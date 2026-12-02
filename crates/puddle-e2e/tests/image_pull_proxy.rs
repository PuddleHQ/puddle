// SPDX-License-Identifier: AGPL-3.0-or-later
//! I test of the image-pull path (P1/P2 without a VM): the msb adapter's real
//! `pull_image` (the SDK's registry client) → the client's own proxy setting
//! ([`MsbConfig::with_registry_proxy`]) → Puddle's [`PullProxy`] with its per-run token → a TLS registry whose certificate chains to a lab root
//! nobody trusts, standing in for a TLS-intercepting company proxy.
//!
//! - **P1**: without the lab root the pull fails on the certificate, after the proxy tunnelled
//!   it, and the registry never sees an HTTP request.
//! - **P2**: with the lab root in [`MsbConfig::with_registry_roots`] the image is pulled through
//!   the proxy and its config comes back; a second pull is served from the cache.
//! - The registry's name resolves only inside the pull proxy, so a pull that skipped the proxy
//!   could not reach it at all.
//! - No log line (every crate, `trace` level) and no error carries the token.
//! - **The token is not in any environment.** After the pulls, neither this process nor a
//!   child it spawns has a variable that holds it. The process environment carries a decoy
//!   `HTTPS_PROXY`/`HTTP_PROXY`/`ALL_PROXY` instead, which the pulls ignore: nothing connects to
//!   it, so Puddle needs no scrubbing of the user's own proxy variables.
//!
//! One test in its own binary: it sets the decoy environment before any thread starts and
//! installs a global log subscriber. The child is this same binary run again with a marker
//! variable, which makes the test print its environment and stop.
#![expect(
    clippy::unwrap_used,
    reason = "helpers outside #[test] functions fail the test by panicking"
)]

use std::fmt::Write as _;
use std::io::{self, Write};
use std::net::Ipv4Addr;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, PoisonError};

use puddle_compute::{ComputeError, Runtime};
use puddle_compute_msb::{MsbConfig, MsbRuntime};
use puddle_netpolicy::PuddleEndpoints;
use puddle_proxy::PullProxy;
use puddle_store::{AuditCursor, AuditFilter, AuditRecord, Limits, Store, SystemClock};
use puddle_types::{ConnectionDecision, ConnectionOrigin, ImageRef};
use tokio::net::TcpListener;

use puddle_e2e::pull_lab::registry::{REPO, Seen, registry};
use puddle_e2e::pull_lab::{self, REGISTRY};

/// Every log line of the process.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn config(home: &std::path::Path, proxy_url: &str) -> MsbConfig {
    // Pulling needs no msb binary: the paths only go into msb's config.json.
    MsbConfig::new(
        home.join("msb-home"),
        home.join("runtime/msb"),
        home.join("runtime/libkrunfw"),
        home.join("guest-share"),
    )
    .with_registry_proxy(proxy_url)
}

/// Set on the re-run of this binary that only prints its environment.
const DUMP_ENV: &str = "PUDDLE_PULL_DUMP_ENV";
const ENV_BEGIN: &str = "<<<ENV-BEGIN>>>";
const ENV_END: &str = "<<<ENV-END>>>";
const TEST_NAME: &str = "image_pulls_go_through_the_pull_proxy_and_trust_only_the_given_roots";

