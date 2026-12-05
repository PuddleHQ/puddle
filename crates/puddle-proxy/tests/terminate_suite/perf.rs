// SPDX-License-Identifier: AGPL-3.0-or-later
//! Throughput of a terminated connection against a spliced one: a 256 MiB upload and a 256 MiB
//! download of the same server, once decrypted by the proxy and once passed through.
//!
//! Slow and only meaningful in a release build, so they are ignored by default. The nightly `perf`
//! workflow runs them; by hand:
//!
//! ```text
//! cargo nextest run --release -p puddle-proxy --test terminate_suite -E "test(/^perf::/)" --run-ignored only --no-capture
//! ```
//!
//! Each test prints what it measured and then asserts a ceiling. The goal (decrypting costs at most
//! ten percent more than splicing) is for a quiet machine, not for a shared runner, where wall times
//! move a lot with other load, so the ceilings sit well above what a release build measured on a
//! workstation (the number is in each constant's comment). They catch a collapse, not a drift: raise
//! one only with a new measurement. Every measured transfer also prints the CPU time the whole
//! process used (user and system), which moves less than the wall time.
//!
//! The rig captures every log line at TRACE level into memory; these tests turn that off first
//! ([`silence_logs`]), because formatting each HTTP/2 and yamux frame event roughly doubled the
//! CPU of an HTTP/2 transfer and added about 90 KiB per idle HTTP/2 connection.
#![expect(clippy::unwrap_used, reason = "tests fail by panicking")]
use crate::terminate_support;

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use terminate_support::{Client, Flaw, Pki, RigBuilder, host, read_response};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

const MIB: usize = 1024 * 1024;

/// Terminated over spliced wall time for the same HTTP/1.1 transfer: 1.27 measured, goal 1.1.
const MAX_TERMINATED_TO_SPLICED: f64 = 2.0;
/// HTTP/2 terminated over HTTP/2 spliced: 0.92 measured.
const MAX_H2_TERMINATED_TO_SPLICED: f64 = 2.0;
/// Resident KiB one idle connection adds to the whole test process, per kind (measured 84, 114,
/// 119 and 161: the ceilings are twice that, rounded).
const MAX_IDLE_KIB: [(&str, usize); 4] = [
    ("spliced", 170),
    ("spliced-h2", 230),
    ("h1", 240),
    ("h2", 320),
];

/// Installs a global subscriber that drops every event, so the rig's own log capture, which
/// would format each event, fails to install and costs nothing. Call it before the first rig. It also
/// reads the allocator's wipe switch (`zeroing_alloc`).
fn silence_logs() {
    crate::zeroing_alloc::configure_from_env();
    let _ = tracing::subscriber::set_global_default(tracing::subscriber::NoSubscriber::default());
}

/// The (user, system) CPU seconds this process has used so far, from `/proc` (so Linux only:
/// elsewhere there is no CPU figure and the wall time stands alone). The clock tick is 100 Hz on
/// every Linux the project runs on.
fn cpu_seconds() -> Option<(f64, f64)> {
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    // Fields 14 and 15 (utime, stime), counted after the parenthesised name.
    let mut ticks = stat
        .rsplit_once(')')?
        .1
        .split_whitespace()
        .skip(11)
        .map(|field| field.parse::<f64>().ok().map(|t| t / 100.0));
    Some((ticks.next()??, ticks.next()??))
}

/// Runs a transfer and prints its wall time and, where the platform tells, the CPU it used.
#[expect(
    clippy::print_stderr,
    reason = "a measurement for the person running it by hand"
)]
async fn measured(label: &str, transfer: impl Future<Output = Duration>) -> Duration {
    let before = cpu_seconds();
    let took = transfer.await;
    let cpu = match (before, cpu_seconds()) {
        (Some((user, system)), Some((user_after, system_after))) => format!(
            "user {:.3} system {:.3}",
            user_after - user,
            system_after - system
        ),
        _ => "cpu unknown".to_owned(),
    };
    eprintln!("M {label} wall {:.3} {cpu}", took.as_secs_f64());
    took
}

