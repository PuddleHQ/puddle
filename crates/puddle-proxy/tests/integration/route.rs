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

/// 256 parallel `CONNECT`s over 4 agent sessions on one Unix-socket/pipe
/// route, 0 failures and none slower than 5 s.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn parallel_connects_256_all_succeed_with_no_connection_starved() {
    let echo = echo_server().await;
    let rig = Rig::with_resolver(
        &ProxyConfig::default(),
        StaticResolver::new().with("echo.test", &[LOCAL]),
    );
    rig.policy.allow(&host("echo.test"));
    let authority = format!("echo.test:{}", echo.port());
    let mut guests = Vec::new();
    for _ in 0..4 {
        guests.push(rig.guest().await);
    }
    let mut set = tokio::task::JoinSet::new();
    for i in 0..256 {
        let mut control = guests[i % 4].control.clone();
        let authority = authority.clone();
        set.spawn(async move { round_trip(&mut control, &authority, i).await });
    }
    let results = tokio::time::timeout(Duration::from_secs(60), async {
        let mut out = Vec::new();
        while let Some(r) = set.join_next().await {
            out.push(r.unwrap());
        }
        out
    })
    .await
    .expect("256 connections did not finish within 60 s");
    let failures: Vec<_> = results.iter().filter_map(|r| r.as_ref().err()).collect();
    assert!(
        failures.is_empty(),
        "{} of 256 failed: {:?}",
        failures.len(),
        failures.first()
    );
    let mut took: Vec<Duration> = results
        .iter()
        .filter_map(|r| r.as_ref().ok().copied())
        .collect();
    took.sort();
    let (median, slowest) = (took[took.len() / 2], took[took.len() - 1]);
    // Relative, not a fixed bar: all 256 start together, so load stretches the median and the
    // slowest alike (1.8 s slowest on 4 cores under 16 busy loops); a connection starved while its
    // peers are served is what this catches.
    assert!(
        slowest < median * 10 + Duration::from_secs(5),
        "slowest connection took {slowest:?}, the median {median:?}"
    );
    assert_eq!(rig.policy.pending().len(), 0);
}

/// Deny ⇒ 403 and a pending item; approve ⇒ the next attempt passes, with no restart (R-8, R-10).
#[tokio::test]
async fn an_unknown_host_is_refused_and_pending_then_passes_once_approved() {
    let echo = echo_server().await;
    let rig = Rig::with_resolver(
        &ProxyConfig::default(),
        StaticResolver::new().with("new.test", &[LOCAL]),
    );
    let mut guest = rig.guest().await;
    let authority = format!("new.test:{}", echo.port());

    let (code, mut reader) = guest.connect_to(&authority).await;
    assert_eq!(code, 403);
    // `status` consumed the head; the body says what to do.
    let body = String::from_utf8(read_all(&mut reader).await.unwrap()).unwrap();
    assert!(
        body.contains("new.test is waiting for approval in Puddle"),
        "{body}"
    );

    let items = rig.policy.pending();
    assert_eq!(items.len(), 1);
    assert_eq!(
        (
            &items[0].workspace,
            items[0].host.to_string(),
            items[0].port,
            items[0].open
        ),
        (&workspace("box"), "new.test".to_owned(), echo.port(), true)
    );

    rig.policy.approve(items[0].id).unwrap();
    let (code, mut reader) = guest.connect_to(&authority).await;
    assert_eq!(code, 200);
    reader.get_mut().write_all(b"ping").await.unwrap();
    let mut back = [0u8; 4];
    reader.read_exact(&mut back).await.unwrap();
    assert_eq!(&back, b"ping");
    assert_eq!(rig.policy.pending().len(), 1, "no new pending item");
}

/// The count a reader waits on to know the audit is complete: open while the tunnel lives, zero
/// only after the connection's record is written.
#[tokio::test]
async fn a_connection_is_open_until_its_record_is_written() {
    let echo = echo_server().await;
    let rig = Rig::with_resolver(
        &ProxyConfig::default(),
        StaticResolver::new().with("echo.test", &[LOCAL]),
    );
    rig.policy.allow(&host("echo.test"));
    assert_eq!(rig.proxy.open_guest_streams(), 0);

    let mut guest = rig.guest().await;
    let (code, mut reader) = guest
        .connect_to(&format!("echo.test:{}", echo.port()))
        .await;
    assert_eq!(code, 200);
    reader.get_mut().write_all(b"ping").await.unwrap();
    let mut back = [0u8; 4];
    reader.read_exact(&mut back).await.unwrap();
    assert_eq!(rig.proxy.open_guest_streams(), 1, "the tunnel is open");
    assert!(
        rig.log.events().is_empty(),
        "nothing is recorded while it is"
    );

    reader.get_mut().shutdown().await.unwrap();
    puddle_test_kit::eventually(
        "the connection is closed and recorded",
        Duration::from_secs(10),
        || match rig.proxy.open_guest_streams() {
            0 => Ok(()),
            open => Err(format!("{open} still open")),
        },
    )
    .await;
    assert_eq!(
        rig.log.events().len(),
        1,
        "at zero open connections the record is already written"
    );
}

/// The agent session ends while a tunnel is open: the proxy aborts the tunnel's task mid-splice,
/// and the connection still leaves its one record, with what had passed and the decision made.
#[tokio::test]
async fn a_tunnel_cut_with_its_agent_session_is_still_recorded() {
    let echo = echo_server().await;
    let rig = Rig::with_resolver(
        &ProxyConfig::default(),
        StaticResolver::new().with("echo.test", &[LOCAL]),
    );
    let rule = rig.policy.allow(&host("echo.test"));
    let mut guest = rig.guest().await;
    let head = format!(
        "CONNECT echo.test:{0} HTTP/1.1\r\nHost: echo.test:{0}\r\n\r\n",
        echo.port()
    );
    let mut stream = guest.stream().await;
    stream.write_all(head.as_bytes()).await.unwrap();
    let mut reader = BufReader::new(stream);
    assert_eq!(status(&mut reader).await.unwrap(), 200);
    reader.get_mut().write_all(b"ping").await.unwrap();
    let mut back = [0u8; 4];
    reader.read_exact(&mut back).await.unwrap();
    assert!(rig.log.events().is_empty(), "the tunnel is still open");

    // The session dies with the tunnel open: no shutdown, no close.
    drop(reader);
    drop(guest);

    let events = rig.events(1).await;
    // Nothing else follows: at zero open connections every record is already written.
    puddle_test_kit::eventually(
        "the cut connection is closed",
        Duration::from_secs(10),
        || rig.proxy.open_guest_streams() == 0,
    )
    .await;
    assert_eq!(rig.log.events().len(), 1, "one record per connection");
    let event = &events[0];
    assert_eq!(
        (event.host.to_string(), event.port),
        ("echo.test".to_owned(), echo.port())
    );
    assert_eq!(
        (
            event.decision,
            event.reason,
            event.rule_id,
            event.outcome,
            event.resolved_ip
        ),
        (
            ConnectionDecision::Allow,
            ConnectionReason::Rule,
            Some(rule),
            Some(ConnectionOutcome::Connected),
            Some(LOCAL)
        )
    );
    let established = "HTTP/1.1 200 Connection Established\r\n\r\n".len() as u64;
    assert_eq!(
        (event.bytes_up, event.bytes_down),
        (head.len() as u64 + 4, established + 4)
    );
}

#[tokio::test]
async fn refusals_carry_decision_headers_and_end_cleanly() {
    let rig = Rig::new(&ProxyConfig::default());
    rig.policy.deny_host(&host("bad.test"));
    let mut guest = rig.guest().await;

    let mut stream = guest.stream().await;
    stream
        .write_all(b"CONNECT bad.test:443 HTTP/1.1\r\n\r\n")
        .await
        .unwrap();
    let mut reader = BufReader::new(stream);
    let (code, headers) = response_head(&mut reader).await.unwrap();
    assert_eq!(code, 403);
    assert_eq!(
        header_value(&headers, "x-puddle-decision").as_deref(),
        Some("deny")
    );
    // A clean end of stream after the body, not a reset.
    let body = read_all(&mut reader).await.unwrap();
    assert!(
        String::from_utf8(body)
            .unwrap()
            .contains("denied by a rule")
    );

    let mut stream = guest.stream().await;
    stream
        .write_all(b"CONNECT new.test:443 HTTP/1.1\r\n\r\n")
        .await
        .unwrap();
    let mut reader = BufReader::new(stream);
    let (code, headers) = response_head(&mut reader).await.unwrap();
    assert_eq!(code, 403);
    assert_eq!(
        header_value(&headers, "x-puddle-decision").as_deref(),
        Some("pending")
    );
    let id: i64 = header_value(&headers, "x-puddle-pending")
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(rig.policy.pending()[0].id, PendingId::from_stored(id));
}

