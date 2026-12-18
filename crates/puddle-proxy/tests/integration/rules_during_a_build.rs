// SPDX-License-Identifier: AGPL-3.0-or-later
//! Rules and rule sets edited while a build is running (playbook 13, `docs/qa/13-rules-and-secrets-during-a-build.md`):
//! the real store decides and records, the real proxy serves one guest session, and a slow
//! "registry" holds a transfer open while the rules change. A rule decides the next request, an
//! open transfer is never cut (R-8), a switch of a rule set per workspace follows the same
//! rule, and the audit lists each request in the order it happened with the rule that decided it.
#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "helpers outside #[test] functions fail the test by panicking"
)]

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use puddle_ipc::IpcRoot;
use puddle_proxy::testing::{AnyAddress, StaticResolver};
use puddle_proxy::{Proxy, ProxyConfig, Route};
use puddle_store::testing::own;
use puddle_store::{Actor, Effect, Limits, ManualClock, NewRule, Pattern, Scope, Store, UserId};
use puddle_types::{NullSink, RuleSetId, WorkspaceId};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::Notify;

use super::route::{Guest, LOCAL, header_value, response_head};

const OWNER: UserId = UserId::OWNER;
const HALF: usize = 1000;
const REGISTRY: &str = "registry.npmjs.org";
const FORGE: &str = "forgejo.lab.test";

/// A server whose `/big` answer sends `HALF` bytes, waits for the gate, then sends `HALF` more:
/// a download that is still running when the rules change. Any other path answers at once.
struct Slow {
    addr: SocketAddr,
    gate: Arc<Notify>,
}

async fn slow_server() -> Slow {
    let listener = TcpListener::bind((LOCAL, 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let gate = Arc::new(Notify::new());
    let shared = gate.clone();
    tokio::spawn(async move {
        while let Ok((mut conn, _)) = listener.accept().await {
            let gate = shared.clone();
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if conn.read_exact(&mut byte).await.is_err() {
                        return;
                    }
                    head.push(byte[0]);
                }
                if head.starts_with(b"GET /big ") {
                    let first = format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n", 2 * HALF);
                    let _ = conn.write_all(first.as_bytes()).await;
                    let _ = conn.write_all(&[b'a'; HALF]).await;
                    gate.notified().await;
                    let _ = conn.write_all(&[b'b'; HALF]).await;
                } else {
                    let _ = conn
                        .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok")
                        .await;
                }
                let _ = conn.shutdown().await;
            });
        }
    });
    Slow { addr, gate }
}

/// The real store and a proxy over it, with one workspace `box` and one guest session.
struct Build {
    store: Arc<Store>,
    clock: Arc<ManualClock>,
    guest: Guest,
    _root: IpcRoot,
    _route: Route,
    _proxy: Arc<Proxy>,
}

fn box_workspace() -> WorkspaceId {
    WorkspaceId::new("box").unwrap()
}

async fn build() -> Build {
    let clock = Arc::new(ManualClock::new(1_800_000_000_000));
    let store = Arc::new(Store::open_in_memory(clock.clone(), Limits::default()).unwrap());
    own(&store, &box_workspace());
    let proxy = Arc::new(
        Proxy::new(store.clone(), Arc::new(NullSink))
            .with_connection_log(store.clone())
            .with_resolver(Arc::new(
                StaticResolver::new()
                    .with(REGISTRY, &[LOCAL])
                    .with(FORGE, &[LOCAL]),
            ))
            .with_address_check(Arc::new(AnyAddress))
            .with_config(ProxyConfig::default()),
    );
    let root = IpcRoot::new().unwrap();
    let route = proxy.serve_route(root.listen().unwrap(), box_workspace());
    let guest = Guest::connect(&route).await;
    Build {
        store,
        clock,
        guest,
        _root: root,
        _route: route,
        _proxy: proxy,
    }
}

