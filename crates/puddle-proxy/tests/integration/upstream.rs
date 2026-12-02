// SPDX-License-Identifier: AGPL-3.0-or-later
//! I tests of upstream chaining: the workspace proxy and the pull proxy send admitted
//! connections out along a company-proxy route, against a scripted proxy on loopback. The hostile
//! cases pin what chaining must never change: the rules, the address guard and the IP rules run
//! first, and no hop is ever contacted for a request admission refused.
#![expect(
    clippy::unwrap_used,
    reason = "helpers outside #[test] functions fail the test by panicking"
)]
use crate::plain_keepalive::{answer, get as keepalive_get, keep_alive_server};
use puddle_proxy_test_support::pull;

use std::io;
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use futures_util::StreamExt;
use puddle_agent_proto::tokio_yamux::{Control, Session, StreamHandle};
use puddle_agent_proto::yamux::client_config;
use puddle_ipc::IpcRoot;
use puddle_netpolicy::PuddleEndpoints;
use puddle_proxy::testing::{AnyAddress, CollectingConnectionLog, StaticPolicy, StaticResolver};
use puddle_proxy::{Proxy, PullProxy, Route, Upstream};
use puddle_proxy_test_support::pull::{LOCAL, echo};
use puddle_types::fixture;
use puddle_types::{ConnectionEvent, ConnectionOutcome, Host, NullSink, WorkspaceId};
use puddle_upstream::{
    BasicAuth, Behaviour, Chain, ChainConfig, Config, Credentials, Discovery, FakeOs, FakeProxy,
    Hop, NoAuth, ProxyAddr, ProxyAuth, ProxyConfig,
};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

fn host(h: &str) -> Host {
    Host::parse_normalised(h).unwrap()
}

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

/// A discovery whose PAC answers `hops` for every URL; the fake OS is returned to count calls.
fn discovery(hops: Vec<Hop>) -> (Arc<Discovery>, Arc<FakeOs>) {
    let os = FakeOs::new(ProxyConfig {
        pac_url: Some("http://pac.corp/p.pac".into()),
        ..ProxyConfig::default()
    });
    os.set_pac(move |_| Ok(hops.clone()));
    (Discovery::new(os.clone(), Config::default()), os)
}

fn upstream(hops: Vec<Hop>, auth: Arc<dyn ProxyAuth>) -> (Upstream, Arc<FakeOs>) {
    let (discovery, os) = discovery(hops);
    let config = ChainConfig::default()
        .with_timeouts(Duration::from_millis(500), Duration::from_millis(400));
    (
        Upstream::new(Chain::with_config(discovery, auth, config)),
        os,
    )
}

fn via(proxy: &FakeProxy) -> Hop {
    Hop::Proxy(proxy.proxy_addr())
}

fn basic(user: &str, password: &str) -> Arc<dyn ProxyAuth> {
    Arc::new(BasicAuth::new().with_default(Credentials::new(user, password)))
}

/// A proxy address nothing answers on. The socket is bound but never listens, so the port stays
/// ours (a released port could be taken by another test's server) and connecting is refused.
fn dead_proxy() -> (ProxyAddr, tokio::net::TcpSocket) {
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let port = socket.local_addr().unwrap().port();
    (ProxyAddr::new("127.0.0.1", port), socket)
}

/// The workspace proxy with one route, an in-memory policy and a connection log.
struct Rig {
    policy: Arc<StaticPolicy>,
    log: Arc<CollectingConnectionLog>,
    route: Route,
    _root: IpcRoot,
}

impl Rig {
    fn new(
        resolver: StaticResolver,
        upstream: Upstream,
        check: Option<Arc<dyn puddle_proxy::AddressCheck>>,
    ) -> Self {
        let policy = Arc::new(StaticPolicy::new());
        let log = Arc::new(CollectingConnectionLog::new());
        let proxy = Proxy::new(policy.clone(), Arc::new(NullSink))
            .with_connection_log(log.clone())
            .with_resolver(Arc::new(resolver))
            .with_address_check(check.unwrap_or_else(|| Arc::new(AnyAddress)))
            .with_upstream(upstream);
        let root = IpcRoot::new().unwrap();
        let route =
            Arc::new(proxy).serve_route(root.listen().unwrap(), WorkspaceId::new("box").unwrap());
        Self {
            policy,
            log,
            route,
            _root: root,
        }
    }

    async fn guest(&self) -> Guest {
        let conn = puddle_ipc::connect(self.route.endpoint().path())
            .await
            .unwrap();
        let mut session = Session::new_client(conn, client_config());
        let control = session.control();
        let driver = tokio::spawn(async move { while let Some(Ok(_)) = session.next().await {} });
        Guest { control, driver }
    }

