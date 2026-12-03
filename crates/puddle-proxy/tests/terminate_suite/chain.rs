// SPDX-License-Identifier: AGPL-3.0-or-later
//! I tests of the upstream leg of a terminated connection through a company proxy: the proxy
//! gets `CONNECT <name>:443` (and the `407` answer on the same connection), the TLS handshake
//! with the real server runs inside that tunnel and is verified exactly as without a proxy.
use crate::terminate_support;

use std::sync::{Arc, PoisonError};
use std::time::Duration;

use puddle_proxy::Upstream;
use puddle_types::fixture;
use puddle_upstream::{
    AuthError, AuthSession, AuthStep, BasicAuth, Behaviour, Chain, ChainConfig, Config,
    Credentials, Discovery, FakeOs, FakeProxy, Hop, ProxyAddr, ProxyAuth, ProxyConfig,
};
use terminate_support::h2_rig::{H2Server, Script, reply};
use terminate_support::{CANARY, FakeServer, Flaw, Pki, Reply, RigBuilder};

fn through(proxy: &FakeProxy, user: &str, password: &str) -> Upstream {
    through_with(
        proxy,
        Arc::new(BasicAuth::new().with_default(Credentials::new(user, password))),
    )
}

fn through_with(proxy: &FakeProxy, auth: Arc<dyn ProxyAuth>) -> Upstream {
    let os = FakeOs::new(ProxyConfig {
        pac_url: Some("http://pac.corp/p.pac".into()),
        ..ProxyConfig::default()
    });
    let hops = vec![Hop::Proxy(proxy.proxy_addr())];
    os.set_pac(move |_| Ok(hops.clone()));
    let config = ChainConfig::default()
        .with_timeouts(Duration::from_millis(500), Duration::from_millis(400));
    Upstream::new(Chain::with_config(
        Discovery::new(os, Config::default()),
        auth,
        config,
    ))
}

#[tokio::test]
async fn a_terminated_connection_goes_through_a_basic_company_proxy_by_name() {
    let pki = Pki::new();
    let server = FakeServer::tls(
        pki.server_config("bound.test", Flaw::None),
        Arc::new(|_| Reply::ok("via the company proxy")),
    )
    .await;
    let proxy_password = fixture::password("proxy");
    let proxy = FakeProxy::start(Behaviour::Basic {
        user: "corp".into(),
        password: proxy_password.clone(),
    })
    .await;
    proxy.resolve_name("bound.test", server.addr);
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .via(through(&proxy, "corp", &proxy_password))
        .build();
    let mut guest = rig.guest();
    let mut client = guest.tls("bound.test:443", None).await.unwrap();
    let response = client.get("bound.test", "/x").await;
    assert_eq!(response.status, 200);
    assert_eq!(response.text(), "via the company proxy");

    let seen = proxy.seen();
    assert!(
        seen.iter()
            .any(|s| s.method == "CONNECT" && s.target == "bound.test:443"),
        "{seen:?}"
    );
    let answer = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        format!("corp:{proxy_password}"),
    );
    assert!(
        seen.iter()
            .any(|s| s.proxy_authorization.as_deref() == Some(&format!("Basic {answer}"))),
        "the 407 was answered with the proxy's credentials: {seen:?}"
    );
    // The injected header travels inside the tunnel only; the company proxy never sees it.
    assert!(
        seen.iter()
            .all(|s| s.headers.iter().all(|(_, v)| !v.contains(CANARY))),
        "{seen:?}"
    );
    assert_eq!(
        server.recorded()[0].headers_named("authorization"),
        [format!("Basic {CANARY}")]
    );
}

#[tokio::test]
async fn a_bad_certificate_behind_the_company_proxy_is_still_a_502_with_nothing_sent() {
    let pki = Pki::new();
    let server = FakeServer::tls(
        pki.server_config("bound.test", Flaw::UnknownRoot),
        Arc::new(|_| Reply::ok("never")),
    )
    .await;
    let proxy = FakeProxy::start(Behaviour::Open).await;
    proxy.resolve_name("bound.test", server.addr);
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .via(through(&proxy, "u", &fixture::password("unused")))
        .build();
    let mut guest = rig.guest();
    let mut client = guest.tls("bound.test:443", None).await.unwrap();
    let response = client.get("bound.test", "/x").await;
    assert_eq!(response.status, 502);
    assert!(server.recorded().is_empty());
    drop(client);
    drop(guest);
    let e = rig.events_exactly(1).await;
    terminate_support::assert_record(
        &e[0],
        puddle_types::ConnectionDecision::Allow,
        Some(puddle_types::ConnectionOutcome::ConnectFailed),
        puddle_types::ConnectionReason::Rule,
    );
}