fn rule(scope: Scope, host: &str, effect: Effect) -> NewRule {
    NewRule {
        scope,
        pattern: Pattern::parse(host).unwrap(),
        effect,
        expires_at: None,
        created_by: Actor::Ui,
    }
}

impl Build {
    fn rule(&self, scope: Scope, host: &str, effect: Effect) -> i64 {
        self.clock.advance(1000);
        self.store
            .as_user(OWNER)
            .add_rule(&rule(scope, host, effect))
            .unwrap()
            .id
            .get()
    }

    /// `GET path` of `host` on a new stream of the guest's session: the status, the
    /// `x-puddle-decision` header and the reader positioned at the body.
    async fn get(
        &mut self,
        host: &str,
        server: &Slow,
        path: &str,
    ) -> (
        u16,
        Option<String>,
        BufReader<puddle_agent_proto::tokio_yamux::StreamHandle>,
    ) {
        self.clock.advance(1000);
        let mut stream = self.guest.stream().await;
        let request = format!(
            "GET http://{host}:{}{path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n",
            server.addr.port()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut reader = BufReader::new(stream);
        let (code, headers) = response_head(&mut reader).await.unwrap();
        let decision = header_value(&headers, "x-puddle-decision");
        (code, decision, reader)
    }

    /// Starts a download of `/big` and reads its first half: the transfer is now in progress.
    async fn start_download(
        &mut self,
        host: &str,
        server: &Slow,
    ) -> BufReader<puddle_agent_proto::tokio_yamux::StreamHandle> {
        let (code, _, mut reader) = self.get(host, server, "/big").await;
        assert_eq!(code, 200);
        let mut first = [0u8; HALF];
        reader.read_exact(&mut first).await.unwrap();
        assert!(first.iter().all(|b| *b == b'a'));
        reader
    }

    /// Waits until the audit holds `count` connection records, and returns them.
    async fn records_written(&self, count: usize) -> Vec<(String, String, Option<i64>, u64)> {
        puddle_test_kit::eventually(
            "the connection records are written",
            Duration::from_secs(5),
            || Some(self.records()).filter(|records| records.len() >= count),
        )
        .await
    }

    /// The `connection` records of the audit, oldest first, as `(host, decision, rule_id, ts)`.
    fn records(&self) -> Vec<(String, String, Option<i64>, u64)> {
        self.store
            .audit_lines(0, 1000)
            .unwrap()
            .into_iter()
            .map(|(_, line)| serde_json::from_str::<Value>(&line).unwrap())
            .filter(|v| v["type"] == "connection")
            .map(|v| {
                (
                    v["host"].as_str().unwrap().to_owned(),
                    v["decision"].as_str().unwrap().to_owned(),
                    v["rule_id"].as_i64(),
                    v["ts"].as_u64().unwrap(),
                )
            })
            .collect()
    }
}

/// Finishes a download the gate holds: the second half arrives, whole and unbroken.
async fn finish(
    reader: &mut BufReader<puddle_agent_proto::tokio_yamux::StreamHandle>,
    server: &Slow,
) {
    server.gate.notify_one();
    let mut rest = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), reader.read_to_end(&mut rest))
        .await
        .expect("the download stalled")
        .unwrap();
    assert_eq!(rest, vec![b'b'; HALF], "the transfer was cut or changed");
}

/// S2b: a host nobody allowed is refused and waits; an Allow added while another download of
/// the same session runs lets the very next request through, and nothing is restarted.
#[tokio::test]
async fn an_allow_added_mid_build_lets_the_stalled_request_pass_and_cuts_nothing() {
    let forge = slow_server().await;
    let registry = slow_server().await;
    let mut build = build().await;
    build.rule(Scope::Global, FORGE, Effect::Allow);
    let mut download = build.start_download(FORGE, &forge).await;

    let (code, decision, _) = build.get(REGISTRY, &registry, "/pkg").await;
    assert_eq!((code, decision.as_deref()), (403, Some("pending")));

    build.rule(Scope::Workspace(box_workspace()), REGISTRY, Effect::Allow);
    let (code, decision, mut reader) = build.get(REGISTRY, &registry, "/pkg").await;
    assert_eq!((code, decision), (200, None));
    let mut body = Vec::new();
    reader.read_to_end(&mut body).await.unwrap();
    assert_eq!(body, b"ok");

    finish(&mut download, &forge).await;
}

