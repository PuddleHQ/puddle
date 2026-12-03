// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a real tool prints when the network fails, against what it prints when a rule says no,
//! and what comes after (QA playbook 16, S4b, S5b and S8b). Real `curl` goes through the real
//! guest agent and proxy; the network's faults are a closed port, a black hole and a link that
//! resets (a userspace shim, see `rig/link_shim.rs`) and a resolver a test breaks and mends.
//!
//! The bars:
//! - a rule's refusal and the network's failure read differently in the tool's own output: the
//!   refusal is a `403` with `x-puddle-decision` (`deny`, or `pending` while it waits in the
//!   inbox), a dead server (a closed port, a black hole) is a `502` with no `x-puddle-decision`;
//!   the body of each names the destination;
//! - a name whose lookup failed (the resolver down, then never answering) is a `502` that never says
//!   "no such name", and the very next try after the resolver is back works, with no restart and
//!   nothing cached;
//! - a download the link cuts half-way ends `curl` with an error and a short file whose hash
//!   differs from the server's (never a clean end), and `curl -C -` finishes it to the same hash.
//!
//! Needs `curl`; without it the case says so and passes locally, and with `PUDDLE_REQUIRE_TOOLS`
//! set it fails instead.
#![cfg(target_os = "linux")]
#![expect(
    clippy::unwrap_used,
    clippy::print_stderr,
    reason = "helpers outside #[test] functions fail the test by panicking; a measurement goes to stderr"
)]

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::process::Command;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use puddle_e2e::lab::WebHost;
use puddle_proxy::testing::{AnyAddress, StaticResolver};
use puddle_proxy::{BoxFuture, ProxyConfig, Resolver};
use puddle_store::{Actor, Effect, NewRule, Pattern, Scope};
use puddle_types::DomainName;
use puddle_upstream::{Config as DiscoveryConfig, Discovery, FakeOs, Hop};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use crate::rig::{LOCAL, LinkShim, Rig, allow, basic, rig_limited, try_tunnel, workspace};

const NAME: &str = "lab.test";
const DOWN_NAME: &str = "down.test";
const DENIED: &str = "denied.test";
const UNKNOWN: &str = "nobody-asked.test";
const SIZE: usize = 1024 * 1024;

fn curl_available() -> bool {
    let ok = Command::new("curl")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    assert!(
        ok || std::env::var_os("PUDDLE_REQUIRE_TOOLS").is_none(),
        "PUDDLE_REQUIRE_TOOLS is set but curl is not on PATH"
    );
    if !ok {
        // skip-ok: the assert above already failed when PUDDLE_REQUIRE_TOOLS is set
        eprintln!("skipped: curl not on PATH");
    }
    ok
}

/// What `curl` did: its exit code and everything it printed to the terminal (`-v` headers included).
struct Curled {
    code: i32,
    text: String,
}

/// A real `curl` for `url` that opens a tunnel through the agent, as a tool in a guest does.
async fn curl(agent: SocketAddr, url: &str, extra: &[&str]) -> Curled {
    let mut command = Command::new("curl");
    command
        .args(["-sS", "-v", "-p", "--max-time", "60"])
        .arg("-x")
        .arg(format!("http://{agent}"))
        .args(extra)
        .arg(url)
        .env_remove("NO_PROXY")
        .env_remove("no_proxy");
    let out = tokio::task::spawn_blocking(move || command.output().unwrap())
        .await
        .unwrap();
    Curled {
        code: out.status.code().unwrap_or(-1),
        text: format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    }
}

/// The line of `text` that tells the developer the tunnel failed (curl's own words).
fn tunnel_failure_line(text: &str) -> String {
    let line = text.lines().find(|l| l.contains("CONNECT tunnel failed"));
    assert!(
        line.is_some(),
        "curl did not report a failed tunnel:\n{text}"
    );
    line.unwrap().to_owned()
}

fn has_header(text: &str, name: &str, value: &str) -> bool {
    text.lines().any(|l| {
        l.to_ascii_lowercase()
            .contains(&format!("{name}: {value}").to_ascii_lowercase())
    })
}

fn deny(rig: &Rig, host: &str) {
    rig.store
        .as_user(puddle_store::UserId::OWNER)
        .add_rule(&NewRule {
            scope: Scope::Workspace(workspace()),
            pattern: Pattern::parse(host).unwrap(),
            effect: Effect::Deny,
            expires_at: None,
            created_by: Actor::Cli,
        })
        .unwrap();
}