/// Runs this test binary as a child process, as Puddle starts msb's runner processes, and returns
/// the environment it sees (`NAME=value` lines).
fn child_environment() -> String {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", TEST_NAME, "--nocapture", "--test-threads=1"])
        .env(DUMP_ENV, "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let (_, rest) = text.split_once(ENV_BEGIN).unwrap();
    let (env, _) = rest.split_once(ENV_END).unwrap();
    env.to_owned()
}

/// The token is in no environment: not this process's, not a child's. The decoy proxy never saw
/// a connection.
fn assert_token_in_no_environment(token: &str, decoy: &std::net::TcpListener) {
    for (name, value) in std::env::vars_os() {
        assert!(
            !value.to_string_lossy().contains(token),
            "{} holds the token",
            name.display()
        );
    }
    let child = child_environment();
    assert!(
        child.contains("HTTPS_PROXY=http://decoy:decoy@"),
        "the child should see the decoy environment:\n{child}"
    );
    assert!(!child.contains(token), "a child process sees the token");
    assert!(
        matches!(decoy.accept(), Err(e) if e.kind() == io::ErrorKind::WouldBlock),
        "the pulls used the environment's proxy"
    );
}

/// What the child prints: this process's environment between the markers.
fn print_environment() {
    let mut dump = String::from(ENV_BEGIN);
    for (name, value) in std::env::vars_os() {
        let _ = writeln!(
            dump,
            "\n{}={}",
            name.to_string_lossy(),
            value.to_string_lossy()
        );
    }
    let _ = writeln!(io::stdout(), "{dump}\n{ENV_END}");
}

/// Puts a decoy proxy into the environment and returns its listener. The pulls take the client's
/// own setting, so nothing may connect to it.
#[expect(
    unsafe_code,
    reason = "the test puts a decoy proxy into the process environment before any thread starts"
)]
fn decoy_environment() -> std::net::TcpListener {
    let decoy = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    decoy.set_nonblocking(true).unwrap();
    let decoy_url = format!("http://decoy:decoy@{}", decoy.local_addr().unwrap());
    // SAFETY: called first in this binary's only test; the harness's other thread only waits for
    // it, and no runtime or other thread has started yet.
    unsafe {
        for name in ["HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY"] {
            std::env::set_var(name, &decoy_url);
        }
        std::env::remove_var("NO_PROXY");
    }
    decoy
}

/// Every spelling of the token a trace log or an error could carry: the plain token, the
/// base64 of the `user:token` userinfo of `proxy_url` (what a client sends in
/// `Proxy-Authorization`) and the `Basic` header value built from it.
fn token_spellings(proxy_url: &str, token: &str) -> Vec<String> {
    use base64::Engine as _;
    let userinfo = proxy_url
        .strip_prefix("http://")
        .and_then(|rest| rest.split_once('@'))
        .map(|(userinfo, _)| userinfo)
        .expect("the proxy URL carries user:token as its userinfo");
    assert!(
        userinfo.ends_with(token),
        "{userinfo} does not end in the token"
    );
    let bare = base64::engine::general_purpose::STANDARD.encode(userinfo);
    vec![token.to_owned(), format!("Basic {bare}"), bare]
}

fn assert_no_spelling(spellings: &[String], text: &str, what: &str) {
    for spelling in spellings {
        assert!(
            !text.contains(spelling.as_str()),
            "{what} carries the token as {spelling}"
        );
    }
}

/// The pulls are in the audit as Puddle's own connections: no workspace, the address connected to,
/// and the bytes that went through.
async fn assert_pulls_are_audited(store: &Store, spellings: &[String]) {
    // connected to, and the bytes that went through.
    let puddle_only = AuditFilter {
        origin: Some(ConnectionOrigin::Puddle),
        ..AuditFilter::default()
    };
    let records = puddle_test_kit::eventually(
        "the pull proxy wrote an audit record with bytes down",
        std::time::Duration::from_secs(5),
        || {
            let records = connection_records(store, &puddle_only);
            records.iter().any(|r| r.bytes_down > 0).then_some(records)
        },
    )
    .await;
    assert!(!records.is_empty(), "the pull proxy wrote no audit record");
    for record in &records {
        assert_eq!(record.workspace_id, None);
        assert_eq!(record.origin, ConnectionOrigin::Puddle);
        assert_eq!(record.host.as_deref(), Some(REGISTRY));
        assert_eq!(record.port, Some(443));
        assert_eq!(record.decision, Some(ConnectionDecision::Allow));
        assert_eq!(record.reason, "puddle_request");
        assert_eq!(record.resolved_ip.as_deref(), Some("127.0.0.1"));
        assert_eq!(record.upstream, None, "no company proxy is configured");
        assert_no_spelling(spellings, &format!("{record:?}"), "an audit record");
    }
    assert!(
        records.iter().any(|r| r.bytes_up > 0 && r.bytes_down > 0),
        "{records:?}"
    );
    let workspace_only = AuditFilter {
        origin: Some(ConnectionOrigin::Workspace),
        ..AuditFilter::default()
    };
    assert_eq!(connection_records(store, &workspace_only).len(), 0);
}