    async fn events(&self, count: usize) -> Vec<ConnectionEvent> {
        let events = self.log.wait_for(count, Duration::from_secs(5)).await;
        assert!(events.len() >= count, "{count} events expected: {events:?}");
        events
    }
}

struct Guest {
    control: Control,
    driver: JoinHandle<()>,
}

impl Drop for Guest {
    fn drop(&mut self) {
        self.driver.abort();
    }
}

impl Guest {
    async fn request(&mut self, text: &str) -> (u16, Vec<String>, BufReader<StreamHandle>) {
        let mut stream = self.control.open_stream().await.unwrap();
        stream.write_all(text.as_bytes()).await.unwrap();
        let mut reader = BufReader::new(stream);
        let (code, headers) = response_head(&mut reader).await.unwrap();
        (code, headers, reader)
    }

    async fn connect_to(&mut self, authority: &str) -> (u16, Vec<String>, BufReader<StreamHandle>) {
        self.request(&format!(
            "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n\r\n"
        ))
        .await
    }
}

async fn response_head<R: AsyncRead + Unpin>(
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
        headers.push(h.trim_end().to_ascii_lowercase());
    }
}

fn header<'a>(headers: &'a [String], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find_map(|h| h.strip_prefix(&format!("{name}:")))
        .map(str::trim)
}

async fn echo_through<R: AsyncRead + AsyncWriteExt + Unpin>(
    stream: &mut BufReader<R>,
    text: &[u8],
) {
    stream.write_all(text).await.unwrap();
    let mut back = vec![0_u8; text.len()];
    stream.read_exact(&mut back).await.unwrap();
    assert_eq!(back, text);
}

async fn read_to_end<R: AsyncRead + Unpin>(reader: &mut BufReader<R>) -> String {
    let mut out = String::new();
    let _ = reader.read_to_string(&mut out).await;
    out
}

// ---- the happy paths ----


/// A company-proxy route that a test can change: the PAC answers what `answer` holds, and
/// `flip` starts a new network epoch the way the OS watcher does after its quiet period.
struct Network {
    discovery: Arc<Discovery>,
    answer: Arc<std::sync::Mutex<Vec<Hop>>>,
}

impl Network {
    fn upstream(hops: Vec<Hop>) -> (Self, Upstream) {
        let os = FakeOs::new(ProxyConfig {
            pac_url: Some("http://pac.corp/p.pac".into()),
            ..ProxyConfig::default()
        });
        let answer = Arc::new(std::sync::Mutex::new(hops));
        let current = Arc::clone(&answer);
        os.set_pac(move |_| Ok(current.lock().unwrap().clone()));
        let discovery = Discovery::new(os, Config::default());
        let config = ChainConfig::default()
            .with_timeouts(Duration::from_millis(500), Duration::from_millis(400));
        let chain = Chain::with_config(Arc::clone(&discovery), Arc::new(NoAuth), config);
        (Self { discovery, answer }, Upstream::new(chain))
    }

    fn flip(&self, hops: Vec<Hop>) {
        *self.answer.lock().unwrap() = hops;
        self.discovery.bump_epoch();
    }
}

/// Reads until the stream ends or fails; true when it ended within `limit`.
async fn ends_within<R: AsyncRead + Unpin>(stream: &mut BufReader<R>, limit: Duration) -> bool {
    let mut buf = [0_u8; 64];
    tokio::time::timeout(limit, async {
        loop {
            match stream.read(&mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
        }
    })
    .await
    .is_ok()
}


struct PullRig {
    route: puddle_proxy::PullRoute,
    credentials: String,
    log: Arc<CollectingConnectionLog>,
}

fn pull_rig(resolver: StaticResolver, upstream: Upstream) -> PullRig {
    let log = Arc::new(CollectingConnectionLog::new());
    let proxy = PullProxy::bind(&PuddleEndpoints::new())
        .unwrap()
        .with_resolver(Arc::new(resolver))
        .with_upstream(upstream)
        .with_connection_log(log.clone());
    let credentials = BASE64.encode(format!("puddle:{}", proxy.token().expose()));
    PullRig {
        route: proxy.serve().unwrap(),
        credentials,
        log,
    }
}

async fn pull_connect(rig: &PullRig, target: &str) -> (String, tokio::net::TcpStream) {
    pull::send(
        rig.route.local_addr(),
        &pull::connect(target, Some(&format!("Basic {}", rig.credentials))),
    )
    .await
}

mod company_proxy;
mod address_guard;
mod outcome;
mod route_change;
mod pulls;
