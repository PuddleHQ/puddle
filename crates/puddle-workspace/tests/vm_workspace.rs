// SPDX-License-Identifier: AGPL-3.0-or-later
//! The workspace lifecycle on real microVMs (K on Linux KVM, W on Windows WHP).
//!
//! - a clone through the route (guest git → `puddle-agent` → vsock route → Puddle's proxy → a
//!   local git server) survives stop, sandbox removal and a new sandbox on the same workspace;
//! - a VMM kill during commits, with the boot hook's `core.fsync=added`, leaves a repository
//!   that passes `git fsck --full`, 5 of 5 times;
//! - a VMM kill right after `Workspaces::clone_checkout` and `Workspaces::sync` keeps the
//!   clone;
//! - a VMM kill in the middle of commits leaves git locks; the next boot's
//!   `Workspaces::after_boot` clears them and `git commit` works again;
//! - a stop and a start keep each checkout's branch, stash, unpushed commits and edits, and the
//!   Repositories listing reads them back;
//! - `fstrim` on stop and "reclaim space" (in the running holder and in a maintenance sandbox)
//!   each return more than 80 % of a deleted 1 GiB to the host's disk image.
//!
//! Runs on the msb adapter over the VM harness's private msb home, with the static
//! `puddle-agent` from `PUDDLE_AGENT_BIN` (`ci/build-agent.sh`).
#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::print_stderr,
    clippy::panic,
    reason = "VM test: a failed step fails the test; measurements go to stderr"
)]

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use microsandbox::Sandbox as SdkSandbox;
use puddle_boot::{
    BootHook, BootPlan, Gate, GatedSandbox, GitIdentity, with_boot_mounts, write_assets,
};
use puddle_compute::{
    DiskSize, ExecOutput, ExecRequest, Runtime, Sandbox, SandboxSpec, VsockRoute,
};
use puddle_compute_msb::{MsbConfig, MsbRuntime};
use puddle_ipc::IpcRoot;
use puddle_proxy::testing::{AnyAddress, StaticPolicy, StaticResolver};
use puddle_proxy::{Proxy, Route};
use puddle_types::{
    GuestEnv, Host, ImageRef, MemoryMib, NullSink, SandboxName, SessionUser, WorkspaceId,
};
use puddle_vm_tests::{DEBIAN_DEVCONTAINER, Settings, VmEnv};
use puddle_workspace::{Layout, WorkspaceConfig, Workspaces};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

mod common;
use common::git_command;

/// The guest port Puddle routes; the agent's default target.
const ROUTE_PORT: u32 = 5000;
/// The agent's listener in the guest.
const GUEST_PROXY: &str = "http://127.0.0.1:3128";
const GIT_HOST: &str = "git.test";
const GIB: u64 = 1024 * 1024 * 1024;

async fn runtime() -> (MsbRuntime, Settings) {
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .try_init();
    let settings = Settings::from_lookup(|var| std::env::var(var).ok()).expect("VM test settings");
    let pair = settings.prepare().expect("msb runtime pair");
    let home = settings.home();
    let config = MsbConfig::new(&home, pair.msb, pair.libkrunfw, home.join("guest-share"))
        .with_runtime_log_level(settings.msb_log_level.clone())
        .with_keep_logs_dir(settings.kept_logs());
    (MsbRuntime::open(config).await.expect("open msb"), settings)
}

/// A run-prefixed name, used for the workspace and its sandbox.
fn names(settings: &Settings, tag: &str) -> (WorkspaceId, SandboxName) {
    let n = format!("{}-wsvol-{tag}", settings.prefix);
    (WorkspaceId::new(&n).unwrap(), SandboxName::new(&n).unwrap())
}

fn workspaces() -> Workspaces {
    Workspaces::new(WorkspaceConfig {
        maintenance_memory: MemoryMib::new(512).unwrap(),
        ..WorkspaceConfig::default()
    })
}

fn base_spec(name: &SandboxName) -> SandboxSpec {
    SandboxSpec::new(name.clone(), ImageRef::new(DEBIAN_DEVCONTAINER).unwrap())
        .with_memory(MemoryMib::new(1024).unwrap())
}

async fn sh<S: Sandbox>(sb: &S, script: &str) -> ExecOutput {
    sb.exec(
        ExecRequest::sh(script)
            .as_user("root")
            .with_timeout(Duration::from_secs(600)),
    )
    .await
    .expect("exec")
}

async fn sh_ok<S: Sandbox>(sb: &S, script: &str) -> String {
    let out = sh(sb, script).await;
    assert!(
        out.status.success(),
        "{script}: exit {}\n{}{}",
        out.status.code,
        out.stdout_text(),
        out.stderr_text()
    );
    out.stdout_text().trim_end().to_owned()
}

/// Boot-hook pieces for one sandbox: assets under the guest-share root, the agent copied there.
struct Boot {
    plan: BootPlan,
    hook: BootHook,
    gate: Gate,
    mounts: Vec<puddle_compute::FileMount>,
    agent: Option<PathBuf>,
}

impl Boot {
    async fn new(rt: &MsbRuntime, tag: &str, env: &GuestEnv, agent: bool) -> Self {
        let image = ImageRef::new(DEBIAN_DEVCONTAINER).unwrap();
        let config = rt.pull_image(&image).await.unwrap();
        let builder = BootPlan::builder(&config)
            .env(env)
            .git_identity(GitIdentity::new("VM Test", "vm@example.org").unwrap());
        let plan = if agent { builder } else { builder.no_agent() }
            .build()
            .unwrap();
        let dir = rt.config().guest_share.join(format!("wsvol-{tag}"));
        let mounts = write_assets(&dir).unwrap();
        // Mounted even for a plan that starts no agent: it is the merge tool for the Machine
        // settings.
        let agent = Some({
            let built = PathBuf::from(
                std::env::var_os("PUDDLE_AGENT_BIN")
                    .expect("PUDDLE_AGENT_BIN: the static puddle-agent (ci/build-agent.sh)"),
            );
            let copy = dir.join("puddle-agent");
            std::fs::copy(&built, &copy).expect("copy the agent into the guest-share root");
            copy
        });
        Self {
            plan,
            hook: BootHook::new(),
            gate: Gate::new(),
            mounts,
            agent,
        }
    }

