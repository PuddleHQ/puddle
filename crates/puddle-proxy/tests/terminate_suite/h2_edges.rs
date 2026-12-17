// SPDX-License-Identifier: AGPL-3.0-or-later
//! Less usual turns of an HTTP/2 terminated connection: a server that is down at the handshake and
//! back later, one that stalls or drops a request, a refused WebSocket, a request the rules let
//! through unchanged. Each one answers on its stream and leaves the connection usable.
#![expect(
    clippy::unwrap_used,
    reason = "helpers outside #[test] functions fail the test by panicking"
)]
use crate::terminate_support;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use puddle_proxy::{InjectDecision, ProxyConfig};
use puddle_types::ReasonCode;
use terminate_support::h2_rig::{H2Server, Script, WsServer, full, reply};
use terminate_support::{FakeServer, Flaw, Pki, Reply, RigBuilder, TestInjector, refuse};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn ok(text: &'static str) -> Script {
    Arc::new(move |_| reply(200, text))
}

/// A TCP front for `target` that hangs up on its first connection and relays every later one: a
/// server that was down for a moment.
async fn down_for_the_first_connection(target: SocketAddr) -> SocketAddr {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let mut count = 0_usize;
        while let Ok((mut tcp, _)) = listener.accept().await {
            count += 1;
            if count == 1 {
                drop(tcp);
                continue;
            }
            tokio::spawn(async move {
                if let Ok(mut up) = tokio::net::TcpStream::connect(target).await {
                    let _ = tokio::io::copy_bidirectional(&mut tcp, &mut up).await;
                }
            });
        }
    });
    addr
}

/// A TCP relay to `target` whose connections the test can cut: a server restarting, a load
/// balancer dropping idle connections.
struct Relay {
    addr: SocketAddr,
    connections: Arc<std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>>,
}

impl Relay {
    async fn to(target: SocketAddr) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let connections = Arc::new(std::sync::Mutex::new(Vec::new()));
        let kept = Arc::clone(&connections);
        tokio::spawn(async move {
            while let Ok((mut tcp, _)) = listener.accept().await {
                let relay = tokio::spawn(async move {
                    if let Ok(mut up) = tokio::net::TcpStream::connect(target).await {
                        let _ = tokio::io::copy_bidirectional(&mut tcp, &mut up).await;
                    }
                });
                kept.lock().unwrap().push(relay);
            }
        });
        Self { addr, connections }
    }

    fn cut(&self) {
        for relay in self.connections.lock().unwrap().drain(..) {
            relay.abort();
        }
    }
}

fn h1_server_config(pki: &Pki) -> Arc<rustls::ServerConfig> {
    let mut config = Arc::into_inner(pki.server_config("bound.test", Flaw::None)).unwrap();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Arc::new(config)
}

#[tokio::test]
async fn an_http11_server_that_was_down_at_the_handshake_is_used_from_the_next_stream() {
    let pki = Pki::new();
    let server = FakeServer::tls(h1_server_config(&pki), Arc::new(|_| Reply::ok("back"))).await;
    let front = down_for_the_first_connection(server.addr).await;
    let rig = RigBuilder::new(&pki).name("bound.test", front).build();
    let mut guest = rig.guest();
    let mut client = guest.h2("bound.test:443", &[b"h2"]).await;
    let first = client.get("bound.test", "/one").await;
    assert_eq!(first.status, 502, "the first stream has the reason");
    let second = client.get("bound.test", "/two").await;
    assert_eq!(second.status, 200);
    assert_eq!(second.text(), "back");
    client.close().await;
    let events = rig.events(1).await;
    assert_eq!(
        events[0].resolved_ip,
        Some(server.addr.ip()),
        "the audit has the address"
    );
}

