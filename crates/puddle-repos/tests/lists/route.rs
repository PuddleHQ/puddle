// SPDX-License-Identifier: AGPL-3.0-or-later
//! The real route: Puddle's own connection (direct, or through a company proxy with Basic
//! sign-in), TLS checked against the roots it is given, one HTTP/1.1 request, and every way that
//! can go wrong. The servers are local; nothing here touches the internet.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use futures_util::future::pending;
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::header::HeaderValue;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use puddle_repos::{Api, ApiRequest, Authorization, HostApi, TransportError};
use puddle_secrets::Secret;
use puddle_upstream::{
    BasicAuth, Behaviour, Chain, ChainConfig, Config, Credentials, Discovery, FakeOs, FakeProxy,
    Hop, HostLookup, NoAuth, ProxyConfig, TlsClient,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket};
use tokio_rustls::TlsAcceptor;

const CANARY: &str = "CANARY-route-token-3b19";

/// A request the server saw.
#[derive(Debug, Clone)]
struct Seen {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

struct Reply {
    status: u16,
    headers: Vec<(&'static str, &'static str)>,
    /// Headers with bytes outside printable ASCII, which a client cannot read as text.
    raw_headers: Vec<(&'static str, &'static [u8])>,
    body: Vec<u8>,
}

impl Reply {
    fn ok(body: &str) -> Self {
        Self {
            status: 200,
            headers: Vec::new(),
            raw_headers: Vec::new(),
            body: body.as_bytes().to_vec(),
        }
    }
}

enum Mode {
    Answer(Arc<dyn Fn(&Seen) -> Reply + Send + Sync>),
    Hang,
    Raw(&'static [u8]),
    HangUp,
    /// Answers one request on a connection and drops it when the next one arrives, as a host
    /// does that closed an idle connection.
    AnswerOnceThenDrop,
}

struct Pki {
    root: CertificateDer<'static>,
    cert: CertificateDer<'static>,
    key: Vec<u8>,
}

impl Pki {
    fn new(san: &str) -> Self {
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let mut ca = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        ca.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        ca.distinguished_name
            .push(rcgen::DnType::CommonName, "git host test root");
        let root = ca.self_signed(&ca_key).unwrap();
        let issuer = rcgen::Issuer::new(ca, ca_key);
        let key = rcgen::KeyPair::generate().unwrap();
        let leaf = rcgen::CertificateParams::new(vec![san.to_owned()]).unwrap();
        let cert = leaf.signed_by(&key, &issuer).unwrap();
        Self {
            root: root.der().clone(),
            cert: cert.der().clone(),
            key: key.serialize_der(),
        }
    }

    #[expect(
        deprecated,
        reason = "ring-only tree; rustls 0.23.48 deprecates the ring provider"
    )]
    fn acceptor(&self) -> TlsAcceptor {
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![self.cert.clone()],
            PrivateKeyDer::try_from(self.key.clone()).unwrap(),
        )
        .unwrap();
        TlsAcceptor::from(Arc::new(config))
    }
}

struct Server {
    addr: SocketAddr,
    seen: Arc<Mutex<Vec<Seen>>>,
    /// TLS connections accepted so far.
    connections: Arc<AtomicUsize>,
}