    /// Creates `spec` with workspace `id` through the boot hook.
    async fn create(
        &self,
        rt: &MsbRuntime,
        w: &Workspaces,
        id: &WorkspaceId,
        spec: SandboxSpec,
    ) -> GatedSandbox<puddle_compute_msb::MsbSandbox> {
        let attachment = w
            .prepare(rt, id, &spec.name, Some(DiskSize::gib(2)))
            .await
            .unwrap();
        let spec = attachment.add_to(with_boot_mounts(
            spec,
            self.mounts.clone(),
            self.agent.as_deref(),
        ));
        match self.hook.create(rt, spec, &self.plan, &self.gate).await {
            Ok(sb) => {
                attachment.commit();
                w.after_boot(sb.ungated(), id, SessionUser::Root)
                    .await
                    .unwrap()
                    .unwrap();
                sb
            }
            Err(e) => {
                attachment.abort(rt).await.unwrap();
                panic!("create failed: {e}");
            }
        }
    }
}

/// A dumb-HTTP git server: serves files under `root`, ignores query strings.
async fn serve_files(root: PathBuf) -> SocketAddr {
    let listener = TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut conn, _)) = listener.accept().await {
            let root = root.clone();
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut buf = [0_u8; 4096];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match conn.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => head.extend_from_slice(buf.get(..n).unwrap_or_default()),
                    }
                }
                let text = String::from_utf8_lossy(&head);
                let target = text.split(' ').nth(1).unwrap_or("/");
                let path = target.split('?').next().unwrap_or("/");
                let file = (!path.split('/').any(|p| p == ".."))
                    .then(|| root.join(path.trim_start_matches('/')))
                    .filter(|f| f.is_file());
                let response = match file.and_then(|f| std::fs::read(f).ok()) {
                    Some(body) => {
                        let mut r = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        )
                        .into_bytes();
                        r.extend_from_slice(&body);
                        r
                    }
                    None => {
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_vec()
                    }
                };
                let _ = conn.write_all(&response).await;
                let _ = conn.shutdown().await;
            });
        }
    });
    addr
}