#[tokio::test]
async fn an_http2_server_that_was_down_at_the_handshake_is_used_from_the_next_stream() {
    let pki = Pki::new();
    let server = H2Server::recording(&pki, "bound.test", ok("back")).await;
    let front = down_for_the_first_connection(server.addr).await;
    let rig = RigBuilder::new(&pki).name("bound.test", front).build();
    let mut guest = rig.guest();
    let mut client = guest.h2("bound.test:443", &[b"h2"]).await;
    assert_eq!(client.get("bound.test", "/one").await.status, 502);
    assert_eq!(client.get("bound.test", "/two").await.text(), "back");
}

#[tokio::test]
async fn an_http11_guest_gets_the_reason_and_the_connection_ends() {
    let pki = Pki::new();
    let server = FakeServer::tls(h1_server_config(&pki), Arc::new(|_| Reply::ok("back"))).await;
    let front = down_for_the_first_connection(server.addr).await;
    let rig = RigBuilder::new(&pki).name("bound.test", front).build();
    let mut guest = rig.guest();
    let mut client = guest.tls("bound.test:443", None).await.unwrap();
    assert_eq!(client.get("bound.test", "/one").await.status, 502);
    assert!(
        client.closed().await,
        "HTTP/1.1 ends the connection after a refusal"
    );
    // A new connection is a new attempt, and the server is there.
    let mut again = guest.tls("bound.test:443", None).await.unwrap();
    assert_eq!(again.get("bound.test", "/two").await.text(), "back");
}

#[tokio::test]
async fn an_idle_http11_connection_the_network_dropped_is_replaced_for_the_next_stream() {
    let pki = Pki::new();
    let server = FakeServer::tls(h1_server_config(&pki), Arc::new(|_| Reply::ok("alive"))).await;
    let relay = Relay::to(server.addr).await;
    let rig = RigBuilder::new(&pki).name("bound.test", relay.addr).build();
    let mut guest = rig.guest();
    let mut client = guest.h2("bound.test:443", &[b"h2"]).await;
    assert_eq!(client.get("bound.test", "/one").await.text(), "alive");
    relay.cut();
    rig.upstream_ended(1).await;
    assert_eq!(client.get("bound.test", "/two").await.text(), "alive");
    assert_eq!(server.accepted(), 2, "the dead connection was not reused");
}

#[tokio::test]
async fn a_request_the_rules_refuse_leaves_the_http11_connection_for_the_next_stream() {
    let pki = Pki::new();
    let server = FakeServer::tls(h1_server_config(&pki), Arc::new(|_| Reply::ok("fine"))).await;
    let injector = TestInjector::new(|view| {
        if view.path() == "/denied" {
            refuse(403, ReasonCode::PushDenied)
        } else {
            terminate_support::inject("x")
        }
    });
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .injector(injector)
        .build();
    let mut guest = rig.guest();
    let mut client = guest.h2("bound.test:443", &[b"h2"]).await;
    assert_eq!(client.get("bound.test", "/one").await.status, 200);
    assert_eq!(client.get("bound.test", "/denied").await.status, 403);
    assert_eq!(client.get("bound.test", "/two").await.status, 200);
    assert_eq!(
        server.accepted(),
        1,
        "the connection the refused stream held was given back, not closed"
    );
}

