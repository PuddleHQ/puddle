// SPDX-License-Identifier: AGPL-3.0-or-later
//! The tools a developer runs all day, over a link that is slow, thin or lossy behind the proxy
//! (QA playbook 16, S2a, S2b and S10a). The real guest agent and proxy carry real `npm`, `pip`
//! and `git` (and the msb adapter's real image pull) to a lab host over a userspace link (see
//! `rig/link_shim.rs`), so no root and no namespace are needed.
//!
//! The bars:
//! - `npm ci` and `pip install` over a link with 600 ms of round trip and a held chunk in ten
//!   leave the same files as the same command run straight at the link, in at most twice its time
//!   plus a few seconds (the link, not a Puddle wait, sets the time);
//! - a `git clone` and a `git push` over a link thinner than the proxy's head, body-stall and
//!   keep-alive timeouts allow for a transfer that stood still, take longer than every one of those timeouts and still finish, so
//!   no timeout counts the whole transfer instead of the silence in it;
//! - an image pull over a thin, lossy link finishes with its download reported as growing,
//!   with no silence in the reports longer than the 60 s the playbook allows.
//!
//! `npm` needs `PUDDLE_REQUIRE_NODE` to be a failure when absent, `pip` and `git` need
//! `PUDDLE_REQUIRE_TOOLS`; without them the case says so and passes locally.
#![cfg(target_os = "linux")]
#![expect(
    clippy::unwrap_used,
    clippy::print_stderr,
    reason = "helpers outside #[test] functions fail the test by panicking; a measurement goes to stderr"
)]

use std::net::IpAddr;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use puddle_compute::{PullPhase, PullProgress, Runtime};
use puddle_e2e::lab::{
    GitHost, Versions, WebAnswer, WebHost, WebOptions, clean_git, git_available,
    pip_index_with_data,
};
use puddle_proxy::ProxyConfig;
use puddle_proxy::testing::StaticResolver;
use puddle_upstream::{Config as DiscoveryConfig, Discovery, FakeOs, Hop};
use sha2::{Digest, Sha256};

use crate::image_pull_resume::lab_behind_a_link;
use crate::lossy_links::{big_package, npm_available, npm_ci};
use crate::rig::{GitRig, LOCAL, LinkShim, NAME as GIT_NAME, Rig, allow, basic, rig_with};

const NAME: &str = "lab.test";

/// The package both tools fetch: this many bytes of data a link has to carry.
const PACKAGE_BYTES: usize = 256 * 1024;

/// How much longer than the same command straight at the link Puddle may make a run, as a factor
/// and an allowance for process start and the proxy's own set-up of a tunnel.
const FACTOR: u32 = 2;
const ALLOWANCE: Duration = Duration::from_secs(5);

fn sha(bytes: &[u8]) -> Vec<u8> {
    Sha256::digest(bytes).to_vec()
}