fn host_git(dir: &Path, args: &[&str]) {
    let out = git_command()
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "T")
        .env("GIT_AUTHOR_EMAIL", "t@example.org")
        .env("GIT_COMMITTER_NAME", "T")
        .env("GIT_COMMITTER_EMAIL", "t@example.org")
        .output()
        .expect("git on the host");
    assert!(
        out.status.success(),
        "host git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A bare repo `repo.git` with two commits under `root`, prepared for dumb HTTP. Returns the
/// head commit.
fn host_repo(root: &Path) -> String {
    let bare = root.join("repo.git");
    std::fs::create_dir_all(&bare).unwrap();
    host_git(&bare, &["init", "-q", "--bare", "-b", "main"]);
    let seed = root.join("seed");
    std::fs::create_dir_all(&seed).unwrap();
    host_git(&seed, &["init", "-q", "-b", "main"]);
    for (file, msg) in [("README.md", "first"), ("src.txt", "second")] {
        std::fs::write(seed.join(file), format!("{msg}\n")).unwrap();
        host_git(&seed, &["add", file]);
        host_git(&seed, &["commit", "-qm", msg]);
    }
    host_git(&seed, &["push", "-q", bare.to_str().unwrap(), "main"]);
    host_git(&bare, &["update-server-info"]);
    let out = git_command()
        .args(["rev-parse", "HEAD"])
        .current_dir(&seed)
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// Puddle's proxy on one route, allowing only the git host (resolved to loopback).
fn proxy_route(root: &IpcRoot, sandbox: &SandboxName) -> Route {
    let policy = Arc::new(StaticPolicy::new());
    policy.allow(&Host::parse_normalised(GIT_HOST).unwrap());
    let resolver = StaticResolver::new().with(GIT_HOST, &[IpAddr::V4(Ipv4Addr::LOCALHOST)]);
    let proxy = Arc::new(
        Proxy::new(policy, Arc::new(NullSink))
            .with_resolver(Arc::new(resolver))
            .with_address_check(Arc::new(AnyAddress)),
    );
    proxy.serve_route(root.listen().unwrap(), sandbox.workspace_id().unwrap())
}

fn proxy_env() -> GuestEnv {
    let mut env = GuestEnv::new();
    for var in ["http_proxy", "HTTP_PROXY", "https_proxy", "HTTPS_PROXY"] {
        env.set(var, GUEST_PROXY).unwrap();
    }
    env.set("GIT_TERMINAL_PROMPT", "0").unwrap();
    env
}

/// The volume root holds `.puddle`, so a clone into it fails; reports whether ext4 made a
/// `lost+found` there.
async fn volume_root_refuses_a_clone<S: Sandbox>(sb: &S, mount: &str, url: &str) {
    let root = sh_ok(sb, &format!("ls -A {mount}")).await;
    eprintln!(
        "volume root holds: {:?} (lost+found {})",
        root.lines().collect::<Vec<_>>(),
        if root.lines().any(|l| l == "lost+found") {
            "present"
        } else {
            "absent"
        }
    );
    assert!(root.lines().any(|l| l == ".puddle"), "volume root: {root}");
    let into_root = sh(sb, &format!("git clone -q {url} {mount}")).await;
    assert!(
        !into_root.status.success(),
        "a clone into the volume root worked"
    );
    assert!(
        into_root.stderr_text().contains("not an empty directory"),
        "{}",
        into_root.stderr_text()
    );
}

/// Clone through the route ⇒ stop ⇒ remove the sandbox ⇒ a new sandbox on the same workspace:
/// HEAD and an untracked marker are intact. Also: a clone into the volume root fails (it holds
/// `.puddle`; msb 0.7.7's ext4 has no `lost+found`, which the test reports), so the checkout goes
/// in a subdirectory. Ends with the delete check (in the running holder, then in a maintenance
/// sandbox) and the delete.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn vm_clone_through_the_route_survives_a_sandbox_rebuild() {
    let (rt, settings) = runtime().await;
    let rt = &rt;
    let (id, name) = names(&settings, "clone");
    let files = tempfile::tempdir().unwrap();
    let head = host_repo(files.path());
    let server = serve_files(files.path().to_path_buf()).await;
    let url = format!("http://{GIT_HOST}:{}/repo.git", server.port());
    let ipc = IpcRoot::new().unwrap();
    let route = proxy_route(&ipc, &name);
    let env = proxy_env();
    let boot = Boot::new(rt, "clone", &env, true).await;
    let spec = || {
        base_spec(&name)
            .with_env(&env)
            .with_route(VsockRoute::new(ROUTE_PORT, route.endpoint().path()))
    };
    let w = workspaces();
    let layout = Layout::new().unwrap();
    let mount = layout.mount().to_string();

    let sb = boot.create(rt, &w, &id, spec()).await;
    volume_root_refuses_a_clone(sb.ungated(), &mount, &url).await;

    let clone = layout
        .clone_request(&url, &repo_dir())
        .unwrap()
        .as_user("root");
    let checkout = layout.checkout(&repo_dir()).unwrap();
    let out = sb.ungated().exec(clone).await.unwrap();
    assert!(
        out.status.success(),
        "clone through the route: {}",
        out.stderr_text()
    );
    let dir = checkout.as_str();
    assert_eq!(
        sh_ok(sb.ungated(), &format!("git -C {dir} rev-parse HEAD")).await,
        head
    );
    sh_ok(
        sb.ungated(),
        &format!("echo kept > {dir}/marker.txt && git -C {dir} config core.fsync"),
    )
    .await;

    let report = w.stop(sb.ungated()).await.unwrap();
    assert!(report.trims[0].is_ok(), "trim on stop: {:?}", report.trims);
    drop(sb);
    rt.remove(&name).await.unwrap();
    w.sandbox_removed(&name);
    assert!(rt.volume(&id.volume_name()).await.unwrap().is_some());

    let again = boot.create(rt, &w, &id, spec()).await;
    assert_eq!(
        sh_ok(again.ungated(), &format!("git -C {dir} rev-parse HEAD")).await,
        head
    );
    assert_eq!(
        sh_ok(again.ungated(), &format!("cat {dir}/marker.txt")).await,
        "kept"
    );
    sh_ok(again.ungated(), &format!("git -C {dir} fsck --full")).await;

    // Delete: checked in the running holder, refused while it runs, checked again after stop.
    let report = w.check_delete(rt, &id).await.unwrap();
    eprintln!("{report}");
    assert_eq!(report.checked_in, name);
    assert_eq!(report.findings.repos.len(), 1);
    assert_eq!(
        report.findings.repos[0].uncommitted.items,
        ["?? marker.txt"]
    );
    assert!(report.findings.repos[0].unpushed.is_empty());
    assert!(w.delete(rt, &id, &report.confirm()).await.is_err());
    w.stop(again.ungated()).await.unwrap();
    drop(again);
    let deleted = w.delete(rt, &id, &report.confirm()).await.unwrap();
    assert_eq!(deleted.removed_sandbox, Some(name.clone()));
    assert!(rt.volume(&id.volume_name()).await.unwrap().is_none());
    assert!(
        rt.list()
            .await
            .unwrap()
            .iter()
            .all(|s| s.name != name.as_str())
    );
    route.shutdown().await;
}

/// The VM's process id, from msb's record.
async fn process_id_of(settings: &Settings, name: &SandboxName) -> u32 {
    let harness = VmEnv::new(settings.clone()).await.unwrap();
    let handle = harness
        .scope(Box::pin(SdkSandbox::get(name.as_str())))
        .await
        .unwrap();
    let pid = handle
        .local()
        .and_then(|l| l.pid)
        .expect("msb records the VM pid");
    u32::try_from(pid).unwrap()
}

fn kill_hard(pid: u32) {
    let status = if cfg!(windows) {
        std::process::Command::new("taskkill")
            .args(["/F", "/PID", &pid.to_string()])
            .status()
    } else {
        std::process::Command::new("kill")
            .args(["-9", &pid.to_string()])
            .status()
    };
    assert!(status.unwrap().success(), "killing VM process {pid}");
}

/// Polls every few milliseconds: a restart right after the status turns down must find the dying
/// runtime already gone, and a slow poll would hide a gap between the two.
async fn wait_down(rt: &MsbRuntime, name: &SandboxName) {
    puddle_test_kit::eventually_async(
        "the VM down after the kill",
        Duration::from_secs(60),
        || async {
            let status = rt
                .list()
                .await
                .unwrap()
                .into_iter()
                .find(|s| s.name == name.as_str())
                .map(|s| s.status);
            if status.is_some_and(puddle_types::WorkspaceStatus::is_down) {
                Ok(())
            } else {
                Err(format!("still {status:?}"))
            }
        },
    )
    .await;
}

/// Waits until the repo at `repo` has `target` commits; on a stall, fails with the leftover git
/// locks and the commit loop's log.
// flake-ok: when it runs out it reads a diagnosis from the VM (leftover git locks, the commit loop's
// log) that a kit panic cannot run, and its 120 s is over the kit's 100 s cap because a VM test runs
// under the vm profile (slow-timeout 120 s, six periods); it is bounded and its panic names the round.
async fn wait_for_commits<S: Sandbox>(sb: &S, repo: &str, round: usize, target: u64) {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let now = sh(sb, &format!("git -C {repo} rev-list --count HEAD")).await;
        if now.status.success()
            && now
                .stdout_text()
                .trim()
                .parse::<u64>()
                .is_ok_and(|n| n >= target)
        {
            return;
        }
        if Instant::now() >= deadline {
            let diag = sh(
                sb,
                &format!(
                    "cd {repo}; find .git -name '*.lock'; git status --short | head; \
                     tail -n 20 /tmp/commit-loop.log"
                ),
            )
            .await;
            panic!(
                "round {round}: the commit loop doesn't commit\n{}{}",
                diag.stdout_text(),
                diag.stderr_text()
            );
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// A VMM kill in the middle of a commit loop, five times: with `core.fsync=added` and `core.fsyncMethod=batch` (written by
/// the boot hook) the repository passes `git fsck --full` after every restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn vm_vmm_kill_during_commits_leaves_git_consistent() {
    const ROUNDS: usize = 5;
    let (rt, settings) = runtime().await;
    let rt = &rt;
    let (id, name) = names(&settings, "fsync");
    let boot = Boot::new(rt, "fsync", &GuestEnv::new(), false).await;
    let w = workspaces();
    let repo = Layout::new().unwrap().checkout(&repo_dir()).unwrap();
    let repo = repo.as_str();
    let mut sb = boot.create(rt, &w, &id, base_spec(&name)).await;
    assert_eq!(
        sh_ok(sb.ungated(), "git config --get core.fsync").await,
        "added"
    );
    assert_eq!(
        sh_ok(sb.ungated(), "git config --get core.fsyncMethod").await,
        "batch"
    );
    sh_ok(
        sb.ungated(),
        &format!("git init -q -b main {repo} && cd {repo} && echo 0 > f && git add f && git commit -qm c0 && sync"),
    )
    .await;
    let mut clean = 0;
    for round in 1..=ROUNDS {
        let count = |s: String| s.parse::<u64>().unwrap();
        let before = count(
            sh_ok(
                sb.ungated(),
                &format!("git -C {repo} rev-list --count HEAD"),
            )
            .await,
        );
        sh_ok(
            sb.ungated(),
            &format!(
                "cd {repo} && find .git -name '*.lock' -delete && setsid sh -c 'i=0; while :; do i=$((i+1)); \
                 echo $i > f$((i % 64)); git add -A && git commit -qm r{round}-$i; done' \
                 </dev/null >/tmp/commit-loop.log 2>&1 &"
            ),
        )
        .await;
        wait_for_commits(sb.ungated(), repo, round, before + 25).await;
        let pid = process_id_of(&settings, &name).await;
        kill_hard(pid);
        drop(sb);
        wait_down(rt, &name).await;
        sb = boot
            .hook
            .start(rt, &name, &boot.plan, &boot.gate)
            .await
            .expect("start after the kill");
        let fsck = sh(sb.ungated(), &format!("git -C {repo} fsck --full")).await;
        let head = sh(sb.ungated(), &format!("git -C {repo} log -1 --format=%s")).await;
        let ok = fsck.status.success() && head.status.success();
        eprintln!(
            "round {round}: fsck {} (exit {}), HEAD {:?}, {}",
            if ok { "clean" } else { "FAILED" },
            fsck.status.code,
            head.stdout_text().trim(),
            fsck.stderr_text().trim()
        );
        clean += usize::from(ok);
    }
    w.stop(sb.ungated()).await.unwrap();
    drop(sb);
    rt.remove(&name).await.unwrap();
    w.sandbox_removed(&name);
    rt.remove_volume(&id.volume_name()).await.unwrap();
    assert_eq!(
        clean, ROUNDS,
        "git fsck clean after {clean} of {ROUNDS} VMM kills"
    );
}

/// Bytes the host file system has allocated for `path` (a sparse disk image).
#[cfg(unix)]
fn allocated(path: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).unwrap().blocks() * 512
}

/// Bytes the host file system has allocated for `path` (a sparse disk image).
#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "GetCompressedFileSizeW is the only way to read a sparse file's allocated size"
)]
fn allocated(path: &Path) -> u64 {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetCompressedFileSizeW;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut high = 0_u32;
    // SAFETY: `wide` is a NUL-terminated UTF-16 path that outlives the call, and `high` is a
    // valid place for the high half of the size.
    let low = unsafe { GetCompressedFileSizeW(wide.as_ptr(), &raw mut high) };
    if low == u32::MAX {
        let e = std::io::Error::last_os_error();
        assert_eq!(e.raw_os_error(), Some(0), "GetCompressedFileSizeW: {e}");
    }
    (u64::from(high) << 32) | u64::from(low)
}