/// The `connection` records `filter` matches, oldest first.
fn connection_records(store: &Store, filter: &AuditFilter) -> Vec<puddle_store::ConnectionRecord> {
    store
        .audit_query_every_user(
            &puddle_store::testing::all_users(),
            filter,
            AuditCursor::After(0),
            500,
        )
        .unwrap()
        .iter()
        .filter_map(|(_, line)| match serde_json::from_str(line).unwrap() {
            AuditRecord::Connection(record) => Some(*record),
            _ => None,
        })
        .collect()
}

#[test]
fn image_pulls_go_through_the_pull_proxy_and_trust_only_the_given_roots() {
    // skip-ok: DUMP_ENV makes this binary print its environment for the parent test, not run the test.
    if std::env::var_os(DUMP_ENV).is_some() {
        print_environment();
        return;
    }
    let captured = Captured::default();
    let writer = captured.clone();
    tracing::subscriber::set_global_default(
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || writer.clone())
            .with_ansi(false)
            .finish(),
    )
    .unwrap();

    let decoy = decoy_environment();
    let registry_listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let registry_addr = registry_listener.local_addr().unwrap();
    let endpoints = PuddleEndpoints::new();
    let store = Arc::new(Store::open_in_memory(Arc::new(SystemClock), Limits::default()).unwrap());
    let proxy = PullProxy::bind(&endpoints)
        .unwrap()
        .with_resolver(Arc::new(pull_lab::LabResolver(registry_addr)))
        .with_connection_log(store.clone());
    let token = proxy.token().expose().to_owned();
    let proxy_url = proxy.proxy_url().expose().to_owned();
    let spellings = token_spellings(&proxy_url, &token);

    let (root, tls) = pull_lab::lab_pki();
    let tls = Arc::new(tls);
    let home = puddle_test_kit::private_tempdir();
    let seen = Arc::new(Seen::default());
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        registry_listener.set_nonblocking(true).unwrap();
        let listener = TcpListener::from_std(registry_listener).unwrap();
        tokio::spawn(registry(listener, tls, Arc::clone(&seen)));
        let route = proxy.serve().unwrap();
        let image = ImageRef::new(&format!("{REGISTRY}/{REPO}:1")).unwrap();

        // P1: no lab root, so the registry client refuses the "interceptor".
        let untrusting = MsbRuntime::open(config(&home.path().join("p1"), &proxy_url))
            .await
            .unwrap();
        let err = untrusting.pull_image(&image).await.unwrap_err();
        let ComputeError::ImagePull { reason, .. } = &err else {
            panic!("expected an image-pull error, got {err:?}");
        };
        let reason = reason.to_ascii_lowercase();
        assert!(
            reason.contains("certificate") || reason.contains("unknownissuer"),
            "P1 must fail on the certificate: {reason}"
        );
        assert_no_spelling(&spellings, &format!("{err:?}"), "the pull error");
        assert!(seen.handshakes_failed.load(Ordering::SeqCst) >= 1);
        assert!(seen.requests().is_empty(), "{:?}", seen.requests());

        // P2: with the lab root, the image comes through the proxy.
        let trusting = MsbRuntime::open(
            config(&home.path().join("p2"), &proxy_url).with_registry_roots([root]),
        )
        .await
        .unwrap();
        let pulled = trusting.pull_image(&image).await.unwrap();
        assert_eq!(pulled.env_var("PUDDLE_LAB"), Some("1"));
        assert_eq!(pulled.cmd, ["/hello"]);
        let requests = seen.requests();
        assert!(
            requests
                .iter()
                .any(|r| r.starts_with(&format!("GET /v2/{REPO}/manifests/")))
                && requests
                    .iter()
                    .filter(|r| r.contains("/blobs/sha256:"))
                    .count()
                    >= 2,
            "{requests:?}"
        );
        // The cache answers a second pull.
        let again = trusting.pull_image(&image).await.unwrap();
        assert_eq!(again, pulled);
        assert_eq!(
            seen.requests().len(),
            requests.len(),
            "served from the cache"
        );
        assert_pulls_are_audited(&store, &spellings).await;
        route.shutdown().await;
    });

    let logs = String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
    assert!(
        logs.contains("image-pull connection") && logs.contains(REGISTRY),
        "the pulls went through the pull proxy:\n{logs}"
    );
    assert_no_spelling(&spellings, &logs, "the captured logs");

    assert_token_in_no_environment(&token, &decoy);
}