/// The refused-then-dropped race of the plain connection (an unread body turning the close into a
/// reset that overtakes the refusal) has no HTTP/2 form: the refusal is a response on one stream
/// and the connection goes on, so a guest that is still sending its body reads the 403.
#[tokio::test]
async fn a_guest_still_sending_its_body_reads_the_refusal_of_its_http2_stream() {
    const BODY: usize = 4 << 20;
    let pki = Pki::new();
    let server = H2Server::recording(&pki, "bound.test", ok("fine")).await;
    let injector = TestInjector::new(|_| refuse(403, ReasonCode::PushDenied));
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .injector(injector)
        .build();
    let chunk = bytes::Bytes::from(vec![b'x'; 64 * 1024]);
    for round in 0..100 {
        let mut guest = rig.guest();
        let client = guest
            .tls_with("bound.test:443", None, &[b"h2"], true)
            .await
            .unwrap();
        let (mut send, connection) = h2::client::handshake(client.stream.into_inner())
            .await
            .unwrap();
        tokio::spawn(connection);
        let request = http::Request::builder()
            .method("POST")
            .uri("https://bound.test/denied")
            .header("content-length", BODY.to_string())
            .body(())
            .unwrap();
        let (response, mut body) = send.send_request(request, false).unwrap();
        let mut sent = 0;
        while sent < BODY {
            body.reserve_capacity(chunk.len());
            match std::future::poll_fn(|cx| body.poll_capacity(cx)).await {
                Some(Ok(granted)) if granted > 0 => {
                    let take = granted.min(chunk.len()).min(BODY - sent);
                    let last = sent + take == BODY;
                    if body.send_data(chunk.slice(..take), last).is_err() {
                        break;
                    }
                    sent += take;
                }
                // the stream was reset or answered: stop sending and read the answer
                _ => break,
            }
        }
        let status = tokio::time::timeout(Duration::from_secs(10), response)
            .await
            .unwrap_or_else(|_| panic!("round {round}: no answer"))
            .unwrap_or_else(|e| panic!("round {round}: {e}"))
            .status();
        assert_eq!(status, 403, "round {round}");
    }
    assert!(
        server.recorded().is_empty(),
        "a refused request never reaches the server"
    );
}

#[tokio::test]
async fn a_request_the_rules_let_through_keeps_the_guests_own_credentials() {
    let pki = Pki::new();
    let server = H2Server::recording(&pki, "bound.test", ok("fine")).await;
    let injector = TestInjector::new(|_| InjectDecision::PassThrough);
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .injector(injector)
        .build();
    let mut guest = rig.guest();
    let mut client = guest.h2("bound.test:443", &[b"h2"]).await;
    let got = client
        .request(
            "GET",
            "bound.test",
            "/",
            &[("authorization", "Bearer guest")],
            full(bytes::Bytes::new()),
        )
        .await;
    assert_eq!(got.status, 200);
    assert_eq!(
        server.recorded()[0].headers_named("authorization"),
        ["Bearer guest"]
    );
    client.close().await;
    assert!(!rig.events(1).await[0].injected);
}

#[tokio::test]
async fn a_server_that_never_finishes_the_tls_handshake_is_a_504_on_the_first_stream() {
    let pki = Pki::new();
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let held = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((tcp, _)) = listener.accept().await {
            held.push(tcp);
        }
    });
    let defaults = ProxyConfig::default();
    let config = defaults.with_terminate_timeouts(
        Duration::from_millis(400),
        defaults.keepalive_timeout,
        defaults.upstream_head_timeout,
        defaults.body_idle_timeout,
    );
    let rig = RigBuilder::new(&pki)
        .name("bound.test", addr)
        .config(&config)
        .build();
    let mut guest = rig.guest();
    let mut client = guest.h2("bound.test:443", &[b"h2"]).await;
    let got = client.get("bound.test", "/").await;
    assert_eq!(got.status, 504);
    assert_eq!(got.header("x-puddle-blocked-by"), Some("upstream-tls"));
    held.abort();
}

#[tokio::test]
async fn a_server_that_does_not_answer_is_a_504_and_the_connection_goes_on() {
    let pki = Pki::new();
    let handler: terminate_support::h2_rig::Handler = Arc::new(|request, _| {
        Box::pin(async move {
            if request.uri().path() == "/slow" {
                // A handler that never answers within the test.
                tokio::time::sleep(Duration::from_secs(60)).await;
            }
            reply(200, "quick")
        })
    });
    let server = H2Server::streaming(&pki, "bound.test", handler).await;
    let defaults = ProxyConfig::default();
    let config = defaults.with_terminate_timeouts(
        defaults.tls_handshake_timeout,
        defaults.keepalive_timeout,
        Duration::from_secs(1),
        defaults.body_idle_timeout,
    );
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .config(&config)
        .build();
    let mut guest = rig.guest();
    let mut client = guest.h2("bound.test:443", &[b"h2"]).await;
    assert_eq!(client.get("bound.test", "/slow").await.status, 504);
    assert_eq!(client.get("bound.test", "/fast").await.text(), "quick");
}

