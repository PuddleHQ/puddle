// SPDX-License-Identifier: AGPL-3.0-or-later
//! I tests: a fake guest (yamux client with the agent's settings) on a real per-workspace endpoint
//! (`puddle-ipc`), the real proxy behind it, an in-memory policy and local servers.
#![expect(
    clippy::unwrap_used,
    reason = "helpers outside #[test] functions fail the test by panicking"
)]

use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use puddle_agent_proto::control::PREAMBLE;
use puddle_agent_proto::host::{AgentReport, AgentReports};
use puddle_agent_proto::tokio_yamux::{Control, Session, StreamHandle};
use puddle_agent_proto::yamux::client_config;
use puddle_agent_proto::{AgentMessage, StubDnsTrouble};
use puddle_ipc::IpcRoot;
use puddle_proxy::testing::{
    AnyAddress, CollectingConnectionLog, StaticPolicy, StaticResolver, node_fetch,
};
use puddle_proxy::{AddressCheck, AddressVerdict, Proxy, ProxyConfig, Route};
use puddle_types::{
    BlockReason, CompanySignal, ConnectionDecision, ConnectionEvent, ConnectionOutcome,
    ConnectionReason, Host, LocalCategory, NullSink, PendingId, RefusedReason, WorkspaceId,
};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

pub(crate) const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

pub(crate) fn host(h: &str) -> Host {
    Host::parse_normalised(h).unwrap()
}

fn workspace(name: &str) -> WorkspaceId {
    WorkspaceId::new(name).unwrap()
}

/// A proxy serving one route, its policy and IPC root.
pub(crate) struct Rig {
    pub(crate) policy: Arc<StaticPolicy>,
    pub(crate) log: Arc<CollectingConnectionLog>,
    pub(crate) proxy: Arc<Proxy>,
    root: IpcRoot,
    route: Route,
}

impl Rig {
    fn new(config: &ProxyConfig) -> Self {
        Self::with_resolver(config, StaticResolver::new())
    }

    /// `*.test` names from `resolver`, every address allowed (the servers are on loopback).
    pub(crate) fn with_resolver(config: &ProxyConfig, resolver: StaticResolver) -> Self {
        Self::with_checks(config, resolver, Arc::new(AnyAddress))
    }

    /// As [`Self::with_resolver`], with `check` deciding which resolved addresses may be used.
    pub(crate) fn with_checks(
        config: &ProxyConfig,
        resolver: StaticResolver,
        check: Arc<dyn AddressCheck>,
    ) -> Self {
        Self::with_proxy(config, resolver, check, |proxy| proxy)
    }

    /// As [`Self::with_checks`], with `tune` applied to the proxy before it serves.
    pub(crate) fn with_proxy(
        config: &ProxyConfig,
        resolver: StaticResolver,
        check: Arc<dyn AddressCheck>,
        tune: impl FnOnce(Proxy) -> Proxy,
    ) -> Self {
        let policy = Arc::new(StaticPolicy::new());
        let log = Arc::new(CollectingConnectionLog::new());
        let proxy = Arc::new(tune(
            Proxy::new(policy.clone(), Arc::new(NullSink))
                .with_connection_log(log.clone())
                .with_resolver(Arc::new(resolver))
                .with_address_check(check)
                .with_config(*config),
        ));
        let root = IpcRoot::new().unwrap();
        let route = proxy.serve_route(root.listen().unwrap(), workspace("box"));
        Self {
            policy,
            log,
            proxy,
            root,
            route,
        }
    }

    pub(crate) async fn guest(&self) -> Guest {
        Guest::connect(&self.route).await
    }

    /// The first `count` connection events, waiting up to 5 s for them.
    pub(crate) async fn events(&self, count: usize) -> Vec<ConnectionEvent> {
        let events = self.log.wait_for(count, Duration::from_secs(5)).await;
        assert!(
            events.len() >= count,
            "{count} events expected, got {events:?}"
        );
        events
    }
}

/// Refuses one address as loopback and lets every other through: a stand-in for the real guard,
/// which cannot be told here that `127.0.0.1` is "the public address" the test server lives at.
struct RefuseOneAddress(IpAddr);

impl AddressCheck for RefuseOneAddress {
    fn check(&self, _workspace: &WorkspaceId, addr: SocketAddr) -> AddressVerdict {
        if addr.ip() == self.0 {
            AddressVerdict::Block(BlockReason::LocalToggle(LocalCategory::Loopback))
        } else {
            AddressVerdict::Allow
        }
    }
}

/// One agent connection: a yamux client session on the route.
pub(crate) struct Guest {
    control: Control,
    driver: JoinHandle<()>,
}

impl Drop for Guest {
    fn drop(&mut self) {
        self.driver.abort();
    }
}

impl Guest {
    pub(crate) async fn connect(route: &Route) -> Self {
        let conn = puddle_ipc::connect(route.endpoint().path()).await.unwrap();
        let mut session = Session::new_client(conn, client_config());
        let control = session.control();
        let driver = tokio::spawn(async move { while let Some(Ok(_)) = session.next().await {} });
        Self { control, driver }
    }

    pub(crate) async fn stream(&mut self) -> StreamHandle {
        self.control.open_stream().await.unwrap()
    }