#[tokio::test]
async fn a_company_proxy_that_refuses_the_tunnel_has_its_refusal_passed_on_and_nothing_is_injected()
{
    let pki = Pki::new();
    let server = FakeServer::tls(
        pki.server_config("bound.test", Flaw::None),
        Arc::new(|_| Reply::ok("never")),
    )
    .await;
    let proxy = FakeProxy::start(Behaviour::Refuse(403)).await;
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .via(through(&proxy, "u", &fixture::password("unused")))
        .build();
    let mut guest = rig.guest();
    let mut client = guest.tls("bound.test:443", None).await.unwrap();
    let response = client.get("bound.test", "/x").await;
    // The company proxy's own refusal, as on a spliced tunnel.
    assert_eq!(response.status, 403);
    assert!(server.recorded().is_empty());
    drop(client);
    drop(guest);
    let e = rig.events_exactly(1).await;
    terminate_support::assert_record(
        &e[0],
        puddle_types::ConnectionDecision::Allow,
        Some(puddle_types::ConnectionOutcome::UpstreamRefused),
        puddle_types::ConnectionReason::Rule,
    );
}

/// A scripted NTLM client (the Windows build uses SSPI behind the same seam).
#[derive(Debug)]
struct NtlmAuth;

#[derive(Debug)]
struct NtlmSession;

impl AuthSession for NtlmSession {
    fn step(&mut self, challenge: Option<&str>) -> Result<AuthStep, AuthError> {
        match challenge.map(str::trim) {
            Some("NTLM") => Ok(AuthStep::Authorization("NTLM T1".into())),
            Some("NTLM CHALLENGE") => Ok(AuthStep::Authorization("NTLM T3".into())),
            other => Err(AuthError::Failed(format!("unexpected challenge {other:?}"))),
        }
    }
}

impl ProxyAuth for NtlmAuth {
    fn begin(
        &self,
        _proxy: &ProxyAddr,
        offered: &[&str],
    ) -> Result<Option<Box<dyn AuthSession>>, AuthError> {
        Ok(offered
            .iter()
            .any(|s| s.eq_ignore_ascii_case("ntlm"))
            .then(|| -> Box<dyn AuthSession> { Box::new(NtlmSession) }))
    }
}

#[tokio::test]
async fn a_terminated_connection_signs_in_to_an_ntlm_company_proxy_on_one_connection() {
    let pki = Pki::new();
    let server = FakeServer::tls(
        pki.server_config("bound.test", Flaw::None),
        Arc::new(|_| Reply::ok("via ntlm")),
    )
    .await;
    let proxy = FakeProxy::start(Behaviour::Ntlm).await;
    proxy.resolve_name("bound.test", server.addr);
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .via(through_with(&proxy, Arc::new(NtlmAuth)))
        .build();
    let mut guest = rig.guest();
    let mut client = guest.tls("bound.test:443", None).await.unwrap();
    let response = client.get("bound.test", "/x").await;
    assert_eq!(response.status, 200);
    assert_eq!(response.text(), "via ntlm");
    assert_eq!(proxy.connections(), 1, "three legs, one connection");
}