#[tokio::test]
async fn a_connection_the_server_drops_in_the_middle_of_a_request_is_a_502_with_the_cause() {
    let pki = Pki::new();
    let arrived = Arc::new(tokio::sync::Notify::new());
    let handler: terminate_support::h2_rig::Handler = {
        let arrived = Arc::clone(&arrived);
        Arc::new(move |_, _| {
            let arrived = Arc::clone(&arrived);
            Box::pin(async move {
                arrived.notify_one();
                std::future::pending::<()>().await;
                reply(200, "never")
            })
        })
    };
    let server = H2Server::streaming(&pki, "bound.test", handler).await;
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .build();
    let mut guest = rig.guest();
    let mut client = guest.h2("bound.test:443", &[b"h2"]).await;
    let asking = client.get("bound.test", "/hang");
    let cutting = async {
        arrived.notified().await;
        server.drop_connections();
    };
    let (got, ()) = tokio::join!(asking, cutting);
    assert_eq!(got.status, 502);
    let text = got.text();
    let cause = text
        .strip_prefix("puddle: the request to bound.test failed: ")
        .unwrap_or_else(|| panic!("{text}"));
    assert!(
        !cause.trim().is_empty(),
        "the answer names no cause: {text}"
    );
}

#[tokio::test]
async fn an_extended_connect_for_a_protocol_other_than_websocket_is_not_implemented() {
    let pki = Pki::new();
    // The server offers extended CONNECT, so the guest is told it may use it.
    let reached = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let handler: terminate_support::h2_rig::Handler = {
        let reached = Arc::clone(&reached);
        Arc::new(move |_, _| {
            reached.store(true, std::sync::atomic::Ordering::SeqCst);
            Box::pin(async { reply(200, "x") })
        })
    };
    let server = H2Server::streaming_with_connect(&pki, "bound.test", handler).await;
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .build();
    let mut guest = rig.guest();
    let mut client = guest.h2("bound.test:443", &[b"h2"]).await;
    let request = http::Request::builder()
        .method("CONNECT")
        .uri("https://bound.test/tunnel")
        .extension(hyper::ext::Protocol::from_static("connect-udp"))
        .body(terminate_support::h2_rig::open_body())
        .unwrap();
    let response = client.sender.send_request(request).await.unwrap();
    assert_eq!(response.status(), 501);
    assert!(!reached.load(std::sync::atomic::Ordering::SeqCst));
}

#[tokio::test]
async fn a_websocket_over_http2_to_an_http11_server_needs_version_13() {
    let pki = Pki::new();
    let server = WsServer::start(&pki, "bound.test").await;
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .build();
    let mut guest = rig.guest();
    let mut client = guest.h2("bound.test:443", &[b"h2"]).await;
    let request = http::Request::builder()
        .method("CONNECT")
        .uri("https://bound.test/chat")
        .header("sec-websocket-version", "8")
        .extension(hyper::ext::Protocol::from_static("websocket"))
        .body(terminate_support::h2_rig::open_body())
        .unwrap();
    let response = client.sender.send_request(request).await.unwrap();
    assert_eq!(response.status(), 400);
    assert!(server.handshakes().is_empty(), "nothing was sent upstream");
}

#[tokio::test]
async fn a_websocket_the_http11_server_answers_wrongly_is_a_502() {
    let pki = Pki::new();
    let server = WsServer::lying(&pki, "bound.test").await;
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .build();
    let mut guest = rig.guest();
    let mut client = guest.h2("bound.test:443", &[b"h2"]).await;
    let request = http::Request::builder()
        .method("CONNECT")
        .uri("https://bound.test/chat")
        .header("sec-websocket-version", "13")
        .extension(hyper::ext::Protocol::from_static("websocket"))
        .body(terminate_support::h2_rig::open_body())
        .unwrap();
    let response = client.sender.send_request(request).await.unwrap();
    assert_eq!(response.status(), 502);
}