impl Server {
    async fn start(pki: &Pki, mode: Mode) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
        let acceptor = pki.acceptor();
        let mode = Arc::new(mode);
        let log = seen.clone();
        let connections = Arc::new(AtomicUsize::new(0));
        let counted = connections.clone();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                counted.fetch_add(1, Ordering::SeqCst);
                let (acceptor, mode, log) = (acceptor.clone(), mode.clone(), log.clone());
                tokio::spawn(async move {
                    let Ok(mut tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    match &*mode {
                        Mode::Raw(bytes) => {
                            let _ = tls.write_all(bytes).await;
                            let _ = tls.shutdown().await;
                        }
                        Mode::HangUp => drop(tls),
                        Mode::AnswerOnceThenDrop => {
                            let mut buf = [0_u8; 4096];
                            if !matches!(tls.read(&mut buf).await, Ok(n) if n > 0) {
                                return;
                            }
                            let answer = b"HTTP/1.1 200 OK\r\ncontent-length: 4\r\n\r\nsame";
                            if tls.write_all(answer).await.is_ok() {
                                // The next request on this connection gets no answer.
                                let _ = tls.read(&mut buf).await;
                            }
                        }
                        Mode::Hang => pending::<()>().await,
                        Mode::Answer(answer) => {
                            let answer = answer.clone();
                            let service = service_fn(move |request: Request<Incoming>| {
                                let (answer, log) = (answer.clone(), log.clone());
                                async move {
                                    let seen = Seen {
                                        method: request.method().to_string(),
                                        path: request
                                            .uri()
                                            .path_and_query()
                                            .map(ToString::to_string)
                                            .unwrap_or_default(),
                                        headers: request
                                            .headers()
                                            .iter()
                                            .map(|(n, v)| {
                                                (
                                                    n.to_string(),
                                                    v.to_str().unwrap_or_default().to_owned(),
                                                )
                                            })
                                            .collect(),
                                    };
                                    let reply = answer(&seen);
                                    log.lock()
                                        .unwrap_or_else(PoisonError::into_inner)
                                        .push(seen);
                                    let mut response = Response::builder().status(reply.status);
                                    for (name, value) in reply.headers {
                                        response = response.header(name, value);
                                    }
                                    for (name, value) in reply.raw_headers {
                                        response = response
                                            .header(name, HeaderValue::from_bytes(value).unwrap());
                                    }
                                    Ok::<_, std::convert::Infallible>(
                                        response.body(Full::new(Bytes::from(reply.body))).unwrap(),
                                    )
                                }
                            });
                            let _ = hyper::server::conn::http1::Builder::new()
                                .serve_connection(TokioIo::new(tls), service)
                                .await;
                        }
                    }
                });
            }
        });
        Self {
            addr,
            seen,
            connections,
        }
    }

    fn connections(&self) -> usize {
        self.connections.load(Ordering::SeqCst)
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// A port on which a connect is refused and that no other test can be handed meanwhile.
///
/// Binding and dropping a listener frees the port for any other process on the machine, and a test
/// binary that runs beside this one may bind it for a TLS server of its own, so the connect would
/// reach that server and fail the handshake instead of being refused. A socket that is bound but
/// never listens keeps the number reserved and still refuses every connect. Keep the first value
/// alive for as long as the port is used.
fn refused_port() -> (TcpSocket, u16) {
    let socket = TcpSocket::new_v4().unwrap();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let port = socket.local_addr().unwrap().port();
    (socket, port)
}

fn direct_chain() -> Arc<Chain> {
    Chain::new(
        Discovery::new(FakeOs::new(ProxyConfig::default()), Config::default()),
        Arc::new(NoAuth),
    )
}

/// The company proxy's password; random per run.
fn proxy_password() -> String {
    puddle_types::fixture::password("proxy")
}

fn through_proxy(proxy: &FakeProxy) -> Arc<Chain> {
    let os = FakeOs::new(ProxyConfig {
        pac_url: Some("http://pac.corp/p.pac".into()),
        ..ProxyConfig::default()
    });
    let hops = vec![Hop::Proxy(proxy.proxy_addr())];
    os.set_pac(move |_| Ok(hops.clone()));
    Chain::with_lookup(
        Discovery::new(os, Config::default()),
        Arc::new(BasicAuth::new().with_default(Credentials::new("corp", proxy_password()))),
        ChainConfig::default()
            .with_timeouts(Duration::from_millis(500), Duration::from_millis(400)),
        // The name is one only the proxy knows (split DNS). The machine's own resolver would
        // answer after seconds when its DNS is slow, as on the host lane, so it is not asked.
        HostLookup::new(|_, _| async { Err(std::io::ErrorKind::NotFound.into()) }),
    )
}

fn request(host: &str, path: &str) -> ApiRequest {
    ApiRequest {
        host: host.to_owned(),
        path: path.to_owned(),
        accept: "application/vnd.github+json",
        headers: &[("x-github-api-version", "2022-11-28")],
        authorization: Authorization::Bearer(Arc::new(Secret::new(CANARY.to_owned()))),
        if_none_match: None,
    }
}

/// The largest answer the test client takes: the real limit is 16 MiB, and a test that crosses it
/// does not need to push that much through a socket.
const TEST_MAX_BODY: usize = 64 * 1024;

fn api(chain: Arc<Chain>, pki: &Pki) -> HostApi {
    HostApi::new(chain, TlsClient::new([pki.root.clone()]).unwrap()).with_max_body(TEST_MAX_BODY)
}

#[tokio::test]
async fn a_request_goes_out_with_the_headers_a_git_host_expects_and_the_answer_comes_back() {
    let pki = Pki::new("localhost");
    let server = Server::start(
        &pki,
        Mode::Answer(Arc::new(|_| Reply {
            status: 200,
            headers: vec![
                ("link", r#"<https://api.example.test/next>; rel="next""#),
                ("x-ratelimit-remaining", "4999"),
                ("x-repeated", "first"),
                ("x-repeated", "second"),
            ],
            raw_headers: vec![("x-not-text", b"value-\xe9")],
            body: br#"[{"full_name":"a/b"}]"#.to_vec(),
        })),
    )
    .await;
    let host = format!("localhost:{}", server.addr.port());

    let reply = api(direct_chain(), &pki)
        .get(request(&host, "/user/repos?per_page=1"))
        .await
        .unwrap();

    assert_eq!(reply.status, 200);
    assert_eq!(reply.body, br#"[{"full_name":"a/b"}]"#);
    assert_eq!(reply.header("x-ratelimit-remaining"), Some("4999"));
    assert_eq!(
        reply.header("link"),
        Some(r#"<https://api.example.test/next>; rel="next""#)
    );
    assert_eq!(reply.header("x-repeated"), Some("first"));
    // A header whose value is not text is left out; the rest of the answer is unaffected.
    assert_eq!(reply.header("x-not-text"), None);
    let seen = server.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(
        (seen[0].method.as_str(), seen[0].path.as_str()),
        ("GET", "/user/repos?per_page=1")
    );
    assert_eq!(
        seen[0].header("authorization"),
        Some(&*format!("Bearer {CANARY}"))
    );
    assert_eq!(seen[0].header("user-agent"), Some("puddle"));
    assert_eq!(
        seen[0].header("accept"),
        Some("application/vnd.github+json")
    );
    assert_eq!(seen[0].header("x-github-api-version"), Some("2022-11-28"));
    assert_eq!(seen[0].header("connection"), None);
    assert_eq!(seen[0].header("host"), Some(host.as_str()));
}

#[tokio::test]
async fn the_pages_of_a_list_travel_over_one_connection() {
    let pki = Pki::new("localhost");
    let server = Server::start(&pki, Mode::Answer(Arc::new(|_| Reply::ok("[]")))).await;
    let host = format!("localhost:{}", server.addr.port());
    let api = api(direct_chain(), &pki);

    for page in 1..=5 {
        let reply = api
            .get(request(&host, &format!("/user/repos?page={page}")))
            .await
            .unwrap();
        assert_eq!(reply.status, 200);
    }

    assert_eq!(server.seen().len(), 5);
    assert_eq!(server.connections(), 1);
}

#[tokio::test]
async fn pages_asked_at_once_use_a_connection_each_and_all_are_kept_for_later() {
    let pki = Pki::new("localhost");
    let server = Server::start(&pki, Mode::Answer(Arc::new(|_| Reply::ok("[]")))).await;
    let host = format!("localhost:{}", server.addr.port());
    let api = Arc::new(api(direct_chain(), &pki));

    let first = futures_util::future::join_all((0..3).map(|n| {
        let (api, host) = (api.clone(), host.clone());
        async move { api.get(request(&host, &format!("/a?n={n}"))).await }
    }))
    .await;
    assert!(first.iter().all(Result::is_ok));
    assert_eq!(server.connections(), 3);

    api.get(request(&host, "/b")).await.unwrap();
    assert_eq!(server.connections(), 3);
}

#[tokio::test]
async fn no_more_than_four_connections_are_kept_for_a_host() {
    let pki = Pki::new("localhost");
    let server = Server::start(&pki, Mode::Answer(Arc::new(|_| Reply::ok("[]")))).await;
    let host = format!("localhost:{}", server.addr.port());
    let api = Arc::new(api(direct_chain(), &pki));
    let five_at_once = || {
        futures_util::future::join_all((0..5).map(|n| {
            let (api, host) = (api.clone(), host.clone());
            async move { api.get(request(&host, &format!("/p?n={n}"))).await }
        }))
    };

    assert!(five_at_once().await.iter().all(Result::is_ok));
    assert_eq!(server.connections(), 5);
    // Four of the five were kept, so the next five open one new connection.
    assert!(five_at_once().await.iter().all(Result::is_ok));
    assert_eq!(server.connections(), 6);
}

#[tokio::test]
async fn a_host_that_says_it_closes_gets_a_new_connection_next_time() {
    let pki = Pki::new("localhost");
    let server = Server::start(
        &pki,
        Mode::Answer(Arc::new(|_| Reply {
            headers: vec![("connection", "close")],
            ..Reply::ok("[]")
        })),
    )
    .await;
    let host = format!("localhost:{}", server.addr.port());
    let api = api(direct_chain(), &pki);

    api.get(request(&host, "/one")).await.unwrap();
    api.get(request(&host, "/two")).await.unwrap();

    assert_eq!(server.connections(), 2);
}

#[tokio::test]
async fn a_kept_connection_the_host_closed_meanwhile_is_replaced_and_the_request_still_answers() {
    let pki = Pki::new("localhost");
    let server = Server::start(&pki, Mode::AnswerOnceThenDrop).await;
    let host = format!("localhost:{}", server.addr.port());
    let api = api(direct_chain(), &pki);
    assert_eq!(api.get(request(&host, "/x")).await.unwrap().body, b"same");

    let reply = api.get(request(&host, "/x")).await.unwrap();

    assert_eq!(reply.body, b"same");
    assert_eq!(server.connections(), 2);
}

#[tokio::test]
async fn a_connection_idle_for_too_long_is_not_used_again() {
    let pki = Pki::new("localhost");
    let server = Server::start(&pki, Mode::Answer(Arc::new(|_| Reply::ok("[]")))).await;
    let host = format!("localhost:{}", server.addr.port());
    let hour = Duration::from_secs(3600);
    let api = api(direct_chain(), &pki).with_idle_time(hour);

    api.get(request(&host, "/one")).await.unwrap();
    // The pool measures idle time on the tokio clock, which is paused only while it moves: the
    // requests are real network IO, and a paused clock would not wait for them.
    tokio::time::pause();
    tokio::time::advance(hour / 2).await;
    tokio::time::resume();
    api.get(request(&host, "/two")).await.unwrap();
    assert_eq!(server.connections(), 1, "inside the idle time it is reused");

    tokio::time::pause();
    tokio::time::advance(hour + Duration::from_secs(1)).await;
    tokio::time::resume();
    api.get(request(&host, "/three")).await.unwrap();

    assert_eq!(server.connections(), 2);
}

#[tokio::test]
async fn a_request_that_failed_for_another_reason_is_not_sent_again_on_a_new_connection() {
    let pki = Pki::new("localhost");
    let server = Server::start(
        &pki,
        Mode::Answer(Arc::new(|seen| {
            if seen.path == "/big" {
                Reply::ok(&"x".repeat(TEST_MAX_BODY + 1))
            } else {
                Reply::ok("[]")
            }
        })),
    )
    .await;
    let host = format!("localhost:{}", server.addr.port());
    let api = api(direct_chain(), &pki);
    api.get(request(&host, "/small")).await.unwrap();

    let err = api.get(request(&host, "/big")).await.unwrap_err();

    assert_eq!(err, TransportError::TooLarge);
    assert_eq!(server.seen().len(), 2);
}

#[tokio::test]
async fn a_validator_goes_out_as_if_none_match_and_a_304_comes_back_with_no_body() {
    let pki = Pki::new("localhost");
    let server = Server::start(
        &pki,
        Mode::Answer(Arc::new(|seen| {
            if seen.header("if-none-match") == Some(r#"W/"abc""#) {
                Reply {
                    status: 304,
                    headers: vec![("etag", r#"W/"abc""#), ("x-ratelimit-remaining", "4999")],
                    raw_headers: Vec::new(),
                    body: Vec::new(),
                }
            } else {
                Reply::ok("[]")
            }
        })),
    )
    .await;
    let host = format!("localhost:{}", server.addr.port());
    let api = api(direct_chain(), &pki);

    let plain = api.get(request(&host, "/user/repos")).await.unwrap();
    let conditional = api
        .get(ApiRequest {
            if_none_match: Some(r#"W/"abc""#.to_owned()),
            ..request(&host, "/user/repos")
        })
        .await
        .unwrap();

    assert_eq!(plain.status, 200);
    assert_eq!(conditional.status, 304);
    assert_eq!(conditional.body.len(), 0);
    assert_eq!(conditional.header("etag"), Some(r#"W/"abc""#));
    assert_eq!(conditional.header("x-ratelimit-remaining"), Some("4999"));
    let seen = server.seen();
    assert_eq!(seen[0].header("if-none-match"), None);
    assert_eq!(seen[1].header("if-none-match"), Some(r#"W/"abc""#));
}

#[tokio::test]
async fn a_company_proxy_that_asks_for_sign_in_is_signed_in_to_and_the_host_is_reached_by_name() {
    let pki = Pki::new("api.git-host.test");
    let server = Server::start(&pki, Mode::Answer(Arc::new(|_| Reply::ok("[]")))).await;
    let proxy = FakeProxy::start(Behaviour::Basic {
        user: "corp".into(),
        password: proxy_password(),
    })
    .await;
    proxy.resolve_name("api.git-host.test", server.addr);

    let reply = api(through_proxy(&proxy), &pki)
        .get(request("api.git-host.test", "/user"))
        .await
        .unwrap();

    assert_eq!(reply.status, 200);
    let proxied = proxy.seen();
    assert!(
        proxied
            .iter()
            .any(|s| s.method == "CONNECT" && s.target == "api.git-host.test:443"),
        "{proxied:?}"
    );
    // The token reached the host inside the tunnel and never the proxy.
    assert_eq!(
        server.seen()[0].header("authorization"),
        Some(&*format!("Bearer {CANARY}"))
    );
    assert!(!format!("{proxied:?}").contains(CANARY));
}

#[tokio::test]
async fn a_redirect_is_handed_back_never_followed() {
    let pki = Pki::new("localhost");
    let server = Server::start(
        &pki,
        Mode::Answer(Arc::new(|_| Reply {
            status: 302,
            headers: vec![("location", "https://evil.example/steal")],
            raw_headers: Vec::new(),
            body: Vec::new(),
        })),
    )
    .await;
    let host = format!("localhost:{}", server.addr.port());

    let reply = api(direct_chain(), &pki)
        .get(request(&host, "/user"))
        .await
        .unwrap();

    assert_eq!(reply.status, 302);
    assert_eq!(reply.header("location"), Some("https://evil.example/steal"));
    assert_eq!(server.seen().len(), 1);
}

#[tokio::test]
async fn an_answer_over_the_size_limit_is_refused() {
    let pki = Pki::new("localhost");
    let server = Server::start(
        &pki,
        Mode::Answer(Arc::new(|_| Reply {
            status: 200,
            headers: Vec::new(),
            raw_headers: Vec::new(),
            body: vec![b' '; TEST_MAX_BODY + 1],
        })),
    )
    .await;
    let host = format!("localhost:{}", server.addr.port());

    let err = api(direct_chain(), &pki)
        .get(request(&host, "/user"))
        .await
        .unwrap_err();

    assert_eq!(err, TransportError::TooLarge);
}

#[tokio::test]
async fn a_certificate_nobody_trusts_is_a_tls_failure_naming_the_reason() {
    let pki = Pki::new("localhost");
    let other = Pki::new("localhost");
    let server = Server::start(&pki, Mode::Answer(Arc::new(|_| Reply::ok("[]")))).await;
    let host = format!("localhost:{}", server.addr.port());

    // The client trusts another root than the one that signed the server's certificate.
    let err = api(direct_chain(), &other)
        .get(request(&host, "/user"))
        .await
        .unwrap_err();

    assert!(
        matches!(&err, TransportError::Tls(why) if why.to_lowercase().contains("certificate") || why.to_lowercase().contains("issuer")),
        "{err:?}"
    );
    assert!(
        server.seen().is_empty(),
        "no request was sent over a connection that is not trusted"
    );
}

#[tokio::test]
async fn a_server_that_does_not_speak_tls_is_a_failed_handshake_not_a_trust_problem() {
    let pki = Pki::new("localhost");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            let _ = tcp
                .write_all(b"HTTP/1.1 400 Bad Request\r\n\r\nplain http\r\n")
                .await;
            let _ = tcp.shutdown().await;
        }
    });

    let err = api(direct_chain(), &pki)
        .get(request(&format!("localhost:{port}"), "/user"))
        .await
        .unwrap_err();

    assert!(
        matches!(&err, TransportError::Unreachable(why) if why.starts_with("the TLS handshake failed")),
        "{err:?}"
    );
}

#[tokio::test]
async fn an_address_instead_of_a_name_is_refused_before_anything_is_sent() {
    let pki = Pki::new("localhost");
    let server = Server::start(&pki, Mode::Answer(Arc::new(|_| Reply::ok("[]")))).await;

    let err = api(direct_chain(), &pki)
        .get(request(
            &format!("127.0.0.1:{}", server.addr.port()),
            "/user",
        ))
        .await
        .unwrap_err();

    assert!(
        matches!(&err, TransportError::Unreachable(why) if why.contains("not a valid server name")),
        "{err:?}"
    );
    assert!(server.seen().is_empty());
}

#[tokio::test]
async fn a_host_nothing_listens_on_is_unreachable() {
    let pki = Pki::new("localhost");
    let (_reserved, closed) = refused_port();
    let err = api(direct_chain(), &pki)
        .get(request(&format!("127.0.0.1:{closed}"), "/user"))
        .await
        .unwrap_err();
    assert!(matches!(err, TransportError::Unreachable(_)), "{err:?}");
}

#[tokio::test]
async fn a_port_held_for_a_refusal_refuses_connects_and_cannot_be_taken_by_a_server() {
    let (_reserved, port) = refused_port();
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    // A server of another test binary could only have been handed this port if the bind worked.
    let taken = TcpListener::bind(addr).await.unwrap_err();
    assert_eq!(taken.kind(), std::io::ErrorKind::AddrInUse);
    let refused = tokio::net::TcpStream::connect(addr).await.unwrap_err();
    assert_eq!(refused.kind(), std::io::ErrorKind::ConnectionRefused);
}

#[tokio::test]
async fn a_host_that_never_answers_times_out() {
    let pki = Pki::new("localhost");
    let server = Server::start(&pki, Mode::Hang).await;
    let host = format!("localhost:{}", server.addr.port());
    let started = std::time::Instant::now();

    let err = api(direct_chain(), &pki)
        .with_timeout(Duration::from_millis(300))
        .get(request(&host, "/user"))
        .await
        .unwrap_err();

    assert_eq!(err, TransportError::Timeout(1));
    // flake-ok: the host never answers, so without the 300 ms timeout the call would not return
    // at all; the bar only names that failure (0.49 s measured under load, 10x under the bar).
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn a_host_that_hangs_up_or_does_not_speak_http_is_a_protocol_failure() {
    let pki = Pki::new("localhost");
    for mode in [
        Mode::HangUp,
        Mode::Raw(b"NOT HTTP AT ALL\r\n\r\n"),
        // An answer that promises a hundred bytes and stops after five.
        Mode::Raw(b"HTTP/1.1 200 OK\r\ncontent-length: 100\r\n\r\nshort"),
    ] {
        let server = Server::start(&pki, mode).await;
        let host = format!("localhost:{}", server.addr.port());
        let err = api(direct_chain(), &pki)
            .get(request(&host, "/user"))
            .await
            .unwrap_err();
        assert!(matches!(err, TransportError::Protocol(_)), "{err:?}");
    }
}

#[tokio::test]
async fn a_token_a_header_cannot_carry_is_refused_before_connecting() {
    let pki = Pki::new("localhost");
    let mut bad = request("localhost:1", "/user");
    bad.authorization = Authorization::Bearer(Arc::new(Secret::new("CANARY-a\nb".to_owned())));
    let err = api(direct_chain(), &pki).get(bad).await.unwrap_err();
    assert_eq!(err, TransportError::BadToken);
}

#[tokio::test]
async fn a_path_that_is_not_a_uri_is_a_protocol_failure() {
    let pki = Pki::new("localhost");
    let server = Server::start(&pki, Mode::Answer(Arc::new(|_| Reply::ok("[]")))).await;
    let host = format!("localhost:{}", server.addr.port());
    let err = api(direct_chain(), &pki)
        .get(request(&host, "/user repos"))
        .await
        .unwrap_err();
    assert!(matches!(err, TransportError::Protocol(_)), "{err:?}");
    assert!(server.seen().is_empty());
}

#[test]
fn the_route_describes_itself_without_a_secret() {
    let pki = Pki::new("localhost");
    let api = api(direct_chain(), &pki);
    assert_eq!(format!("{api:?}"), "HostApi { .. }");
}

/// The `connection` events a `HostApi` wrote.
#[derive(Default)]
struct Written(Mutex<Vec<puddle_types::ConnectionEvent>>);

impl puddle_types::ConnectionLog for Written {
    fn record(&self, event: &puddle_types::ConnectionEvent) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(event.clone());
    }
}

impl Written {
    fn events(&self) -> Vec<puddle_types::ConnectionEvent> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

fn logged(chain: Arc<Chain>, pki: &Pki) -> (HostApi, Arc<Written>) {
    let written = Arc::new(Written::default());
    let api = api(chain, pki).with_connection_log(written.clone());
    (api, written)
}

#[tokio::test]
async fn a_listing_request_is_audited_as_puddles_own_connection_with_its_host_and_outcome() {
    let pki = Pki::new("localhost");
    let server = Server::start(&pki, Mode::Answer(Arc::new(|_| Reply::ok("[1,2,3]")))).await;
    let host = format!("localhost:{}", server.addr.port());
    let (api, written) = logged(direct_chain(), &pki);

    api.get(request(&host, "/user/repos?per_page=1&secret=CANARY-query"))
        .await
        .unwrap();

    let events = written.events();
    assert_eq!(events.len(), 1, "{events:?}");
    let event = &events[0];
    assert_eq!(event.origin, puddle_types::ConnectionOrigin::Puddle);
    assert_eq!(event.workspace, None);
    assert_eq!(event.host.to_string(), "localhost");
    assert_eq!(event.port, server.addr.port());
    assert_eq!(event.decision, puddle_types::ConnectionDecision::Allow);
    assert_eq!(event.reason, puddle_types::ConnectionReason::PuddleRequest);
    assert_eq!(event.bytes_down, 7);
    let line = event.http.as_ref().unwrap();
    assert_eq!((line.method(), line.path()), ("GET", "/user/repos"));
    // Neither the token nor the query is in the record.
    assert!(!format!("{events:?}").contains(CANARY));
    assert!(!format!("{events:?}").contains("CANARY-query"));
}

#[tokio::test]
async fn a_listing_request_that_failed_says_why_in_the_audit() {
    use puddle_types::ConnectionReason::PuddleRequestFailed;
    let pki = Pki::new("localhost");
    let other = Pki::new("localhost");
    let server = Server::start(
        &pki,
        Mode::Answer(Arc::new(|_| Reply {
            status: 401,
            headers: Vec::new(),
            raw_headers: Vec::new(),
            body: b"bad credentials".to_vec(),
        })),
    )
    .await;
    let host = format!("localhost:{}", server.addr.port());
    let (_reserved, closed) = refused_port();

    let (api_ok, refused) = logged(direct_chain(), &pki);
    assert_eq!(
        api_ok.get(request(&host, "/user")).await.unwrap().status,
        401
    );
    let (api_tls, tls) = logged(direct_chain(), &other);
    api_tls.get(request(&host, "/user")).await.unwrap_err();
    let (api_gone, gone) = logged(direct_chain(), &pki);
    api_gone
        .get(request(&format!("127.0.0.1:{closed}"), "/user"))
        .await
        .unwrap_err();

    let reason = |written: &Written| written.events()[0].reason;
    assert_eq!(
        reason(&refused),
        PuddleRequestFailed(puddle_types::FailedRequestCode::HostRefused)
    );
    for (status, code) in [
        (429, puddle_types::FailedRequestCode::RateLimited),
        (404, puddle_types::FailedRequestCode::HostError),
        (503, puddle_types::FailedRequestCode::HostError),
    ] {
        let server = Server::start(
            &pki,
            Mode::Answer(Arc::new(move |_| Reply {
                status,
                headers: Vec::new(),
                raw_headers: Vec::new(),
                body: Vec::new(),
            })),
        )
        .await;
        let (api, written) = logged(direct_chain(), &pki);
        let host = format!("localhost:{}", server.addr.port());
        api.get(request(&host, "/user")).await.unwrap();
        assert_eq!(reason(&written), PuddleRequestFailed(code), "{status}");
    }
    assert_eq!(
        reason(&tls),
        PuddleRequestFailed(puddle_types::FailedRequestCode::Tls)
    );
    assert_eq!(
        reason(&gone),
        PuddleRequestFailed(puddle_types::FailedRequestCode::Unreachable)
    );
    assert_eq!(
        reason(&gone).to_string(),
        "puddle_request_failed:unreachable"
    );
}

#[tokio::test]
async fn the_other_ways_a_listing_request_fails_have_their_own_audit_codes() {
    use puddle_types::ConnectionReason::PuddleRequestFailed;
    let pki = Pki::new("localhost");
    let timeouts = Server::start(&pki, Mode::Hang).await;
    let hangs_up = Server::start(&pki, Mode::HangUp).await;
    let big = Server::start(
        &pki,
        Mode::Answer(Arc::new(|_| Reply::ok(&"x".repeat(TEST_MAX_BODY + 1)))),
    )
    .await;
    let written = Arc::new(Written::default());
    // Only the server that never answers gets a short limit: a big answer must not run into it.
    let quick = api(direct_chain(), &pki)
        .with_timeout(Duration::from_millis(200))
        .with_connection_log(written.clone());
    let api = api(direct_chain(), &pki).with_connection_log(written.clone());
    let host_of = |server: &Server| format!("localhost:{}", server.addr.port());
    quick
        .get(request(&host_of(&timeouts), "/user"))
        .await
        .unwrap_err();
    api.get(request(&host_of(&hangs_up), "/user"))
        .await
        .unwrap_err();
    api.get(request(&host_of(&big), "/user")).await.unwrap_err();
    let mut bad = request("localhost", "/user");
    bad.authorization = Authorization::Bearer(Arc::new(Secret::new("bad\ntoken".to_owned())));
    api.get(bad).await.unwrap_err();

    let reasons: Vec<_> = written.events().iter().map(|e| e.reason).collect();
    assert_eq!(
        reasons,
        [
            PuddleRequestFailed(puddle_types::FailedRequestCode::Timeout),
            PuddleRequestFailed(puddle_types::FailedRequestCode::Protocol),
            PuddleRequestFailed(puddle_types::FailedRequestCode::TooLarge),
            PuddleRequestFailed(puddle_types::FailedRequestCode::BadToken),
        ]
    );
}

#[tokio::test]
async fn a_host_name_the_log_cannot_hold_is_not_recorded_and_the_listing_still_says_why_it_failed()
{
    let pki = Pki::new("localhost");
    let (api, written) = logged(direct_chain(), &pki);
    let err = api.get(request("not a host", "/user")).await.unwrap_err();
    assert!(matches!(err, TransportError::Unreachable(_)), "{err:?}");
    assert_eq!(written.events().len(), 0);
}