#[tokio::test]
async fn http2_runs_end_to_end_inside_the_company_proxy_tunnel() {
    use terminate_support::h2_rig::{H2Server, Script, full, reply};
    let pki = Pki::new();
    let script: Script = Arc::new(|_| reply(200, "h2 via the company proxy"));
    let server = H2Server::recording(&pki, "bound.test", script).await;
    let proxy_password = fixture::password("proxy");
    let proxy = FakeProxy::start(Behaviour::Basic {
        user: "corp".into(),
        password: proxy_password.clone(),
    })
    .await;
    proxy.resolve_name("bound.test", server.addr);
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .via(through(&proxy, "corp", &proxy_password))
        .build();
    let mut guest = rig.guest();
    let mut client = guest.h2("bound.test:443", &[b"h2", b"http/1.1"]).await;
    let mut tasks = Vec::new();
    for i in 0..20 {
        let mut sender = client.sender.clone();
        tasks.push(tokio::spawn(async move {
            let request = http::Request::builder()
                .uri(format!("https://bound.test/n/{i}"))
                .body(full(bytes::Bytes::new()))
                .unwrap();
            terminate_support::h2_rig::collect(sender.send_request(request).await.unwrap()).await
        }));
    }
    for task in tasks {
        let got = task.await.unwrap();
        assert_eq!(got.status, 200);
        assert_eq!(got.text(), "h2 via the company proxy");
    }
    let _ = &mut client;
    assert_eq!(proxy.connections(), 1, "twenty streams, one tunnel");
    let seen = proxy.seen();
    assert!(
        seen.iter()
            .any(|s| s.method == "CONNECT" && s.target == "bound.test:443"),
        "{seen:?}"
    );
    assert!(
        seen.iter()
            .all(|s| s.headers.iter().all(|(_, v)| !v.contains(CANARY))),
        "the credential travels inside the tunnel only"
    );
    assert_eq!(
        server.recorded()[0].headers_named("authorization"),
        [format!("Basic {CANARY}")]
    );
}

#[tokio::test]
async fn an_h2_guest_over_an_http11_server_behind_a_company_proxy_uses_a_few_tunnels() {
    use terminate_support::h2_rig::{collect, full};
    let pki = Pki::new();
    let server = FakeServer::tls(
        pki.server_config("bound.test", Flaw::None),
        Arc::new(|r| Reply::ok(&format!("h1 {}", r.target)).after(Duration::from_millis(50))),
    )
    .await;
    let proxy = FakeProxy::start(Behaviour::Open).await;
    proxy.resolve_name("bound.test", server.addr);
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .via(through(&proxy, "u", &fixture::password("unused")))
        .build();
    let mut guest = rig.guest();
    let client = guest.h2("bound.test:443", &[b"h2"]).await;
    let mut tasks = Vec::new();
    for i in 0..40 {
        let mut sender = client.sender.clone();
        tasks.push(tokio::spawn(async move {
            let request = http::Request::builder()
                .uri(format!("https://bound.test/n/{i}"))
                .body(full(bytes::Bytes::new()))
                .unwrap();
            collect(sender.send_request(request).await.unwrap()).await
        }));
    }
    for (i, task) in tasks.into_iter().enumerate() {
        assert_eq!(task.await.unwrap().text(), format!("h1 /n/{i}"));
    }
    let tunnels = proxy.connections();
    assert!(
        (2..=8).contains(&tunnels),
        "{tunnels} tunnels for 40 streams"
    );
}

/// A company-proxy route that a test can change: `flip` starts a new network epoch the way the
/// OS watcher does after its quiet period.
struct Network {
    discovery: Arc<Discovery>,
    answer: Arc<std::sync::Mutex<Vec<Hop>>>,
}

impl Network {
    fn through(proxy: &FakeProxy) -> (Self, Upstream) {
        let os = FakeOs::new(ProxyConfig {
            pac_url: Some("http://pac.corp/p.pac".into()),
            ..ProxyConfig::default()
        });
        let answer = Arc::new(std::sync::Mutex::new(vec![Hop::Proxy(proxy.proxy_addr())]));
        let current = Arc::clone(&answer);
        os.set_pac(move |_| {
            Ok(current
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone())
        });
        let discovery = Discovery::new(os, Config::default());
        let config = ChainConfig::default()
            .with_timeouts(Duration::from_millis(500), Duration::from_millis(400));
        let chain = Chain::with_config(Arc::clone(&discovery), Arc::new(BasicAuth::new()), config);
        (Self { discovery, answer }, Upstream::new(chain))
    }

    fn flip(&self, hops: Vec<Hop>) {
        *self.answer.lock().unwrap_or_else(PoisonError::into_inner) = hops;
        self.discovery.bump_epoch();
    }
}

fn connects(proxy: &FakeProxy) -> usize {
    proxy
        .seen()
        .iter()
        .filter(|s| s.method == "CONNECT")
        .count()
}

