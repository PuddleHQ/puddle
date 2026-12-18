// SPDX-License-Identifier: AGPL-3.0-or-later
//! The chain against proxies that misbehave in ways the fake proxy does not script: a `407` with
//! no challenge, a body of unknown or cut-short length, a connection closed after the sign-in, a
//! credential the proxy stopped accepting. A [`Scripted`] proxy sends the replies it was given,
//! one per request, whatever the request says.
#![expect(
    clippy::unwrap_used,
    reason = "helpers outside #[test] functions fail the test by panicking"
)]

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use puddle_test_kit::{capture_logs, next_event_within, no_event_for};
use puddle_types::fixture;
use puddle_upstream::{
    AuthError, AuthSession, AuthStep, Behaviour, Chain, ChainError, Destination, Discovery,
    FakeProxy, Form, Hop, NoAuth, ProxyAddr, ProxyAuth, Request, SignInOutcome,
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

use super::chain::{NtlmAuth, basic, chain, discovery, http, https};

const BASIC_407: &str = "HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"x\"\r\nContent-Length: 0\r\n\r\n";
const ESTABLISHED: &str = "HTTP/1.1 200 Connection established\r\n\r\n";

/// One reply of a script, and whether the proxy closes the connection after it.
#[derive(Clone)]
struct Reply {
    bytes: Vec<u8>,
    close: bool,
}

fn reply(text: &str) -> Reply {
    Reply {
        bytes: text.as_bytes().to_vec(),
        close: false,
    }
}

impl Reply {
    fn then_closes(mut self) -> Self {
        self.close = true;
        self
    }
}

/// What a request carried: the number of the connection (from 1) and its `Proxy-Authorization`.
type Hit = (usize, Option<String>);

/// A proxy on loopback whose n-th connection is answered with the n-th script: each request head
/// read gets the next reply of it. A connection past its script, or after it, is held open
/// without a word until the client leaves.
struct Scripted {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<Hit>>>,
    task: JoinHandle<()>,
}

impl Drop for Scripted {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Scripted {
    async fn start(scripts: Vec<Vec<Reply>>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let accepted = AtomicUsize::new(0);
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&requests);
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let number = accepted.fetch_add(1, Ordering::SeqCst) + 1;
                let script = scripts.get(number - 1).cloned().unwrap_or_default();
                tokio::spawn(serve(stream, number, script, Arc::clone(&log)));
            }
        });
        Self {
            addr,
            requests,
            task,
        }
    }

    fn hop(&self) -> Hop {
        Hop::Proxy(ProxyAddr::new("127.0.0.1", self.addr.port()))
    }

    fn requests(&self) -> Vec<Hit> {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

async fn serve(stream: TcpStream, number: usize, script: Vec<Reply>, log: Arc<Mutex<Vec<Hit>>>) {
    let mut reader = BufReader::new(stream);
    for next in script {
        let mut authorization = None;
        let mut first = true;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                return;
            }
            let line = line.trim_end();
            if line.is_empty() && !first {
                break;
            }
            first = false;
            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("proxy-authorization")
            {
                authorization = Some(value.trim().to_owned());
            }
        }
        log.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((number, authorization));
        if reader.get_mut().write_all(&next.bytes).await.is_err() {
            return;
        }
        if next.close {
            let _ = reader.get_mut().shutdown().await;
            return;
        }
    }
    let mut sink = [0_u8; 64];
    while matches!(reader.read(&mut sink).await, Ok(n) if n > 0) {}
}

fn tunnel_request(dest: &Destination) -> Request<'_> {
    Request::new(dest, Form::Tunnel, &[]).name_ok(true)
}

#[expect(clippy::panic, reason = "a helper that fails the test by panicking")]
fn auth_failed(err: ChainError) -> String {
    match err {
        ChainError::AuthFailed { why, .. } => why,
        other => panic!("expected a failed sign-in, got: {other}"),
    }
}

#[tokio::test]
async fn a_407_without_a_challenge_fails_the_sign_in_and_says_so() {
    let proxy = Scripted::start(vec![vec![reply(
        "HTTP/1.1 407 Proxy Authentication Required\r\nContent-Length: 0\r\n\r\n",
    )]])
    .await;
    let chain = chain(vec![proxy.hop()], basic("alice", &fixture::password("pw")));
    let dest = https("a.test");
    let err = chain.connect(&tunnel_request(&dest)).await.unwrap_err();
    assert_eq!(auth_failed(err), "407 without a Proxy-Authenticate header");
    assert_eq!(proxy.requests(), [(1, None)], "no second try");
}

