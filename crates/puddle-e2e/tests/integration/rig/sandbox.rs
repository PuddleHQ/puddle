// SPDX-License-Identifier: AGPL-3.0-or-later
//! The sandbox side of the corporate-lab tests: the real guest agent, the real proxy (SQLite
//! rules and audit) and upstream chaining over a chosen OS proxy layer, plus the small clients
//! and servers around them. The fixtures themselves are `puddle_e2e::lab`.
#![expect(
    clippy::unwrap_used,
    reason = "helpers outside #[test] functions fail the test by panicking"
)]

use std::fmt::Write as _;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use super::{LOCAL, PROXY_ANSWER};
use puddle_agent::config::Target;
use puddle_agent::{Agent, Config};
use puddle_ipc::IpcRoot;
use puddle_proxy::testing::{AnyAddress, StaticResolver};
use puddle_proxy::{AddressCheck, Proxy, Route, Upstream};
use puddle_store::{
    Actor, ConnectionRecorder, Effect, Limits, NewRule, Pattern, Scope, Store, SystemClock,
};
use puddle_types::{NullSink, Problems, WorkspaceId};
use puddle_upstream::{
    BasicAuth, Chain, Config as DiscoveryConfig, Credentials, Discovery, FakeOs, Hop, OsProxy,
    ProxyAddr, ProxyAuth, ProxyConfig,
};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

pub(crate) fn workspace() -> WorkspaceId {
    WorkspaceId::new("e2e").unwrap()
}

pub(crate) struct Rig {
    pub(crate) store: Arc<Store>,
    pub(crate) proxy: Arc<Proxy>,
    /// The problems the host would list at `GET /api/problems`, as far as the proxy's wiring raises them.
    pub(crate) problems: Arc<Problems>,
    pub(crate) agent: Agent,
    _route: Route,
    _root: IpcRoot,
}

/// A second workspace on the same proxy: its own route and guest agent, its own rules.
pub(crate) struct Neighbour {
    pub(crate) workspace: WorkspaceId,
    pub(crate) agent: Agent,
    _route: Route,
    _root: IpcRoot,
}

impl Rig {
    /// Makes workspace `name` on this rig's proxy, the way the host runs many workspaces on one.
    pub(crate) async fn neighbour(&self, name: &str) -> Neighbour {
        let workspace = WorkspaceId::new(name).unwrap();
        puddle_store::testing::own(&self.store, &workspace);
        let root = IpcRoot::new().unwrap();
        let route = self
            .proxy
            .serve_route(root.listen().unwrap(), workspace.clone());
        let config = Config {
            listen: SocketAddr::new(IpAddr::V4(LOCAL), 0),
            target: Target::Unix(route.endpoint().path().to_path_buf()),
            oom: None,
            bridge: None,
            ..Config::default()
        };
        let agent = Agent::start(config).await.unwrap();
        Neighbour {
            workspace,
            agent,
            _route: route,
            _root: root,
        }
    }
}

/// The proxy over `hops` (a PAC answer), authenticating with `auth`; names are unknown to the
/// resolver, so only Squid can reach them.
pub(crate) async fn rig(hops: Vec<Hop>, auth: Arc<dyn ProxyAuth>) -> Rig {
    let os = FakeOs::new(ProxyConfig {
        pac_url: Some("http://pac.corp/proxy.pac".into()),
        ..ProxyConfig::default()
    });
    os.set_pac(move |_| Ok(hops.clone()));
    rig_over(os, auth).await
}

/// The proxy over any OS proxy layer (a real PAC engine, say), authenticating with `auth`.
pub(crate) async fn rig_over(os: Arc<dyn OsProxy>, auth: Arc<dyn ProxyAuth>) -> Rig {
    let discovery = Discovery::new(os, DiscoveryConfig::default());
    rig_with(discovery, auth, StaticResolver::new()).await
}

/// The proxy over a discovery the test keeps (to end the network epoch), with `resolver` for the
/// names this host can resolve itself.
pub(crate) async fn rig_with(
    discovery: Arc<Discovery>,
    auth: Arc<dyn ProxyAuth>,
    resolver: StaticResolver,
) -> Rig {
    rig_checked(discovery, auth, resolver, Arc::new(AnyAddress)).await
}

/// Like [`rig_with`], with the real address check of the product (`check`) in place of the
/// double that lets every address through, so a refusal by category can be seen.
pub(crate) async fn rig_checked(
    discovery: Arc<Discovery>,
    auth: Arc<dyn ProxyAuth>,
    resolver: StaticResolver,
    check: Arc<dyn AddressCheck>,
) -> Rig {
    rig_limited(
        discovery,
        auth,
        Arc::new(resolver),
        check,
        &puddle_proxy::ProxyConfig::default(),
    )
    .await
}