    /// Sends `head` on a new stream and returns the response status code with the reader.
    async fn request(&mut self, head: &str) -> (u16, BufReader<StreamHandle>) {
        let mut stream = self.stream().await;
        stream.write_all(head.as_bytes()).await.unwrap();
        let mut reader = BufReader::new(stream);
        let code = status(&mut reader).await.unwrap();
        (code, reader)
    }

    async fn connect_to(&mut self, authority: &str) -> (u16, BufReader<StreamHandle>) {
        self.request(&format!(
            "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n\r\n"
        ))
        .await
    }
}

/// Reads a response head; returns the status code.
pub(crate) async fn status<R: AsyncRead + Unpin>(reader: &mut BufReader<R>) -> io::Result<u16> {
    let (code, _) = response_head(reader).await?;
    Ok(code)
}

/// Reads a response head; returns the status code and the header lines.
pub(crate) async fn response_head<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
) -> io::Result<(u16, Vec<String>)> {
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    let code = line
        .split(' ')
        .nth(1)
        .and_then(|c| c.parse().ok())
        .ok_or_else(|| io::Error::other(format!("bad status line {line:?}")))?;
    let mut headers = Vec::new();
    loop {
        let mut h = String::new();
        reader.read_line(&mut h).await?;
        if h == "\r\n" || h.is_empty() {
            return Ok((code, headers));
        }
        headers.push(h.trim_end().to_owned());
    }
}

pub(crate) fn header_value(headers: &[String], name: &str) -> Option<String> {
    headers.iter().find_map(|h| {
        let (n, v) = h.split_once(':')?;
        n.eq_ignore_ascii_case(name).then(|| v.trim().to_owned())
    })
}

/// Reads to the end; a reset or other error is returned as is.
pub(crate) async fn read_all<R: AsyncRead + Unpin>(reader: &mut R) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    reader.read_to_end(&mut out).await?;
    Ok(out)
}

/// An echo server: sends back everything, then closes after the client's FIN.
async fn echo_server() -> SocketAddr {
    let listener = TcpListener::bind((LOCAL, 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (mut conn, _) = listener.accept().await.unwrap();
            tokio::spawn(async move {
                let (mut r, mut w) = conn.split();
                let _ = tokio::io::copy(&mut r, &mut w).await;
                let _ = w.shutdown().await;
            });
        }
    });
    addr
}

/// A one-shot HTTP server: reads one request head (and `body_len` body bytes), sends it back to
/// the test, answers with `response`, and closes. Returns its address and a channel with what it
/// received (head + body, and everything after until close).
async fn http_server(
    response: &'static str,
    body_len: usize,
) -> (
    SocketAddr,
    tokio::sync::oneshot::Receiver<(String, Vec<u8>)>,
) {
    let listener = TcpListener::bind((LOCAL, 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let (conn, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(conn);
        let mut head = String::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            head.push_str(&line);
            if line == "\r\n" || line.is_empty() {
                break;
            }
        }
        let mut body = vec![0u8; body_len];
        reader.read_exact(&mut body).await.unwrap();
        reader
            .get_mut()
            .write_all(response.as_bytes())
            .await
            .unwrap();
        reader.get_mut().shutdown().await.unwrap();
        // Anything after the request (a pipelined second request) would arrive here.
        let mut rest = Vec::new();
        let _ = reader.read_to_end(&mut rest).await;
        body.extend(rest);
        let _ = tx.send((head, body));
    });
    (addr, rx)
}

/// One `CONNECT` through `guest`, 64 KiB each way, checked byte for byte. Returns its duration.
/// The 64 KiB connection `i` sends: byte `n` is `(n + i) % 251`. Built once, outside the timed
/// part: in a coverage build, making it per connection costs more than proxying it.
fn echo_payload(i: usize) -> &'static [u8] {
    const LEN: usize = 64 * 1024;
    static BYTES: OnceLock<Vec<u8>> = OnceLock::new();
    let bytes = BYTES.get_or_init(|| {
        (0..LEN + 251)
            .map(|n| u8::try_from(n % 251).unwrap())
            .collect()
    });
    bytes.split_at(i % 251).1.split_at(LEN).0
}

async fn round_trip(control: &mut Control, authority: &str, i: usize) -> io::Result<Duration> {
    let payload = echo_payload(i);
    let started = Instant::now();
    let mut stream = control
        .open_stream()
        .await
        .map_err(|e| io::Error::other(format!("open: {e:?}")))?;
    stream
        .write_all(format!("CONNECT {authority} HTTP/1.1\r\n\r\n").as_bytes())
        .await?;
    let mut reader = BufReader::new(stream);
    let code = status(&mut reader).await?;
    if code != 200 {
        return Err(io::Error::other(format!("connection {i}: status {code}")));
    }
    let (mut rd, mut wr) = tokio::io::split(reader);
    let upload = async {
        wr.write_all(payload).await?;
        wr.shutdown().await
    };
    let mut back = Vec::new();
    let download = rd.read_to_end(&mut back);
    let (up, down) = tokio::join!(upload, download);
    up?;
    down?;
    if back != payload {
        return Err(io::Error::other(format!("connection {i}: echo mismatch")));
    }
    Ok(started.elapsed())
}

mod connections;
mod limits_and_addresses;
mod plain_http;
mod reports;
