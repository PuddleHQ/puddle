// SPDX-License-Identifier: AGPL-3.0-or-later
//! Desktop attach end to end on a real microVM (Linux KVM and Windows WHP): a real OpenSSH `ssh` logs in to a
//! workspace through the ssh config entry the host wrote, the bridge, the endpoint and the
//! runtime's own SSH server, with the login key the host made.
//!
//! This binary is its own `ProxyCommand`: the entry names it as the bridge program and it relays
//! as `puddle ssh-bridge` does when it is started with `ssh-bridge <endpoint>` (the real bridge
//! has its own tests against OpenSSH's `sshd -i`). It has no test harness for that reason, and
//! answers the runner's `--list` itself.
//!
//! What the hostile guest part shows: the login key's private half never reaches the guest and
//! the guest has no SSH daemon of its own; another key is refused by the runtime's server; a host
//! key a workspace had before it was rebuilt does not stop the next login; with the switch off
//! the name does not resolve and the old endpoint says so.
//!
//! The same login on an Alpine image (musl, no `sudo`, no SSH daemon installed) reaches a shell as
//! the session user: the server is the runtime's, so the image needs nothing for it.
#![expect(
    clippy::unwrap_used,
    reason = "a plain test program for a VM: a failed step fails the run; measurements go to stderr"
)]

use puddle_host_test_support::support;
use puddle_host_test_support::vm_support;

use std::process::ExitCode;

type Case = (&'static str, fn());

#[cfg(any(unix, windows))]
const CASES: &[Case] = &[
    (
        "vm_desktop_attach_logs_in_with_the_hosts_key_and_nothing_else",
        attach::logs_in_with_the_hosts_key_and_nothing_else,
    ),
    (
        "vm_desktop_attach_on_an_alpine_image_reaches_a_shell_as_the_session_user",
        attach::on_an_alpine_image_reaches_a_shell_as_the_session_user,
    ),
];

#[cfg(not(any(unix, windows)))]
const CASES: &[Case] = &[];

fn main() -> ExitCode {
    vm_support::run_cases(CASES)
}

#[cfg(any(unix, windows))]
#[expect(
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "a plain test program for a VM: a failed step fails the run"
)]
mod attach {
    use std::path::{Path, PathBuf};
    use std::process::Output;
    use std::sync::Arc;
    use std::time::Duration;

    use puddle_compute_msb::MsbRuntime;
    use puddle_host::{Host, HostOptions, VsCodeLauncher};
    use puddle_types::WorkspaceId;
    use serde_json::json;

    use crate::support::{Api, Events, ended, named_id_options};
    use crate::vm_support::{VmHost, guest, start_vm_host_config};

    const WAIT: Duration = Duration::from_secs(120);

    /// OpenSSH's own `ssh` and `ssh-keygen`. On Windows these are the ones Windows ships, not the
    /// copies that come with Git (`ssh_config.rs` pins the entry's form against the former).
    fn openssh(tool: &str) -> PathBuf {
        if cfg!(windows) {
            let root = std::env::var_os("SystemRoot").expect("SystemRoot is set");
            let path = PathBuf::from(root)
                .join("System32")
                .join("OpenSSH")
                .join(format!("{tool}.exe"));
            assert!(path.is_file(), "{} is not installed", path.display());
            path
        } else {
            PathBuf::from(tool)
        }
    }

    /// A path as an ssh option value: forward slashes, which every OpenSSH reads.
    fn option_path(path: &Path) -> String {
        path.display().to_string().replace('\\', "/")
    }

    /// A stand-in for VS Code's `code` command that writes its arguments one per line to `seen`.
    /// On Windows it is a `code.cmd`, the form the launcher runs there.
    fn stub_code(dir: &Path, seen: &Path) -> PathBuf {
        if cfg!(windows) {
            let bin = dir.join("code.cmd");
            std::fs::write(
                &bin,
                format!(
                    "@echo off\r\n>\"{0}\" echo %1\r\n>>\"{0}\" echo %2\r\n",
                    seen.display()
                ),
            )
            .unwrap();
            bin
        } else {
            let bin = dir.join("code");
            let text = format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n", seen.display());
            #[cfg(unix)]
            puddle_test_kit::write_executable(&bin, &text);
            #[cfg(not(unix))]
            std::fs::write(&bin, text).unwrap();
            bin
        }
    }

