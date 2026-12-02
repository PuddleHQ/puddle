// SPDX-License-Identifier: AGPL-3.0-or-later
//! Plain HTTP on a kept-alive guest connection: every request is decided, judged and recorded on
//! its own, a request for the same host reuses the upstream connection, and nothing a request
//! leaves behind (a pipelined request, a body the server did not wait for, a head cut in pieces)
//! is read as more than it is.
#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "helpers outside #[test] functions fail the test by panicking"
)]

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use puddle_proxy::testing::StaticResolver;
use puddle_proxy::{AddressCheck, AddressVerdict, ProxyConfig};
use puddle_types::{
    BlockReason, ConnectionDecision, ConnectionOutcome, ConnectionReason, LocalCategory,
    ReasonCode, WorkspaceId,
};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

use super::route::{LOCAL, Rig, header_value, host, read_all, response_head};

/// A request as a [`keep_alive_server`] saw it: `METHOD path` and the body.
type Request = (String, Vec<u8>);

/// What a [`keep_alive_server`] saw: each request as `METHOD path` with its body, and how many
/// connections it accepted.
#[derive(Clone, Default)]
pub(crate) struct Seen {
    requests: Arc<Mutex<Vec<Request>>>,
    accepts: Arc<AtomicUsize>,
}

impl Seen {
    fn requests(&self) -> Vec<Request> {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn lines(&self) -> Vec<String> {
        self.requests().into_iter().map(|(line, _)| line).collect()
    }

    fn accepts(&self) -> usize {
        self.accepts.load(Ordering::SeqCst)
    }
}

/// An HTTP/1.1 server that keeps its connections open. Each request's answer depends on its
/// path: `/early` is a `413` sent before the body is read (then the server closes), `/204` and
/// `/304` have no body, `/chunked` is chunked, `/close` runs to the end of the connection, `/drop`
/// closes with no answer, `/silent` never answers, `/short` sends 3 of the 10 bytes it announces
/// and closes, `/extra` is followed by a second answer nobody asked for, a `HEAD` gets a length
/// and no body, and anything else gets its own path back as the body.
pub(crate) async fn keep_alive_server() -> (SocketAddr, Seen) {
    let listener = TcpListener::bind((LOCAL, 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Seen::default();
    let shared = seen.clone();
    tokio::spawn(async move {
        while let Ok((conn, _)) = listener.accept().await {
            shared.accepts.fetch_add(1, Ordering::SeqCst);
            let seen = shared.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(conn);
                while let Some(close) = serve_one(&mut reader, &seen).await {
                    if close {
                        let _ = reader.get_mut().shutdown().await;
                        return;
                    }
                }
            });
        }
    });
    (addr, seen)
}

/// Serves one request; `None` at the end of the connection, `Some(true)` when the server closes.
async fn serve_one(reader: &mut BufReader<tokio::net::TcpStream>, seen: &Seen) -> Option<bool> {
    let mut line = String::new();
    if reader.read_line(&mut line).await.ok()? == 0 {
        return None;
    }
    let mut parts = line.split(' ');
    let (method, path) = (parts.next()?.to_owned(), parts.next()?.to_owned());
    let (mut length, mut chunked) = (0, false);
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).await.ok()?;
        let lower = header.to_ascii_lowercase();
        if let Some(value) = lower.strip_prefix("content-length:") {
            length = value.trim().parse().ok()?;
        }
        chunked |= lower.starts_with("transfer-encoding:") && lower.contains("chunked");
        if header == "\r\n" || header.is_empty() {
            break;
        }
    }
    let label = format!("{method} {path}");
    match path.as_str() {
        "/drop" => return Some(true),
        "/silent" => {
            // simulated server that accepts the request and never answers; the test cuts it off first
            tokio::time::sleep(Duration::from_secs(10)).await;
            return Some(true);
        }
        _ => {}
    }
    if path == "/early" {
        seen.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((label, Vec::new()));
        let answer =
            "HTTP/1.1 413 Payload Too Large\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
        reader.get_mut().write_all(answer.as_bytes()).await.ok()?;
        return Some(true);
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).await.ok()?;
    if chunked {
        loop {
            let mut size = String::new();
            reader.read_line(&mut size).await.ok()?;
            let size = usize::from_str_radix(size.trim(), 16).ok()?;
            let mut piece = vec![0; size + 2];
            reader.read_exact(&mut piece).await.ok()?;
            if size == 0 {
                break;
            }
            body.extend_from_slice(&piece[..size]);
        }
    }
    seen.requests
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((label, body));
    let (answer, close) = match (method.as_str(), path.as_str()) {
        ("HEAD", _) => (
            "HTTP/1.1 200 OK\r\ncontent-length: 4\r\n\r\n".to_owned(),
            false,
        ),
        (_, "/204") => ("HTTP/1.1 204 No Content\r\n\r\n".to_owned(), false),
        (_, "/304") => (
            "HTTP/1.1 304 Not Modified\r\ncontent-length: 4\r\n\r\n".to_owned(),
            false,
        ),
        (_, "/chunked") => (
            "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n".to_owned(),
            false,
        ),
        (_, "/close") => ("HTTP/1.1 200 OK\r\n\r\nuntil-close".to_owned(), true),
        (_, "/short") => ("HTTP/1.1 200 OK\r\ncontent-length: 10\r\n\r\nabc".to_owned(), true),
        (_, "/extra") => (
            "HTTP/1.1 200 OK\r\ncontent-length: 6\r\n\r\n/extraHTTP/1.1 200 OK\r\ncontent-length: 6\r\n\r\npoison"
                .to_owned(),
            false,
        ),
        _ => (
            format!(
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{path}",
                path.len()
            ),
            false,
        ),
    };
    reader.get_mut().write_all(answer.as_bytes()).await.ok()?;
    Some(close)
}