#[tokio::test]
async fn a_kept_http11_connection_is_not_reused_after_the_company_proxy_leaves_the_route() {
    let pki = Pki::new();
    let server = FakeServer::tls(
        pki.server_config("bound.test", Flaw::None),
        Arc::new(|_| Reply::ok("hello")),
    )
    .await;
    let proxy = FakeProxy::start(Behaviour::Open).await;
    proxy.resolve_name("bound.test", server.addr);
    let (network, up) = Network::through(&proxy);
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .via(up)
        .build();
    let mut guest = rig.guest();
    let mut client = guest.tls("bound.test:443", None).await.unwrap();
    assert_eq!(client.get("bound.test", "/1").await.status, 200);
    assert_eq!(client.get("bound.test", "/2").await.status, 200);
    assert_eq!(connects(&proxy), 1, "both on the one proxy tunnel");

    // The machine leaves the company network: the route is DIRECT now.
    network.flip(vec![Hop::Direct]);
    assert_eq!(client.get("bound.test", "/3").await.status, 200);
    assert_eq!(
        connects(&proxy),
        1,
        "the third request did not use the company proxy"
    );
    assert_eq!(
        server.accepted(),
        2,
        "the third went out on a new direct connection"
    );
}

#[tokio::test]
async fn an_h2_connection_is_not_reused_after_the_company_proxy_leaves_the_route() {
    let pki = Pki::new();
    let script: Script = Arc::new(|_| reply(200, "hello"));
    let server = H2Server::recording(&pki, "bound.test", script).await;
    let proxy = FakeProxy::start(Behaviour::Open).await;
    proxy.resolve_name("bound.test", server.addr);
    let (network, up) = Network::through(&proxy);
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .via(up)
        .build();
    let mut guest = rig.guest();
    let mut client = guest.h2("bound.test:443", &[b"h2"]).await;
    assert_eq!(client.get("bound.test", "/1").await.status, 200);
    assert_eq!(connects(&proxy), 1);

    network.flip(vec![Hop::Direct]);
    assert_eq!(client.get("bound.test", "/2").await.status, 200);
    assert_eq!(
        connects(&proxy),
        1,
        "the second request did not use the company proxy"
    );
    assert_eq!(
        server.accepted.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "the second went out on a new direct connection"
    );
}

// ---------------------------------------------------------------------------------------------
// A route that is lost while a WebSocket is piped or HTTP/2 streams are in flight

mod route_lost {
    use super::{
        FakeServer, Flaw, Network, Pki, Reply, RigBuilder, Upstream, connects, terminate_support,
    };

    use std::sync::Arc;
    use std::time::Duration;

    use bytes::Bytes;
    use http_body_util::BodyExt as _;
    use puddle_upstream::{Behaviour, FakeProxy, Hop};
    use terminate_support::h2_rig::{
        BoxError, H2Server, Handler, WsServer, accept_for, open_body, reply,
    };
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::sync::Notify;

    const KEY: &str = "dGhlIHNhbXBsZSBub25jZQ==";
    const LIMIT: Duration = Duration::from_secs(5);

    #[expect(clippy::unwrap_used, reason = "a test helper fails by panicking")]
    fn extended_connect(path: &str) -> http::Request<terminate_support::h2_rig::ReqBody> {
        http::Request::builder()
            .method("CONNECT")
            .uri(format!("https://bound.test{path}"))
            .extension(hyper::ext::Protocol::from_static("websocket"))
            .body(open_body())
            .unwrap()
    }

    /// An answer whose body gives one chunk and then never ends.
    fn unfinished_answer() -> terminate_support::h2_rig::Reply {
        let chunks = futures_util::stream::iter([Ok::<_, BoxError>(http_body::Frame::data(
            Bytes::from_static(b"first"),
        ))])
        .chain(futures_util::stream::pending());
        let mut answer =
            http::Response::new(http_body_util::StreamBody::new(chunks).boxed_unsync());
        *answer.status_mut() = http::StatusCode::OK;
        answer
    }

    use futures_util::StreamExt as _;