/// A resolver a test breaks and mends: `Down` fails the way a dead resolver does, `Hang` never
/// answers, `Up` knows the names of `names`.
#[derive(Debug)]
struct Switch {
    mode: AtomicU8,
    names: Vec<(String, IpAddr)>,
    lookups: Mutex<Vec<String>>,
}

const UP: u8 = 0;
const DOWN: u8 = 1;
const HANG: u8 = 2;

impl Switch {
    fn set(&self, mode: u8) {
        self.mode.store(mode, Ordering::SeqCst);
    }

    fn lookups(&self) -> usize {
        self.lookups
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
}

impl Switch {
    fn lookup<'a>(
        &'a self,
        name: &'a DomainName,
        port: u16,
    ) -> BoxFuture<'a, io::Result<Vec<SocketAddr>>> {
        self.lookups
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(name.as_str().to_owned());
        Box::pin(async move {
            match self.mode.load(Ordering::SeqCst) {
                DOWN => Err(io::Error::other("the resolver did not answer")),
                HANG => std::future::pending().await,
                _ => self
                    .names
                    .iter()
                    .find(|(n, _)| n == name.as_str())
                    .map(|(_, ip)| vec![SocketAddr::new(*ip, port)])
                    .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such name")),
            }
        })
    }
}

async fn rig_over(resolver: Arc<dyn Resolver>, limits: &ProxyConfig) -> Rig {
    let os = FakeOs::new(puddle_upstream::ProxyConfig {
        pac_url: Some("http://pac.corp/proxy.pac".into()),
        ..puddle_upstream::ProxyConfig::default()
    });
    os.set_pac(|_| Ok(vec![Hop::Direct]));
    let rig = rig_limited(
        Discovery::new(os, DiscoveryConfig::default()),
        basic("lab", &puddle_types::fixture::password("lab")),
        resolver,
        Arc::new(AnyAddress),
        limits,
    )
    .await;
    for name in [NAME, DOWN_NAME, DENIED] {
        allow(&rig.store, name);
    }
    deny(&rig, DENIED);
    rig
}