/// A server that drains `Content-Length` bytes of a POST and answers with that many bytes of
/// `x`: the same work for both paths, with no per-request allocation of the body.
async fn bulk_server(pki: &Pki, name: &str) -> std::net::SocketAddr {
    let acceptor = TlsAcceptor::from(pki.server_config(name, Flaw::None));
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                // The answer goes out as a head and then a body: without this, Nagle holds the body
                // until the peer's delayed ACK (about 40 ms) and every small request measures that.
                tcp.set_nodelay(true).unwrap();
                let Ok(tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let mut reader = BufReader::new(tls);
                loop {
                    let mut length = 0_usize;
                    let mut line = String::new();
                    if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                        return;
                    }
                    loop {
                        let mut h = String::new();
                        reader.read_line(&mut h).await.unwrap();
                        if h == "\r\n" {
                            break;
                        }
                        if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                            length = v.trim().parse().unwrap();
                        }
                    }
                    let mut left = length;
                    let mut buf = vec![0_u8; 256 * 1024];
                    while left > 0 {
                        let take = left.min(buf.len());
                        let n = reader.read(buf.split_at_mut(take).0).await.unwrap();
                        assert_ne!(n, 0);
                        left -= n;
                    }
                    let head = format!("HTTP/1.1 200 OK\r\ncontent-length: {length}\r\n\r\n");
                    reader.get_mut().write_all(head.as_bytes()).await.unwrap();
                    let chunk = vec![b'x'; 256 * 1024];
                    let mut left = length;
                    while left > 0 {
                        let n = left.min(chunk.len());
                        reader
                            .get_mut()
                            .write_all(chunk.split_at(n).0)
                            .await
                            .unwrap();
                        left -= n;
                    }
                    reader.get_mut().flush().await.unwrap();
                }
            });
        }
    });
    addr
}

