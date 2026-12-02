// SPDX-License-Identifier: AGPL-3.0-or-later
//! One workspace's slow downloads leave another workspace's request alone (QA playbook 16, S3b
//! and the proxy's promise that a slow reader holds nothing else up): two workspaces on one
//! proxy, each with its own guest agent. In the first, real `curl` downloads a file larger than a
//! yamux window over a link that carries 128 KiB a second, and a second `curl` reads a file as
//! large over a fast link at 64 KiB a second (a reader that holds the stream's window full). In
//! the second workspace a request to a host nothing shapes takes what it takes alone, plus at
//! most the 5 s the promise allows.
//! The shaped link is a userspace shim (see `rig/link_shim.rs`), so no root and no namespace.
//!
//! Needs `curl`; without it the case says so and passes locally, and with `PUDDLE_REQUIRE_TOOLS`
//! set it fails instead.
#![cfg(target_os = "linux")]
#![expect(
    clippy::unwrap_used,
    clippy::print_stderr,
    reason = "helpers outside #[test] functions fail the test by panicking; a measurement goes to stderr"
)]

use std::net::{IpAddr, SocketAddr};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use puddle_e2e::lab::{WebAnswer, WebHost, WebOptions};
use puddle_proxy::testing::StaticResolver;
use puddle_upstream::{Config as DiscoveryConfig, Discovery, FakeOs, Hop, ProxyConfig};

use crate::rig::{LOCAL, LinkShim, Rig, allow, allow_in, basic, rig_with};

const NAME: &str = "lab.test";

/// More than the 16 MiB yamux window of a stream, so the download cannot sit whole in the session's buffers.
const BIG: usize = 24 * 1024 * 1024;
const SMALL: usize = 256 * 1024;
/// What the promise and the playbook allow another workspace's request to lose.
const ALLOWED_DELAY: Duration = Duration::from_secs(5);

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

/// A `curl` for `http://NAME:port/path` through the agent at `agent`, a tunnel the way a guest
/// tool opens one; `extra` goes before the URL.
fn curl(agent: SocketAddr, port: u16, path: &str, extra: &[&str]) -> Command {
    let mut command = Command::new("curl");
    command
        .args(["-sS", "-p", "--max-time", "300", "-o", "/dev/null"])
        .args(["-w", "%{http_code} %{size_download}"])
        .arg("-x")
        .arg(format!("http://{agent}"))
        .args(extra)
        .arg(format!("http://{NAME}:{port}{path}"))
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

/// How long a `curl` run to its end takes, and what it printed (`<status> <bytes>`).
async fn timed(mut command: Command) -> (Duration, String) {
    tokio::task::spawn_blocking(move || {
        let started = Instant::now();
        let out = command.output().unwrap();
        let took = started.elapsed();
        assert!(
            out.status.success(),
            "curl failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        (took, String::from_utf8_lossy(&out.stdout).into_owned())
    })
    .await
    .unwrap()
}

async fn rig() -> Rig {
    let os = FakeOs::new(ProxyConfig {
        pac_url: Some("http://pac.corp/proxy.pac".into()),
        ..ProxyConfig::default()
    });
    os.set_pac(|_| Ok(vec![Hop::Direct]));
    let discovery = Discovery::new(os, DiscoveryConfig::default());
    let resolver = StaticResolver::new().with(NAME, &[IpAddr::V4(LOCAL)]);
    let rig = rig_with(
        discovery,
        basic("lab", &puddle_types::fixture::password("lab")),
        resolver,
    )
    .await;
    allow(&rig.store, NAME);
    rig
}

/// Kills the slow downloads however the test ends.
struct Downloads(Vec<Child>);

impl Drop for Downloads {
    fn drop(&mut self) {
        for child in &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn slow_downloads_in_one_workspace_leave_a_fast_request_in_another_within_5_seconds() {
    if !curl_available() {
        return;
    }
    let origin = WebHost::start(
        &[NAME],
        WebOptions {
            responder: Some(Arc::new(|seen| {
                let path = seen.target.split('?').next().unwrap_or_default();
                let size = match path {
                    "/big" => BIG,
                    "/small" => SMALL,
                    _ => return None,
                };
                Some(WebAnswer {
                    status: 200,
                    content_type: "application/octet-stream",
                    body: vec![7_u8; size],
                })
            })),
            ..WebOptions::default()
        },
    )
    .await;
    // The thin link: the first workspace's way to the origin carries 128 KiB a second.
    let thin = LinkShim::start(origin.plain_addr());
    thin.rate(128 * 1024);
    let rig = rig().await;
    let other = rig.neighbour("other").await;
    allow_in(&rig.store, &other.workspace, NAME);

    // The other workspace's request alone: the baseline of the bar.
    let fast_port = origin.plain_addr().port();
    let (baseline, printed) = timed(curl(other.agent.local_addr(), fast_port, "/small", &[])).await;
    assert_eq!(printed, format!("200 {SMALL}"));

    // Two slow downloads of 24 MiB in the first workspace: one over the thin link, one read at
    // 64 KiB a second over the fast one.
    let mut slow = Downloads(Vec::new());
    for (port, extra) in [
        (thin.addr().port(), &[][..]),
        (fast_port, &["--limit-rate", "64k"][..]),
    ] {
        let mut command = curl(rig.agent.local_addr(), port, "/big", extra);
        slow.0.push(command.spawn().unwrap());
    }
    // Both are going: the thin link carried bytes and the proxy has the two tunnels open.
    puddle_test_kit::eventually(
        "the slow downloads are under way",
        Duration::from_secs(30),
        || thin.carried().bytes_down > 256 * 1024,
    )
    .await;
    // A second of a reader that cannot keep up, so the window of its stream is full or filling.
    // flake-ok: a fixed stretch of slow reading; the check is the time the other request takes next.
    tokio::time::sleep(Duration::from_secs(5)).await;

    let (during, printed) = timed(curl(other.agent.local_addr(), fast_port, "/small", &[])).await;
    assert_eq!(printed, format!("200 {SMALL}"));
    eprintln!(
        "INFO perf other workspace's 256 KiB: alone {baseline:?}, beside two slow downloads {during:?} (limit: loopback and the proxy's tunnel set-up)"
    );
    // The slow downloads were still going when the request finished: it was not luck of timing.
    for child in &mut slow.0 {
        assert!(
            child.try_wait().unwrap().is_none(),
            "a slow download ended before the other workspace's request was measured"
        );
    }
    assert!(
        during <= baseline + ALLOWED_DELAY,
        "the other workspace's request took {during:?} beside slow downloads, {baseline:?} alone"
    );
}