fn short_limits() -> ProxyConfig {
    let mut limits = ProxyConfig::default();
    limits.connect_timeout = Duration::from_secs(2);
    limits.resolve_timeout = Duration::from_secs(2);
    limits
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dead_server_reads_as_a_502_and_a_refusal_as_a_403_in_what_curl_prints() {
    if !curl_available() {
        return;
    }
    // A closed port and a black hole, both behind names this host resolves itself.
    let held = puddle_test_kit::ReservedPort::new();
    let hole_link = LinkShim::start(SocketAddr::new(IpAddr::V4(LOCAL), held.port()));
    hole_link.blackhole().await;
    let switch = Arc::new(Switch {
        mode: AtomicU8::new(UP),
        names: vec![
            (NAME.to_owned(), IpAddr::V4(LOCAL)),
            (DOWN_NAME.to_owned(), IpAddr::V4(LOCAL)),
        ],
        lookups: Mutex::default(),
    });
    let rig = rig_over(Arc::new(SharedSwitch(switch)), &short_limits()).await;
    let agent = rig.agent.local_addr();

    let closed = format!("{NAME}:{}", held.port());
    let hole = format!("{DOWN_NAME}:{}", hole_link.addr().port());
    let denied = format!("{DENIED}:80");
    let pending = format!("{UNKNOWN}:80");
    let (closed_run, hole_run, denied_run, pending_run) = (
        curl(agent, &format!("http://{closed}/"), &[]).await,
        curl(agent, &format!("http://{hole}/"), &[]).await,
        curl(agent, &format!("http://{denied}/"), &[]).await,
        curl(agent, &format!("http://{pending}/"), &[]).await,
    );
    for (what, run) in [
        ("closed port", &closed_run),
        ("black hole", &hole_run),
        ("denied by a rule", &denied_run),
        ("waiting in the inbox", &pending_run),
    ] {
        eprintln!(
            "INFO curl for {what}: exit {}: {}",
            run.code,
            tunnel_failure_line(&run.text)
        );
        assert_ne!(run.code, 0, "{what}: curl reported success");
    }

    // The network's failures: a 502, no decision header.
    for (what, run) in [("closed port", &closed_run), ("black hole", &hole_run)] {
        assert!(
            tunnel_failure_line(&run.text).contains("502"),
            "{what}: {}",
            run.text
        );
        assert!(
            !run.text.to_ascii_lowercase().contains("x-puddle-decision"),
            "{what}: an outage carries a rule's decision header:\n{}",
            run.text
        );
    }
    // The rule's refusals: a 403 that says which decision.
    let denial = tunnel_failure_line(&denied_run.text);
    assert!(denial.contains("403"), "{}", denied_run.text);
    assert!(
        has_header(&denied_run.text, "x-puddle-decision", "deny"),
        "{}",
        denied_run.text
    );
    assert!(
        tunnel_failure_line(&pending_run.text).contains("403"),
        "{}",
        pending_run.text
    );
    assert!(
        has_header(&pending_run.text, "x-puddle-decision", "pending"),
        "{}",
        pending_run.text
    );
    // Read in the tool's own output alone, a refusal and an outage are different texts.
    let (outage, refusal) = (
        tunnel_failure_line(&closed_run.text),
        tunnel_failure_line(&denied_run.text),
    );
    assert_ne!(outage, refusal);

    // The body of each, as a tool that prints bodies gets it, names the destination.
    for (what, authority, host) in [
        ("closed port", &closed, NAME),
        ("black hole", &hole, DOWN_NAME),
        ("denied by a rule", &denied, DENIED),
    ] {
        let text = try_tunnel(agent, authority).await.unwrap_err();
        assert!(
            text.contains(host),
            "{what}: the body does not name {host}: {text}"
        );
        assert!(text.contains("puddle: "), "{what}: {text}");
    }
}

/// A [`Switch`] the rig and the test both hold.
#[derive(Clone, Debug)]
struct SharedSwitch(Arc<Switch>);

impl Resolver for SharedSwitch {
    fn resolve<'a>(
        &'a self,
        name: &'a DomainName,
        port: u16,
    ) -> BoxFuture<'a, io::Result<Vec<SocketAddr>>> {
        self.0.lookup(name, port)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_name_that_failed_to_resolve_works_on_the_next_try_after_the_resolver_returns() {
    if !curl_available() {
        return;
    }
    let origin = WebHost::start(&[NAME], puddle_e2e::lab::WebOptions::default()).await;
    let switch = Arc::new(Switch {
        mode: AtomicU8::new(DOWN),
        names: vec![(NAME.to_owned(), IpAddr::V4(LOCAL))],
        lookups: Mutex::default(),
    });
    let rig = rig_over(Arc::new(SharedSwitch(Arc::clone(&switch))), &short_limits()).await;
    let agent = rig.agent.local_addr();
    let authority = format!("{NAME}:{}", origin.plain_addr().port());
    let url = format!("http://{authority}/");

    // The resolver answers nothing useful. The rig's proxy has a route, so a name this host cannot
    // look up is left to the route (the table of refusals in the proxy spec), which cannot reach it either: a 502 that
    // names the destination and never says "no such name".
    let down = curl(agent, &url, &[]).await;
    assert_ne!(down.code, 0);
    assert!(
        tunnel_failure_line(&down.text).contains("502"),
        "{}",
        down.text
    );
    let body = try_tunnel(agent, &authority).await.unwrap_err();
    eprintln!("INFO resolver down: {body}");
    assert!(body.contains(NAME), "{body}");
    assert!(
        !body.contains("no such name") && !body.contains("does not exist"),
        "a failed lookup read as a missing name: {body}"
    );

    // The resolver never answers: the same 502 after the proxy's lookup limit, and no rule's decision header.
    switch.set(HANG);
    let hung = curl(agent, &url, &[]).await;
    assert_ne!(hung.code, 0);
    assert!(
        tunnel_failure_line(&hung.text).contains("502"),
        "{}",
        hung.text
    );
    assert!(
        !hung.text.to_ascii_lowercase().contains("x-puddle-decision"),
        "{}",
        hung.text
    );
    let body = try_tunnel(agent, &authority).await.unwrap_err();
    eprintln!("INFO resolver hung: {body}");
    assert!(body.contains(NAME), "{body}");

    // The resolver is back: the very next try works, and the proxy looked the name up again.
    let before = switch.lookups();
    switch.set(UP);
    let up = curl(agent, &url, &[]).await;
    assert_eq!(
        up.code, 0,
        "the name still fails after the resolver came back:\n{}",
        up.text
    );
    assert!(up.text.contains("200 OK"), "{}", up.text);
    assert!(
        switch.lookups() > before,
        "the answer came from a cache, not a new lookup"
    );
    // ... and again: it stays working.
    assert_eq!(curl(agent, &url, &[]).await.code, 0);
}

/// An origin that serves one megabyte at `/sized` (with a length, and `Range` for a resume) and
/// at `/open` (no length, ended by closing).
async fn origin(body: Arc<Vec<u8>>) -> SocketAddr {
    let listener = TcpListener::bind((LOCAL, 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut conn, _)) = listener.accept().await {
            let body = Arc::clone(&body);
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut byte = [0_u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if conn.read_exact(&mut byte).await.is_err() {
                        return;
                    }
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let start = head
                    .lines()
                    .find_map(|l| {
                        l.strip_prefix("Range: bytes=")
                            .or_else(|| l.strip_prefix("range: bytes="))
                    })
                    .and_then(|r| r.split('-').next())
                    .and_then(|n| n.parse::<usize>().ok());
                let reply = if head.starts_with("GET /sized ") {
                    let from = start.unwrap_or(0);
                    let status = if start.is_some() {
                        "206 Partial Content"
                    } else {
                        "200 OK"
                    };
                    format!(
                        "HTTP/1.1 {status}\r\ncontent-length: {}\r\ncontent-range: bytes {from}-{}/{}\r\naccept-ranges: bytes\r\nconnection: close\r\n\r\n",
                        body.len() - from,
                        body.len() - 1,
                        body.len()
                    )
                } else {
                    "HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n".to_owned()
                };
                let _ = conn.write_all(reply.as_bytes()).await;
                let _ = conn
                    .write_all(body.get(start.unwrap_or(0)..).unwrap_or_default())
                    .await;
                let _ = conn.shutdown().await;
            });
        }
    });
    addr
}