async fn transfer(client: &mut Client, host: &str, mib: usize) -> Duration {
    let started = Instant::now();
    // Upload and read at once: a yamux stream whose reader is idle does not get its window back.
    let (read, mut write) = tokio::io::split(&mut client.stream);
    let mut read = BufReader::new(read);
    let upload = async {
        write
            .write_all(
                format!(
                    "POST /bulk HTTP/1.1\r\nHost: {host}\r\nContent-Length: {}\r\n\r\n",
                    mib * MIB
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let chunk = vec![b'u'; 64 * 1024];
        let mut left = mib * MIB;
        while left > 0 {
            let n = left.min(chunk.len());
            write.write_all(chunk.split_at(n).0).await.unwrap();
            left -= n;
        }
        write.flush().await.unwrap();
    };
    let (response, ()) = tokio::join!(read_response(&mut read, "POST"), upload);
    let response = response.unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(response.body.len(), mib * MIB);
    assert!(response.body.iter().all(|b| *b == b'x'));
    started.elapsed()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a 256 MiB transfer, meaningful only in a release build; run by the nightly perf workflow or by hand"]
async fn terminating_costs_little_next_to_splicing() {
    silence_logs();
    let pki = Pki::new();
    let bound = bulk_server(&pki, "bound.test").await;
    let spliced = bulk_server(&pki, "unbound.test").await;
    let rig = RigBuilder::new(&pki)
        .name("bound.test", bound)
        .name("unbound.test", spliced)
        .allow(vec!["bound.test", "unbound.test"])
        .build();
    let _ = host("bound.test");
    let mut guest = rig.guest();
    let mut decrypted = guest.tls("bound.test:443", None).await.unwrap();
    let mut passed = guest
        .tls_trusting("unbound.test:443", std::slice::from_ref(&pki.root))
        .await
        .unwrap();
    // Warm both paths, then measure each twice and keep the faster run.
    transfer(&mut decrypted, "bound.test", 16).await;
    transfer(&mut passed, "unbound.test", 16).await;
    for mib in [32, 64, 128] {
        let t = transfer(&mut decrypted, "bound.test", mib).await;
        eprintln!("T {mib} {t:?}");
    }
    let mut best_terminated = Duration::MAX;
    let mut best_spliced = Duration::MAX;
    for _ in 0..2 {
        best_spliced =
            best_spliced.min(measured("spliced", transfer(&mut passed, "unbound.test", 256)).await);
        best_terminated = best_terminated
            .min(measured("terminated", transfer(&mut decrypted, "bound.test", 256)).await);
    }
    let ratio = best_terminated.as_secs_f64() / best_spliced.as_secs_f64();
    eprintln!(
        "256 MiB up and 256 MiB down: terminated {best_terminated:.2?}, spliced {best_spliced:.2?}, ratio {ratio:.2}"
    );
    assert!(
        ratio <= MAX_TERMINATED_TO_SPLICED,
        "terminating cost {ratio:.2} times splicing, above {MAX_TERMINATED_TO_SPLICED}"
    );
    let _ = Arc::strong_count(&rig.ca);
}

/// Scrubbed over plain wall time for the same HTTP/1.1 transfer from a host a secret is for (the
/// answer is searched for the real value in every form, and streams without a length).
const MAX_SCRUBBED_TO_PLAIN: f64 = 2.0;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a 256 MiB transfer, meaningful only in a release build; run by the nightly perf workflow or by hand"]
async fn scrubbing_answers_costs_little_next_to_not_scrubbing() {
    silence_logs();
    let pki = Pki::new();
    let server = bulk_server(&pki, "bound.test").await;
    let plain = RigBuilder::new(&pki).name("bound.test", server).build();
    let stand_ins = Arc::new(puddle_proxy::StandIns::new());
    for n in 0..8 {
        let name = format!("SECRET_{n}");
        stand_ins
            .insert(
                puddle_proxy::StandIn::new(
                    puddle_proxy::StandInOrigin::Secret,
                    &name,
                    &puddle_proxy::secret_stand_in(&name).unwrap(),
                    puddle_proxy::SecretValue::new(format!("sk-live-{n}-5c1d9e0a47b2a9f0e1d2c3b4")),
                    puddle_proxy::TerminationSet::parse(["bound.test"]).unwrap(),
                )
                .unwrap(),
            )
            .unwrap();
    }
    let scrubbed = RigBuilder::new(&pki)
        .name("bound.test", server)
        .stand_ins(&stand_ins)
        .build();
    let mut plain_guest = plain.guest();
    let mut scrubbed_guest = scrubbed.guest();
    let mut without = plain_guest.tls("bound.test:443", None).await.unwrap();
    let mut with = scrubbed_guest.tls("bound.test:443", None).await.unwrap();
    transfer(&mut without, "bound.test", 16).await;
    transfer(&mut with, "bound.test", 16).await;
    let mut best_plain = Duration::MAX;
    let mut best_scrubbed = Duration::MAX;
    for _ in 0..3 {
        best_plain =
            best_plain.min(measured("unscrubbed", transfer(&mut without, "bound.test", 256)).await);
        best_scrubbed =
            best_scrubbed.min(measured("scrubbed", transfer(&mut with, "bound.test", 256)).await);
    }
    let ratio = best_scrubbed.as_secs_f64() / best_plain.as_secs_f64();
    eprintln!(
        "256 MiB up and 256 MiB down, 8 secrets for the host: scrubbed {best_scrubbed:.2?}, not scrubbed {best_plain:.2?}, ratio {ratio:.2}"
    );
    assert!(
        ratio <= MAX_SCRUBBED_TO_PLAIN,
        "scrubbing cost {ratio:.2} times not scrubbing, above {MAX_SCRUBBED_TO_PLAIN}"
    );
}

/// A response bigger than a yamux stream window has to arrive although the guest sends nothing
/// while it waits: the proxy's writer stalled on a full window until its guest side was read.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_download_larger_than_the_stream_window_arrives() {
    let pki = Pki::new();
    let bound = bulk_server(&pki, "bound.test").await;
    let rig = RigBuilder::new(&pki).name("bound.test", bound).build();
    let mut guest = rig.guest();
    for _ in 0..8 {
        let mut client = guest.tls("bound.test:443", None).await.unwrap();
        let took = tokio::time::timeout(
            Duration::from_secs(20),
            transfer(&mut client, "bound.test", 40),
        )
        .await;
        assert!(took.is_ok(), "40 MiB up and down stalled");
    }
}

/// A server that answers `GET /<n>` with `n` bytes of `x` and counts in `written` the answer bytes
/// it has handed to the proxy.
async fn sized_server(pki: &Pki, name: &str, written: Arc<AtomicUsize>) -> std::net::SocketAddr {
    let acceptor = TlsAcceptor::from(pki.server_config(name, Flaw::None));
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            let written = written.clone();
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let mut reader = BufReader::new(tls);
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                        return;
                    }
                    let size: usize = line
                        .split(' ')
                        .nth(1)
                        .and_then(|path| path.trim_start_matches('/').parse().ok())
                        .unwrap();
                    loop {
                        let mut h = String::new();
                        reader.read_line(&mut h).await.unwrap();
                        if h == "\r\n" {
                            break;
                        }
                    }
                    let head = format!("HTTP/1.1 200 OK\r\ncontent-length: {size}\r\n\r\n");
                    reader.get_mut().write_all(head.as_bytes()).await.unwrap();
                    let chunk = vec![b'x'; 256 * 1024];
                    let mut left = size;
                    while left > 0 {
                        let n = left.min(chunk.len());
                        if reader
                            .get_mut()
                            .write_all(chunk.split_at(n).0)
                            .await
                            .is_err()
                        {
                            return;
                        }
                        left -= n;
                        written.fetch_add(n, Ordering::SeqCst);
                    }
                    reader.get_mut().flush().await.unwrap();
                }
            });
        }
    });
    addr
}

