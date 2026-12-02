// SPDX-License-Identifier: AGPL-3.0-or-later
//! A 300 MB object through the guest's way in, the proxy and the injector, with real `git` (and
//! real `git lfs`) in the guest's place and the real `git http-backend` as the forge: a plain push
//! with no LFS, and an LFS push and pull. Playbook 14 S4c and S5a.
//!
//! Needs `git`, and `git lfs` for the LFS test; without them the tests skip unless
//! `PUDDLE_REQUIRE_TOOLS` is set.
#![cfg(unix)]
#![expect(
    clippy::unwrap_used,
    clippy::print_stderr,
    reason = "helpers outside #[test] functions fail the test by panicking; a measurement goes to stderr"
)]
use crate::rig;

use std::path::Path;
use std::time::{Duration, Instant};

use puddle_e2e::lab::{Versions, clean_git, git_available};
use rig::{GitRig, NAME, PERSONAL, WORK};
use sha2::{Digest as _, Sha256};

const SIZE: usize = 300 * 1024 * 1024;
/// Playbook 14 S5a: a push that hangs over 10 minutes is a defect.
const LIMIT: Duration = Duration::from_secs(600);

/// `SIZE` bytes that neither git's zlib nor the transfer can shrink, the same on every run.
fn incompressible() -> Vec<u8> {
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut out = Vec::with_capacity(SIZE);
    while out.len() < SIZE {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        out.extend_from_slice(&state.to_le_bytes());
    }
    out.truncate(SIZE);
    out
}

fn hex(data: &[u8]) -> String {
    use std::fmt::Write as _;
    Sha256::digest(data)
        .iter()
        .fold(String::new(), |mut out, byte| {
            write!(out, "{byte:02x}").unwrap();
            out
        })
}

/// Megabytes per second of one `SIZE` transfer that began at `started`.
fn mb_per_s(started: Instant) -> f64 {
    f64::from(u32::try_from(SIZE / (1024 * 1024)).unwrap()) / started.elapsed().as_secs_f64()
}

fn basic(token: &str) -> String {
    use base64::Engine as _;
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{token}"))
    )
}

fn lfs_available() -> bool {
    let found = std::process::Command::new("git")
        .args(["lfs", "version"])
        .output()
        .is_ok_and(|out| out.status.success());
    assert!(
        found || std::env::var_os("PUDDLE_REQUIRE_TOOLS").is_none(),
        "PUDDLE_REQUIRE_TOOLS is set but git lfs is not installed"
    );
    if !found {
        // skip-ok: the assert above already failed when PUDDLE_REQUIRE_TOOLS is set
        eprintln!("skipped: git lfs not found");
    }
    found
}

fn head_of(host: &puddle_e2e::lab::GitHost, repo: &str) -> String {
    let mut command = clean_git(host.scratch());
    command
        .arg("--git-dir")
        .arg(host.repo_path(repo))
        .args(["rev-parse", "refs/heads/main"]);
    let out = command.output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// Clones `acme/web` into `dir/<name>` and returns the clone's path.
async fn clone(rig: &GitRig, dir: &Path, name: &str, env: &[(&str, &str)]) -> std::path::PathBuf {
    let url = format!("https://{NAME}/acme/web.git");
    let ran = rig.run_env(dir, &["clone", "-q", &url, name], env).await;
    assert!(ran.ok, "{}", ran.stderr);
    dir.join(name)
}

/// Nothing the guest holds is a token: its home folder (the clone's `.git` included) has no
/// copy of either identity's token.
fn assert_guest_holds_no_token(root: &Path) {
    for entry in std::fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            assert_guest_holds_no_token(&path);
        } else if std::fs::metadata(&path).unwrap().len() < 1024 * 1024 {
            let text = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned();
            assert!(
                !text.contains(WORK) && !text.contains(PERSONAL),
                "a token is in {}",
                path.display()
            );
        }
    }
}