/// Like [`rig_checked`], with any resolver (one a test can break and mend) and the proxy's
/// limits and timeouts set to `limits`.
pub(crate) async fn rig_limited(
    discovery: Arc<Discovery>,
    auth: Arc<dyn ProxyAuth>,
    resolver: Arc<dyn puddle_proxy::Resolver>,
    check: Arc<dyn AddressCheck>,
    limits: &puddle_proxy::ProxyConfig,
) -> Rig {
    let store = Arc::new(Store::open_in_memory(Arc::new(SystemClock), Limits::default()).unwrap());
    puddle_store::testing::own(&store, &workspace());
    let chain = Chain::new(discovery, auth);
    let problems = Arc::new(Problems::new(Arc::new(NullSink)));
    let proxy = Arc::new(
        Proxy::new(store.clone(), Arc::new(NullSink))
            .with_connection_log(Arc::new(ConnectionRecorder::new(
                store.clone(),
                Arc::clone(&problems),
            )))
            .with_resolver(resolver)
            .with_address_check(check)
            .with_upstream(Upstream::new(chain))
            .with_config(*limits),
    );
    let root = IpcRoot::new().unwrap();
    let route = proxy.serve_route(root.listen().unwrap(), workspace());
    let config = Config {
        listen: SocketAddr::new(IpAddr::V4(LOCAL), 0),
        target: Target::Unix(route.endpoint().path().to_path_buf()),
        oom: None,
        bridge: None,
        ..Config::default()
    };
    let agent = Agent::start(config).await.unwrap();
    Rig {
        store,
        proxy,
        problems,
        agent,
        _route: route,
        _root: root,
    }
}

/// The proxy over `hops` with the product's address check at `access` (the toggles one workspace
/// runs with), resolving the names of `resolver` itself.
pub(crate) async fn rig_guarded(
    hops: Vec<Hop>,
    resolver: StaticResolver,
    access: puddle_netpolicy::LocalAccess,
) -> Rig {
    let os = FakeOs::new(ProxyConfig {
        pac_url: Some("http://pac.corp/proxy.pac".into()),
        ..ProxyConfig::default()
    });
    os.set_pac(move |_| Ok(hops.clone()));
    let discovery = Discovery::new(os, DiscoveryConfig::default());
    let check = Arc::new(puddle_netpolicy::NetPolicy::new(Arc::new(access)));
    rig_checked(
        discovery,
        basic("lab", &puddle_types::fixture::password("lab")),
        resolver,
        check,
    )
    .await
}

/// Like [`rig_guarded`], with the host's company-network `signals`.
pub(crate) async fn rig_company(
    hops: Vec<Hop>,
    resolver: StaticResolver,
    access: puddle_netpolicy::LocalAccess,
    signals: puddle_netpolicy::StaticSignals,
) -> Rig {
    let os = FakeOs::new(ProxyConfig {
        pac_url: Some("http://pac.corp/proxy.pac".into()),
        ..ProxyConfig::default()
    });
    os.set_pac(move |_| Ok(hops.clone()));
    let discovery = Discovery::new(os, DiscoveryConfig::default());
    let check = Arc::new(
        puddle_netpolicy::NetPolicy::new(Arc::new(access)).with_company_signals(Arc::new(signals)),
    );
    rig_checked(
        discovery,
        basic("lab", &puddle_types::fixture::password("lab")),
        resolver,
        check,
    )
    .await
}

pub(crate) fn allow(store: &Store, host: &str) {
    allow_in(store, &workspace(), host);
}

/// Allows `host` for `workspace` only.
pub(crate) fn allow_in(store: &Store, workspace: &WorkspaceId, host: &str) {
    store
        .as_user(puddle_store::UserId::OWNER)
        .add_rule(&NewRule {
            scope: Scope::Workspace(workspace.clone()),
            pattern: Pattern::parse(host).unwrap(),
            effect: Effect::Allow,
            expires_at: None,
            created_by: Actor::Cli,
        })
        .unwrap();
}

pub(crate) async fn connection_records(store: &Store, count: usize) -> Vec<Value> {
    puddle_test_kit::eventually(
        &format!("{count} connection audit records"),
        puddle_test_kit::MAX_WAIT,
        || {
            let records: Vec<Value> = store
                .audit_lines(0, 100_000)
                .unwrap()
                .into_iter()
                .map(|(_, line)| serde_json::from_str::<Value>(&line).unwrap())
                .filter(|v| v["type"] == "connection")
                .collect();
            (records.len() >= count).then_some(records)
        },
    )
    .await
}