    #[tokio::test]
    async fn a_websocket_over_http11_ends_when_the_route_loses_its_hop() {
        let pki = Pki::new();
        let server = WsServer::start(&pki, "bound.test").await;
        let proxy = FakeProxy::start(Behaviour::Open).await;
        proxy.resolve_name("bound.test", server.addr);
        let (network, up): (Network, Upstream) = Network::through(&proxy);
        let rig = RigBuilder::new(&pki)
            .name("bound.test", server.addr)
            .via(up)
            .build();
        let mut guest = rig.guest();
        let mut client = guest.tls("bound.test:443", None).await.unwrap();
        client
            .send(
                format!(
                    "GET /chat HTTP/1.1\r\nHost: bound.test\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Key: {KEY}\r\nSec-WebSocket-Version: 13\r\n\r\n"
                )
                .as_bytes(),
            )
            .await;
        let mut head = String::new();
        loop {
            let mut line = String::new();
            tokio::io::AsyncBufReadExt::read_line(&mut client.stream, &mut line)
                .await
                .unwrap();
            if line == "\r\n" {
                break;
            }
            head.push_str(&line);
        }
        assert!(head.starts_with("HTTP/1.1 101"), "{head}");
        assert!(
            head.to_ascii_lowercase()
                .contains(&accept_for(KEY).to_ascii_lowercase()),
            "{head}"
        );
        client.stream.write_all(b"\x81\x82mask!hi").await.unwrap();
        let mut echo = [0_u8; 9];
        client.stream.read_exact(&mut echo).await.unwrap();

        network.flip(vec![Hop::Direct]);
        let mut rest = [0_u8; 16];
        let read = tokio::time::timeout(LIMIT, client.stream.read(&mut rest))
            .await
            .expect("the WebSocket is still piped over the old route");
        assert!(matches!(read, Ok(0) | Err(_)), "{read:?}");
    }

    #[tokio::test]
    async fn a_websocket_over_http2_ends_when_the_route_loses_its_hop() {
        let pki = Pki::new();
        let handler: Handler = Arc::new(|mut request, _| {
            Box::pin(async move {
                let upgrade = hyper::upgrade::on(&mut request);
                tokio::spawn(async move {
                    let Ok(upgraded) = upgrade.await else { return };
                    let mut io = hyper_util::rt::TokioIo::new(upgraded);
                    let mut buf = [0_u8; 64];
                    while let Ok(n) = io.read(&mut buf).await {
                        if n == 0 || io.write_all(&buf[..n]).await.is_err() {
                            return;
                        }
                    }
                });
                reply(200, "")
            })
        });
        let server = H2Server::streaming_with_connect(&pki, "bound.test", handler).await;
        let proxy = FakeProxy::start(Behaviour::Open).await;
        proxy.resolve_name("bound.test", server.addr);
        let (network, up) = Network::through(&proxy);
        let rig = RigBuilder::new(&pki)
            .name("bound.test", server.addr)
            .via(up)
            .build();
        let mut guest = rig.guest();
        let mut client = guest.h2("bound.test:443", &[b"h2"]).await;
        let mut response = client
            .sender
            .send_request(extended_connect("/chat"))
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let mut io = hyper_util::rt::TokioIo::new(hyper::upgrade::on(&mut response).await.unwrap());
        io.write_all(b"before").await.unwrap();
        let mut echo = [0_u8; 6];
        io.read_exact(&mut echo).await.unwrap();

        network.flip(vec![Hop::Direct]);
        let mut rest = [0_u8; 16];
        let read = tokio::time::timeout(LIMIT, io.read(&mut rest))
            .await
            .expect("the WebSocket is still piped over the old route");
        assert!(matches!(read, Ok(0) | Err(_)), "{read:?}");
    }

    #[tokio::test]
    async fn an_h2_stream_waiting_for_its_answer_is_ended_when_the_route_loses_its_hop() {
        let pki = Pki::new();
        let reached = Arc::new(Notify::new());
        let seen = Arc::clone(&reached);
        let handler: Handler = Arc::new(move |_, _| {
            seen.notify_one();
            Box::pin(std::future::pending())
        });
        let server = H2Server::streaming(&pki, "bound.test", handler).await;
        let proxy = FakeProxy::start(Behaviour::Open).await;
        proxy.resolve_name("bound.test", server.addr);
        let (network, up) = Network::through(&proxy);
        let rig = RigBuilder::new(&pki)
            .name("bound.test", server.addr)
            .via(up)
            .build();
        let mut guest = rig.guest();
        let client = guest.h2("bound.test:443", &[b"h2"]).await;
        let mut sender = client.sender.clone();
        let request = http::Request::builder()
            .uri("https://bound.test/slow")
            .body(terminate_support::h2_rig::full(Bytes::new()))
            .unwrap();
        let waiting = tokio::spawn(async move {
            sender
                .send_request(request)
                .await
                .map(|response| response.status().as_u16())
        });
        tokio::time::timeout(LIMIT, reached.notified())
            .await
            .expect("the request reached the server");

        network.flip(vec![Hop::Direct]);
        let ended = tokio::time::timeout(LIMIT, waiting)
            .await
            .expect("the stream is still waiting on the old route")
            .unwrap();
        assert!(
            matches!(ended, Err(_) | Ok(502)),
            "the stream was not ended: {ended:?}"
        );
    }