/// The proxy and agent over a direct route, with `NAME` allowed and resolving to this machine.
async fn rig() -> Rig {
    let os = FakeOs::new(puddle_upstream::ProxyConfig {
        pac_url: Some("http://pac.corp/proxy.pac".into()),
        ..puddle_upstream::ProxyConfig::default()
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

/// What one `pip install` printed and left behind.
struct PipRun {
    ok: bool,
    log: String,
    target: tempfile::TempDir,
}

/// Whether `pip` can run here; panics when `PUDDLE_REQUIRE_TOOLS` is set and it cannot.
fn pip_available() -> bool {
    let ok = Command::new("python3")
        .args(["-m", "pip", "--version"])
        .output()
        .is_ok_and(|o| o.status.success());
    assert!(
        ok || std::env::var_os("PUDDLE_REQUIRE_TOOLS").is_none(),
        "PUDDLE_REQUIRE_TOOLS is set but pip is not available"
    );
    if !ok {
        // skip-ok: the assert above already failed when PUDDLE_REQUIRE_TOOLS is set
        eprintln!("skipped: pip not available");
    }
    ok
}

/// Installs `probe-big` from the index at `host:port` into a fresh folder, through the HTTP proxy
/// `proxy` when given and straight to the host otherwise.
async fn pip_install(host: &str, port: u16, proxy: Option<&str>) -> PipRun {
    let target = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let mut command = Command::new("python3");
    command
        .args([
            "-m",
            "pip",
            "install",
            "--disable-pip-version-check",
            "--no-cache-dir",
            "--no-deps",
            "--retries",
            "0",
            "--timeout",
            "120",
        ])
        .arg("--target")
        .arg(target.path())
        .arg("--index-url")
        .arg(format!("http://{host}:{port}/simple/"))
        .args(["--trusted-host", host, "probe-big"])
        .env("HOME", home.path())
        .env("PIP_CONFIG_FILE", "/dev/null")
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .env_remove("http_proxy")
        .env_remove("HTTP_PROXY");
    if let Some(proxy) = proxy {
        command.args(["--proxy", proxy]);
    }
    let out = tokio::task::spawn_blocking(move || command.output().unwrap())
        .await
        .unwrap();
    drop(home);
    PipRun {
        ok: out.status.success(),
        log: format!(
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
        target,
    }
}

fn assert_no_puddle_gateway_error(tool: &str, log: &str) {
    for code in [" 502 ", " 504 ", "Bad Gateway", "Gateway Timeout"] {
        assert!(
            !log.contains(code),
            "{tool} printed a Puddle-made error ({code:?}):\n{log}"
        );
    }
}

fn assert_within_the_stated_factor(tool: &str, direct: Duration, through: Duration) {
    eprintln!(
        "INFO perf {tool}: straight at the link {direct:?}, through Puddle {through:?} (limit of both: the link's 300 ms per chunk and the held chunks)"
    );
    assert!(
        through <= direct * FACTOR + ALLOWANCE,
        "{tool} took {through:?} through Puddle against {direct:?} straight at the same link"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn npm_ci_and_pip_install_over_600_ms_of_round_trip_and_loss_leave_what_a_direct_run_leaves_in_the_stated_factor()
 {
    let (npm, pip) = (npm_available(), pip_available());
    if !npm && !pip {
        return;
    }
    let tarball = big_package(PACKAGE_BYTES);
    let npm_body = tarball.clone();
    let pip_for_name = pip_index_with_data(NAME, "probe-big", PACKAGE_BYTES);
    let pip_for_direct = pip_index_with_data("127.0.0.1", "probe-big", PACKAGE_BYTES);
    let registry = WebHost::start(
        &[NAME],
        WebOptions {
            responder: Some(Arc::new(move |seen| {
                let path = seen.target.split('?').next().unwrap_or_default();
                if path == "/probe-big/-/probe-big-1.0.0.tgz" {
                    return Some(WebAnswer {
                        status: 200,
                        content_type: "application/octet-stream",
                        body: npm_body.clone(),
                    });
                }
                pip_for_name(seen).or_else(|| pip_for_direct(seen))
            })),
            ..WebOptions::default()
        },
    )
    .await;
    let link = LinkShim::start(registry.plain_addr());
    // The numbers of the playbook: 300 ms each way (about 600 ms of round trip), and one chunk in
    // ten held a retransmission timeout, which is how a 2 % loss shows to a program above TCP.
    link.lossy(Duration::from_millis(300), 10, Duration::from_secs(1));
    let rig = rig().await;
    let agent = format!("http://{}", rig.agent.local_addr());
    let port = link.addr().port();

    if npm {
        let started = Instant::now();
        let direct = npm_ci("127.0.0.1", port, None).await;
        let direct_took = started.elapsed();
        assert!(
            direct.ok,
            "npm ci straight at the link failed:\n{}",
            direct.log
        );
        let started = Instant::now();
        let through = npm_ci(NAME, port, Some(&agent)).await;
        let through_took = started.elapsed();
        assert!(through.ok, "npm ci through Puddle failed:\n{}", through.log);
        assert_no_puddle_gateway_error("npm", &through.log);
        let file = |run: &crate::lossy_links::NpmRun| {
            std::fs::read(run.project.path().join("node_modules/probe-big/noise.bin")).unwrap()
        };
        assert_eq!(
            sha(&file(&through)),
            sha(&file(&direct)),
            "npm ci left other bytes through Puddle"
        );
        assert_within_the_stated_factor("npm ci", direct_took, through_took);
    }

    if pip {
        let started = Instant::now();
        let direct = pip_install("127.0.0.1", port, None).await;
        let direct_took = started.elapsed();
        assert!(
            direct.ok,
            "pip straight at the link failed:\n{}",
            direct.log
        );
        let started = Instant::now();
        let through = pip_install(NAME, port, Some(&agent)).await;
        let through_took = started.elapsed();
        assert!(through.ok, "pip through Puddle failed:\n{}", through.log);
        assert_no_puddle_gateway_error("pip", &through.log);
        let data =
            |run: &PipRun| std::fs::read(run.target.path().join("probe_big/data.bin")).unwrap();
        assert_eq!(data(&direct).len(), PACKAGE_BYTES);
        assert_eq!(
            sha(&data(&through)),
            sha(&data(&direct)),
            "pip left other bytes through Puddle"
        );
        assert_within_the_stated_factor("pip install", direct_took, through_took);
    }

    // The link did what the case says.
    let carried = link.carried();
    assert!(
        carried.bytes_down >= 2 * PACKAGE_BYTES as u64 && carried.stalled_chunks >= 1,
        "the link did not carry and hold what the case needs: {carried:?}"
    );
}

/// Bytes git cannot shrink, the same on every run; another `seed`, nothing in common with them
/// (git sends only what the forge lacks, and would delta a copy to nothing).
fn incompressible(len: usize, seed: u64) -> Vec<u8> {
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15 ^ seed;
    let mut out = Vec::with_capacity(len);
    while out.len() < len {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        out.extend_from_slice(&state.to_le_bytes());
    }
    out.truncate(len);
    out
}

async fn git_ok(rig: &GitRig, dir: &Path, args: &[&str]) -> String {
    let ran = rig.run(dir, args).await;
    assert!(ran.ok, "git {args:?}: {}", ran.stderr);
    ran.stdout
}

/// The commit `refs/heads/main` names in the forge's own repository.
fn forge_head(host: &GitHost) -> String {
    let mut command = clean_git(host.scratch());
    command
        .arg("--git-dir")
        .arg(host.repo_path("acme/web"))
        .args(["rev-parse", "refs/heads/main"]);
    let out = command.output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// The thinnest the link gets: a megabyte takes 16 s.
const THIN: u64 = 64 * 1024;
/// The proxy's time limits in this case: every one of them is shorter than either transfer, bar
/// the one for the forge's answer, which starts once the body is in the socket buffers (the link's
/// rate does not move it).
const SHORTENED: Duration = Duration::from_secs(3);

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_git_clone_and_push_over_a_thin_link_take_longer_than_every_proxy_timeout_and_finish() {
    if !git_available() {
        return;
    }
    let host = GitHost::start(GIT_NAME, Versions::Http1).await;
    let link = LinkShim::start(host.addr());
    let mut limits = ProxyConfig::default();
    limits.head_timeout = SHORTENED;
    limits.body_idle_timeout = SHORTENED;
    limits.keepalive_timeout = SHORTENED;
    let rig = GitRig::behind_with_limits(host, link.addr(), &limits).await;
    let url = format!("https://{GIT_NAME}/acme/web.git");

    // Seed the forge over the link at full speed: one megabyte nothing can compress.
    let seed = rig.work("seed");
    git_ok(&rig, &seed, &["clone", "-q", &url, "web"]).await;
    let seed = seed.join("web");
    let big = incompressible(1024 * 1024, 1);
    std::fs::write(seed.join("big.bin"), &big).unwrap();
    git_ok(&rig, &seed, &["add", "big.bin"]).await;
    git_ok(&rig, &seed, &["commit", "-q", "-m", "big"]).await;
    git_ok(&rig, &seed, &["push", "-q", "origin", "main"]).await;

    link.rate(THIN);

    let dir = rig.work("guest");
    let started = Instant::now();
    let clone = tokio::time::timeout(
        Duration::from_secs(180),
        rig.run(&dir, &["clone", "-q", &url, "web"]),
    )
    .await
    .expect("the clone over the thin link hung");
    let clone_took = started.elapsed();
    assert!(
        clone.ok,
        "the clone failed after {clone_took:?}: {}",
        clone.stderr
    );
    assert!(
        clone_took > SHORTENED * 3,
        "the link was not thin enough to outlast the timeouts: {clone_took:?}"
    );
    let clone_dir = dir.join("web");
    assert_eq!(
        sha(&std::fs::read(clone_dir.join("big.bin")).unwrap()),
        sha(&big),
        "the cloned file differs"
    );
    eprintln!("INFO perf clone of 1 MiB at {THIN} B/s: {clone_took:?} (limit: the link's rate)");

    // A push of its own: a megabyte up the same thin link.
    let more = incompressible(1024 * 1024, 2);
    std::fs::write(clone_dir.join("more.bin"), &more).unwrap();
    git_ok(&rig, &clone_dir, &["add", "more.bin"]).await;
    git_ok(&rig, &clone_dir, &["commit", "-q", "-m", "more"]).await;
    let started = Instant::now();
    let push = tokio::time::timeout(
        Duration::from_secs(180),
        rig.run(&clone_dir, &["push", "-q", "origin", "main"]),
    )
    .await
    .expect("the push over the thin link hung");
    let push_took = started.elapsed();
    assert!(
        push.ok,
        "the push failed after {push_took:?}: {}",
        push.stderr
    );
    assert!(
        push_took > SHORTENED * 3,
        "the push did not outlast the timeouts: {push_took:?}"
    );
    let local = git_ok(&rig, &clone_dir, &["rev-parse", "HEAD"]).await;
    assert_eq!(
        forge_head(&rig.host),
        local.trim(),
        "the forge lacks the push"
    );
    for text in [&clone.stderr, &push.stderr] {
        assert_no_puddle_gateway_error("git", text);
    }
    eprintln!("INFO perf push of 1 MiB at {THIN} B/s: {push_took:?} (limit: the link's rate)");
}

/// The longest the playbook lets a create sit with no text.
const SILENCE: Duration = Duration::from_secs(60);

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_image_pull_over_a_thin_lossy_link_reports_its_download_growing_and_finishes() {
    let lab = lab_behind_a_link().await;
    let link = lab.link.as_ref().unwrap();
    // Playbook 16 S10a's shape at a scale a test can wait for: a thin link with a held chunk in ten.
    link.rate(96 * 1024);
    link.lossy(Duration::from_millis(50), 10, Duration::from_millis(500));
    let seen: Mutex<Vec<(Instant, PullProgress)>> = Mutex::new(Vec::new());
    let report = |p: PullProgress| {
        seen.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((Instant::now(), p));
    };
    let started = Instant::now();
    let config = lab
        .runtime
        .pull_image_reporting(&lab.image, &report)
        .await
        .unwrap();
    let took = started.elapsed();
    assert_eq!(config.env_var("PUDDLE_LAB"), Some("resume"));
    let seen = seen.into_inner().unwrap_or_else(PoisonError::into_inner);
    let downloads: Vec<_> = seen
        .iter()
        .filter(|(_, p)| p.phase == PullPhase::Downloading)
        .collect();
    let (_, last) = downloads.last().expect("a download was reported");
    assert_eq!(Some(last.done), last.total, "{seen:?}");
    assert!(
        downloads.len() >= 3,
        "the download was reported {} times over {took:?}",
        downloads.len()
    );
    assert!(
        downloads.windows(2).all(|w| w[0].1.done <= w[1].1.done),
        "the count only grows"
    );
    // No silence: from the start to the first report and between every two reports (the last
    // report is the end of the pull, which `pull_image_reporting` returns right after).
    let mut previous = started;
    for (at, _) in &seen {
        assert!(
            at.duration_since(previous) < SILENCE,
            "no report for {:?}",
            at.duration_since(previous)
        );
        previous = *at;
    }
    assert!(
        took > Duration::from_secs(3),
        "the link was not thin: the pull took {took:?}"
    );
    eprintln!("INFO perf image pull over the thin lossy link {took:?} (limit: the link's rate)");
}