/// The program the agent names on a `CONNECT` reaches the policy with the request; a copy that
/// is not the first, or a name with nothing usable in it, does not.
#[tokio::test]
async fn the_program_named_on_a_connect_reaches_the_policy() {
    let rig = Rig::new(&ProxyConfig::default());
    let mut guest = rig.guest().await;
    for head in [
        "CONNECT named.test:443 HTTP/1.1\r\nx-puddle-program: pip\r\nx-puddle-program: sh\r\n\r\n",
        "CONNECT unnamed.test:443 HTTP/1.1\r\nx-puddle-program: /\r\n\r\n",
    ] {
        let mut stream = guest.stream().await;
        stream.write_all(head.as_bytes()).await.unwrap();
        let mut reader = BufReader::new(stream);
        let (code, _) = response_head(&mut reader).await.unwrap();
        assert_eq!(code, 403);
    }
    let programs: Vec<Option<String>> = rig
        .policy
        .pending()
        .into_iter()
        .map(|p| p.program.map(|p| p.to_string()))
        .collect();
    assert_eq!(programs, vec![Some("pip".to_owned()), None]);
}

#[tokio::test]
async fn a_head_over_64_kib_gets_431() {
    let rig = Rig::new(&ProxyConfig::default());
    let mut guest = rig.guest().await;
    let head = format!(
        "GET http://a.test/ HTTP/1.1\r\nX-Big: {}\r\n\r\n",
        "a".repeat(64 * 1024)
    );
    let (code, _) = guest.request(&head).await;
    assert_eq!(code, 431);
    assert_eq!(rig.policy.decisions(), 0);
}

#[tokio::test]
async fn a_head_that_never_ends_gets_408() {
    let rig = Rig::new(&ProxyConfig::default().with_head_timeout(Duration::from_millis(200)));
    let mut guest = rig.guest().await;
    let started = Instant::now();
    let (code, mut reader) = guest
        .request("CONNECT slow.test:443 HTTP/1.1\r\nX-Slow: ")
        .await;
    assert_eq!(code, 408);
    // The 200 ms head deadline is what ended it: not at once (a parse error would be), and not the
    // default 30 s, which the refusal names in whole seconds ("within 30s"; 200 ms is "within 0s").
    let elapsed = started.elapsed();
    assert!(elapsed >= Duration::from_millis(200), "{elapsed:?}");
    let mut said = String::new();
    reader.read_to_string(&mut said).await.unwrap();
    assert!(said.contains("not received within 0s"), "{said}");
    assert_eq!(rig.policy.decisions(), 0);
}

#[tokio::test]
async fn requests_that_are_not_for_a_proxy_get_400() {
    let rig = Rig::new(&ProxyConfig::default());
    let mut guest = rig.guest().await;
    for head in [
        "GET / HTTP/1.1\r\nHost: a.test\r\n\r\n",
        "GET https://a.test/ HTTP/1.1\r\n\r\n",
        "CONNECT a.test HTTP/1.1\r\n\r\n",
        "CONNECT user@a.test:443 HTTP/1.1\r\n\r\n",
        "CONNECT under_score.test:443 HTTP/1.1\r\n\r\n",
        "CONNECT 0x7f.1:443 HTTP/1.1\r\n\r\n",
        "POST http://a.test/ HTTP/1.1\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n",
        "GET http://a.test/ HTTP/9\r\n\r\n",
    ] {
        let (code, _) = guest.request(head).await;
        assert_eq!(code, 400, "{head:?}");
    }
    assert_eq!(rig.policy.decisions(), 0);
}

#[tokio::test]
async fn a_stream_closed_before_a_request_is_dropped_quietly() {
    let rig = Rig::new(&ProxyConfig::default());
    let mut guest = rig.guest().await;
    let mut stream = guest.stream().await;
    stream.write_all(b"\r\n").await.unwrap();
    stream.shutdown().await.unwrap();
    let got = read_all(&mut stream).await.unwrap_or_default();
    assert_eq!(got.len(), 0);
    assert_eq!(rig.policy.decisions(), 0);
}

/// A plain-HTTP request goes upstream rebuilt: `Host` is the checked target, hop-by-hop headers
/// and the guest's proxy credential are gone, and the body is exactly its framed length. A request
/// pipelined behind it (for another host) is not part of it: it is decided on its own, here
/// refused, and its bytes never reach the first server.
#[tokio::test]
async fn a_plain_http_request_is_forwarded_with_the_checked_host() {
    let response = "HTTP/1.1 200 OK\r\ncontent-length: 5\r\n\r\nhello";
    let (server, received) = http_server(response, 4).await;
    let rig = Rig::with_resolver(
        &ProxyConfig::default(),
        StaticResolver::new().with("web.test", &[LOCAL]),
    );
    rig.policy.allow(&host("web.test"));
    let mut guest = rig.guest().await;
    let mut stream = guest.stream().await;
    let port = server.port();
    let first = format!(
        "POST http://Web.Test:{port}/up?x=1 HTTP/1.1\r\nHost: evil.test\r\nConnection: keep-alive, X-Hop\r\nX-Hop: 1\r\nProxy-Authorization: Basic Zm9v\r\nContent-Length: 4\r\nAccept: */*\r\n\r\nbody"
    );
    let second = "GET http://evil.test/ HTTP/1.1\r\n\r\n";
    stream
        .write_all(format!("{first}{second}").as_bytes())
        .await
        .unwrap();
    let mut reader = BufReader::new(stream);
    let (code, headers) = response_head(&mut reader).await.unwrap();
    assert_eq!(code, 200);
    assert_eq!(
        header_value(&headers, "content-length").as_deref(),
        Some("5")
    );
    let mut hello = [0u8; 5];
    reader.read_exact(&mut hello).await.unwrap();
    assert_eq!(&hello, b"hello");
    let (code, headers) = response_head(&mut reader).await.unwrap();
    assert_eq!(code, 403, "the pipelined request is decided on its own");
    assert_eq!(
        header_value(&headers, "x-puddle-decision").as_deref(),
        Some("pending")
    );
    let (head, rest) = received.await.unwrap();
    let lines: Vec<&str> = head.trim_end().split("\r\n").collect();
    assert_eq!(lines[0], "POST /up?x=1 HTTP/1.1");
    let mut fields: Vec<String> = lines[1..].iter().map(|l| l.to_ascii_lowercase()).collect();
    fields.sort();
    assert_eq!(
        fields,
        [
            "accept: */*".to_owned(),
            "content-length: 4".to_owned(),
            format!("host: web.test:{port}"),
        ]
    );
    assert_eq!(
        rest, b"body",
        "the pipelined request must not reach this server"
    );
    let events = rig.events(2).await;
    let http = events[0].http.as_ref().unwrap();
    assert_eq!((http.method(), http.path()), ("POST", "/up"));
    assert_eq!(
        (
            events[0].decision,
            events[0].resolved_ip,
            events[0].bytes_down
        ),
        (
            ConnectionDecision::Allow,
            Some(LOCAL),
            response.len() as u64
        )
    );
    assert!(events[0].bytes_up >= first.len() as u64);
    assert_eq!(
        (events[1].host.to_string(), events[1].decision),
        ("evil.test".to_owned(), ConnectionDecision::Pending)
    );
    assert_eq!(
        events[0].bytes_up + events[1].bytes_up,
        (first.len() + second.len()) as u64,
        "every byte the guest sent is on one of the two records"
    );
}

