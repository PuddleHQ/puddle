// SPDX-License-Identifier: AGPL-3.0-or-later
//! A bulk byte source for the vsock load tests: an HTTP/1.1 server that answers `GET /gate/<n>` with
//! `n` zero bytes once a whole load has connected, and `GET /stall/<n>` with a head and the first
//! 64 KiB of `n` bytes, then nothing until the client leaves. `GET /keepalive/<n>` answers `n` zero bytes
//! and keeps the connection open for the next request, for as long as the client sends them. Test code only.
//!
//! The gate is what makes the load simultaneous: no body starts until `gate` connections have asked
//! for one, so every stream of a run is open at the same moment and the test does not depend on how
//! fast the client starts its transfers. A client that never opens `gate` connections sees silence
//! and its stall detector fires, which is the right failure.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Barrier, Notify};

/// How much of a `/stall/` body is sent before the silence.
pub const STALL_AFTER_BYTES: usize = 65_536;

const CHUNK: usize = 65_536;
const MAX_HEAD: usize = 16_384;

/// The server. Stops accepting when dropped (answers in progress finish or end with their client).
pub struct BulkHost {
    addr: SocketAddr,
    served: Arc<AtomicUsize>,
    stop: Arc<Notify>,
}

impl Drop for BulkHost {
    fn drop(&mut self) {
        self.stop.notify_one();
    }
}

/// What a request line asks for.
#[derive(Debug, PartialEq, Eq)]
enum Ask {
    Gate(u64),
    Stall(u64),
    Keepalive(u64),
    /// Probe: a 16-byte kept-alive answer after a spin of `n` microseconds, with host stamps.
    Delay(u64),
}

/// Probe stamps of `/delay/` requests: (head complete, reply written), on the host's monotonic clock
/// (`QueryPerformanceCounter` on Windows).
pub static DELAY_STAMPS: std::sync::Mutex<Vec<(std::time::Instant, std::time::Instant)>> =
    std::sync::Mutex::new(Vec::new());

/// Reads `GET /gate/<n>`, `GET /stall/<n>` or `GET /keepalive/<n>` from the head of a request.
fn parse_ask(head: &str) -> Option<Ask> {
    let line = head.lines().next()?;
    let mut parts = line.split_whitespace();
    if parts.next()? != "GET" {
        return None;
    }
    let path = parts.next()?;
    let (kind, n) = path.strip_prefix('/')?.split_once('/')?;
    let n = n.parse().ok()?;
    match kind {
        "gate" => Some(Ask::Gate(n)),
        "stall" => Some(Ask::Stall(n)),
        "keepalive" => Some(Ask::Keepalive(n)),
        "delay" => Some(Ask::Delay(n)),
        _ => None,
    }
}

impl BulkHost {
    /// Starts the server on a loopback port; `gate` is how many `/gate/` requests must be waiting
    /// before any of them gets its body.
    ///
    /// # Errors
    ///
    /// When no loopback port can be bound.
    pub async fn start(gate: usize) -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let addr = listener.local_addr()?;
        let served = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(Notify::new());
        tokio::spawn(accept_loop(
            listener,
            Arc::new(Barrier::new(gate)),
            served.clone(),
            stop.clone(),
        ));
        Ok(Self { addr, served, stop })
    }

    /// Where the server listens.
    #[must_use]
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// How many `/gate/` bodies have been sent to the end.
    #[must_use]
    pub fn served(&self) -> usize {
        self.served.load(Ordering::SeqCst)
    }
}

/// Answers every connection on its own task until `stop` is notified, then closes the listener.
async fn accept_loop(
    listener: TcpListener,
    gate: Arc<Barrier>,
    served: Arc<AtomicUsize>,
    stop: Arc<Notify>,
) {
    loop {
        tokio::select! {
            () = stop.notified() => return,
            Ok((tcp, _)) = listener.accept() => {
                let (gate, served) = (gate.clone(), served.clone());
                tokio::spawn(async move {
                    // A client that leaves mid-answer is not the server's problem.
                    let _ = answer(tcp, &gate, &served).await;
                });
            }
        }
    }
}