/// The bytes the proxy logged as sent by the guest to the forge, over every connection.
async fn logged_bytes_up(rig: &GitRig) -> u64 {
    rig.records_where(|records| {
        records
            .iter()
            .any(|r| r["bytes_up"].as_u64().unwrap_or(0) > 0)
    })
    .await
    .iter()
    .map(|r| r["bytes_up"].as_u64().unwrap_or(0))
    .sum()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_300_mb_plain_push_reaches_the_forge_with_no_token_in_the_guest_and_its_size_in_activity()
{
    if !git_available() {
        return;
    }
    let rig = GitRig::new(Versions::Http1).await;
    let dir = rig.work("w");
    let clone = clone(&rig, &dir, "web", &[]).await;
    std::fs::write(clone.join("blob.bin"), incompressible()).unwrap();
    for args in [&["add", "blob.bin"][..], &["commit", "-q", "-m", "blob"]] {
        let ran = rig.run(&clone, args).await;
        assert!(ran.ok, "{args:?}: {}", ran.stderr);
    }
    let started = Instant::now();
    let ran = tokio::time::timeout(LIMIT, rig.run(&clone, &["push", "-q", "origin", "main"]))
        .await
        .expect("the 300 MB push hung over 10 minutes");
    assert!(ran.ok, "{}", ran.stderr);
    eprintln!(
        "INFO perf plain push {:.1} MB/s (limits: the test host's loopback, git's pack, the CGI's buffered body)",
        mb_per_s(started)
    );

    // The push finished and the forge has the object: not only the ref.
    let local = rig.run(&clone, &["rev-parse", "HEAD"]).await.stdout;
    assert_eq!(head_of(&rig.host, "acme/web"), local.trim());
    let blob = rig
        .run(&clone, &["rev-parse", "HEAD:blob.bin"])
        .await
        .stdout;
    let mut check = clean_git(rig.host.scratch());
    check
        .arg("--git-dir")
        .arg(rig.host.repo_path("acme/web"))
        .args(["cat-file", "-s", blob.trim()]);
    let out = check.output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        SIZE.to_string(),
        "the forge's repository holds the whole object: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // The forge saw one credential, the proxy's, and the guest holds none.
    for request in rig.host.seen() {
        assert_eq!(
            request.headers_named("authorization"),
            [basic(WORK)],
            "{} {}",
            request.method,
            request.target
        );
    }
    assert_guest_holds_no_token(rig.home.path());
    // Activity (the connection records) carries the byte count of the push.
    let up = logged_bytes_up(&rig).await;
    assert!(
        up >= SIZE as u64,
        "the records name {up} bytes sent, less than the {SIZE} pushed"
    );
    let audit = rig.audit_text();
    assert!(!audit.contains(WORK) && !audit.contains(PERSONAL));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_300_mb_lfs_object_pushes_and_pulls_back_identical_with_no_token_in_the_guest() {
    if !git_available() || !lfs_available() {
        return;
    }
    let rig = GitRig::new(Versions::Http1).await;
    let dir = rig.work("w");
    let clone = clone(&rig, &dir, "assets", &[("GIT_LFS_SKIP_SMUDGE", "1")]).await;
    let data = incompressible();
    let sha = hex(&data);
    std::fs::write(clone.join("big.psd"), &data).unwrap();
    drop(data);
    for args in [
        &["lfs", "install", "--local"][..],
        &["lfs", "track", "*.psd"],
        &["add", ".gitattributes", "big.psd"],
        &["commit", "-q", "-m", "asset"],
    ] {
        let ran = rig.run(&clone, args).await;
        assert!(ran.ok, "{args:?}: {}", ran.stderr);
    }
    let started = Instant::now();
    let ran = tokio::time::timeout(LIMIT, rig.run(&clone, &["push", "origin", "main"]))
        .await
        .expect("the 300 MB LFS push hung over 10 minutes");
    assert!(ran.ok, "{}", ran.stderr);
    eprintln!(
        "INFO perf lfs push {:.1} MB/s (limits: the test host's loopback, the fake forge's buffered body)",
        mb_per_s(started)
    );
    let stored = rig.host.lfs_object(&sha).expect("the forge has the object");
    assert_eq!(stored.len(), SIZE);
    drop(stored);

    // A fresh clone pulls the object and gets the same bytes.
    let second = clone_fresh(&rig, &dir).await;
    let started = Instant::now();
    let ran = tokio::time::timeout(LIMIT, rig.run(&second, &["lfs", "pull"]))
        .await
        .expect("the 300 MB LFS pull hung over 10 minutes");
    assert!(ran.ok, "{}", ran.stderr);
    eprintln!(
        "INFO perf lfs pull {:.1} MB/s (limits: the test host's loopback, the fake forge's buffered body)",
        mb_per_s(started)
    );
    let pulled = std::fs::read(second.join("big.psd")).unwrap();
    assert_eq!(hex(&pulled), sha);

    for request in rig.host.seen() {
        assert_eq!(
            request.headers_named("authorization"),
            [basic(WORK)],
            "{} {}",
            request.method,
            request.target
        );
    }
    assert_guest_holds_no_token(rig.home.path());
    let audit = rig.audit_text();
    assert!(!audit.contains(WORK) && !audit.contains(PERSONAL));
}

/// A second clone of the repository, with LFS set up in it and no object fetched yet.
async fn clone_fresh(rig: &GitRig, dir: &Path) -> std::path::PathBuf {
    let second = clone(rig, dir, "assets-2", &[("GIT_LFS_SKIP_SMUDGE", "1")]).await;
    let ran = rig.run(&second, &["lfs", "install", "--local"]).await;
    assert!(ran.ok, "{}", ran.stderr);
    second
}