#[tokio::test]
async fn a_websocket_the_http2_server_refuses_is_its_answer_on_that_stream() {
    let pki = Pki::new();
    let handler: terminate_support::h2_rig::Handler =
        Arc::new(|_, _| Box::pin(async { reply(403, "no sockets here") }));
    let server = H2Server::streaming_with_connect(&pki, "bound.test", handler).await;
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .build();
    let mut guest = rig.guest();
    let mut client = guest.h2("bound.test:443", &[b"h2"]).await;
    let request = http::Request::builder()
        .method("CONNECT")
        .uri("https://bound.test/chat")
        .extension(hyper::ext::Protocol::from_static("websocket"))
        .body(terminate_support::h2_rig::open_body())
        .unwrap();
    let response = client.sender.send_request(request).await.unwrap();
    assert_eq!(response.status(), 403);
    let got = terminate_support::h2_rig::collect(response).await;
    assert_eq!(got.text(), "no sockets here");
    assert_eq!(client.get("bound.test", "/after").await.status, 403);
}

#[tokio::test]
async fn a_guest_that_stops_its_handshake_after_the_hello_is_dropped_at_the_handshake_timeout() {
    let pki = Pki::new();
    let server = H2Server::recording(&pki, "bound.test", ok("x")).await;
    let defaults = ProxyConfig::default();
    let config = defaults.with_terminate_timeouts(
        Duration::from_millis(400),
        defaults.keepalive_timeout,
        defaults.upstream_head_timeout,
        defaults.body_idle_timeout,
    );
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .config(&config)
        .build();
    let guest = rig.guest();
    let (port, _bridge) = guest.bridge("bound.test:443").await;
    let mut tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    // A ClientHello, and then silence: the guest never answers the server's flight.
    let config = terminate_support::Guest::client_config(std::slice::from_ref(&pki.root), &[b"h2"]);
    let mut conn = rustls::ClientConnection::new(
        Arc::new(config),
        rustls::pki_types::ServerName::try_from("bound.test").unwrap(),
    )
    .unwrap();
    let mut hello = Vec::new();
    conn.write_tls(&mut hello).unwrap();
    tcp.write_all(&hello).await.unwrap();
    let mut sink = Vec::new();
    let ended = tokio::time::timeout(Duration::from_secs(10), tcp.read_to_end(&mut sink)).await;
    assert!(ended.is_ok(), "the proxy hung up");
    let e = rig.events_exactly(1).await;
    terminate_support::assert_record(
        &e[0],
        puddle_types::ConnectionDecision::Allow,
        Some(puddle_types::ConnectionOutcome::Connected),
        puddle_types::ConnectionReason::Rule,
    );
}

#[tokio::test]
async fn a_guest_that_sends_no_hello_at_all_is_dropped_at_the_handshake_timeout() {
    let pki = Pki::new();
    let server = H2Server::recording(&pki, "bound.test", ok("x")).await;
    let defaults = ProxyConfig::default();
    let config = defaults.with_terminate_timeouts(
        Duration::from_millis(400),
        defaults.keepalive_timeout,
        defaults.upstream_head_timeout,
        defaults.body_idle_timeout,
    );
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .config(&config)
        .build();
    let mut guest = rig.guest();
    let (code, mut tunnel) = guest.connect_to("bound.test:443").await;
    assert_eq!(code, 200);
    let mut sink = Vec::new();
    let ended = tokio::time::timeout(Duration::from_secs(10), tunnel.read_to_end(&mut sink)).await;
    assert!(ended.is_ok(), "the proxy hung up");
    assert!(server.recorded().is_empty());
    let e = rig.events_exactly(1).await;
    terminate_support::assert_record(
        &e[0],
        puddle_types::ConnectionDecision::Allow,
        None,
        puddle_types::ConnectionReason::Rule,
    );
}