#[tokio::test]
async fn a_remembered_basic_header_the_proxy_stops_accepting_is_forgotten() {
    let secret = fixture::password("pw");
    let proxy = Scripted::start(vec![
        vec![reply(BASIC_407), reply(ESTABLISHED)],
        // The password changed at the proxy: even the remembered header is answered with a 407.
        vec![reply(BASIC_407), reply(BASIC_407)],
        vec![reply(BASIC_407), reply(ESTABLISHED)],
    ])
    .await;
    let chain = chain(vec![proxy.hop()], basic("alice", &secret));
    let dest = https("a.test");
    let request = tunnel_request(&dest);

    chain.connect(&request).await.unwrap();
    let first = proxy.requests();
    assert_eq!(first.len(), 2);
    assert_eq!(first[0], (1, None));
    let header = first[1].1.clone().expect("the credential was sent");

    let why = auth_failed(chain.connect(&request).await.unwrap_err());
    assert_eq!(
        why,
        "proxy authentication failed: the proxy rejected the configured credentials"
    );
    let second = proxy.requests();
    assert_eq!(second[2], (2, Some(header.clone())), "sent up front");

    chain.connect(&request).await.unwrap();
    let third = proxy.requests();
    assert_eq!(third.len(), 6);
    assert_eq!(
        third[4],
        (3, None),
        "the header the proxy rejected is not sent again"
    );
    assert_eq!(third[5], (3, Some(header)));
}

#[tokio::test]
async fn a_407_whose_body_length_is_unknown_is_not_waited_for() {
    let proxy = Scripted::start(vec![
        vec![reply(
            "HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"x\"\r\n\r\n",
        )],
        vec![reply(ESTABLISHED)],
    ])
    .await;
    let chain = chain(vec![proxy.hop()], basic("alice", &fixture::password("pw")));
    let dest = https("a.test");
    chain.connect(&tunnel_request(&dest)).await.unwrap();
    let seen = proxy.requests();
    assert_eq!(seen[0], (1, None));
    assert_eq!(seen[1].0, 2);
    assert!(seen[1].1.is_some());
}

#[tokio::test]
async fn a_407_body_the_proxy_cuts_short_moves_the_next_leg_to_a_fresh_connection() {
    let proxy = Scripted::start(vec![
        vec![
            reply(
                "HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"x\"\r\nContent-Length: 100\r\n\r\n0123456789",
            )
            .then_closes(),
        ],
        vec![reply(ESTABLISHED)],
    ])
    .await;
    let chain = chain(vec![proxy.hop()], basic("alice", &fixture::password("pw")));
    let dest = https("a.test");
    chain.connect(&tunnel_request(&dest)).await.unwrap();
    assert_eq!(proxy.requests()[1].0, 2);
}

/// A Basic 407 with a body of `len` bytes, of which `sent` follow the head.
fn basic_407_with_body(len: usize, sent: usize) -> Reply {
    let mut bytes = format!(
        "HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"x\"\r\nContent-Length: {len}\r\n\r\n"
    )
    .into_bytes();
    bytes.resize(bytes.len() + sent, b'x');
    Reply {
        bytes,
        close: false,
    }
}

/// The most a 407 body may be before the chain gives up reading it and dials again.
const DRAIN_LIMIT: usize = 64 * 1024;

#[tokio::test]
async fn a_407_body_up_to_the_drain_limit_is_read_and_the_connection_is_reused() {
    let proxy = Scripted::start(vec![vec![
        basic_407_with_body(DRAIN_LIMIT, DRAIN_LIMIT),
        reply(ESTABLISHED),
    ]])
    .await;
    let chain = chain(vec![proxy.hop()], basic("alice", &fixture::password("pw")));
    let dest = https("a.test");
    chain.connect(&tunnel_request(&dest)).await.unwrap();
    assert_eq!(
        proxy.requests().iter().map(|r| r.0).collect::<Vec<_>>(),
        [1, 1],
        "the credential follows on the same connection"
    );
}

#[tokio::test]
async fn a_407_body_over_the_drain_limit_is_not_read_the_chain_dials_again() {
    let proxy = Scripted::start(vec![
        vec![basic_407_with_body(DRAIN_LIMIT + 1, 0)],
        vec![reply(ESTABLISHED)],
    ])
    .await;
    let chain = chain(vec![proxy.hop()], basic("alice", &fixture::password("pw")));
    let dest = https("a.test");
    chain.connect(&tunnel_request(&dest)).await.unwrap();
    assert_eq!(proxy.requests()[1].0, 2);
}