/// The sequential variant of a keep-alive host switch: the guest asks for `web.test`, waits for
/// the answer, then asks for `evil.test` on the same stream. The second request is decided on its
/// own: `evil.test` has no rule, so it becomes a pending request and a `403`, nothing connects to
/// it, and the two requests are two records.
#[tokio::test]
async fn hostile_hg09_a_second_request_after_the_first_answer_is_decided_on_its_own() {
    let response = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok";
    let (server, received) = http_server(response, 0).await;
    let rig = Rig::with_resolver(
        &ProxyConfig::default(),
        StaticResolver::new()
            .with("web.test", &[LOCAL])
            .with("evil.test", &[LOCAL]),
    );
    rig.policy.allow(&host("web.test"));
    let mut guest = rig.guest().await;
    let stream = guest.stream().await;
    let mut reader = BufReader::new(stream);
    let first = format!(
        "GET http://web.test:{}/ HTTP/1.1\r\nHost: web.test\r\nConnection: keep-alive\r\n\r\n",
        server.port()
    );
    reader.get_mut().write_all(first.as_bytes()).await.unwrap();
    assert_eq!(status(&mut reader).await.unwrap(), 200);
    let mut ok = [0u8; 2];
    reader.read_exact(&mut ok).await.unwrap();
    assert_eq!(&ok, b"ok");
    received.await.unwrap();
    let trap = TcpListener::bind((LOCAL, 0)).await.unwrap();
    let second = format!(
        "GET http://evil.test:{}/ HTTP/1.1\r\nHost: evil.test\r\n\r\n",
        trap.local_addr().unwrap().port()
    );
    reader.get_mut().write_all(second.as_bytes()).await.unwrap();
    let (code, headers) = response_head(&mut reader).await.unwrap();
    assert_eq!(code, 403);
    assert_eq!(
        header_value(&headers, "x-puddle-decision").as_deref(),
        Some("pending")
    );
    let accepted = tokio::time::timeout(Duration::from_millis(300), trap.accept()).await;
    assert!(accepted.is_err(), "evil.test was connected to");
    let events = rig.events(2).await;
    assert_eq!(
        events
            .iter()
            .map(|e| (e.host.to_string(), e.decision))
            .collect::<Vec<_>>(),
        [
            ("web.test".to_owned(), ConnectionDecision::Allow),
            ("evil.test".to_owned(), ConnectionDecision::Pending)
        ]
    );
    assert_eq!(
        (rig.policy.decisions(), rig.policy.pending().len()),
        (2, 1),
        "each request was decided, and the second one is waiting for approval"
    );
}