    #[tokio::test]
    async fn an_h2_answer_being_streamed_is_reset_when_the_route_loses_its_hop() {
        let pki = Pki::new();
        let handler: Handler = Arc::new(|_, _| Box::pin(async { unfinished_answer() }));
        let server = H2Server::streaming(&pki, "bound.test", handler).await;
        let proxy = FakeProxy::start(Behaviour::Open).await;
        proxy.resolve_name("bound.test", server.addr);
        let (network, up) = Network::through(&proxy);
        let rig = RigBuilder::new(&pki)
            .name("bound.test", server.addr)
            .via(up)
            .build();
        let mut guest = rig.guest();
        let mut client = guest.h2("bound.test:443", &[b"h2"]).await;
        let request = http::Request::builder()
            .uri("https://bound.test/stream")
            .body(terminate_support::h2_rig::full(Bytes::new()))
            .unwrap();
        let response = client.sender.send_request(request).await.unwrap();
        assert_eq!(response.status(), 200);
        let mut body = response.into_body();
        let first = body.frame().await.unwrap().unwrap();
        assert_eq!(first.into_data().unwrap(), "first");

        network.flip(vec![Hop::Direct]);
        let next = tokio::time::timeout(LIMIT, body.frame())
            .await
            .expect("the answer is still streaming from the old route");
        assert!(
            matches!(next, Some(Err(_))),
            "the stream was not reset: {next:?}"
        );
    }

    #[tokio::test]
    async fn an_h2_guest_request_in_flight_to_an_http11_server_is_reset_when_the_route_loses_its_hop()
     {
        let pki = Pki::new();
        let reached = Arc::new(Notify::new());
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let (seen, held) = (Arc::clone(&reached), Arc::clone(&gate));
        let server = FakeServer::tls(
            pki.server_config("bound.test", Flaw::None),
            Arc::new(move |request| {
                if request.target == "/slow" {
                    seen.notify_one();
                    Reply::ok("old route").held_by(&held)
                } else {
                    Reply::ok("new route")
                }
            }),
        )
        .await;
        let proxy = FakeProxy::start(Behaviour::Open).await;
        proxy.resolve_name("bound.test", server.addr);
        let (network, up) = Network::through(&proxy);
        let rig = RigBuilder::new(&pki)
            .name("bound.test", server.addr)
            .via(up)
            .build();
        let mut guest = rig.guest();
        let mut client = guest.h2("bound.test:443", &[b"h2"]).await;
        let mut sender = client.sender.clone();
        let request = http::Request::builder()
            .uri("https://bound.test/slow")
            .body(terminate_support::h2_rig::full(Bytes::new()))
            .unwrap();
        let waiting = tokio::spawn(async move {
            match sender.send_request(request).await {
                Ok(response) => Ok(response.status().as_u16()),
                Err(err) => Err(err.to_string()),
            }
        });
        tokio::time::timeout(LIMIT, reached.notified())
            .await
            .expect("the request reached the server");

        network.flip(vec![Hop::Direct]);
        let ended = tokio::time::timeout(LIMIT, waiting)
            .await
            .expect("the stream is still waiting on the old route")
            .unwrap();
        gate.add_permits(1);
        assert!(
            matches!(ended, Err(_) | Ok(502)),
            "the stream was not ended: {ended:?}"
        );
        let next = client.get("bound.test", "/next").await;
        assert_eq!((next.status, next.text()), (200, "new route".to_owned()));
        assert_eq!(
            connects(&proxy),
            1,
            "the next request used the company proxy"
        );
        assert_eq!(
            server.accepted(),
            2,
            "the next went out on a new connection"
        );
    }
}