/// Writes 1 GiB of random data on the workspace, syncs, deletes it, syncs; returns the image's
/// allocation after the write.
async fn fill_and_delete<S: Sandbox>(sb: &S, mount: &str, image: &Path) -> u64 {
    sh_ok(
        sb,
        &format!("dd if=/dev/urandom of={mount}/big bs=1M count=1024 status=none && sync"),
    )
    .await;
    let full = allocated(image);
    sh_ok(sb, &format!("rm {mount}/big && sync")).await;
    full
}

#[expect(
    clippy::cast_precision_loss,
    reason = "GiB with two decimals for the log line"
)]
fn check_reclaimed(what: &str, full: u64, after: u64) {
    let reclaimed = full.saturating_sub(after);
    eprintln!(
        "{what}: image {:.2} GiB after the write, {:.2} GiB after the trim, {:.0} % of 1 GiB returned",
        full as f64 / GIB as f64,
        after as f64 / GIB as f64,
        reclaimed as f64 * 100.0 / GIB as f64
    );
    assert!(
        reclaimed * 10 > GIB * 8,
        "{what}: only {reclaimed} bytes of a deleted 1 GiB returned"
    );
}

/// Checks one trim: it succeeds and > 80 % of the deleted 1 GiB is back in the host image. msb
/// keeps `VIRTIO_BLK_F_DISCARD` on every host, including Linux's bounded writeback for raw disks,
/// so a refusal ("the discard operation is not supported") is a failure.
fn expect_trim(
    what: &str,
    trim: Result<puddle_workspace::TrimReport, puddle_workspace::WorkspaceError>,
    full: u64,
    image: &Path,
) {
    let report = trim.unwrap_or_else(|e| panic!("{what}: {e}"));
    eprintln!("{what}: {report:?}");
    check_reclaimed(what, full, allocated(image));
}

/// `fstrim` on stop, "reclaim space" in the running holder, and "reclaim space" of a stopped
/// workspace (maintenance sandbox) each return > 80 % of a deleted 1 GiB to the host image.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn vm_trim_returns_deleted_space_to_the_host_image() {
    let (rt, settings) = runtime().await;
    let rt = &rt;
    let (id, name) = names(&settings, "trim");
    let w = workspaces();
    let mount = Layout::new().unwrap().mount().to_string();
    let image = settings
        .home()
        .join("volumes")
        .join(id.volume_name().as_str())
        .join("disk.raw");

    // 1. fstrim on stop.
    let sb = w
        .create(rt, &id, base_spec(&name), Some(DiskSize::gib(4)))
        .await
        .unwrap();
    assert!(image.is_file(), "no disk image at {}", image.display());
    let full = fill_and_delete(&sb, &mount, &image).await;
    let report = w.stop(&sb).await.unwrap();
    drop(sb);
    let trim = report
        .trims
        .into_iter()
        .next()
        .expect("one workspace trimmed");
    expect_trim("fstrim on stop", trim, full, &image);

    // 2. reclaim space while the sandbox runs.
    let sb = rt.start(&name).await.unwrap();
    let full = fill_and_delete(&sb, &mount, &image).await;
    let trim = w.reclaim_space(rt, &id).await;
    expect_trim("reclaim space, running", trim, full, &image);

    // 3. reclaim space of a stopped workspace: a maintenance sandbox does it.
    let full = fill_and_delete(&sb, &mount, &image).await;
    sb.stop().await.unwrap();
    drop(sb);
    let trim = w.reclaim_space(rt, &id).await;
    expect_trim("reclaim space, stopped", trim, full, &image);
    assert!(
        rt.list()
            .await
            .unwrap()
            .iter()
            .all(|s| !puddle_workspace::is_maintenance_name(&s.name)),
        "the maintenance sandbox is gone"
    );

    rt.remove(&name).await.unwrap();
    w.sandbox_removed(&name);
    rt.remove_volume(&id.volume_name()).await.unwrap();
}