async fn answer(mut tcp: TcpStream, gate: &Barrier, served: &AtomicUsize) -> std::io::Result<()> {
    let mut head = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let end = loop {
            if let Some(at) = head.windows(4).position(|w| w == b"\r\n\r\n") {
                break at + 4;
            }
            let n = tcp.read(&mut chunk).await?;
            if n == 0 || head.len() + n > MAX_HEAD {
                return Ok(());
            }
            head.extend_from_slice(chunk.get(..n).unwrap_or_default());
        };
        let Some(ask) = parse_ask(&String::from_utf8_lossy(&head)) else {
            return tcp
                .write_all(
                    b"HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                )
                .await;
        };
        match ask {
            Ask::Keepalive(n) => {
                let size = usize::try_from(n).map_or(CHUNK, |n| n.min(CHUNK));
                // One write, so a request costs one round trip and no more.
                let mut reply =
                    reply_head(u64::try_from(size).unwrap_or_default(), "keep-alive").into_bytes();
                reply.resize(reply.len() + size, 0);
                tcp.write_all(&reply).await?;
                served.fetch_add(1, Ordering::SeqCst);
                // The next request starts after this head; a client that does not pipeline leaves nothing.
                head.drain(..end);
            }
            Ask::Delay(us) => {
                let arrived = std::time::Instant::now();
                let until = arrived + std::time::Duration::from_micros(us);
                // A spin, not a timer sleep: the host's timer granularity is what is being measured.
                tokio::task::spawn_blocking(move || {
                    while std::time::Instant::now() < until {
                        std::hint::spin_loop();
                    }
                })
                .await
                .ok();
                let mut reply = reply_head(16, "keep-alive").into_bytes();
                reply.resize(reply.len() + 16, 0);
                tcp.write_all(&reply).await?;
                let written = std::time::Instant::now();
                if let Ok(mut stamps) = DELAY_STAMPS.lock() {
                    stamps.push((arrived, written));
                }
                head.drain(..end);
            }
            Ask::Gate(n) => return answer_gate(tcp, n, gate, served).await,
            Ask::Stall(n) => return answer_stall(tcp, n).await,
        }
    }
}

fn reply_head(length: u64, connection: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/octet-stream\r\ncontent-length: {length}\r\nconnection: {connection}\r\n\r\n"
    )
}

/// `n` zero bytes, once the whole load has asked; then the connection ends.
async fn answer_gate(
    mut tcp: TcpStream,
    n: u64,
    gate: &Barrier,
    served: &AtomicUsize,
) -> std::io::Result<()> {
    tcp.write_all(reply_head(n, "close").as_bytes()).await?;
    let zeros = vec![0u8; CHUNK];
    gate.wait().await;
    let mut left = n;
    while left > 0 {
        let k = usize::try_from(left).map_or(CHUNK, |l| l.min(CHUNK));
        tcp.write_all(zeros.get(..k).unwrap_or_default()).await?;
        left -= k as u64;
    }
    tcp.shutdown().await?;
    served.fetch_add(1, Ordering::SeqCst);
    Ok(())
}

/// The head and the first 64 KiB, then silence until the client leaves.
async fn answer_stall(mut tcp: TcpStream, n: u64) -> std::io::Result<()> {
    tcp.write_all(reply_head(n, "close").as_bytes()).await?;
    let first = usize::try_from(n).map_or(STALL_AFTER_BYTES, |n| n.min(STALL_AFTER_BYTES));
    tcp.write_all(vec![0u8; first].as_slice()).await?;
    let mut chunk = [0u8; 1024];
    // Hold the connection open until the client gives up: read returns when it closes.
    let _closed = tcp.read(&mut chunk).await?;
    Ok(())
}

#[cfg(test)]
mod tests;