/// A client socket that pauses before its first write after the server's flight has arrived: a
/// client that stalls in the middle of its handshake, as curl does while it reads its trust
/// anchors from a busy disk.
struct StallsAfterServerFlight {
    inner: tokio::net::TcpStream,
    pause: Duration,
    heard: bool,
    stall: Option<std::pin::Pin<Box<tokio::time::Sleep>>>,
    stalled: bool,
}

impl tokio::io::AsyncRead for StallsAfterServerFlight {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let this = self.get_mut();
        let before = buf.filled().len();
        let polled = std::pin::Pin::new(&mut this.inner).poll_read(cx, buf);
        this.heard |= buf.filled().len() > before;
        polled
    }
}

impl tokio::io::AsyncWrite for StallsAfterServerFlight {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        data: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        use std::future::Future as _;
        let this = self.get_mut();
        if this.heard && !this.stalled {
            let pause = this.pause;
            // Simulated latency: the stall is the behaviour under test.
            let stall = this
                .stall
                .get_or_insert_with(|| Box::pin(tokio::time::sleep(pause)));
            std::task::ready!(stall.as_mut().poll(cx));
            this.stalled = true;
        }
        std::pin::Pin::new(&mut this.inner).poll_write(cx, data)
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

/// A `GET /` to a bound host from a guest that stalls 1 s in its handshake, with a 300 ms budget
/// for the proxy's own handshakes and `guest_budget` for the guest's: the response, or the error
/// that ended it.
async fn get_with_a_stalled_handshake(guest_budget: Duration) -> Result<String, String> {
    let pki = Pki::new();
    let server = FakeServer::tls(
        pki.server_config("bound.test", Flaw::None),
        Arc::new(|_| Reply::ok("hello")),
    )
    .await;
    let defaults = ProxyConfig::default();
    let config = defaults
        .with_terminate_timeouts(
            Duration::from_millis(300),
            defaults.keepalive_timeout,
            defaults.upstream_head_timeout,
            defaults.body_idle_timeout,
        )
        .with_guest_handshake_timeout(guest_budget);
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .config(&config)
        .build();
    let guest = rig.guest();
    let (port, _bridge) = guest.bridge("bound.test:443").await;
    let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let stalling = StallsAfterServerFlight {
        inner: tcp,
        pause: Duration::from_secs(1),
        heard: false,
        stall: None,
        stalled: false,
    };
    let roots = [rig.ca.certificate().der().clone()];
    let client = terminate_support::Guest::client_config(&roots, &[b"http/1.1"]);
    let mut tls = tokio_rustls::TlsConnector::from(Arc::new(client))
        .connect(
            rustls::pki_types::ServerName::try_from("bound.test").unwrap(),
            stalling,
        )
        .await
        .map_err(|e| e.to_string())?;
    tls.write_all(b"GET / HTTP/1.1\r\nHost: bound.test\r\nConnection: close\r\n\r\n")
        .await
        .map_err(|e| e.to_string())?;
    let mut answer = Vec::new();
    let read = tokio::time::timeout(Duration::from_secs(10), tls.read_to_end(&mut answer)).await;
    let answer = String::from_utf8_lossy(&answer).into_owned();
    match read {
        Ok(Ok(_)) => Ok(answer),
        // A server that ends with a close and no `close_notify` still gave its whole answer.
        Ok(Err(_)) if !answer.is_empty() => Ok(answer),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err("no answer within 10 s".to_owned()),
    }
}

#[tokio::test]
async fn a_guest_that_stalls_in_its_handshake_longer_than_the_upstream_budget_still_gets_its_answer()
 {
    let answer = get_with_a_stalled_handshake(Duration::from_secs(10))
        .await
        .unwrap();
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(answer.ends_with("hello"), "{answer}");
}

#[tokio::test]
async fn a_guest_that_stalls_in_its_handshake_past_its_own_budget_is_dropped() {
    let ended = get_with_a_stalled_handshake(Duration::from_millis(300)).await;
    assert!(
        ended.is_err(),
        "the 1 s stall outlasts a 300 ms budget: {ended:?}"
    );
}

#[tokio::test]
async fn a_request_with_a_large_header_goes_through_over_http2() {
    // Cookies and tokens of several kilobytes are ordinary; the limit on a header list is far above.
    let pki = Pki::new();
    let server = H2Server::recording(&pki, "bound.test", ok("fine")).await;
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .build();
    let mut guest = rig.guest();
    let mut client = guest.h2("bound.test:443", &[b"h2"]).await;
    let cookie = "c".repeat(8 * 1024);
    let got = client
        .request(
            "GET",
            "bound.test",
            "/big",
            &[("cookie", &cookie)],
            full(bytes::Bytes::new()),
        )
        .await;
    assert_eq!((got.status, got.text().as_str()), (200, "fine"));
    assert_eq!(server.recorded()[0].header("cookie"), Some(cookie.as_str()));
}

/// A TCP front on `host` for `target`: the first connection it takes is relayed, and when
/// `once` is set the listener is closed after it, so later connections to it are refused.
async fn front_on(host: &str, target: SocketAddr, once: bool) -> SocketAddr {
    let listener = TcpListener::bind((host, 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            tokio::spawn(async move {
                if let Ok(mut up) = tokio::net::TcpStream::connect(target).await {
                    let _ = tokio::io::copy_bidirectional(&mut tcp, &mut up).await;
                }
            });
            if once {
                return;
            }
        }
    });
    addr
}