/// The stop-time `fstrim -a` also reaches the root disk: 512 MiB written to `/` (an overlay whose
/// upper layer is the sandbox's `upper.ext4`) and deleted come back to the host image. `fstrim /`
/// itself is refused by overlayfs; the fork exposes the upper layer at `/.msb/rootfs/upperfs`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn vm_trim_returns_deleted_root_disk_space_to_the_host_image() {
    let (rt, settings) = runtime().await;
    let rt = &rt;
    let (_, name) = names(&settings, "roottrim");
    let image = settings
        .home()
        .join("sandboxes")
        .join(name.as_str())
        .join("upper.ext4");
    let sb = rt
        .create(base_spec(&name))
        .await
        .unwrap_or_else(|e| panic!("create: {e}"));
    assert!(image.is_file(), "no root disk image at {}", image.display());
    sh_ok(
        &sb,
        "dd if=/dev/urandom of=/root-trim-big bs=1M count=512 status=none && sync",
    )
    .await;
    let full = allocated(&image);
    sh_ok(&sb, "rm /root-trim-big && sync").await;
    let out = sh(&sb, "fstrim -a -v").await;
    eprintln!("fstrim -a: {}{}", out.stdout_text(), out.stderr_text());
    let after = allocated(&image);
    let reclaimed = full.saturating_sub(after);
    eprintln!("root disk: {full} bytes after the write, {after} after the trim");
    assert!(
        reclaimed * 10 > 512 * 1024 * 1024 * 8,
        "only {reclaimed} bytes of a deleted 512 MiB returned from the root disk (fstrim exit {})",
        out.status.code
    );
    sb.stop().await.unwrap();
    drop(sb);
    rt.remove(&name).await.unwrap();
}

/// A volume no sandbox holds (its sandbox removed, as when the workspace list lost its entry)
/// still gives up its checkouts: a maintenance sandbox reads the repository the guest made, with
/// its remote and branch, and leaves the volume as it found it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn vm_restore_reads_checkouts_of_an_unheld_volume() {
    let (rt, settings) = runtime().await;
    let rt = &rt;
    let (id, name) = names(&settings, "orphan");
    let w = workspaces();
    let layout = Layout::new().unwrap();
    let repo = layout.checkout(&repo_dir()).unwrap();

    let sb = w
        .create(rt, &id, base_spec(&name), Some(DiskSize::gib(2)))
        .await
        .unwrap();
    sh_ok(
        &sb,
        &format!(
            "set -e; git init -q -b main '{repo}'; cd '{repo}'; \
             git config user.email vm@example.org; git config user.name 'VM Test'; \
             echo hi > note.txt; git add note.txt; git commit -q -m first; \
             git remote add origin https://example.test/team/lab.git"
        ),
    )
    .await;
    w.stop(&sb).await.unwrap();
    drop(sb);
    rt.remove(&name).await.unwrap();
    w.sandbox_removed(&name);

    let list = w.list_checkouts_of_unheld_volume(rt, &id).await.unwrap();
    assert_eq!(list.checkouts.len(), 1, "{list:?}");
    let found = &list.checkouts[0];
    assert_eq!(found.dir, "repo");
    assert_eq!(
        found.remote_url.as_deref(),
        Some("https://example.test/team/lab.git")
    );
    assert_eq!(found.branch.as_deref(), Some("main"));
    assert!(!found.dirty, "{found:?}");
    assert!(
        rt.list()
            .await
            .unwrap()
            .iter()
            .all(|s| !puddle_workspace::is_maintenance_name(&s.name)),
        "the maintenance sandbox is gone"
    );

    // The volume is untouched: a second read gives the same answer.
    let again = w.list_checkouts_of_unheld_volume(rt, &id).await.unwrap();
    assert_eq!(again, list);
    rt.remove_volume(&id.volume_name()).await.unwrap();
}

/// The root-disk figures msb's listing gives for `name`.
async fn root_disk_of(rt: &MsbRuntime, name: &SandboxName) -> puddle_compute::RootDiskUse {
    rt.list()
        .await
        .unwrap()
        .into_iter()
        .find(|s| s.name == name.as_str())
        .and_then(|s| s.root_disk)
        .unwrap_or_else(|| panic!("no root disk figures for {name}"))
}

/// The host reads the root disk's figures from the sandbox listing: the image's capacity as the
/// size and what the image takes on the host as the use, which grows with what the guest writes
/// and stays far below the 95 % warning on a mostly empty disk.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn vm_root_disk_use_follows_what_the_guest_writes() {
    let (rt, settings) = runtime().await;
    let rt = &rt;
    let (_, name) = names(&settings, "rootuse");
    let sb = rt
        .create(base_spec(&name))
        .await
        .unwrap_or_else(|e| panic!("create: {e}"));
    let before = root_disk_of(rt, &name).await;
    assert!(before.size.as_mib() > 0, "the root disk has a size");
    assert!(before.used <= before.size, "the use never exceeds the size");

    sh_ok(
        &sb,
        "dd if=/dev/urandom of=/root-use-big bs=1M count=512 status=none && sync",
    )
    .await;
    let after = root_disk_of(rt, &name).await;
    assert_eq!(
        after.size, before.size,
        "writing does not change the capacity"
    );
    let grew = after.used.as_mib().saturating_sub(before.used.as_mib());
    assert!(
        grew * 10 >= 512 * 8,
        "the use grew by {grew} MiB for 512 MiB written ({} -> {})",
        before.used,
        after.used
    );
    let percent = puddle_settings::DiskWarningPercent::default();
    assert!(
        !percent.reached(
            u64::from(after.used.as_mib()),
            u64::from(after.size.as_mib())
        ),
        "a disk with 512 MiB written is not at the default warning ({} of {})",
        after.used,
        after.size
    );
    assert!(
        percent.reached(
            u64::from(after.size.as_mib()),
            u64::from(after.size.as_mib())
        ),
        "a full disk is at the default warning"
    );

    sb.stop().await.unwrap();
    drop(sb);
    rt.remove(&name).await.unwrap();
}