/// S4a: a deny added while a transfer runs leaves that transfer to finish (R-8), and the next
/// request, on a new connection, is refused with the rule's number.
#[tokio::test]
async fn a_deny_added_mid_transfer_lets_it_finish_and_refuses_the_next_request() {
    let forge = slow_server().await;
    let mut build = build().await;
    build.rule(Scope::Global, FORGE, Effect::Allow);
    let mut download = build.start_download(FORGE, &forge).await;

    let deny = build.rule(Scope::Workspace(box_workspace()), FORGE, Effect::Deny);
    let (code, decision, mut reader) = build.get(FORGE, &forge, "/next").await;
    assert_eq!((code, decision.as_deref()), (403, Some("deny")));
    let mut body = String::new();
    reader.read_to_string(&mut body).await.unwrap();
    assert!(
        body.contains(&format!("is denied by a rule (rule {deny})")),
        "{body}"
    );

    finish(&mut download, &forge).await;
}

/// S5b: switching a rule set off for one workspace during a build leaves the open transfer
/// alone and makes the next new connection ask again, while the set stays on elsewhere.
#[tokio::test]
async fn a_set_switched_off_for_the_workspace_mid_build_applies_to_the_next_connection_only() {
    let registry = slow_server().await;
    let mut build = build().await;
    let set = RuleSetId::BuiltIn("package-registries");
    build
        .store
        .switch_rule_set(OWNER, set, None, Some(true), Actor::Ui)
        .unwrap();
    let mut download = build.start_download(REGISTRY, &registry).await;

    build
        .store
        .switch_rule_set(OWNER, set, Some(&box_workspace()), Some(false), Actor::Ui)
        .unwrap();
    let (code, decision, _) = build.get(REGISTRY, &registry, "/pkg").await;
    assert_eq!((code, decision.as_deref()), (403, Some("pending")));

    finish(&mut download, &registry).await;
}

/// S9b: the audit lists the build's requests in the order they happened, each with the rule that
/// decided it: a refusal with no rule, the allow after the rule was added, the deny after the
/// second rule.
#[tokio::test]
async fn the_audit_lists_the_requests_in_order_with_the_rule_that_decided_each() {
    let registry = slow_server().await;
    let mut build = build().await;
    let (code, ..) = build.get(REGISTRY, &registry, "/1").await;
    assert_eq!(code, 403);
    // A record is written on a lane thread after the response head leaves, so the next request
    // waits for it: its record would otherwise race this one on a loaded machine.
    build.records_written(1).await;
    let allow = build.rule(Scope::Workspace(box_workspace()), REGISTRY, Effect::Allow);
    let (code, _, mut reader) = build.get(REGISTRY, &registry, "/2").await;
    assert_eq!(code, 200);
    reader.read_to_end(&mut Vec::new()).await.unwrap();
    // the allowed request's record is written when its connection ends
    build.records_written(2).await;
    let deny = build.rule(Scope::Workspace(box_workspace()), REGISTRY, Effect::Deny);
    let (code, ..) = build.get(REGISTRY, &registry, "/3").await;
    assert_eq!(code, 403);

    let records = build.records_written(3).await;
    let shown: Vec<_> = records
        .iter()
        .map(|(host, decision, rule, _)| (host.as_str(), decision.as_str(), *rule))
        .collect();
    assert_eq!(
        shown,
        [
            (REGISTRY, "pending", None),
            (REGISTRY, "allow", Some(allow)),
            (REGISTRY, "deny", Some(deny)),
        ]
    );
    assert!(
        records.windows(2).all(|pair| pair[0].3 <= pair[1].3),
        "times go backwards: {records:?}"
    );
}