#[tokio::test]
async fn a_connection_based_sign_in_cannot_carry_a_plain_request_the_proxy_then_closes() {
    let proxy = Scripted::start(vec![vec![
        reply(
            "HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: NTLM\r\nContent-Length: 0\r\n\r\n",
        ),
        reply(
            "HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: NTLM CHALLENGE\r\nContent-Length: 0\r\n\r\n",
        ),
        reply("HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").then_closes(),
    ]])
    .await;
    let chain = chain(vec![proxy.hop()], Arc::new(NtlmAuth));
    let dest = http("plain.test");
    let err = chain
        .connect(&Request::new(&dest, Form::Absolute, &[]).name_ok(true))
        .await
        .unwrap_err();
    let why = auth_failed(err);
    assert!(
        why.contains("closes the connection after each answer"),
        "{why}"
    );
    assert_eq!(
        proxy.requests().iter().map(|r| r.0).collect::<Vec<_>>(),
        [1, 1, 1],
        "all three legs on the one connection, no new one to sign in on"
    );
    let kept = chain.sign_ins();
    assert_eq!(kept[0].outcome, SignInOutcome::Failed);
    assert_eq!(kept[0].scheme.as_deref(), Some("NTLM"));
}

#[tokio::test]
async fn a_refused_probe_before_any_login_is_logged_and_asked_again_on_the_next_connection() {
    let (logs, _guard) = capture_logs();
    let forbidden = || {
        reply("HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
            .then_closes()
    };
    let proxy = Scripted::start(vec![vec![forbidden()], vec![], vec![forbidden()], vec![]]).await;
    let chain = chain(vec![proxy.hop()], Arc::new(NoAuth));
    let dest = http("plain.test");
    let request = Request::new(&dest, Form::Absolute, &[]).name_ok(true);

    chain.connect(&request).await.unwrap();
    let text = logs.text();
    assert!(
        text.contains("authentication probe was refused before a login was asked for"),
        "{text}"
    );
    assert!(text.contains("status=403"), "{text}");

    chain.connect(&request).await.unwrap();
    assert_eq!(
        proxy.requests(),
        [(1, None), (3, None)],
        "a refusal does not make the proxy an open one: probe again"
    );
}

#[tokio::test]
async fn an_ipv6_name_is_sent_in_brackets() {
    let proxy = FakeProxy::start(Behaviour::Open).await;
    let chain = chain(vec![Hop::Proxy(proxy.proxy_addr())], Arc::new(NoAuth));
    let dest = https("2001:db8::1");
    let err = chain.connect(&tunnel_request(&dest)).await.unwrap_err();
    assert!(
        matches!(err, ChainError::Refused { status: 502, .. }),
        "{err}"
    );
    assert_eq!(proxy.seen()[0].target, "[2001:db8::1]:443");
}

#[derive(Debug)]
struct NoSignInConfigured;

impl ProxyAuth for NoSignInConfigured {
    fn begin(
        &self,
        _proxy: &ProxyAddr,
        offered: &[&str],
    ) -> Result<Option<Box<dyn AuthSession>>, AuthError> {
        if offered.is_empty() {
            Ok(None)
        } else {
            Err(AuthError::Failed(
                "no sign-in is configured for this proxy".into(),
            ))
        }
    }
}

#[tokio::test]
async fn an_auth_that_cannot_begin_when_the_proxy_asks_fails_the_sign_in_with_its_reason() {
    let proxy = FakeProxy::start(Behaviour::Always407).await;
    let chain = chain(
        vec![Hop::Proxy(proxy.proxy_addr())],
        Arc::new(NoSignInConfigured),
    );
    let dest = https("a.test");
    let why = auth_failed(chain.connect(&tunnel_request(&dest)).await.unwrap_err());
    assert_eq!(
        why,
        "proxy authentication failed: no sign-in is configured for this proxy"
    );
    assert_eq!(proxy.seen().len(), 1, "the proxy was asked once");
}

/// Cannot sign in before a challenge: `begin` refuses an empty offer, or its first step fails.
#[derive(Debug)]
struct PreemptiveFails {
    at_begin: bool,
}

#[derive(Debug)]
struct FailingStep;

impl AuthSession for FailingStep {
    fn step(&mut self, _challenge: Option<&str>) -> Result<AuthStep, AuthError> {
        Err(AuthError::Failed("no ticket for this proxy".into()))
    }
}

impl ProxyAuth for PreemptiveFails {
    fn begin(
        &self,
        _proxy: &ProxyAddr,
        _offered: &[&str],
    ) -> Result<Option<Box<dyn AuthSession>>, AuthError> {
        if self.at_begin {
            Err(AuthError::Failed("no ticket cache".into()))
        } else {
            Ok(Some(Box::new(FailingStep)))
        }
    }
}

#[tokio::test]
async fn a_sign_in_that_cannot_begin_before_any_challenge_fails_with_its_reason() {
    let proxy = FakeProxy::start(Behaviour::Always407).await;
    let chain = chain(
        vec![Hop::Proxy(proxy.proxy_addr())],
        Arc::new(PreemptiveFails { at_begin: true }),
    );
    let why = auth_failed(
        chain
            .connect(&tunnel_request(&https("a.test")))
            .await
            .unwrap_err(),
    );
    assert_eq!(why, "proxy authentication failed: no ticket cache");
    assert!(proxy.seen().is_empty(), "nothing was sent to the proxy");
}

#[tokio::test]
async fn a_first_step_that_fails_before_any_challenge_fails_with_its_reason() {
    let proxy = FakeProxy::start(Behaviour::Always407).await;
    let chain = chain(
        vec![Hop::Proxy(proxy.proxy_addr())],
        Arc::new(PreemptiveFails { at_begin: false }),
    );
    let why = auth_failed(
        chain
            .connect(&tunnel_request(&https("a.test")))
            .await
            .unwrap_err(),
    );
    assert_eq!(why, "proxy authentication failed: no ticket for this proxy");
    assert!(proxy.seen().is_empty(), "nothing was sent to the proxy");
}

#[derive(Debug)]
struct AlreadyDone;

#[derive(Debug)]
struct DoneSession;

impl AuthSession for DoneSession {
    fn step(&mut self, _challenge: Option<&str>) -> Result<AuthStep, AuthError> {
        Ok(AuthStep::Done)
    }
}

impl ProxyAuth for AlreadyDone {
    fn begin(
        &self,
        _proxy: &ProxyAddr,
        _offered: &[&str],
    ) -> Result<Option<Box<dyn AuthSession>>, AuthError> {
        Ok(Some(Box::new(DoneSession)))
    }
}

#[tokio::test]
async fn a_proxy_that_asks_again_after_the_sign_in_is_complete_fails_it() {
    let proxy = FakeProxy::start(Behaviour::Always407).await;
    let chain = chain(vec![Hop::Proxy(proxy.proxy_addr())], Arc::new(AlreadyDone));
    let dest = https("a.test");
    let why = auth_failed(chain.connect(&tunnel_request(&dest)).await.unwrap_err());
    assert_eq!(
        why,
        "the proxy asked again after authentication was complete"
    );
}

#[tokio::test]
async fn a_name_the_proxy_cannot_resolve_is_a_502_from_the_proxy() {
    let proxy = FakeProxy::start(Behaviour::Open).await;
    let chain = chain(vec![Hop::Proxy(proxy.proxy_addr())], Arc::new(NoAuth));
    let dest = https("nowhere.test");
    let err = chain.connect(&tunnel_request(&dest)).await.unwrap_err();
    match err {
        ChainError::Refused { status, reason, .. } => {
            assert_eq!(status, 502);
            assert_eq!(reason, "Bad Gateway");
        }
        other => panic!("{other}"),
    }
    assert_eq!(proxy.seen()[0].target, "nowhere.test:443");
}

#[tokio::test]
async fn a_client_that_leaves_before_its_request_is_complete_is_not_recorded() {
    let proxy = FakeProxy::start(Behaviour::Open).await;
    for sent in [&b""[..], b"CONNECT a.test:443 HTTP/1.1\r\nHost: a.test\r\n"] {
        let mut client = TcpStream::connect(proxy.addr()).await.unwrap();
        client.write_all(sent).await.unwrap();
        client.shutdown().await.unwrap();
        let mut answer = Vec::new();
        client.read_to_end(&mut answer).await.unwrap();
        assert!(answer.is_empty(), "{answer:?}");
    }
    assert_eq!(proxy.connections(), 2);
    assert!(proxy.seen().is_empty(), "{:?}", proxy.seen());
}

#[tokio::test]
async fn a_chain_made_with_new_keeps_its_discovery_and_tells_of_a_failing_sign_in_once() {
    let right = fixture::password("right");
    let proxy = FakeProxy::start(Behaviour::Basic {
        user: "bob".into(),
        password: right,
    })
    .await;
    let discovery: Arc<Discovery> = discovery(vec![Hop::Proxy(proxy.proxy_addr())]);
    let wrong = basic("bob", &fixture::password("wrong"));
    let chain = Chain::new(Arc::clone(&discovery), wrong);
    assert!(Arc::ptr_eq(chain.discovery(), &discovery));
    let mut failures = chain.sign_in_failures();
    let dest = https("a.test");
    let request = tunnel_request(&dest);

    chain.connect(&request).await.unwrap_err();
    let told = next_event_within(
        "the failing sign-in is told",
        Duration::from_secs(5),
        &mut failures,
    )
    .await;
    assert_eq!(told.proxy, proxy.proxy_addr());
    assert_eq!(told.outcome, SignInOutcome::Failed);
    chain.connect(&request).await.unwrap_err();
    no_event_for(
        "a retried wrong password is the same episode",
        Duration::from_millis(300),
        &mut failures,
    )
    .await;
}