/// The reset of a root disk, as the host does it for a stopped workspace (`reset_root_disk_work`):
/// the sandbox is removed, its root disk goes with it and the volume stays; the next start makes a
/// fresh root disk from the image and mounts the same volume with its files.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn vm_reset_root_disk_keeps_the_volume_and_makes_a_fresh_root_disk() {
    let (rt, settings) = runtime().await;
    let rt = &rt;
    let (id, name) = names(&settings, "reset");
    let w = workspaces();
    let mount = Layout::new().unwrap().mount().to_string();
    let upper = settings
        .home()
        .join("sandboxes")
        .join(name.as_str())
        .join("upper.ext4");

    // First life: one file on the volume, one on the root disk (a package installed to `/usr`
    // would sit there).
    let sb = w
        .create(rt, &id, base_spec(&name), Some(DiskSize::gib(1)))
        .await
        .unwrap();
    sh_ok(
        &sb,
        &format!(
            "echo kept > {mount}/volume-marker && echo lost > /root-disk-marker && \
             dd if=/dev/urandom of=/root-disk-big bs=1M count=256 status=none && sync"
        ),
    )
    .await;
    let full = root_disk_of(rt, &name).await;
    assert!(
        full.used.as_mib() >= 200,
        "root disk use before: {}",
        full.used
    );
    w.stop(&sb).await.unwrap();
    drop(sb);

    // The reset: remove the sandbox and nothing else.
    rt.remove(&name).await.unwrap();
    w.sandbox_removed(&name);
    assert!(!upper.exists(), "the root disk image went with the sandbox");
    assert!(
        rt.volume(&id.volume_name()).await.unwrap().is_some(),
        "the volume stays after the reset"
    );

    // The next start: a new sandbox on the same volume.
    let attachment = w.prepare_existing(rt, &id, &name).await.unwrap();
    let sb = rt
        .create(attachment.add_to(base_spec(&name)))
        .await
        .unwrap();
    attachment.commit();
    let seen = sh_ok(
        &sb,
        &format!(
            "cat {mount}/volume-marker; test ! -e /root-disk-marker && echo root-clean; \
             test ! -e /root-disk-big && echo big-gone"
        ),
    )
    .await;
    assert_eq!(seen, "kept\nroot-clean\nbig-gone", "after the reset");
    let fresh = root_disk_of(rt, &name).await;
    eprintln!(
        "root disk use: {} before the reset, {} after",
        full.used, fresh.used
    );
    assert!(
        fresh.used.as_mib() < full.used.as_mib() / 2,
        "a fresh root disk takes less than the used one ({} against {})",
        fresh.used,
        full.used
    );

    sb.stop().await.unwrap();
    drop(sb);
    rt.remove(&name).await.unwrap();
    w.sandbox_removed(&name);
    rt.remove_volume(&id.volume_name()).await.unwrap();
}

/// Kills the VM of `name` hard, waits until msb sees it down, and starts it again through the
/// boot hook.
async fn kill_and_restart(
    rt: &MsbRuntime,
    settings: &Settings,
    boot: &Boot,
    name: &SandboxName,
    sb: GatedSandbox<puddle_compute_msb::MsbSandbox>,
) -> GatedSandbox<puddle_compute_msb::MsbSandbox> {
    let pid = process_id_of(settings, name).await;
    kill_hard(pid);
    drop(sb);
    wait_down(rt, name).await;
    boot.hook
        .start(rt, name, &boot.plan, &boot.gate)
        .await
        .expect("start after the kill")
}

/// A VMM kill right after a clone: the checkout survives when it went through
/// `Workspaces::clone_checkout` and then `Workspaces::sync`. A control clone without the sync is killed
/// first and only reported: whether it survives is up to the guest's writeback timing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn vm_kill_right_after_a_synced_clone_keeps_the_repo() {
    let (rt, settings) = runtime().await;
    let rt = &rt;
    let (id, name) = names(&settings, "clonekill");
    let files = tempfile::tempdir().unwrap();
    let head = host_repo(files.path());
    let server = serve_files(files.path().to_path_buf()).await;
    let url = format!("http://{GIT_HOST}:{}/repo.git", server.port());
    let ipc = IpcRoot::new().unwrap();
    let route = proxy_route(&ipc, &name);
    let env = proxy_env();
    let boot = Boot::new(rt, "clonekill", &env, true).await;
    let w = workspaces();
    let layout = Layout::new().unwrap();
    let mount = layout.mount().to_string();
    let spec = base_spec(&name)
        .with_env(&env)
        .with_route(VsockRoute::new(ROUTE_PORT, route.endpoint().path()));
    let mut sb = boot.create(rt, &w, &id, spec).await;

    // Control: a plain clone, killed at once.
    let control = format!("{mount}/control");
    let out = sb
        .ungated()
        .exec(
            ExecRequest::new("git", ["clone", "-q", "--", url.as_str(), control.as_str()])
                .as_user("root"),
        )
        .await
        .unwrap();
    assert!(out.status.success(), "control clone: {}", out.stderr_text());
    sb = kill_and_restart(rt, &settings, &boot, &name, sb).await;
    let survived = sh(sb.ungated(), &format!("git -C {control} rev-parse HEAD")).await;
    eprintln!(
        "control (clone without sync, killed at once): {}",
        if survived.status.success() {
            "survived"
        } else {
            "LOST"
        }
    );
    w.after_boot(sb.ungated(), &id, SessionUser::Root)
        .await
        .unwrap()
        .unwrap();

    // The product path, five times: the clone and the sync after it return, the VM is killed
    // at once.
    let mut kept = 0;
    for round in 1..=5 {
        let checkout = format!("{mount}/repo");
        sh_ok(sb.ungated(), &format!("rm -rf {checkout} && sync")).await;
        let dir = w
            .clone_checkout(sb.ungated(), &id, &url, &repo_dir(), SessionUser::Root)
            .await
            .unwrap();
        w.sync(sb.ungated(), &id).await.unwrap();
        assert_eq!(dir.as_str(), checkout);
        sb = kill_and_restart(rt, &settings, &boot, &name, sb).await;
        let got = sh(sb.ungated(), &format!("git -C {checkout} rev-parse HEAD")).await;
        let fsck = sh(sb.ungated(), &format!("git -C {checkout} fsck --full")).await;
        let ok = got.status.success() && got.stdout_text().trim() == head && fsck.status.success();
        eprintln!(
            "round {round}: clone synced, killed at once: {} ({})",
            if ok { "repo intact" } else { "REPO LOST" },
            got.stderr_text().trim()
        );
        kept += usize::from(ok);
        w.after_boot(sb.ungated(), &id, SessionUser::Root)
            .await
            .unwrap()
            .unwrap();
    }
    w.stop(sb.ungated()).await.unwrap();
    drop(sb);
    rt.remove(&name).await.unwrap();
    w.sandbox_removed(&name);
    rt.remove_volume(&id.volume_name()).await.unwrap();
    route.shutdown().await;
    assert_eq!(
        kept, 5,
        "repo intact after {kept} of 5 kills right after a clone"
    );
}