/// The guest sends a second request while the first answer's download is stalled on a full yamux
/// window: the proxy must keep the second request's bytes (not read and drop them while it waits
/// on the window), and the first download must finish once the guest reads.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pipelined_request_sent_during_a_stalled_download_is_kept() {
    const FIRST: usize = 48 * MIB;
    let pki = Pki::new();
    let written = Arc::new(AtomicUsize::new(0));
    let bound = sized_server(&pki, "bound.test", written.clone()).await;
    let rig = RigBuilder::new(&pki).name("bound.test", bound).build();
    let mut guest = rig.guest();
    let mut client = guest.tls("bound.test:443", None).await.unwrap();
    client
        .send(format!("GET /{FIRST} HTTP/1.1\r\nHost: bound.test\r\n\r\n").as_bytes())
        .await;
    // The guest reads nothing, so once the server's count stops short of the whole answer the
    // proxy's writer is stalled on a full yamux window.
    let mut last = usize::MAX;
    // flake-ok: the guest reads nothing meanwhile, so a count that holds still can only be a stall; a wrong guess only weakens the test.
    while last != written.load(Ordering::SeqCst) || last == 0 {
        last = written.load(Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    assert!(
        last < FIRST,
        "the whole answer fit in the buffers: no stall"
    );
    client
        .send(b"GET /5 HTTP/1.1\r\nHost: bound.test\r\n\r\n")
        .await;
    let both = tokio::time::timeout(Duration::from_secs(20), async {
        let first = client.response("GET").await;
        let second = client.response("GET").await;
        (first, second)
    })
    .await;
    let (first, second) = both.expect("the first download or the pipelined second answer stalled");
    assert_eq!(first.status, 200);
    assert_eq!(first.body.len(), FIRST);
    assert!(first.body.iter().all(|b| *b == b'x'));
    assert_eq!(second.status, 200);
    assert_eq!(second.body, b"xxxxx");
}

// ---------------------------------------------------------------------------------------------
// HTTP/2: throughput next to HTTP/1.1, and memory per idle connection.

mod h2_perf {
    use super::*;
    use bytes::Bytes;
    use http_body_util::BodyExt as _;
    use terminate_support::h2_rig::{H2Guest, H2Server, Handler, ReqBody};

    /// An HTTP/2 server with the bulk server's behaviour: drain the request body, answer with as
    /// many bytes of `x` as it had.
    pub(super) async fn bulk_h2_server(pki: &Pki, name: &str) -> H2Server {
        let chunk = Bytes::from(vec![b'x'; 256 * 1024]);
        let handler: Handler = Arc::new(move |request, _| {
            let chunk = chunk.clone();
            Box::pin(async move {
                let mut body = request.into_body();
                let mut total = 0_usize;
                while let Some(frame) = body.frame().await {
                    if let Ok(data) = frame.unwrap().into_data() {
                        total += data.len();
                    }
                }
                let stream = futures_util::stream::unfold(total, move |left| {
                    let chunk = chunk.clone();
                    async move {
                        if left == 0 {
                            return None;
                        }
                        let n = left.min(chunk.len());
                        Some((
                            Ok::<_, terminate_support::h2_rig::BoxError>(http_body::Frame::data(
                                chunk.slice(..n),
                            )),
                            left - n,
                        ))
                    }
                });
                http::Response::new(http_body_util::StreamBody::new(stream).boxed_unsync())
            })
        });
        H2Server::bulk(pki, name, handler).await
    }

    pub(super) async fn transfer_h2(client: &mut H2Guest, host: &str, mib: usize) -> Duration {
        let started = Instant::now();
        let chunk = Bytes::from(vec![b'u'; 64 * 1024]);
        let total = mib * MIB;
        let body: ReqBody =
            http_body_util::StreamBody::new(futures_util::stream::unfold(total, move |left| {
                let chunk = chunk.clone();
                async move {
                    if left == 0 {
                        return None;
                    }
                    let n = left.min(chunk.len());
                    Some((
                        Ok::<_, terminate_support::h2_rig::BoxError>(http_body::Frame::data(
                            chunk.slice(..n),
                        )),
                        left - n,
                    ))
                }
            }))
            .boxed_unsync();
        let request = http::Request::builder()
            .method("POST")
            .uri(format!("https://{host}/bulk"))
            .header("content-length", total.to_string())
            .body(body)
            .unwrap();
        let response = client.sender.send_request(request).await.unwrap();
        assert_eq!(response.status(), 200);
        let mut body = response.into_body();
        let mut got = 0_usize;
        while let Some(frame) = body.frame().await {
            if let Ok(data) = frame.unwrap().into_data() {
                assert!(data.iter().all(|b| *b == b'x'));
                got += data.len();
            }
        }
        assert_eq!(got, total);
        started.elapsed()
    }

    pub(super) fn rss_kib() -> usize {
        std::fs::read_to_string("/proc/self/status")
            .unwrap()
            .lines()
            .find_map(|l| l.strip_prefix("VmRSS:"))
            .and_then(|v| v.trim().trim_end_matches("kB").trim().parse().ok())
            .unwrap()
    }

    /// The resident memory once it stops moving: two readings 100 ms apart within 512 KiB of each
    /// other (at most ten seconds of waiting, then the last reading).
    pub(super) async fn settled_rss_kib() -> usize {
        let mut last = rss_kib();
        // flake-ok: samples at a fixed 100 ms spacing and settles for the last reading on timeout, a measurement not a pass condition.
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let now = rss_kib();
            if now.abs_diff(last) <= 512 {
                return now;
            }
            last = now;
        }
        last
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a 256 MiB transfer, meaningful only in a release build; run by the nightly perf workflow or by hand"]
async fn http2_costs_little_next_to_http11() {
    use h2_perf::{bulk_h2_server, transfer_h2};
    silence_logs();
    let pki = Pki::new();
    let h1 = bulk_server(&pki, "bound.test").await;
    let h2 = bulk_h2_server(&pki, "bound.test").await;
    let h2_spliced = bulk_h2_server(&pki, "unbound.test").await;
    let rig_h1 = RigBuilder::new(&pki).name("bound.test", h1).build();
    let rig_h2 = RigBuilder::new(&pki)
        .name("bound.test", h2.addr)
        .name("unbound.test", h2_spliced.addr)
        .allow(vec!["bound.test", "unbound.test"])
        .build();
    let rig_translated = RigBuilder::new(&pki).name("bound.test", h1).build();
    let mut g1 = rig_h1.guest();
    let mut g2 = rig_h2.guest();
    let mut g3 = rig_translated.guest();
    let mut g4 = rig_h2.guest();
    let mut http11 = g1.tls("bound.test:443", None).await.unwrap();
    let mut http2 = g2.h2_bulk("bound.test:443").await;
    let mut translated = g3.h2_bulk("bound.test:443").await;
    // The same two endpoints with nothing decrypted in between: what HTTP/2 costs by itself.
    let mut passed = {
        let (code, reader) = g4.connect_to("unbound.test:443").await;
        assert_eq!(code, 200);
        let config =
            terminate_support::Guest::client_config(std::slice::from_ref(&pki.root), &[b"h2"]);
        let tls = tokio_rustls::TlsConnector::from(Arc::new(config))
            .connect(
                rustls::pki_types::ServerName::try_from("unbound.test".to_owned()).unwrap(),
                reader,
            )
            .await
            .unwrap();
        terminate_support::Guest::h2_over_bulk(Client {
            alpn: Some(b"h2".to_vec()),
            stream: BufReader::new(tls),
        })
        .await
    };
    transfer(&mut http11, "bound.test", 16).await;
    transfer_h2(&mut http2, "bound.test", 16).await;
    transfer_h2(&mut translated, "bound.test", 16).await;
    transfer_h2(&mut passed, "unbound.test", 16).await;
    let mut best = [Duration::MAX; 4];
    for _ in 0..3 {
        best[0] =
            best[0].min(measured("h1 terminated", transfer(&mut http11, "bound.test", 256)).await);
        best[1] = best[1]
            .min(measured("h2 terminated", transfer_h2(&mut http2, "bound.test", 256)).await);
        best[2] = best[2].min(
            measured(
                "h2 translated",
                transfer_h2(&mut translated, "bound.test", 256),
            )
            .await,
        );
        best[3] = best[3]
            .min(measured("h2 spliced", transfer_h2(&mut passed, "unbound.test", 256)).await);
    }
    eprintln!(
        "256 MiB up and 256 MiB down: HTTP/1.1 terminated {:.2?}; HTTP/2 spliced {:.2?}, terminated {:.2?} (ratio {:.2}), terminated to an HTTP/1.1 server {:.2?}",
        best[0],
        best[3],
        best[1],
        best[1].as_secs_f64() / best[3].as_secs_f64(),
        best[2],
    );
    let ratio = best[1].as_secs_f64() / best[3].as_secs_f64();
    assert!(
        ratio <= MAX_H2_TERMINATED_TO_SPLICED,
        "terminated HTTP/2 cost {ratio:.2} times spliced HTTP/2, above {MAX_H2_TERMINATED_TO_SPLICED}"
    );
}

/// An HTTP/2 connection to `unbound.test`, which is spliced: the guest and the server talk TLS
/// to each other.
async fn spliced_h2(
    guest: &mut terminate_support::Guest,
    pki: &Pki,
) -> terminate_support::h2_rig::H2Guest {
    let (code, reader) = guest.connect_to("unbound.test:443").await;
    assert_eq!(code, 200);
    let config = terminate_support::Guest::client_config(std::slice::from_ref(&pki.root), &[b"h2"]);
    let tls = tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(
            rustls::pki_types::ServerName::try_from("unbound.test".to_owned()).unwrap(),
            reader,
        )
        .await
        .unwrap();
    terminate_support::Guest::h2_over(Client {
        alpn: Some(b"h2".to_vec()),
        stream: BufReader::new(tls),
    })
    .await
}

/// Resident memory the process gains per idle connection, measured in a process of its own per
/// kind of connection (a heap that an earlier kind grew and freed would flatter the next).
#[expect(
    clippy::print_stderr,
    reason = "a measurement for the person running it by hand"
)]
async fn idle_memory(kind: &str) {
    use h2_perf::{bulk_h2_server, settled_rss_kib};
    const N: usize = 400;
    silence_logs();
    let pki = Pki::new();
    let h1 = bulk_server(&pki, "bound.test").await;
    let spliced = bulk_server(&pki, "unbound.test").await;
    let h2 = bulk_h2_server(&pki, "bound.test").await;
    let h2_spliced = bulk_h2_server(&pki, "unbound.test").await;
    let rig = RigBuilder::new(&pki)
        .name("bound.test", if kind == "h2" { h2.addr } else { h1 })
        .name(
            "unbound.test",
            if kind == "spliced-h2" {
                h2_spliced.addr
            } else {
                spliced
            },
        )
        .allow(vec!["bound.test", "unbound.test"])
        .build();
    let mut guest = rig.guest();
    // Warm up the allocator, the TLS tables and the runtime, then take the baseline.
    for _ in 0..16 {
        match kind {
            "h2" => {
                let mut c = guest.h2("bound.test:443", &[b"h2"]).await;
                c.get("bound.test", "/").await;
            }
            "spliced-h2" => {
                let mut c = spliced_h2(&mut guest, &pki).await;
                c.get("unbound.test", "/").await;
            }
            "spliced" => {
                let mut c = guest
                    .tls_trusting("unbound.test:443", std::slice::from_ref(&pki.root))
                    .await
                    .unwrap();
                c.get("unbound.test", "/").await;
            }
            _ => {
                let mut c = guest.tls("bound.test:443", None).await.unwrap();
                c.get("bound.test", "/").await;
            }
        }
    }
    let before = settled_rss_kib().await;
    let mut held_h1 = Vec::new();
    let mut held_h2 = Vec::new();
    for _ in 0..N {
        match kind {
            "h2" => {
                let mut c = guest.h2("bound.test:443", &[b"h2"]).await;
                assert_eq!(c.get("bound.test", "/").await.status, 200);
                held_h2.push(c);
            }
            "spliced-h2" => {
                let mut c = spliced_h2(&mut guest, &pki).await;
                c.get("unbound.test", "/").await;
                held_h2.push(c);
            }
            "spliced" => {
                let mut c = guest
                    .tls_trusting("unbound.test:443", std::slice::from_ref(&pki.root))
                    .await
                    .unwrap();
                c.get("unbound.test", "/").await;
                held_h1.push(c);
            }
            _ => {
                let mut c = guest.tls("bound.test:443", None).await.unwrap();
                c.get("bound.test", "/").await;
                held_h1.push(c);
            }
        }
    }
    let grown = settled_rss_kib().await.saturating_sub(before);
    eprintln!(
        "{kind}: {} KiB per idle connection ({N} connections, whole test process: proxy, guest and server)",
        grown / N
    );
    let ceiling = MAX_IDLE_KIB.iter().find(|(k, _)| *k == kind).unwrap().1;
    assert!(
        grown / N <= ceiling,
        "{kind}: {} KiB per idle connection, above {ceiling}",
        grown / N
    );
    drop((held_h1, held_h2));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "measures resident memory of the whole test process; run by the nightly perf workflow or by hand in a release build"]