/// One response as the guest reads it: status, header lines and the body its framing gives.
pub(crate) struct Answer {
    pub(crate) code: u16,
    headers: Vec<String>,
    pub(crate) body: Vec<u8>,
}

impl Answer {
    fn closes(&self) -> bool {
        header_value(&self.headers, "connection").is_some_and(|v| v.eq_ignore_ascii_case("close"))
    }
}

pub(crate) async fn answer<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
    method: &str,
) -> Answer {
    let (code, headers) = response_head(reader).await.unwrap();
    let mut body = Vec::new();
    let no_body = method == "HEAD" || code == 204 || code == 304 || (100..200).contains(&code);
    if no_body {
    } else if let Some(length) = header_value(&headers, "content-length") {
        body = vec![0; length.parse().unwrap()];
        reader.read_exact(&mut body).await.unwrap();
    } else if header_value(&headers, "transfer-encoding").is_some() {
        loop {
            let mut size = String::new();
            reader.read_line(&mut size).await.unwrap();
            let size = usize::from_str_radix(size.trim(), 16).unwrap();
            let mut piece = vec![0; size + 2];
            reader.read_exact(&mut piece).await.unwrap();
            if size == 0 {
                break;
            }
            body.extend_from_slice(&piece[..size]);
        }
    } else {
        reader.read_to_end(&mut body).await.unwrap();
    }
    Answer {
        code,
        headers,
        body,
    }
}

/// A rig that knows `web.test`, `other.test` and `evil.test` (all on loopback) and allows the
/// first two.
fn rig(config: &ProxyConfig) -> Rig {
    let rig = Rig::with_resolver(
        config,
        StaticResolver::new()
            .with("web.test", &[LOCAL])
            .with("other.test", &[LOCAL])
            .with("evil.test", &[LOCAL]),
    );
    rig.policy.allow(&host("web.test"));
    rig.policy.allow(&host("other.test"));
    rig
}

pub(crate) fn get(host: &str, server: SocketAddr, path: &str) -> String {
    format!(
        "GET http://{host}:{}{path} HTTP/1.1\r\nHost: {host}\r\n\r\n",
        server.port()
    )
}

/// Reads to the end within 5 s: the proxy ended the connection.
async fn ended<R: AsyncRead + Unpin>(reader: &mut R) -> Vec<u8> {
    tokio::time::timeout(Duration::from_secs(5), read_all(reader))
        .await
        .expect("the proxy kept the connection open")
        .unwrap_or_default()
}

mod reuse_and_decisions;
mod framing_and_limits;
mod failures_and_records;