/// A request whose framing two readers would read differently is refused with a `400` before
/// anything connects: the second request hidden in its body never reaches a server and is never
/// judged, so no rule needs to know about `evil.test`.
#[tokio::test]
async fn hostile_hg09_a_request_hidden_in_an_ambiguous_plain_body_is_refused_before_anything_connects()
 {
    let web = TcpListener::bind((LOCAL, 0)).await.unwrap();
    let port = web.local_addr().unwrap().port();
    let rig = Rig::with_resolver(
        &ProxyConfig::default(),
        StaticResolver::new()
            .with("web.test", &[LOCAL])
            .with("evil.test", &[LOCAL]),
    );
    rig.policy.allow(&host("web.test"));
    let hidden = format!("GET http://evil.test:{port}/ HTTP/1.1\r\nHost: evil.test\r\n\r\n");
    for framing in [
        "Content-Length: 4\r\nTransfer-Encoding: chunked",
        "Content-Length: 4\r\nContent-Length: 5",
        "Transfer-Encoding: chunked, gzip",
        "Transfer-Encoding: gzip",
    ] {
        let mut guest = rig.guest().await;
        let mut stream = guest.stream().await;
        let request = format!(
            "POST http://web.test:{port}/ HTTP/1.1\r\nHost: web.test\r\n{framing}\r\n\r\n0\r\n\r\n{hidden}"
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let back = tokio::time::timeout(Duration::from_secs(5), read_all(&mut stream))
            .await
            .unwrap_or_else(|_| panic!("{framing}: no answer, the request was forwarded"))
            .unwrap_or_default();
        let back = String::from_utf8_lossy(&back).into_owned();
        assert!(back.starts_with("HTTP/1.1 400"), "{framing}: {back}");
    }
    let accepted = tokio::time::timeout(Duration::from_millis(300), web.accept()).await;
    assert!(accepted.is_err(), "a server was connected to");
    assert_eq!(rig.policy.pending().len(), 0);
}

/// A guest's `Proxy-Authorization` is addressed to Puddle's proxy: the server behind it never sees
/// it, and the guest's own `Authorization` goes through once, as sent.
#[tokio::test]
async fn hostile_hg17_the_guests_proxy_authorization_never_reaches_a_plain_http_server() {
    let response = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok";
    let (server, received) = http_server(response, 0).await;
    let rig = Rig::with_resolver(
        &ProxyConfig::default(),
        StaticResolver::new().with("web.test", &[LOCAL]),
    );
    rig.policy.allow(&host("web.test"));
    let mut guest = rig.guest().await;
    let mut stream = guest.stream().await;
    let request = format!(
        "GET http://web.test:{}/ HTTP/1.1\r\nHost: web.test\r\nProxy-Authorization: Basic Z3Vlc3Q6cHc=\r\nproxy-authorization: Bearer second\r\nProxy-Connection: keep-alive\r\nAuthorization: Bearer mine\r\nConnection: close\r\n\r\n",
        server.port()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let back = String::from_utf8(read_all(&mut stream).await.unwrap()).unwrap();
    assert_eq!(
        back,
        response.replace("\r\n\r\n", "\r\nconnection: close\r\n\r\n")
    );
    let (head, _) = received.await.unwrap();
    let lower = head.to_ascii_lowercase();
    assert!(
        !lower.contains("proxy-authorization")
            && !lower.contains("z3vlc3q6cha=")
            && !lower.contains("second"),
        "{head}"
    );
    assert_eq!(
        lower.matches("authorization: bearer mine\r\n").count(),
        1,
        "{head}"
    );
}

/// Through the route: a name that resolves to a refused address and an allowed one is
/// connected to the allowed one only, and the audit row names that address, not the refused one.
#[tokio::test]
async fn hostile_hg08_a_mixed_answer_is_connected_at_the_allowed_address_and_audited_as_such() {
    let refused = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2));
    let response = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok";
    let (server, received) = http_server(response, 0).await;
    let rig = Rig::with_checks(
        &ProxyConfig::default(),
        StaticResolver::new().with("mixed.test", &[refused, LOCAL]),
        Arc::new(RefuseOneAddress(refused)),
    );
    rig.policy.allow(&host("mixed.test"));
    let mut guest = rig.guest().await;
    let mut stream = guest.stream().await;
    let request = format!(
        "GET http://mixed.test:{}/ HTTP/1.1\r\nConnection: close\r\n\r\n",
        server.port()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let back = String::from_utf8(read_all(&mut stream).await.unwrap()).unwrap();
    assert_eq!(
        back,
        response.replace("\r\n\r\n", "\r\nconnection: close\r\n\r\n")
    );
    received.await.unwrap();
    let event = &rig.events(1).await[0];
    assert_eq!(
        (event.host.to_string(), event.decision, event.resolved_ip),
        (
            "mixed.test".to_owned(),
            ConnectionDecision::Allow,
            Some(LOCAL)
        ),
        "the row names the address connected to, never the refused one"
    );
    assert_eq!(
        event.refused_address.as_ref().map(|(ip, _)| *ip),
        Some(refused),
        "the row also names the refused address"
    );
}

#[tokio::test]
async fn a_chunked_upload_is_forwarded_with_its_framing() {
    let response = "HTTP/1.1 201 Created\r\ncontent-length: 0\r\n\r\n";
    let chunked = "4\r\nabcd\r\n0\r\n\r\n";
    let (server, received) = http_server(response, chunked.len()).await;
    let rig = Rig::with_resolver(
        &ProxyConfig::default(),
        StaticResolver::new().with("web.test", &[LOCAL]),
    );
    rig.policy.allow(&host("web.test"));
    let mut guest = rig.guest().await;
    let mut stream = guest.stream().await;
    let request = format!(
        "PUT http://web.test:{}/f HTTP/1.1\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{chunked}",
        server.port()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let back = String::from_utf8(read_all(&mut stream).await.unwrap()).unwrap();
    assert!(back.starts_with("HTTP/1.1 201"), "{back}");
    let (head, body) = received.await.unwrap();
    assert!(
        head.to_ascii_lowercase()
            .contains("transfer-encoding: chunked\r\n"),
        "{head}"
    );
    assert_eq!(body, chunked.as_bytes());
}

#[tokio::test]
async fn bytes_sent_with_the_connect_reach_the_server() {
    let echo = echo_server().await;
    let rig = Rig::new(&ProxyConfig::default());
    rig.policy.allow(&host("127.0.0.1"));
    let mut guest = rig.guest().await;
    let mut stream = guest.stream().await;
    // The TLS ClientHello often arrives in the same packet as the CONNECT.
    stream
        .write_all(format!("CONNECT {echo} HTTP/1.1\r\n\r\nearly").as_bytes())
        .await
        .unwrap();
    let mut reader = BufReader::new(stream);
    assert_eq!(status(&mut reader).await.unwrap(), 200);
    let mut back = [0u8; 5];
    reader.read_exact(&mut back).await.unwrap();
    assert_eq!(&back, b"early");
}

#[tokio::test]
async fn an_unreachable_server_is_a_502() {
    // Held without listening: refused, and no other test can start a server on it.
    let held = puddle_test_kit::ReservedPort::new();
    let closed = SocketAddr::from(([127, 0, 0, 1], held.port()));
    let rig = Rig::new(&ProxyConfig::default());
    rig.policy.allow(&host("127.0.0.1"));
    let mut guest = rig.guest().await;
    let (code, _) = guest.connect_to(&closed.to_string()).await;
    assert_eq!(code, 502);
}

#[tokio::test]
async fn a_policy_failure_is_a_503() {
    let rig = Rig::new(&ProxyConfig::default());
    rig.policy.allow(&host("127.0.0.1"));
    rig.policy.set_unavailable(true);
    let mut guest = rig.guest().await;
    let (code, _) = guest.connect_to("127.0.0.1:443").await;
    assert_eq!(code, 503);
}

#[tokio::test]
async fn the_default_address_check_blocks_loopback_even_when_allowed() {
    let policy = Arc::new(StaticPolicy::new());
    policy.allow(&host("127.0.0.1"));
    let proxy = Arc::new(Proxy::new(policy.clone(), Arc::new(NullSink)));
    let root = IpcRoot::new().unwrap();
    let route = proxy.serve_route(root.listen().unwrap(), workspace("box"));
    let mut guest = Guest::connect(&route).await;
    let mut stream = guest.stream().await;
    stream
        .write_all(b"CONNECT 127.0.0.1:22 HTTP/1.1\r\n\r\n")
        .await
        .unwrap();
    let mut reader = BufReader::new(stream);
    let (code, headers) = response_head(&mut reader).await.unwrap();
    assert_eq!(code, 403);
    assert_eq!(
        header_value(&headers, "x-puddle-blocked").as_deref(),
        Some("toggle:loopback")
    );
    // Blocked at the name stage: the rules were never asked, nothing went pending (R-14).
    assert_eq!(policy.pending().len(), 0);
    assert_eq!(policy.decisions(), 0);
}

/// What the guest sees when it asks for a cloud metadata endpoint: the toggle named, never an
/// approval to give, and with the toggle on an ordinary pending row.
#[tokio::test]
async fn a_cloud_metadata_destination_is_refused_naming_its_toggle_and_waits_for_approval_once_it_is_on()
 {
    let targets = ["169.254.169.254:80", "metadata.google.internal:80"];
    let guard = |access: puddle_netpolicy::LocalAccess| -> Arc<dyn AddressCheck> {
        Arc::new(puddle_netpolicy::NetPolicy::new(Arc::new(access)))
    };
    let off = Rig::with_checks(
        &ProxyConfig::default(),
        StaticResolver::new(),
        guard(puddle_netpolicy::LocalAccess::NONE),
    );
    let mut guest = off.guest().await;
    for target in targets {
        let mut stream = guest.stream().await;
        stream
            .write_all(format!("CONNECT {target} HTTP/1.1\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut reader = BufReader::new(stream);
        let (code, headers) = response_head(&mut reader).await.unwrap();
        assert_eq!(code, 403, "{target}");
        assert_eq!(
            header_value(&headers, "x-puddle-blocked").as_deref(),
            Some("toggle:metadata"),
            "{target}"
        );
        assert_eq!(header_value(&headers, "x-puddle-pending"), None, "{target}");
        let body = String::from_utf8(read_all(&mut reader).await.unwrap()).unwrap();
        assert!(
            body.contains("turn on 'Cloud metadata'") && body.contains("toggle is off"),
            "{target}: {body}"
        );
    }
    assert_eq!(off.policy.pending().len(), 0, "no pending row");
    assert_eq!(off.policy.decisions(), 0, "the rules were never asked");

    // With the toggle on, the same requests are ordinary unknown hosts.
    let on = Rig::with_checks(
        &ProxyConfig::default(),
        StaticResolver::new(),
        guard(puddle_netpolicy::LocalAccess::NONE.with_toggle(LocalCategory::Metadata, true)),
    );
    let mut guest = on.guest().await;
    for target in targets {
        let mut stream = guest.stream().await;
        stream
            .write_all(format!("CONNECT {target} HTTP/1.1\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut reader = BufReader::new(stream);
        let (code, headers) = response_head(&mut reader).await.unwrap();
        assert_eq!(code, 403, "{target}");
        assert_eq!(
            header_value(&headers, "x-puddle-decision").as_deref(),
            Some("pending"),
            "{target}"
        );
        assert_eq!(header_value(&headers, "x-puddle-blocked"), None, "{target}");
    }
    assert_eq!(on.policy.pending().len(), 2);
}

/// The workspace is the route's. Two routes, the same request: each pending item names the
/// workspace of the route it came in on.
#[tokio::test]
async fn each_route_speaks_for_its_own_workspace() {
    let policy = Arc::new(StaticPolicy::new());
    let proxy = Arc::new(Proxy::new(policy.clone(), Arc::new(NullSink)));
    let root = IpcRoot::new().unwrap();
    let a = proxy.serve_route(root.listen().unwrap(), workspace("alpha"));
    let b = proxy.serve_route(root.listen().unwrap(), workspace("beta"));
    assert_eq!(a.workspace(), &workspace("alpha"));
    for route in [&a, &b] {
        let mut guest = Guest::connect(route).await;
        let (code, _) = guest.connect_to("same.test:443").await;
        assert_eq!(code, 403);
    }
    let workspaces: Vec<_> = policy.pending().into_iter().map(|p| p.workspace).collect();
    assert_eq!(workspaces, vec![workspace("alpha"), workspace("beta")]);
}

#[tokio::test]
async fn connections_over_the_workspace_limit_get_503_until_one_closes() {
    let echo = echo_server().await;
    let rig = Rig::new(&ProxyConfig::default().with_max_streams_per_workspace(2));
    rig.policy.allow(&host("127.0.0.1"));
    let mut guest = rig.guest().await;
    let target = echo.to_string();
    let (c1, first) = guest.connect_to(&target).await;
    let (c2, _second) = guest.connect_to(&target).await;
    assert_eq!((c1, c2), (200, 200));
    let (c3, _) = guest.connect_to(&target).await;
    assert_eq!(c3, 503);
    // Closing one frees its slot.
    let mut first = first.into_inner();
    first.shutdown().await.unwrap();
    let _ = read_all(&mut first).await;
    drop(first);
    let guest = tokio::sync::Mutex::new(guest);
    puddle_test_kit::eventually_async(
        "the closed connection's slot is freed",
        Duration::from_secs(5),
        || async {
            let (code, _) = guest.lock().await.connect_to(&target).await;
            code == 200
        },
    )
    .await;
}

/// The refusal says why in its body and reaches the audit with its destination, so the user can
/// see which connections the limit turned away. A connection that never says where it was going
/// has no destination and leaves no record.
#[tokio::test]
async fn a_connection_over_the_limit_is_refused_with_its_reason_and_audited() {
    let echo = echo_server().await;
    let rig = Rig::new(
        &ProxyConfig::default()
            .with_max_streams_per_workspace(1)
            .with_head_timeout(Duration::from_millis(300)),
    );
    rig.policy.allow(&host("127.0.0.1"));
    let mut guest = rig.guest().await;
    let (code, _held) = guest.connect_to(&echo.to_string()).await;
    assert_eq!(code, 200);

    let (code, mut reader) = guest.connect_to("blocked.test:443").await;
    assert_eq!(code, 503);
    let body = String::from_utf8(read_all(&mut reader).await.unwrap()).unwrap();
    assert!(
        body.contains("too many open connections from this workspace (limit 1)"),
        "{body:?}"
    );

    let mut silent = guest.stream().await;
    silent
        .write_all(b"CONNECT never.test:443 HTT")
        .await
        .unwrap();
    let mut silent = BufReader::new(silent);
    assert_eq!(status(&mut silent).await.unwrap(), 503);

    let events = rig.events(1).await;
    assert_eq!(events.len(), 1, "{events:?}");
    let event = &events[0];
    assert_eq!(
        (
            event.host.to_string(),
            event.port,
            event.decision,
            event.reason.to_string()
        ),
        (
            "blocked.test".to_owned(),
            443,
            ConnectionDecision::Blocked,
            "connection_limit".to_owned()
        )
    );
    assert_eq!(
        (rig.policy.decisions(), rig.policy.pending().len()),
        (1, 0),
        "only the held connection was decided; the refused one never reached the rules"
    );
}

#[tokio::test]
async fn agent_connections_over_the_route_limit_are_dropped() {
    let rig = Rig::new(&ProxyConfig::default().with_max_sessions_per_route(1));
    let mut first = rig.guest().await;
    // The first session is served (and counted once its first frame arrives).
    let (code, _) = first.connect_to("x.test:443").await;
    assert_eq!(code, 403);
    let mut second = rig.guest().await;
    // The host drops the connection: opening a stream fails, or the stream ends with nothing.
    if let Ok(mut stream) = second.control.open_stream().await {
        let _ = stream
            .write_all(b"CONNECT x.test:443 HTTP/1.1\r\n\r\n")
            .await;
        let got = tokio::time::timeout(Duration::from_secs(5), read_all(&mut stream))
            .await
            .expect("the refused session must end, not hang");
        assert!(
            !matches!(got, Ok(ref bytes) if !bytes.is_empty()),
            "{got:?}"
        );
    }
    assert_eq!(rig.policy.pending()[0].attempts, 1);
}

#[tokio::test]
async fn a_shut_down_route_accepts_no_one() {
    let rig = Rig::new(&ProxyConfig::default());
    let path = rig.route.endpoint().path().to_path_buf();
    let mut guest = rig.guest().await;
    let (code, _) = guest.connect_to("x.test:443").await;
    assert_eq!(code, 403);
    let Rig {
        route, root, proxy, ..
    } = rig;
    route.shutdown().await;
    // On Windows the pipe goes away once the runtime has cancelled its acceptors (puddle-ipc).
    #[cfg(unix)]
    assert!(puddle_ipc::connect(&path).await.is_err());
    let _ = path;
    // The proxy itself still serves other routes.
    let again = proxy.serve_route(root.listen().unwrap(), workspace("box"));
    let mut guest = Guest::connect(&again).await;
    let (code, _) = guest.connect_to("x.test:443").await;
    assert_eq!(code, 403);
}

/// A hostile or confused client on the route that doesn't speak yamux is dropped; the route
/// keeps serving the real agent.
#[tokio::test]
async fn a_connection_that_is_not_an_agent_is_dropped_and_the_route_keeps_serving() {
    let rig = Rig::new(&ProxyConfig::default());
    let mut intruder = puddle_ipc::connect(rig.route.endpoint().path())
        .await
        .unwrap();
    intruder
        .write_all(b"CONNECT x.test:443 HTTP/1.1\r\n\r\n")
        .await
        .unwrap();
    let got = tokio::time::timeout(Duration::from_secs(5), read_all(&mut intruder))
        .await
        .expect("the host must close the connection");
    assert!(
        !matches!(got, Ok(ref bytes) if !bytes.is_empty()),
        "{got:?}"
    );
    assert_eq!(rig.policy.decisions(), 0);
    let mut guest = rig.guest().await;
    let (code, _) = guest.connect_to("x.test:443").await;
    assert_eq!(code, 403);
}

/// A server may answer before it has read the whole upload (an early `413`, say): the guest gets
/// the answer and a clean end.
#[tokio::test]
async fn a_server_answering_before_the_upload_ends_reaches_the_guest() {
    let listener = TcpListener::bind((LOCAL, 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut conn, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 1024];
        let _ = conn.read(&mut buf).await;
        conn.write_all(b"HTTP/1.1 413 Payload Too Large\r\ncontent-length: 0\r\n\r\n")
            .await
            .unwrap();
        conn.shutdown().await.unwrap();
        // Keep reading so the upload doesn't fail on our side first.
        let _ = tokio::io::copy(&mut conn, &mut tokio::io::sink()).await;
    });
    let rig = Rig::new(&ProxyConfig::default());
    rig.policy.allow(&host("127.0.0.1"));
    let mut guest = rig.guest().await;
    let mut stream = guest.stream().await;
    stream
        .write_all(
            format!("POST http://127.0.0.1:{port}/ HTTP/1.1\r\nContent-Length: 1000000\r\n\r\n")
                .as_bytes(),
        )
        .await
        .unwrap();
    let mut reader = BufReader::new(stream);
    let code = tokio::time::timeout(Duration::from_secs(5), status(&mut reader))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(code, 413);
}

/// Plain HTTP: a server that resets mid-request makes the guest stream fail, not end
/// cleanly as if the response were complete. The server resets only once the guest has the
/// head and part of the body: a reset that overtakes unread data (Windows discards it) is
/// before any response, and a 502 is the right answer to that.
#[tokio::test]
async fn a_server_reset_during_a_plain_http_request_reaches_the_guest_as_an_error() {
    let (seen_tx, seen_rx) = tokio::sync::oneshot::channel::<()>();
    let listener = TcpListener::bind((LOCAL, 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut conn, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 1024];
        let _ = conn.read(&mut buf).await;
        conn.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 100\r\n\r\npart")
            .await
            .unwrap();
        let _ = seen_rx.await;
        conn.set_zero_linger().unwrap();
        drop(conn);
    });
    let rig = Rig::new(&ProxyConfig::default());
    rig.policy.allow(&host("127.0.0.1"));
    let mut guest = rig.guest().await;
    let mut stream = guest.stream().await;
    stream
        .write_all(format!("GET http://127.0.0.1:{port}/ HTTP/1.1\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut seen = Vec::new();
    let mut chunk = [0u8; 256];
    while !seen.ends_with(b"part") {
        let n = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut chunk))
            .await
            .unwrap()
            .unwrap();
        assert_ne!(
            n, 0,
            "the guest's answer ended before the body began: {seen:?}"
        );
        seen.extend_from_slice(&chunk[..n]);
    }
    seen_tx.send(()).unwrap();
    let got = tokio::time::timeout(Duration::from_secs(5), read_all(&mut stream))
        .await
        .unwrap();
    assert!(got.is_err(), "the guest saw a clean end: {got:?}");
}

/// R-24: a connection that ends is reported once, with its rule, the address connected to and
/// the bytes each way as the guest saw them.
#[tokio::test]
async fn an_allowed_connect_is_reported_with_address_and_bytes() {
    let echo = echo_server().await;
    let rig = Rig::with_resolver(
        &ProxyConfig::default(),
        StaticResolver::new().with("echo.test", &[LOCAL]),
    );
    let rule = rig.policy.allow(&host("echo.test"));
    let mut guest = rig.guest().await;
    let head = format!(
        "CONNECT echo.test:{0} HTTP/1.1\r\nHost: echo.test:{0}\r\n\r\n",
        echo.port()
    );
    let mut stream = guest.stream().await;
    stream.write_all(head.as_bytes()).await.unwrap();
    let mut reader = BufReader::new(stream);
    assert_eq!(status(&mut reader).await.unwrap(), 200);
    reader.get_mut().write_all(b"ping").await.unwrap();
    let mut back = [0u8; 4];
    reader.read_exact(&mut back).await.unwrap();
    assert!(
        rig.log.events().is_empty(),
        "recorded before the connection ended"
    );
    reader.get_mut().shutdown().await.unwrap();
    read_all(&mut reader).await.unwrap();

    let events = rig.events(1).await;
    let event = &events[0];
    assert_eq!(
        (
            event.workspace.as_ref().map(WorkspaceId::as_str),
            event.host.to_string(),
            event.port
        ),
        (Some("box"), "echo.test".to_owned(), echo.port())
    );
    assert_eq!(
        (
            event.decision,
            event.reason,
            event.rule_id,
            event.pending_id
        ),
        (
            ConnectionDecision::Allow,
            ConnectionReason::Rule,
            Some(rule),
            None
        )
    );
    assert_eq!(event.resolved_ip, Some(LOCAL));
    assert_eq!(event.http, None, "a tunnel has no request line");
    let established = "HTTP/1.1 200 Connection Established\r\n\r\n".len() as u64;
    assert_eq!(
        (event.bytes_up, event.bytes_down),
        (head.len() as u64 + 4, established + 4)
    );
}

/// Every refusal after the destination is known is reported with its decision and reason; one
/// refused before that (no destination) is not.
#[tokio::test]
async fn refused_connections_are_reported_with_decision_and_reason() {
    // Held without listening: refused, and no other test can start a server on it.
    let held = puddle_test_kit::ReservedPort::new();
    let closed = SocketAddr::from(([127, 0, 0, 1], held.port()));
    let rig = Rig::new(&ProxyConfig::default());
    let deny = rig.policy.deny_host(&host("bad.test"));
    let allow = rig.policy.allow(&host("127.0.0.1"));
    let mut guest = rig.guest().await;

    let (code, _) = guest
        .request("GET /not-a-proxy-request HTTP/1.1\r\n\r\n")
        .await;
    assert_eq!(code, 400);
    let (code, _) = guest.connect_to("bad.test:443").await;
    assert_eq!(code, 403);
    rig.events(1).await;
    let (code, _) = guest.connect_to("new.test:443").await;
    assert_eq!(code, 403);
    rig.events(2).await;
    let (code, _) = guest.connect_to(&closed.to_string()).await;
    assert_eq!(code, 502);
    rig.events(3).await;
    rig.policy.set_unavailable(true);
    let (code, _) = guest.connect_to("127.0.0.1:443").await;
    assert_eq!(code, 503);

    let events = rig.events(4).await;
    let got: Vec<_> = events
        .iter()
        .map(|e| {
            (
                e.host.to_string(),
                e.decision,
                e.reason,
                e.rule_id,
                e.resolved_ip,
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            (
                "bad.test".to_owned(),
                ConnectionDecision::Deny,
                ConnectionReason::Rule,
                Some(deny),
                None
            ),
            (
                "new.test".to_owned(),
                ConnectionDecision::Pending,
                ConnectionReason::NoRule,
                None,
                None
            ),
            (
                "127.0.0.1".to_owned(),
                ConnectionDecision::Allow,
                ConnectionReason::Rule,
                Some(allow),
                None
            ),
            (
                "127.0.0.1".to_owned(),
                ConnectionDecision::Blocked,
                ConnectionReason::PolicyUnavailable,
                None,
                None
            ),
        ]
    );
    assert_eq!(events[1].pending_id, Some(rig.policy.pending()[0].id));
    assert!(events.iter().all(|e| e.bytes_up > 0 && e.bytes_down > 0));
}

/// A name that resolves only to loopback under the default address check is blocked after the
/// allow; the record keeps the rule that allowed the name and names the toggle.
#[tokio::test]
async fn a_block_after_an_allow_is_reported_with_the_rule_and_the_toggle() {
    let policy = Arc::new(StaticPolicy::new());
    let rule = policy.allow(&host("web.test"));
    let log = Arc::new(CollectingConnectionLog::new());
    let proxy = Arc::new(
        Proxy::new(policy, Arc::new(NullSink))
            .with_connection_log(log.clone())
            .with_resolver(Arc::new(StaticResolver::new().with("web.test", &[LOCAL]))),
    );
    let root = IpcRoot::new().unwrap();
    let route = proxy.serve_route(root.listen().unwrap(), workspace("box"));
    let mut guest = Guest::connect(&route).await;
    let (code, _) = guest
        .request("GET http://web.test/a?token=CANARY-route-1 HTTP/1.1\r\n\r\n")
        .await;
    assert_eq!(code, 403);
    let events = log.wait_for(1, Duration::from_secs(5)).await;
    let event = &events[0];
    assert_eq!(event.decision, ConnectionDecision::Blocked);
    assert!(
        matches!(
            event.reason,
            ConnectionReason::Blocked(BlockReason::LocalToggle(_))
        ),
        "{:?}",
        event.reason
    );
    assert_eq!((event.rule_id, event.resolved_ip), (Some(rule), None));
    assert_eq!(event.http.as_ref().unwrap().path(), "/a");
    assert!(!format!("{event:?}").contains("CANARY"));
}

/// Node `fetch` and Yarn Berry send `http://` as `CONNECT host:80`. Node's exact bytes
/// (port changed to the test server's) pass through unchanged, and the audit names the method and
/// path as for an absolute-form request, without the query string.
#[tokio::test]
async fn node_fetch_connect_for_plain_http_is_relayed_unchanged_and_audited_with_method_and_path() {
    let response = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok";
    let (head_part, body_part) = node_fetch::TUNNELED.split_once("\r\n\r\n").unwrap();
    let (server, received) = http_server(response, body_part.len()).await;
    let rig = Rig::with_resolver(
        &ProxyConfig::default(),
        StaticResolver::new().with("node.fixture.test", &[LOCAL]),
    );
    let rule = rig.policy.allow(&host("node.fixture.test"));
    let mut guest = rig.guest().await;
    let connect = node_fetch::CONNECT.replace(
        "node.fixture.test:80",
        &format!("node.fixture.test:{}", server.port()),
    );
    let (code, mut reader) = guest.request(&connect).await;
    assert_eq!(code, 200);
    reader
        .get_mut()
        .write_all(node_fetch::TUNNELED.as_bytes())
        .await
        .unwrap();
    reader.get_mut().shutdown().await.unwrap();
    let back = String::from_utf8(read_all(&mut reader).await.unwrap()).unwrap();
    assert_eq!(back, response);
    let (head, body) = received.await.unwrap();
    assert_eq!(
        head,
        format!("{head_part}\r\n\r\n"),
        "head changed in the tunnel"
    );
    assert_eq!(body, body_part.as_bytes());

    let event = &rig.events(1).await[0];
    let http = event.http.as_ref().expect("method and path recorded");
    assert_eq!((http.method(), http.path()), ("POST", "/some/path"));
    assert_eq!(
        (event.decision, event.rule_id, event.resolved_ip),
        (ConnectionDecision::Allow, Some(rule), Some(LOCAL))
    );
    assert!(
        !format!("{event:?}").contains("canary"),
        "query string reached the audit: {event:?}"
    );
    let established = "HTTP/1.1 200 Connection Established\r\n\r\n".len();
    assert_eq!(
        (event.bytes_up, event.bytes_down),
        (
            (connect.len() + node_fetch::TUNNELED.len()) as u64,
            (established + response.len()) as u64
        )
    );
}

/// `CONNECT host:80` is decided exactly like `GET http://host/`: the same pending item
/// (counted twice), the same deny rule, and nothing resolved or connected before the decision.
#[tokio::test]
async fn connect_to_port_80_and_absolute_form_http_get_the_same_decision() {
    let rig = Rig::new(&ProxyConfig::default());
    let mut guest = rig.guest().await;
    let (code, _) = guest.request(node_fetch::CONNECT).await;
    assert_eq!(code, 403);
    let (code, _) = guest
        .request(
            "GET http://node.fixture.test/some/path HTTP/1.1\r\nHost: node.fixture.test\r\n\r\n",
        )
        .await;
    assert_eq!(code, 403);
    let items = rig.policy.pending();
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(
        (items[0].host.to_string(), items[0].port, items[0].attempts),
        ("node.fixture.test".to_owned(), 80, 2)
    );
    let events = rig.events(2).await;
    for event in &events {
        assert_eq!(
            (
                event.decision,
                event.port,
                event.pending_id,
                event.resolved_ip
            ),
            (ConnectionDecision::Pending, 80, Some(items[0].id), None)
        );
    }

    let rule = rig.policy.deny_host(&host("denied.test"));
    for head in [
        "CONNECT denied.test:80 HTTP/1.1\r\n\r\n",
        "GET http://denied.test/ HTTP/1.1\r\n\r\n",
    ] {
        let (code, mut reader) = guest.request(head).await;
        assert_eq!(code, 403, "{head}");
        let body = String::from_utf8(read_all(&mut reader).await.unwrap()).unwrap();
        assert!(body.contains(&format!("rule {rule}")), "{head}: {body}");
    }
}

/// Hostile guest: a tunnel to an allowed name that carries a request for another host
/// still reaches only the checked address, and is recorded under the tunnel's name. A tunnel
/// that doesn't start with an HTTP/1.x request line (here TLS) is relayed as before, with no
/// request line.
#[tokio::test]
async fn a_tunnel_only_ever_reaches_the_checked_address_whatever_it_carries() {
    let response = "HTTP/1.1 204 No Content\r\n\r\n";
    let (server, received) = http_server(response, 0).await;
    let rig = Rig::with_resolver(
        &ProxyConfig::default(),
        StaticResolver::new().with("web.test", &[LOCAL]),
    );
    rig.policy.allow(&host("web.test"));
    let mut guest = rig.guest().await;
    let (code, mut reader) = guest
        .connect_to(&format!("web.test:{}", server.port()))
        .await;
    assert_eq!(code, 200);
    let fronted = "GET http://evil.test/x HTTP/1.1\r\nHost: evil.test\r\n\r\n";
    reader
        .get_mut()
        .write_all(fronted.as_bytes())
        .await
        .unwrap();
    reader.get_mut().shutdown().await.unwrap();
    let back = String::from_utf8(read_all(&mut reader).await.unwrap()).unwrap();
    assert_eq!(back, response);
    assert_eq!(received.await.unwrap().0, fronted);
    let event = &rig.events(1).await[0];
    assert_eq!(
        (event.host.to_string(), event.resolved_ip),
        ("web.test".to_owned(), Some(LOCAL))
    );
    assert_eq!(
        event.http.as_ref().map(|h| h.path().to_owned()),
        Some("/x".to_owned())
    );
    assert!(
        rig.policy.pending().is_empty(),
        "evil.test was never asked about"
    );

    let echo = echo_server().await;
    rig.policy.allow(&host("127.0.0.1"));
    let (code, mut reader) = guest.connect_to(&echo.to_string()).await;
    assert_eq!(code, 200);
    let hello = b"\x16\x03\x01\x02\x00\x01\x00\x01\xfc\x03\x03";
    reader.get_mut().write_all(hello).await.unwrap();
    reader.get_mut().shutdown().await.unwrap();
    assert_eq!(read_all(&mut reader).await.unwrap(), hello);
    let events = rig.events(2).await;
    assert_eq!(events[1].http, None);
}

/// Keeps every agent report with the workspace the proxy gave it.
#[derive(Default)]
struct KeptReports(std::sync::Mutex<Vec<(WorkspaceId, AgentReport)>>);

impl AgentReports for KeptReports {
    fn report(&self, workspace: &WorkspaceId, report: AgentReport) {
        self.0.lock().unwrap().push((workspace.clone(), report));
    }
}

/// What a workspace's agent told the watcher.
#[derive(Default)]
struct Watched {
    link: std::sync::Mutex<Option<(WorkspaceId, puddle_agent_proto::forward::GuestLink)>>,
    ports: std::sync::Mutex<Vec<(WorkspaceId, Vec<u16>)>>,
    ended: std::sync::Mutex<Vec<(WorkspaceId, puddle_agent_proto::host::SessionId)>>,
}

impl puddle_agent_proto::host::GuestWatcher for Watched {
    fn link(&self, workspace: &WorkspaceId, link: puddle_agent_proto::forward::GuestLink) {
        *self.link.lock().unwrap() = Some((workspace.clone(), link));
    }

    fn ports(&self, workspace: &WorkspaceId, ports: Vec<u16>) {
        self.ports.lock().unwrap().push((workspace.clone(), ports));
    }

    fn session_ended(&self, workspace: &WorkspaceId, session: puddle_agent_proto::host::SessionId) {
        self.ended
            .lock()
            .unwrap()
            .push((workspace.clone(), session));
    }
}

#[tokio::test]
async fn an_agent_report_is_about_the_workspace_of_its_route_whatever_it_says() {
    let reports = Arc::new(KeptReports::default());
    let proxy = Arc::new(
        Proxy::new(Arc::new(StaticPolicy::new()), Arc::new(NullSink))
            .with_agent_reports(reports.clone()),
    );
    let root = IpcRoot::new().unwrap();
    let alpha = proxy.serve_route(root.listen().unwrap(), workspace("alpha"));
    let _beta = proxy.serve_route(root.listen().unwrap(), workspace("beta"));
    let mut guest = Guest::connect(&alpha).await;
    let mut control = guest.stream().await;
    control.write_all(PREAMBLE).await.unwrap();
    for msg in [
        AgentMessage::entrypoint_exited(3, "beta".to_owned()),
        AgentMessage::stub_dns(StubDnsTrouble::RecordsLeftOut, 2),
    ] {
        control.write_all(&msg.to_line().unwrap()).await.unwrap();
    }
    control.flush().await.unwrap();
    puddle_test_kit::eventually(
        "the two agent reports arrived",
        Duration::from_secs(5),
        || reports.0.lock().unwrap().len() >= 2,
    )
    .await;
    assert_eq!(
        *reports.0.lock().unwrap(),
        vec![
            (
                workspace("alpha"),
                AgentReport::EntrypointExited {
                    status: 3,
                    tail: "beta".to_owned()
                }
            ),
            (
                workspace("alpha"),
                AgentReport::StubDns {
                    kind: StubDnsTrouble::RecordsLeftOut,
                    count: 2
                }
            ),
        ]
    );
}

#[tokio::test]
async fn the_guest_watcher_gets_the_link_and_the_ports_of_the_routes_workspace() {
    use puddle_agent_proto::AgentMessage;
    use puddle_agent_proto::control::PREAMBLE;
    let watched = Arc::new(Watched::default());
    let proxy = Arc::new(
        Proxy::new(Arc::new(StaticPolicy::new()), Arc::new(NullSink))
            .with_guest_watcher(watched.clone()),
    );
    let root = IpcRoot::new().unwrap();
    let route = proxy.serve_route(root.listen().unwrap(), workspace("box"));
    let mut guest = Guest::connect(&route).await;
    let mut control = guest.stream().await;
    control.write_all(PREAMBLE).await.unwrap();
    // Whatever name the guest might claim, the workspace is the route's.
    control
        .write_all(&AgentMessage::hello().to_line().unwrap())
        .await
        .unwrap();
    control
        .write_all(&AgentMessage::ports([8080, 3000]).to_line().unwrap())
        .await
        .unwrap();
    puddle_test_kit::eventually(
        "the ports and the link of the agent arrived",
        Duration::from_secs(5),
        || !watched.ports.lock().unwrap().is_empty() && watched.link.lock().unwrap().is_some(),
    )
    .await;
    assert_eq!(
        *watched.ports.lock().unwrap(),
        [(workspace("box"), vec![3000, 8080])]
    );
    let (linked, link) = watched.link.lock().unwrap().take().unwrap();
    assert_eq!(linked, workspace("box"));

    // The session ends with the guest's connection, and the watcher hears of it.
    drop(control);
    drop(guest);
    puddle_test_kit::eventually(
        "the end of the agent session arrived",
        Duration::from_secs(5),
        || !watched.ended.lock().unwrap().is_empty(),
    )
    .await;
    // It names the session whose link the watcher was given.
    assert_eq!(
        *watched.ended.lock().unwrap(),
        [(workspace("box"), link.session())]
    );
}

#[tokio::test]
async fn the_end_of_one_of_two_sessions_names_that_session_only() {
    use puddle_agent_proto::AgentMessage;
    use puddle_agent_proto::control::PREAMBLE;
    let watched = Arc::new(Watched::default());
    let proxy = Arc::new(
        Proxy::new(Arc::new(StaticPolicy::new()), Arc::new(NullSink))
            .with_guest_watcher(watched.clone()),
    );
    let root = IpcRoot::new().unwrap();
    let route = proxy.serve_route(root.listen().unwrap(), workspace("box"));
    let mut hello = Vec::new();
    for _ in 0..2 {
        let mut guest = Guest::connect(&route).await;
        let mut control = guest.stream().await;
        control.write_all(PREAMBLE).await.unwrap();
        control
            .write_all(&AgentMessage::hello().to_line().unwrap())
            .await
            .unwrap();
        control.flush().await.unwrap();
        let (_, link) = puddle_test_kit::eventually(
            "the agent session started",
            Duration::from_secs(5),
            || watched.link.lock().unwrap().clone(),
        )
        .await;
        hello.push((guest, control, link.session()));
        *watched.link.lock().unwrap() = None;
    }
    let (first_guest, first_control, first) = hello.remove(0);
    assert_ne!(first, hello[0].2);
    drop(first_control);
    drop(first_guest);
    puddle_test_kit::eventually(
        "the end of the first session arrived",
        Duration::from_secs(5),
        || !watched.ended.lock().unwrap().is_empty(),
    )
    .await;
    assert_eq!(*watched.ended.lock().unwrap(), [(workspace("box"), first)]);
}

#[tokio::test]
async fn stopping_a_route_reports_the_end_of_each_session_it_cuts_off() {
    use puddle_agent_proto::AgentMessage;
    use puddle_agent_proto::control::PREAMBLE;
    let watched = Arc::new(Watched::default());
    let proxy = Arc::new(
        Proxy::new(Arc::new(StaticPolicy::new()), Arc::new(NullSink))
            .with_guest_watcher(watched.clone()),
    );
    let root = IpcRoot::new().unwrap();
    let route = proxy.serve_route(root.listen().unwrap(), workspace("box"));
    let mut guest = Guest::connect(&route).await;
    let mut control = guest.stream().await;
    control.write_all(PREAMBLE).await.unwrap();
    control
        .write_all(&AgentMessage::hello().to_line().unwrap())
        .await
        .unwrap();
    control.flush().await.unwrap();
    puddle_test_kit::eventually("the agent session started", Duration::from_secs(5), || {
        watched.link.lock().unwrap().is_some()
    })
    .await;
    // The guest stays connected: the route's stop is what ends the session.
    route.shutdown().await;
    let (_, link) = watched.link.lock().unwrap().take().unwrap();
    assert_eq!(
        *watched.ended.lock().unwrap(),
        [(workspace("box"), link.session())]
    );
    drop(control);
}

/// Whether anything still accepts on `path`.
async fn listening(path: &std::path::Path) -> bool {
    puddle_ipc::connect(path).await.is_ok()
}

#[tokio::test]
async fn shutdown_returns_only_once_nothing_accepts_on_the_route_any_more() {
    let rig = Rig::new(&ProxyConfig::default());
    let path = rig.route.endpoint().path().to_owned();
    let _guest = rig.guest().await;
    assert!(listening(&path).await);
    let Rig { route, root, .. } = rig;
    route.shutdown().await;
    // A blocking connect cannot yield, so a shutdown that only asked the task to stop would
    // still be listening here. The Windows probe has no blocking form, but shutdown closes the
    // pipe instances before it returns, so one attempt is enough.
    #[cfg(unix)]
    assert!(
        std::os::unix::net::UnixStream::connect(&path).is_err(),
        "the listener outlived shutdown"
    );
    #[cfg(not(unix))]
    assert!(!listening(&path).await, "the listener outlived shutdown");
    drop(root);
}

#[tokio::test]
async fn dropping_the_route_stops_the_accept_loop() {
    let rig = Rig::new(&ProxyConfig::default());
    let path = rig.route.endpoint().path().to_owned();
    let Rig { route, root, .. } = rig;
    drop(route);
    puddle_test_kit::eventually_async(
        "the accept loop ends after the route is dropped",
        Duration::from_secs(10),
        || async { !listening(&path).await },
    )
    .await;
    drop(root);
}

/// Through the route: an address an IP rule denies is dropped from the answer and named on the
/// audit row with its reason, whether another address is connected to or none is left.
#[tokio::test]
async fn an_ip_rule_deny_names_the_refused_address_on_the_audit_row() {
    let denied = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2));
    let response = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok";
    let (server, received) = http_server(response, 0).await;
    let rig = Rig::with_resolver(
        &ProxyConfig::default(),
        StaticResolver::new()
            .with("mixed.test", &[denied, LOCAL])
            .with("only.test", &[denied]),
    );
    rig.policy.allow(&host("mixed.test"));
    rig.policy.allow(&host("only.test"));
    rig.policy.deny_host(&host("127.0.0.2"));
    let mut guest = rig.guest().await;
    let mut stream = guest.stream().await;
    let request = format!(
        "GET http://mixed.test:{}/ HTTP/1.1\r\nConnection: close\r\n\r\n",
        server.port()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let back = String::from_utf8(read_all(&mut stream).await.unwrap()).unwrap();
    assert_eq!(
        back,
        response.replace("\r\n\r\n", "\r\nconnection: close\r\n\r\n")
    );
    received.await.unwrap();
    // A request is recorded when it ends, which can be after the guest has its answer: wait for
    // the first row so the refused CONNECT cannot be recorded ahead of it.
    rig.events(1).await;
    let (code, _) = guest.connect_to("only.test:443").await;
    assert_eq!(code, 403);
    let events = rig.events(2).await;
    let refused: Vec<_> = events
        .iter()
        .map(|e| (e.host.to_string(), e.decision, e.refused_address))
        .collect();
    assert_eq!(
        refused,
        [
            (
                "mixed.test".to_owned(),
                ConnectionDecision::Allow,
                Some((denied, RefusedReason::IpRule))
            ),
            (
                "only.test".to_owned(),
                ConnectionDecision::Deny,
                Some((denied, RefusedReason::IpRule))
            ),
        ]
    );
}

/// A guard that refuses `refused` and lets a local address through only after an exact allow of
/// the name, which it also puts in the company network.
struct CompanyLocal {
    refused: IpAddr,
}

impl AddressCheck for CompanyLocal {
    fn check(&self, _workspace: &WorkspaceId, addr: SocketAddr) -> AddressVerdict {
        if addr.ip() == self.refused {
            AddressVerdict::Block(BlockReason::LocalToggle(LocalCategory::Loopback))
        } else {
            AddressVerdict::ExactOnly(LocalCategory::Loopback)
        }
    }

    fn company_signal(&self, _host: &Host, addr: SocketAddr) -> Option<CompanySignal> {
        (addr.ip() != self.refused).then_some(CompanySignal::DnsSuffix)
    }
}

/// A wildcard allow whose address needs an exact allow asks the rules again; the record that comes
/// out keeps what the address walk saw: the company-network category and the refused address.
#[tokio::test]
async fn a_wildcard_allow_that_falls_back_to_the_exact_rule_keeps_the_address_findings_on_the_row()
{
    let refused = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2));
    let rig = Rig::with_checks(
        &ProxyConfig::default(),
        StaticResolver::new().with("wild.test", &[refused, LOCAL]),
        Arc::new(CompanyLocal { refused }),
    );
    rig.policy.allow_as_suffix(&host("wild.test"));
    let mut guest = rig.guest().await;
    let mut stream = guest.stream().await;
    stream
        .write_all(b"GET http://wild.test:9/ HTTP/1.1\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let _ = read_all(&mut stream).await;
    let event = &rig.events(1).await[0];
    assert_eq!(event.decision, ConnectionDecision::Pending, "{event:?}");
    assert_eq!(event.company_network, Some(CompanySignal::DnsSuffix));
    assert_eq!(
        event.refused_address.as_ref().map(|(ip, _)| *ip),
        Some(refused)
    );
}