    /// Runs `ssh` with `args`, failing the test when it takes longer than [`WAIT`].
    async fn ssh(args: &[&str]) -> Output {
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        let run = tokio::task::spawn_blocking(move || {
            std::process::Command::new(openssh("ssh"))
                .args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=60"])
                .args(&args)
                .output()
                .expect("OpenSSH's ssh runs (a requirement of this test)")
        });
        tokio::time::timeout(WAIT, run)
            .await
            .expect("ssh finished in time")
            .unwrap()
    }

    fn text(out: &Output) -> String {
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    }

    fn keygen(path: &Path) -> String {
        let out = std::process::Command::new(openssh("ssh-keygen"))
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(path)
            .output()
            .expect("ssh-keygen runs");
        assert!(out.status.success(), "{}", text(&out));
        std::fs::read_to_string(path.with_extension("pub"))
            .unwrap()
            .trim()
            .to_owned()
    }

    pub(super) fn logs_in_with_the_hosts_key_and_nothing_else() {
        in_big_runtime(|| Box::pin(run()));
    }

    pub(super) fn on_an_alpine_image_reaches_a_shell_as_the_session_user() {
        in_big_runtime(|| Box::pin(run_alpine()));
    }

    /// The story is one large future, and a Windows main thread has 1 MiB of stack where Linux
    /// gives 8: it runs on a thread of its own with room.
    fn in_big_runtime(story: fn() -> std::pin::Pin<Box<dyn Future<Output = ()>>>) {
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(4)
                    .enable_all()
                    .build()
                    .unwrap()
                    .block_on(story());
            })
            .unwrap()
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    }

    /// The one booted VM and everything the phases share.
    struct Story {
        scratch: tempfile::TempDir,
        seen: PathBuf,
        empty_cfg: String,
        known_hosts: String,
        user_config: PathBuf,
        host: Host<MsbRuntime>,
        runtime: MsbRuntime,
        api: Api,
        events: Events,
        name: String,
        name_static: &'static str,
        workspace: WorkspaceId,
        sandbox: WorkspaceId,
        ssh_dir: PathBuf,
        config: PathBuf,
        alias: String,
        cfg: String,
    }

    impl Story {
        async fn direct(&self, on: bool) {
            let reply = self
                .api
                .put(
                    &format!("/api/settings/workspaces/{}", self.name),
                    &json!({"overrides": {"direct_ssh": on}}).to_string(),
                )
                .await;
            assert_eq!(reply.status, 200, "{}", reply.body);
        }

        async fn bare(&self, proxy: &str, identity: &Path) -> Output {
            ssh(&[
                "-F",
                &self.empty_cfg,
                "-o",
                proxy,
                "-o",
                &format!("IdentityFile={}", option_path(identity)),
                "-o",
                "IdentitiesOnly=yes",
                "-o",
                "IdentityAgent=none",
                "-o",
                &format!("UserKnownHostsFile={}", self.known_hosts),
                "-o",
                "StrictHostKeyChecking=no",
                "root@x",
                "true",
            ])
            .await
        }
    }

    /// Alpine has no `sudo` and no SSH daemon: the login still lands as `agent` in its home, the
    /// editor opens on the entry's host, and nothing listens on port 22 in the guest.
    async fn run_alpine() {
        let story = boot("dalp", Some("alpine:3")).await;
        story.direct(true).await;
        let login = ssh(&[
            "-F",
            &story.cfg,
            &story.alias,
            "id -un; echo \"$HOME\"; ! command -v sshd >/dev/null && echo no-sshd; echo from-the-guest",
        ])
        .await;
        assert!(login.status.success(), "{}", text(&login));
        let said = String::from_utf8_lossy(&login.stdout).into_owned();
        assert_eq!(
            said, "agent\n/home/agent\nno-sshd\nfrom-the-guest\n",
            "{said}"
        );
        phase_editor_opens(&story).await;
        phase_two_checkouts_open_the_volume_root(&story).await;
        phase_hostile_guest(&story).await;
        story.host.shutdown().await;
    }

    async fn run() {
        let mut story = boot("dattach", None).await;
        phase_off(&story).await;
        let first_endpoint = phase_on(&story).await;
        phase_editor_opens(&story).await;
        #[cfg(unix)]
        phase_link_drops(&story).await;
        phase_hostile_guest(&story).await;
        let other_pub = phase_other_key(&story, &first_endpoint).await;
        let second_endpoint =
            phase_stale_host_key_and_restart(&mut story, &other_pub, &first_endpoint).await;
        phase_off_again(&story, &second_endpoint).await;
        phase_user_config(&story);
        story.host.shutdown().await;
    }

    async fn boot(tag: &str, image: Option<&str>) -> Story {
        let scratch = tempfile::tempdir().unwrap();
        let seen = scratch.path().join("code-args");
        let bin = stub_code(scratch.path(), &seen);
        // `/dev/null` is not a path on Windows: an empty file stands in for the user's own config
        // and known hosts.
        let empty = scratch.path().join("empty");
        std::fs::write(&empty, "").unwrap();
        let empty_cfg = option_path(&empty);
        // ssh records the host key of `StrictHostKeyChecking=no` in its known-hosts file, so that
        // file must not also be the config file read again by the next call.
        let known_hosts = option_path(&scratch.path().join("bare_known_hosts"));
        let mut options: HostOptions = named_id_options();
        options.launcher = Arc::new(VsCodeLauncher::with_program(&bin));
        let user_config = scratch.path().join("home/.ssh/config");
        let uc = user_config.clone();
        let exe = std::env::current_exe().unwrap();
        let VmHost {
            host,
            runtime,
            settings,
            root,
            ..
        } = Box::pin(start_vm_host_config(tag, options, move |config| {
            config.ssh.bridge_program = Some(exe);
            config.ssh.user_config = Some(uc);
        }))
        .await;
        let name = format!("{}-{tag}", settings.prefix.as_str());
        let workspace = WorkspaceId::new(&name).unwrap();
        let sandbox = workspace.clone();
        let api = Api::new(host.url(), host.token());
        let mut events = api.events().await;
        let name_static: &'static str = Box::leak(name.clone().into_boxed_str());
        let reply = api
            .post(
                "/api/workspaces",
                &match image {
                    Some(image) => json!({"name": name, "repositories": [], "image": image, "memory_mib": 1024}),
                    None => json!({"name": name, "repositories": [], "memory_mib": 1024}),
                }
                .to_string(),
            )
            .await;
        assert_eq!(reply.status, 202, "{}", reply.body);
        let end = events
            .until(ended(name_static), Duration::from_secs(600))
            .await;
        assert_eq!(end["step"], "done", "{end}");

        let ssh_dir = root.join("ssh");
        let config = ssh_dir.join("config");
        let alias = format!("puddle-{name}");
        let cfg = config.to_str().unwrap().to_owned();
        Story {
            scratch,
            seen,
            empty_cfg,
            known_hosts,
            user_config,
            host,
            runtime,
            api,
            events,
            name,
            name_static,
            workspace,
            sandbox,
            ssh_dir,
            config,
            alias,
            cfg,
        }
    }

    /// Off: no endpoint and no entry yet (nothing of Puddle's exists), nothing for the name to resolve to.
    async fn phase_off(s: &Story) {
        assert!(
            s.host
                .workspaces()
                .ssh_endpoint(&s.workspace)
                .await
                .is_none()
        );
        // (No file of Puddle's exists yet, so nothing defines the name.)
        let off = ssh(&["-F", &s.empty_cfg, &s.alias, "true"]).await;
        assert!(!off.status.success());
        assert!(
            text(&off).contains("Could not resolve hostname"),
            "{}",
            text(&off)
        );
    }

    /// On: ssh logs in as the new workspace's session user, `agent`, who becomes root with sudo,
    /// through the entry, with Puddle's own file and through the user's file's include line.
    async fn phase_on(s: &Story) -> PathBuf {
        s.direct(true).await;
        let first_endpoint = s
            .host
            .workspaces()
            .ssh_endpoint(&s.workspace)
            .await
            .unwrap();
        let login = ssh(&[
            "-F",
            &s.cfg,
            &s.alias,
            "id -un; echo \"$HOME\"; sudo -n id -un; printenv USER; printenv LOGNAME; echo from-the-guest",
        ])
        .await;
        assert!(login.status.success(), "{}", text(&login));
        let said = String::from_utf8_lossy(&login.stdout).into_owned();
        assert!(
            said.starts_with("agent\n/home/agent\nroot\nagent\nagent\n")
                && said.contains("from-the-guest"),
            "{said}"
        );
        let uc = s.user_config.to_str().unwrap();
        let through_include = ssh(&["-F", uc, &s.alias, "hostname"]).await;
        assert!(
            through_include.status.success(),
            "{}",
            text(&through_include)
        );
        first_endpoint
    }

    /// The editor is opened on the entry's host.
    async fn phase_editor_opens(s: &Story) {
        let attach = s
            .api
            .post(
                &format!("/api/workspaces/{}/attach", s.name),
                &json!({"mode": "desktop"}).to_string(),
            )
            .await;
        assert_eq!(attach.json()["opened"], true, "{}", attach.body);
        let args = std::fs::read_to_string(&s.seen)
            .unwrap()
            .replace("\r\n", "\n");
        assert!(
            // The folder, on an image with git and on one without: the volume holds no checkout.
            args.starts_with("--folder-uri\nvscode-remote://ssh-remote+")
                && args.contains(&format!("+{}/workspace", s.alias)),
            "{args}"
        );
    }

    /// Two checkouts (on an image without git, Alpine here) open the volume root as a plain
    /// folder, and the attach writes no multi-root file.
    async fn phase_two_checkouts_open_the_volume_root(s: &Story) {
        let made = guest(
            &s.runtime,
            &s.sandbox,
            "! command -v git >/dev/null && mkdir -p /workspace/api/.git /workspace/web/.git && echo made",
        )
        .await;
        assert_eq!(made.trim(), "made", "{made}");
        let attach = s
            .api
            .post(
                &format!("/api/workspaces/{}/attach", s.name),
                &json!({"mode": "desktop"}).to_string(),
            )
            .await;
        assert_eq!(attach.json()["opened"], true, "{}", attach.body);
        let args = std::fs::read_to_string(&s.seen)
            .unwrap()
            .replace("\r\n", "\n");
        assert_eq!(
            args.lines().collect::<Vec<_>>(),
            [
                "--folder-uri",
                &format!("vscode-remote://ssh-remote+{}/workspace", s.alias)
            ],
            "{args}"
        );
        let files = guest(
            &s.runtime,
            &s.sandbox,
            "ls /workspace/.puddle/editor 2>/dev/null; echo done",
        )
        .await;
        assert_eq!(
            files.trim(),
            "done",
            "a multi-root file was written: {files}"
        );
    }

    /// Hostile guest: the private key is nowhere in the guest, and the guest has no SSH daemon.
    async fn phase_hostile_guest(s: &Story) {
        let found = guest(
            &s.runtime,
            &s.sandbox,
            "grep -rIl 'BEGIN OPENSSH PRIVATE' /root /etc /home /tmp /run /workspace /opt /var 2>/dev/null; echo done",
        )
        .await;
        assert_eq!(
            found.trim(),
            "done",
            "a private key is in the guest: {found}"
        );
        let listening = guest(&s.runtime, &s.sandbox, "cat /proc/net/tcp /proc/net/tcp6 2>/dev/null | awk 'NR>1 && $4==\"0A\" {print $2}'; echo done").await;
        assert!(
            !listening.contains(":0016"),
            "something listens on port 22 in the guest: {listening}"
        );
    }

    /// Another key is refused by the runtime's server; the host's own key is not. Returns the
    /// other key's public half.
    async fn phase_other_key(s: &Story, first_endpoint: &Path) -> String {
        let other = s.scratch.path().join("other");
        let other_pub = keygen(&other);
        // The entry's own form: the program and the endpoint each in quotes, nothing around both.
        let proxy = format!(
            "ProxyCommand=\"{}\" ssh-bridge \"{}\"",
            std::env::current_exe().unwrap().display(),
            first_endpoint.display()
        );
        let refused = s.bare(&proxy, &other).await;
        assert_eq!(refused.status.code(), Some(255), "{}", text(&refused));
        assert!(
            text(&refused).contains("Permission denied"),
            "{}",
            text(&refused)
        );
        let ours = s.bare(&proxy, &s.ssh_dir.join("login_ed25519")).await;
        assert!(ours.status.success(), "control: {}", text(&ours));
        other_pub
    }

    /// A host key left over from before the sandbox was made anew stops ssh until the host forgets
    /// it, which it does when the endpoint opens. Returns the endpoint after the restart.
    async fn phase_stale_host_key_and_restart(
        s: &mut Story,
        other_pub: &str,
        first_endpoint: &Path,
    ) -> PathBuf {
        let known = s.ssh_dir.join("known_hosts").join(&s.name);
        std::fs::write(&known, format!("{} {other_pub}\n", s.alias)).unwrap();
        let stale = ssh(&["-F", &s.cfg, &s.alias, "true"]).await;
        assert_eq!(stale.status.code(), Some(255), "control: {}", text(&stale));
        assert!(
            text(&stale).contains("HOST IDENTIFICATION HAS CHANGED"),
            "{}",
            text(&stale)
        );
        s.api
            .post(&format!("/api/workspaces/{}/stop", s.name), "")
            .await;
        s.events
            .until(ended(s.name_static), Duration::from_secs(120))
            .await;
        // The refused login and the host key refusal above end their sessions with no SSH
        // disconnect (msb's server calls that "early eof"); neither is a failure of direct SSH.
        assert!(
            !s.events
                .seen
                .iter()
                .any(|event| event["type"] == "workspace_ssh_failed"),
            "direct SSH reported a failure: {:?}",
            s.events.seen
        );
        let config_text = std::fs::read_to_string(&s.config).unwrap();
        assert!(
            config_text.contains("ssh-bridge --closed not-running"),
            "a stopped workspace has an entry that says it is not running: {config_text}"
        );
        let stopped = ssh(&["-F", &s.cfg, &s.alias, "true"]).await;
        assert!(!stopped.status.success());
        assert!(
            text(&stopped).contains("the workspace is not running"),
            "{}",
            text(&stopped)
        );
        s.api
            .post(&format!("/api/workspaces/{}/start", s.name), "")
            .await;
        s.events
            .until(ended(s.name_static), Duration::from_secs(300))
            .await;
        let second_endpoint = s
            .host
            .workspaces()
            .ssh_endpoint(&s.workspace)
            .await
            .unwrap();
        assert_ne!(first_endpoint, second_endpoint);
        let again = ssh(&["-F", &s.cfg, &s.alias, "echo again"]).await;
        assert!(again.status.success(), "{}", text(&again));
        second_endpoint
    }

    /// Off again: the entry stays but is closed and says why, and so does the endpoint's old name.
    async fn phase_off_again(s: &Story, second_endpoint: &Path) {
        s.direct(false).await;
        let config_text = std::fs::read_to_string(&s.config).unwrap();
        assert!(
            config_text.contains("ssh-bridge --closed direct-ssh-off"),
            "{config_text}"
        );
        let gone = ssh(&["-F", &s.cfg, &s.alias, "true"]).await;
        assert!(!gone.status.success());
        assert!(
            text(&gone).contains("direct SSH is off for this workspace"),
            "{}",
            text(&gone)
        );
        let old = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("ssh-bridge")
            .arg(second_endpoint)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert!(!old.status.success());
        assert!(
            String::from_utf8_lossy(&old.stderr).contains("direct SSH is off for it"),
            "{}",
            text(&old)
        );
        let refused = s
            .api
            .post(
                &format!("/api/workspaces/{}/attach", s.name),
                &json!({"mode": "desktop"}).to_string(),
            )
            .await;
        assert_eq!(refused.status, 409, "{}", refused.body);
    }

    /// The direct SSH session rides out a blackholed client link (QA playbook 16, S7b): the
    /// bridge, the one stretch of this path that is a link, stops relaying for 20 s and for 90 s
    /// (`SIGSTOP`, then `SIGCONT`: bytes neither pass nor are refused, as on a dropped route).
    /// Plain SSH stalls and resumes with no keepalive set; no tick of the session's output is lost
    /// or repeated and the workspace stays Running.
    #[cfg(unix)]
    async fn phase_link_drops(s: &Story) {
        for secs in [20_u64, 90] {
            ssh_session_rides_out(s, Duration::from_secs(secs)).await;
        }
        // The endpoint still takes a new login after both drops.
        let again = ssh(&["-F", &s.cfg, &s.alias, "echo after-the-drops"]).await;
        assert!(again.status.success(), "{}", text(&again));
        assert!(text(&again).contains("after-the-drops"), "{}", text(&again));
    }

    /// Every process below `pid`, children first.
    #[cfg(unix)]
    fn descendants(pid: u32) -> Vec<u32> {
        let out = std::process::Command::new("pgrep")
            .args(["-P", &pid.to_string()])
            .output()
            .expect("pgrep runs");
        let mut all = Vec::new();
        for child in String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .filter_map(|n| n.parse::<u32>().ok())
        {
            all.extend(descendants(child));
            all.push(child);
        }
        all
    }

    #[cfg(unix)]
    fn signal(name: &str, pids: &[u32]) {
        for pid in pids {
            let status = std::process::Command::new("kill")
                .args([name, &pid.to_string()])
                .status()
                .expect("kill runs");
            assert!(status.success(), "kill {name} {pid}");
        }
    }

    /// The next numbered line of the session, which must come within 60 s.
    #[cfg(unix)]
    async fn next_tick(ticks: &mut tokio::sync::mpsc::UnboundedReceiver<u64>) -> u64 {
        tokio::time::timeout(Duration::from_secs(60), ticks.recv())
            .await
            .expect("a tick within 60 s")
            .expect("ssh still prints")
    }

    /// One session that prints a numbered line a second; `hold` is how long its bridge is stopped.
    #[cfg(unix)]
    async fn ssh_session_rides_out(s: &Story, hold: Duration) {
        use std::io::BufRead as _;
        use std::process::Stdio;

        let mut child = std::process::Command::new(openssh("ssh"))
            .args([
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=60",
                "-F",
                &s.cfg,
            ])
            .arg(&s.alias)
            .arg("i=0; while :; do i=$((i+1)); echo tick-$i; sleep 1; done")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("ssh starts");
        let out = child.stdout.take().unwrap();
        let (tx, mut ticks) = tokio::sync::mpsc::unbounded_channel::<u64>();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                if let Some(n) = line.strip_prefix("tick-").and_then(|n| n.parse().ok()) {
                    let _ = tx.send(n);
                }
            }
        });
        for want in 1..=3 {
            assert_eq!(next_tick(&mut ticks).await, want);
        }

        let bridge = descendants(child.id());
        assert!(!bridge.is_empty(), "ssh has no ProxyCommand child");
        signal("-STOP", &bridge);
        // What was in flight before the stop still arrives; the window is long enough for it.
        let mut last = 3;
        puddle_test_kit::no_event_matching(
            "drain of in-flight ticks",
            Duration::from_secs(2),
            &mut ticks,
            |n| {
                last = n;
                None::<u64>
            },
        )
        .await;
        puddle_test_kit::no_event_for("output through a stopped bridge", hold, &mut ticks).await;
        assert!(
            child.try_wait().unwrap().is_none(),
            "ssh ended during the drop"
        );
        let status = s
            .api
            .get(&format!("/api/workspaces/{}", s.name))
            .await
            .json();
        assert_eq!(status["status"], "running", "{status}");

        signal("-CONT", &bridge);
        // The session resumes where it stood: the next number, none skipped.
        assert_eq!(
            next_tick(&mut ticks).await,
            last + 1,
            "the session lost or repeated output over a {} s drop",
            hold.as_secs()
        );
        assert!(
            child.try_wait().unwrap().is_none(),
            "ssh ended after the drop"
        );
        child.kill().unwrap();
        child.wait().unwrap();
    }

    /// The include line is in the user's file once, and nothing else is.
    fn phase_user_config(s: &Story) {
        let user = std::fs::read_to_string(&s.user_config).unwrap();
        assert_eq!(user.lines().count(), 1, "{user}");
        assert_eq!(user.matches("Include").count(), 1);
    }
}