/// A VMM kill in the middle of a commit loop leaves git locks (planted too, so the test doesn't
/// depend on timing); the next boot's `after_boot` removes them and `git commit` works.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn vm_kill_mid_commit_then_boot_clears_the_locks() {
    let (rt, settings) = runtime().await;
    let rt = &rt;
    let (id, name) = names(&settings, "locks");
    let boot = Boot::new(rt, "locks", &GuestEnv::new(), false).await;
    let w = workspaces();
    let repo = Layout::new().unwrap().checkout(&repo_dir()).unwrap();
    let repo = repo.as_str();
    let mut sb = boot.create(rt, &w, &id, base_spec(&name)).await;
    sh_ok(
        sb.ungated(),
        &format!("git init -q -b main {repo} && cd {repo} && echo 0 > f && git add f && git commit -qm c0 && sync"),
    )
    .await;
    sh_ok(
        sb.ungated(),
        &format!(
            "cd {repo} && setsid sh -c 'i=0; while [ ! -e /tmp/stop-loop ]; do i=$((i+1)); echo $i > f$((i % 64)); \
             git add -A && git commit -qm l-$i; done; touch /tmp/loop-done' </dev/null >/tmp/commit-loop.log 2>&1 &"
        ),
    )
    .await;
    wait_for_commits(sb.ungated(), repo, 1, 25).await;
    // A git still running would delete a lock planted while it holds the same one (seen on K and W).
    // The loop runs its git calls one after another, so once it has exited nothing is left to race.
    sh_ok(
        sb.ungated(),
        "touch /tmp/stop-loop; for _ in $(seq 1 300); do [ -e /tmp/loop-done ] && exit 0; sleep 0.1; done; \
         echo the commit loop did not stop >&2; exit 1",
    )
    .await;
    // The locks a killed git leaves.
    sh_ok(
        sb.ungated(),
        &format!(
            "cd {repo}/.git && touch index.lock HEAD.lock refs/heads/main.lock packed-refs.lock && sync"
        ),
    )
    .await;
    sb = kill_and_restart(rt, &settings, &boot, &name, sb).await;
    let before = sh_ok(
        sb.ungated(),
        &format!("find {repo}/.git -name '*.lock' | sort"),
    )
    .await;
    eprintln!("locks after the kill, before the boot step:\n{before}");
    assert!(
        before.lines().count() >= 4,
        "the kill left no locks: {before:?}"
    );
    let blocked = sh(
        sb.ungated(),
        &format!("git -C {repo} commit --allow-empty -qm blocked"),
    )
    .await;
    assert!(
        !blocked.status.success() && blocked.stderr_text().contains(".lock"),
        "git didn't refuse with the locks present: {}",
        blocked.stderr_text()
    );

    let report = w
        .after_boot(sb.ungated(), &id, SessionUser::Root)
        .await
        .unwrap()
        .unwrap();
    eprintln!("cleared: {report:?}");
    assert!(!report.skipped_busy);
    assert!(report.removed_count() >= 4, "{report:?}");
    let after = sh_ok(sb.ungated(), &format!("find {repo}/.git -name '*.lock'")).await;
    assert_eq!(after, "", "locks left after the boot step");
    sh_ok(sb.ungated(), &format!("cd {repo} && echo post > post.txt && git add -A && git commit -qm after-the-crash && git fsck --full")).await;
    assert_eq!(
        sh_ok(sb.ungated(), &format!("git -C {repo} log -1 --format=%s")).await,
        "after-the-crash"
    );
    w.stop(sb.ungated()).await.unwrap();
    drop(sb);
    rt.remove(&name).await.unwrap();
    w.sandbox_removed(&name);
    rt.remove_volume(&id.volume_name()).await.unwrap();
}

/// A power cut leaves `HEAD` and the index zero-filled (the renames reached the journal, the data
/// blocks did not). The boot step rewrites `HEAD` from `logs/HEAD` and rebuilds the index, and the
/// repository then passes `git fsck --full` and takes a commit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn vm_zero_filled_head_and_index_are_repaired_at_boot() {
    let (rt, settings) = runtime().await;
    let rt = &rt;
    let (id, name) = names(&settings, "gitfix");
    let boot = Boot::new(rt, "gitfix", &GuestEnv::new(), false).await;
    let w = workspaces();
    let repo = Layout::new().unwrap().checkout(&repo_dir()).unwrap();
    let repo = repo.as_str();
    let mut sb = boot.create(rt, &w, &id, base_spec(&name)).await;
    sh_ok(
        sb.ungated(),
        &format!(
            "git init -q -b main {repo} && cd {repo} && echo 0 > f && git add f && git commit -qm c0 \
             && git checkout -qb feature && echo 1 > g && git add g && git commit -qm c1 \
             && echo edit > f && head -c 24 /dev/zero > .git/HEAD && head -c 500 /dev/zero > .git/index \\
             && chown -R 1000:1000 {repo} && sync"
        ),
    )
    .await;
    // The repository belongs to another user than the root the boot step runs as.
    let safe = "export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=safe.directory GIT_CONFIG_VALUE_0='*';";
    let broken = sh(sb.ungated(), &format!("{safe} git -C {repo} status")).await;
    assert!(
        !broken.status.success() && broken.stderr_text().contains("not a git repository"),
        "git still works: {}",
        broken.stderr_text()
    );
    sb = kill_and_restart(rt, &settings, &boot, &name, sb).await;
    let report = w
        .after_boot(sb.ungated(), &id, SessionUser::Root)
        .await
        .unwrap()
        .unwrap();
    eprintln!("repaired: {report:?}");
    assert_eq!(report.repaired.len(), 2, "{report:?}");
    assert!(report.damaged.is_empty(), "{report:?}");
    assert_eq!(
        sh_ok(
            sb.ungated(),
            &format!("stat -c %u {repo}/.git/HEAD {repo}/.git/index")
        )
        .await,
        "1000\n1000",
        "the repaired files keep the repository's owner (read before the test's own git runs as root)"
    );
    sh_ok(
        sb.ungated(),
        &format!("{safe} cd {repo} && git fsck --full"),
    )
    .await;
    assert_eq!(
        sh_ok(
            sb.ungated(),
            &format!("{safe} git -C {repo} branch --show-current")
        )
        .await,
        "feature"
    );
    assert_eq!(
        sh_ok(
            sb.ungated(),
            &format!("{safe} git -C {repo} status --porcelain")
        )
        .await,
        " M f"
    );
    w.stop(sb.ungated()).await.unwrap();
    drop(sb);
    rt.remove(&name).await.unwrap();
    w.sandbox_removed(&name);
    rt.remove_volume(&id.volume_name()).await.unwrap();
}