#[tokio::test]
async fn the_audit_keeps_the_address_of_the_first_connection_when_the_server_is_reached_again_elsewhere()
 {
    let pki = Pki::new();
    let server = H2Server::recording(&pki, "bound.test", ok("again")).await;
    let first = front_on("127.0.0.1", server.addr, true).await;
    let second = front_on("127.0.0.2", server.addr, false).await;
    let rig = RigBuilder::new(&pki)
        .name("bound.test", first)
        .name("bound.test", second)
        .build();
    let mut guest = rig.guest();
    let mut client = guest.h2("bound.test:443", &[b"h2"]).await;
    assert_eq!(client.get("bound.test", "/1").await.text(), "again");
    server.drop_connections();
    rig.upstream_ended(1).await;
    // The first front is gone, so this stream's new connection goes to the second address.
    assert_eq!(client.get("bound.test", "/2").await.text(), "again");
    assert_eq!(server.accepted.load(std::sync::atomic::Ordering::SeqCst), 2);
    client.close().await;
    let event = &rig.events(1).await[0];
    assert_eq!(event.resolved_ip, Some(first.ip()));
}

#[tokio::test]
async fn a_websocket_refused_before_anything_is_sent_leaves_the_http11_connection_for_the_next_stream()
 {
    let pki = Pki::new();
    let server = FakeServer::tls(h1_server_config(&pki), Arc::new(|_| Reply::ok("fine"))).await;
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .build();
    let mut guest = rig.guest();
    let mut client = guest.h2("bound.test:443", &[b"h2"]).await;
    assert_eq!(client.get("bound.test", "/one").await.status, 200);
    let request = http::Request::builder()
        .method("CONNECT")
        .uri("https://bound.test/chat")
        .header("sec-websocket-version", "8")
        .extension(hyper::ext::Protocol::from_static("websocket"))
        .body(terminate_support::h2_rig::open_body())
        .unwrap();
    let response = client.sender.send_request(request).await.unwrap();
    assert_eq!(response.status(), 400);
    assert_eq!(client.get("bound.test", "/two").await.status, 200);
    assert_eq!(
        server.accepted(),
        1,
        "the connection the refused stream held was given back, not closed"
    );
}