pub(crate) async fn status_and_body(
    agent: SocketAddr,
    request: &str,
) -> (u16, Vec<String>, String) {
    let mut conn = TcpStream::connect(agent).await.unwrap();
    conn.write_all(request.as_bytes()).await.unwrap();
    let mut reader = BufReader::new(conn);
    let head = async {
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let code: u16 = line.split(' ').nth(1).unwrap().parse().unwrap();
        let mut headers = Vec::new();
        loop {
            let mut h = String::new();
            reader.read_line(&mut h).await.unwrap();
            if h == "\r\n" || h.is_empty() {
                break;
            }
            headers.push(h.trim_end().to_ascii_lowercase());
        }
        (code, headers)
    };
    let (code, headers) = tokio::time::timeout(PROXY_ANSWER, head)
        .await
        .map_err(|_| format!("no answer from the proxy at {agent} within {PROXY_ANSWER:?}"))
        .unwrap();
    let mut body = String::new();
    // A proxy that answers and then keeps the connection open must fail the test with a name, not
    // hang it until the runner kills it.
    tokio::time::timeout(PROXY_ANSWER, reader.read_to_string(&mut body))
        .await
        .map_err(|_| format!("the body from {agent} did not end within {PROXY_ANSWER:?}"))
        .unwrap()
        .ok();
    (code, headers, body)
}

pub(crate) fn basic(user: &str, password: &str) -> Arc<dyn ProxyAuth> {
    Arc::new(BasicAuth::new().with_default(Credentials::new(user, password)))
}

/// A proxy address nothing answers on: bound but never listening, so the port stays ours and
/// connecting is refused.
pub(crate) fn dead_proxy() -> (ProxyAddr, tokio::net::TcpSocket) {
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.bind(SocketAddr::new(IpAddr::V4(LOCAL), 0)).unwrap();
    let port = socket.local_addr().unwrap().port();
    (ProxyAddr::new("127.0.0.1", port), socket)
}

/// Opens a `CONNECT authority` tunnel through the agent; the stream after the `200` headers.
pub(crate) async fn tunnel(agent: SocketAddr, authority: &str) -> BufReader<TcpStream> {
    try_tunnel(agent, authority).await.unwrap()
}

/// The status line, the `x-puddle-*` headers and the body of a refusal, so a failing test names
/// the rule or block that refused (the status line alone cannot tell them apart).
async fn refusal_text(reader: &mut BufReader<TcpStream>, status: String) -> String {
    let mut text = status;
    let mut length = 0_usize;
    loop {
        let mut h = String::new();
        if !matches!(reader.read_line(&mut h).await, Ok(n) if n > 0) || h == "\r\n" {
            break;
        }
        if let Some((name, value)) = h.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().unwrap_or(0);
            }
            if name.to_ascii_lowercase().starts_with("x-puddle-") {
                text.push_str(&h);
            }
        }
    }
    let mut body = vec![0_u8; length.min(4096)];
    if reader.read_exact(&mut body).await.is_ok() {
        let _ = write!(text, "body: {}", String::from_utf8_lossy(&body));
    }
    text
}

/// Like [`tunnel`], with the refusal (status line, `x-puddle-*` headers, body) as the error, so a test can add its fixture's log.
pub(crate) async fn try_tunnel(
    agent: SocketAddr,
    authority: &str,
) -> Result<BufReader<TcpStream>, String> {
    let mut conn = TcpStream::connect(agent).await.unwrap();
    conn.write_all(format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut reader = BufReader::new(conn);
    let head = async {
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        if !line.starts_with("HTTP/1.1 200") {
            return Err(refusal_text(&mut reader, line).await);
        }
        loop {
            let mut h = String::new();
            reader.read_line(&mut h).await.unwrap();
            if h == "\r\n" {
                return Ok(());
            }
        }
    };
    tokio::time::timeout(PROXY_ANSWER, head)
        .await
        .map_err(|_| {
            format!("no CONNECT answer from the proxy at {agent} within {PROXY_ANSWER:?}")
        })??;
    Ok(reader)
}

/// Sends 64 KiB through an established tunnel to an echo server and returns what came back.
pub(crate) async fn echo_roundtrip(reader: BufReader<TcpStream>) -> (Vec<u8>, Vec<u8>) {
    let payload: Vec<u8> = (0..64 * 1024usize)
        .map(|n| u8::try_from(n % 251).unwrap())
        .collect();
    // No half-close: a proxy may end the whole tunnel on the client's FIN, so read the echo in full.
    let (mut rd, mut wr) = tokio::io::split(reader);
    let upload = async {
        wr.write_all(&payload).await.unwrap();
    };
    let download = async {
        let mut back = vec![0_u8; payload.len()];
        rd.read_exact(&mut back).await.unwrap();
        back
    };
    let ((), back) = tokio::time::timeout(PROXY_ANSWER, async { tokio::join!(upload, download) })
        .await
        .map_err(|_| format!("the echo did not come back within {PROXY_ANSWER:?}"))
        .unwrap();
    (payload, back)
}