fn sha(bytes: &[u8]) -> Vec<u8> {
    Sha256::digest(bytes).to_vec()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_download_the_link_cuts_half_way_is_an_error_and_a_short_file_and_resumes_to_the_same_hash()
 {
    if !curl_available() {
        return;
    }
    #[expect(clippy::cast_possible_truncation, reason = "a repeating byte pattern")]
    let body: Arc<Vec<u8>> = Arc::new((0..SIZE).map(|i| (i.wrapping_mul(31) >> 3) as u8).collect());
    let link = LinkShim::start(origin(Arc::clone(&body)).await);
    let resolver = StaticResolver::new().with(NAME, &[IpAddr::V4(LOCAL)]);
    let rig = rig_over(Arc::new(resolver), &ProxyConfig::default()).await;
    let agent = rig.agent.local_addr();
    let dir = tempfile::tempdir().unwrap();
    let port = link.addr().port();

    for path in ["sized", "open"] {
        // The link goes down at about 40 % of the file and comes back.
        link.reset_once(SIZE as u64 * 4 / 10);
        let file = dir.path().join(format!("{path}.bin"));
        let out = tokio::task::spawn_blocking({
            let agent = format!("http://{agent}");
            let file = file.clone();
            let url = format!("http://{NAME}:{port}/{path}");
            move || {
                Command::new("curl")
                    .args(["-sS", "-p", "--max-time", "60", "-x", &agent, "-o"])
                    .arg(&file)
                    .arg(&url)
                    .output()
                    .unwrap()
            }
        })
        .await
        .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        eprintln!(
            "INFO curl for a cut /{path}: exit {:?}: {}",
            out.status.code(),
            stderr.trim()
        );
        assert!(
            !out.status.success(),
            "CRITICAL: curl reported success for a download cut half-way ({path})"
        );
        let got = std::fs::read(&file).unwrap_or_default();
        assert!(got.len() < SIZE, "the cut download is whole ({path})");
        assert_ne!(
            sha(&got),
            sha(&body),
            "the cut download has the server's hash ({path})"
        );
        assert!(
            got.as_slice() == body.get(..got.len()).unwrap(),
            "what came is not the file's start ({path})"
        );

        if path == "sized" {
            // `curl -C -` goes on from the bytes it has and the hash then matches.
            let resumed = tokio::task::spawn_blocking({
                let agent = format!("http://{agent}");
                let file = file.clone();
                let url = format!("http://{NAME}:{port}/{path}");
                move || {
                    Command::new("curl")
                        .args([
                            "-sS",
                            "-p",
                            "--max-time",
                            "60",
                            "-x",
                            &agent,
                            "-C",
                            "-",
                            "-o",
                        ])
                        .arg(&file)
                        .arg(&url)
                        .output()
                        .unwrap()
                }
            })
            .await
            .unwrap();
            assert!(
                resumed.status.success(),
                "the resume failed: {}",
                String::from_utf8_lossy(&resumed.stderr)
            );
            assert_eq!(
                sha(&std::fs::read(&file).unwrap()),
                sha(&body),
                "the resumed file differs"
            );
        }
    }
}