/// What a developer reads before closing the laptop: status, stashes and the last commits of
/// one checkout.
async fn work_state<S: Sandbox>(sb: &S, mount: &str, dir: &str) -> String {
    sh_ok(
        sb,
        &format!(
            "cd '{mount}/{dir}' && git status -sb && echo '--stash' && git stash list && \
             echo '--log' && git log --oneline -3"
        ),
    )
    .await
}

/// The evening before: three checkouts, each with a different unfinished state.
async fn leave_unfinished_work<S: Sandbox>(sb: &S, mount: &str) {
    let init = |dir: &str| {
        format!(
            "set -e; cd '{mount}'; git init -q -b main {dir}; cd {dir}; \
             git config user.email vm@example.org; git config user.name 'VM Test'; \
             echo base > README.md; echo v1 > app.js; git add .; git commit -qm base; \
             git remote add origin https://example.test/acme/{dir}.git"
        )
    };
    sh_ok(
        sb,
        &format!(
            "{}; git switch -qc feature/rate-limit; echo edit >> README.md; git stash -q; \
             echo wip >> app.js; echo n > notes.txt",
            init("api")
        ),
    )
    .await;
    sh_ok(
        sb,
        &format!(
            "{}; git switch -qc feature/header; echo 1 > h1; git add h1; git commit -qm h1; \
             echo 2 > h2; git add h2; git commit -qm h2",
            init("web")
        ),
    )
    .await;
    sh_ok(
        sb,
        &format!(
            "{}; git checkout -q --detach HEAD; echo edit >> app.js",
            init("tools")
        ),
    )
    .await;
}

/// Stops the workspace's VM and starts it again through the boot hook.
async fn stop_and_start(
    rt: &MsbRuntime,
    w: &Workspaces,
    boot: &Boot,
    name: &SandboxName,
    sb: GatedSandbox<puddle_compute_msb::MsbSandbox>,
) -> GatedSandbox<puddle_compute_msb::MsbSandbox> {
    w.stop(sb.ungated()).await.unwrap();
    drop(sb);
    wait_down(rt, name).await;
    boot.hook
        .start(rt, name, &boot.plan, &boot.gate)
        .await
        .expect("start after the stop")
}

/// A stop and a start of the workspace keep a checkout's branch, stash, unpushed commits, edits
/// and untracked files byte for byte, and the listing the Repositories section reads (branch,
/// "changes", short commit) reports them after the start and after a branch switch and a second
/// stash.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn vm_work_state_survives_a_stop_and_start_and_is_listed_for_repositories() {
    let (rt, settings) = runtime().await;
    let rt = &rt;
    let (id, name) = names(&settings, "workstate");
    let boot = Boot::new(rt, "workstate", &GuestEnv::new(), false).await;
    let w = workspaces();
    let mount = Layout::new().unwrap().mount().to_string();
    let mut sb = boot.create(rt, &w, &id, base_spec(&name)).await;

    leave_unfinished_work(sb.ungated(), &mount).await;

    let mut evening = Vec::new();
    for dir in ["api", "web", "tools"] {
        evening.push(work_state(sb.ungated(), &mount, dir).await);
    }
    let mut heads_before = Vec::new();
    for dir in ["api", "web", "tools"] {
        heads_before.push(
            sh_ok(
                sb.ungated(),
                &format!("git -C '{mount}/{dir}' rev-parse -q --verify --short HEAD"),
            )
            .await,
        );
    }

    sb = stop_and_start(rt, &w, &boot, &name, sb).await;
    w.after_boot(sb.ungated(), &id, SessionUser::Root)
        .await
        .unwrap()
        .unwrap();

    for (dir, before) in ["api", "web", "tools"].into_iter().zip(&evening) {
        assert_eq!(
            &work_state(sb.ungated(), &mount, dir).await,
            before,
            "{dir}: status, stash and log after the start"
        );
    }
    // A Puddle that was restarted in between knows nothing of this workspace but the volume.
    let list = workspaces()
        .list_checkouts(sb.ungated(), &id)
        .await
        .unwrap();
    let found = |dir: &str| {
        list.checkouts
            .iter()
            .find(|c| c.dir == dir)
            .unwrap_or_else(|| panic!("{dir} not listed: {list:?}"))
    };
    assert_eq!(list.checkouts.len(), 3, "{list:?}");
    let (api, web, tools) = (found("api"), found("web"), found("tools"));
    assert_eq!(api.branch.as_deref(), Some("feature/rate-limit"));
    assert!(api.dirty, "{api:?}");
    assert_eq!(web.branch.as_deref(), Some("feature/header"));
    assert!(!web.dirty, "{web:?}");
    assert_eq!(tools.branch, None, "detached");
    assert!(tools.dirty, "{tools:?}");
    for (c, head) in [api, web, tools].into_iter().zip(&heads_before) {
        assert_eq!(c.head.as_deref(), Some(head.as_str()), "{c:?}");
        assert_eq!(c.unreadable, None, "{c:?}");
    }

    // Switch branches and stash again, stop, start: nothing of the other branch is lost.
    sh_ok(
        sb.ungated(),
        &format!(
            "set -e; cd '{mount}/api'; git stash pop -q; git add -A; git commit -qm work; \
             git switch -q main; git switch -qc feature/second; echo more >> app.js; git stash -q; \
             sync"
        ),
    )
    .await;
    let second = work_state(sb.ungated(), &mount, "api").await;
    sb = stop_and_start(rt, &w, &boot, &name, sb).await;
    assert_eq!(work_state(sb.ungated(), &mount, "api").await, second);
    let branches = sh_ok(
        sb.ungated(),
        &format!("git -C '{mount}/api' branch --format='%(refname:short)'"),
    )
    .await;
    assert_eq!(
        branches.lines().collect::<Vec<_>>(),
        ["feature/rate-limit", "feature/second", "main"]
    );
    assert_eq!(
        sh_ok(
            sb.ungated(),
            &format!("git -C '{mount}/api' log --format=%s feature/rate-limit -1")
        )
        .await,
        "work"
    );
    let api = w
        .list_checkouts(sb.ungated(), &id)
        .await
        .unwrap()
        .checkouts
        .into_iter()
        .find(|c| c.dir == "api")
        .unwrap();
    assert_eq!(api.branch.as_deref(), Some("feature/second"));
    assert!(!api.dirty, "the second stash took the edit: {api:?}");

    w.stop(sb.ungated()).await.unwrap();
    drop(sb);
    rt.remove(&name).await.unwrap();
    w.sandbox_removed(&name);
    rt.remove_volume(&id.volume_name()).await.unwrap();
}

/// The checkout the lab repository is cloned into.
fn repo_dir() -> puddle_types::CheckoutDir {
    puddle_types::CheckoutDir::new("repo").unwrap()
}