async fn memory_of_an_idle_spliced_connection() {
    idle_memory("spliced").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "measures resident memory of the whole test process; run by the nightly perf workflow or by hand in a release build"]
async fn memory_of_an_idle_spliced_http2_connection() {
    idle_memory("spliced-h2").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "measures resident memory of the whole test process; run by the nightly perf workflow or by hand in a release build"]
async fn memory_of_an_idle_terminated_http11_connection() {
    idle_memory("h1").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "measures resident memory of the whole test process; run by the nightly perf workflow or by hand in a release build"]
async fn memory_of_an_idle_terminated_http2_connection() {
    idle_memory("h2").await;
}

/// One kept-alive HTTP/1.1 connection through the terminating proxy: a small POST and its same-sized
/// answer, many times in a row. Prints the median and the 99th percentile of the round trip, which
/// is what an allocator's per-call cost shows in (a bulk transfer moves a few large blocks, this
/// moves many small ones).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a latency measurement, meaningful only in a release build; run by the nightly perf workflow or by hand"]
async fn small_requests_on_a_kept_alive_connection() {
    const REQUESTS: usize = 5000;
    const BODY: usize = 1024;
    /// A median round trip through the proxy on a shared runner is well under a millisecond; this
    /// catches a collapse, not a drift.
    const MAX_MEDIAN: Duration = Duration::from_millis(20);
    silence_logs();
    let pki = Pki::new();
    let bound = bulk_server(&pki, "bound.test").await;
    let rig = RigBuilder::new(&pki).name("bound.test", bound).build();
    let mut guest = rig.guest();
    let mut client = guest.tls("bound.test:443", None).await.unwrap();
    let request = {
        let mut r =
            format!("POST /small HTTP/1.1\r\nHost: bound.test\r\nContent-Length: {BODY}\r\n\r\n")
                .into_bytes();
        r.extend(std::iter::repeat_n(b'u', BODY));
        r
    };
    let mut times = Vec::with_capacity(REQUESTS);
    for round in 0..REQUESTS + 200 {
        let started = Instant::now();
        client.stream.write_all(&request).await.unwrap();
        client.stream.flush().await.unwrap();
        let response = read_response(&mut client.stream, "POST").await.unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.body.len(), BODY);
        if round >= 200 {
            times.push(started.elapsed());
        }
    }
    times.sort_unstable();
    let median = times.get(times.len() / 2).copied().unwrap();
    let p99 = times.get(times.len() * 99 / 100).copied().unwrap();
    eprintln!(
        "M latency median_us {} p99_us {} requests {REQUESTS}",
        median.as_micros(),
        p99.as_micros()
    );
    assert!(
        median <= MAX_MEDIAN,
        "median round trip {median:?}, above {MAX_MEDIAN:?}"
    );
    let _ = Arc::strong_count(&rig.ca);
}
