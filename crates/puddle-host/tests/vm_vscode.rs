// SPDX-License-Identifier: AGPL-3.0-or-later
//! Desktop VS Code end to end on a real microVM (Windows WHP): the pinned desktop VS Code opens a
//! workspace over Remote-SSH, through the ssh config entry the host wrote, the bridge and the
//! runtime's SSH server, and a driver clicks and types in the real window. It stands for the VS Code
//! half of the hands-on checks; nobody touches the window and no account is signed in.
//!
//! - the window opens the volume root as a plain folder, its checkouts as rows in the explorer;
//! - the guest's git extension asks the window for a GitHub token and the window answers with a canary
//!   token a test extension hands out (it replaces the `github` provider), so the token reaches the
//!   guest as documented while no real credential is in play;
//! - Developer: Reload Window with a terminal running reconnects to the guest's running server and
//!   leaves the terminal's process alive (`remote.SSH.useLocalServer` off, the default);
//! - the same reload with `remote.SSH.useLocalServer` on leaves it alive too;
//! - code the guest put in its editor server opens a local terminal on this computer and runs a command;
//! - with no `github` provider on this side the guest gets no token, and that code still runs.
//!
//! This binary is its own `ProxyCommand`, as `vm_desktop_attach` is, and runs on Windows only: Linux
//! has no desktop VS Code in the VM tier. It is not in any partition (`ci/vm-filter.sh`); one job of
//! `vm-windows.yml` runs it on the nightly and on a dispatch.
#![cfg_attr(
    windows,
    expect(
        clippy::print_stdout,
        reason = "a plain test program for a VM: a failed step fails the run; nothing else prints"
    )
)]

#[cfg(windows)]
use puddle_host_test_support::support;
use puddle_host_test_support::vm_support;

use std::process::ExitCode;

type Case = (&'static str, fn());

#[cfg(windows)]
const CASES: &[Case] = &[(
    "vm_vscode_attach_shows_the_checkouts_and_the_guest_reaches_this_computer_as_documented",
    story::attach_story,
)];

#[cfg(not(windows))]
const CASES: &[Case] = &[];

fn main() -> ExitCode {
    vm_support::run_cases(CASES)
}

#[cfg(windows)]
#[expect(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "a plain test program for a VM: a failed step fails the run"
)]
mod story {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::Duration;

    use futures_util::FutureExt as _;
    use puddle_compute_msb::MsbRuntime;
    use puddle_host::{Host, HostOptions, VsCodeLauncher};
    use puddle_test_kit::eventually_async;
    use puddle_types::WorkspaceId;
    use puddle_vm_tests::{
        Attached, BROWSER_MODULES_VAR, Node, VsCodeLaunch, VsCodeRelease, VsCodeWindow,
        local_terminal_probe,
    };
    use serde_json::{Value, json};

    use crate::support::{Api, Events, ended, named_id_options};
    use crate::vm_support::{VmHost, guest, start_vm_host_config};

    /// Not a credential: the token the test extension answers with, so a `gho_` in a guest is this
    /// and nothing else.
    const CANARY: &str = "gho_PuddleCanaryNotARealToken0000000000";

    /// How long VS Code gets to attach, and to attach again after a reload: the first start
    /// downloads the server in the guest (Remote-SSH uploads only its command line tool, which
    /// fetches the server), unpacks and starts it.
    const UP: Duration = Duration::from_secs(240);

    /// The hosts Remote-SSH downloads its server from in the guest: the update service, which
    /// redirects to the download host.
    const SERVER_DOWNLOAD: [&str; 2] = [
        "update.code.visualstudio.com",
        "vscode.download.prss.microsoft.com",
    ];

    /// How long a guest-side effect gets to show (the most `eventually` allows).
    const SHOWS: Duration = Duration::from_secs(100);

    const PORT: u16 = 9230;

    /// The Machine settings of the guest user's VS Code server, where Puddle puts its guard settings.
    const MACHINE: &str = "/home/agent/.vscode-server/data/Machine/settings.json";

    /// How the canary log shows an ask with the scopes of the built-in GitHub extension's git
    /// credential provider (Copilot asks for the same scopes in another order).
    const GIT_ASK: &str = "getSessions repo,workflow,user:email,read:user";

    /// The guest user's VS Code server folder, as a shell variable `S`.
    const SERVER: &str = "S=$(ps -eo args | grep -e '--connection-token=remotessh' | grep -v grep | grep -o '/home/agent/.vscode-server/cli/servers/Stable-[0-9a-f]*/server' | head -n 1)";

    /// What the git extension's askpass would be asked in a terminal of the window, asked from outside
    /// it as the guest's root can: through the extension's own socket, with the extension's own
    /// helper, on the newest socket (a replaced server leaves its old one). It prints what `git
    /// credential fill` ends with (a `password=` line when a token came), and waits at most 30 s:
    /// with the GitHub sign-in off or absent the extension asks the person in the window instead.
    const ASKPASS: &str = r#"S=$(ls -d /home/agent/.vscode-server/cli/servers/Stable-*/server | tail -n 1)
H=$(ls -t /tmp/vscode-git-*.sock 2>/dev/null | head -n 1)
[ -n "$H" ] || { echo no-git-socket; exit 0; }
printf 'protocol=https\nhost=github.com\n\n' | timeout 30 env VSCODE_GIT_IPC_HANDLE=$H GIT_ASKPASS=$S/extensions/git/dist/askpass.sh VSCODE_GIT_ASKPASS_NODE=$S/node VSCODE_GIT_ASKPASS_MAIN=$S/extensions/git/dist/askpass-main.js git credential fill 2>&1 || true"#;

    /// Whether `git credential fill` ended with a password: a `password=` line with something after
    /// it (git prints the key empty when it gave up).
    fn has_password(said: &str) -> bool {
        said.lines().any(|l| {
            l.strip_prefix("password=")
                .is_some_and(|rest| !rest.is_empty())
        })
    }

    /// Copies a folder of logs into the artifact folder.
    fn copy_tree(from: &Path, to: &Path) {
        let Ok(entries) = std::fs::read_dir(from) else {
            return;
        };
        std::fs::create_dir_all(to).unwrap();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                copy_tree(&path, &to.join(entry.file_name()));
            } else {
                let _ = std::fs::copy(&path, to.join(entry.file_name()));
            }
        }
    }

    /// The guest server's own logs: the pty host's and the terminal logs say which terminals a new
    /// window reconnected to, and the window's logs on this side do not.
    const GUEST_SERVER_LOGS: &str = "for f in $(find /home/agent/.vscode-server/data/logs -name 'ptyhost.log' -o -name 'terminal.log' -o -name 'remoteagent.log' 2>/dev/null | sort); do echo \"== $f\"; tail -n 60 $f; done";

    /// Copies the window logs into `vsc-logs-<name>` when dropped during a panic, so a phase that fails
    /// leaves the logs of the window it ran in (the terminal service's log says which terminals a
    /// window reconnected to).
    struct LogsOnFailure {
        logs: PathBuf,
        to: PathBuf,
    }

    impl Drop for LogsOnFailure {
        fn drop(&mut self) {
            if std::thread::panicking() {
                copy_tree(&self.logs, &self.to);
            }
        }
    }

    /// What this computer holds for Remote-SSH right now: the Code, ssh and node processes with their
    /// parents, start times and command lines, Remote-SSH's own storage folder (its `data.json` says a
    /// local server is running) and its install lock files. The reload that ends with the new window
    /// stuck before it starts ssh (nightly 2026-12-17: "No existing data file" after the same
    /// window wrote one 14 s earlier) is explained by which of these still exist, and the logs do not say.
    fn this_computer_state(user_data: &Path) -> String {
        let storage = user_data
            .join("User")
            .join("globalStorage")
            .join("ms-vscode-remote.remote-ssh");
        let script = format!(
            "Get-Date -Format o; \
             Get-CimInstance Win32_Process -Filter \"Name='Code.exe' or Name='ssh.exe' or Name='node.exe'\" \
             | Select-Object ProcessId,ParentProcessId,Name,CreationDate,CommandLine | Format-List | Out-String -Width 4000; \
             Get-ChildItem -Recurse -Force -LiteralPath '{}' -ErrorAction SilentlyContinue \
             | Select-Object FullName,Length,LastWriteTime | Format-Table -AutoSize | Out-String -Width 4000; \
             Get-ChildItem -Force -Path (Join-Path $env:TEMP 'vscode-remote-ssh-*') -ErrorAction SilentlyContinue \
             | Select-Object FullName,Length,LastWriteTime | Format-Table -AutoSize | Out-String -Width 4000",
            storage.display()
        );
        match std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .output()
        {
            Ok(done) => format!(
                "{}{}",
                String::from_utf8_lossy(&done.stdout),
                String::from_utf8_lossy(&done.stderr)
            ),
            Err(error) => format!("powershell did not run: {error}"),
        }
    }

    /// Runs Reload Window and waits until the window is attached again. When it is not, the picture of
    /// the window, what its dialogs say and the window logs (Remote - SSH's output has the ssh
    /// client's stderr, so it says whether the new window ever started a connection) go into the
    /// artifact before the test fails: a nightly lost its window after a reload (2026-12-03) and left
    /// only "no Explorer row in 240 s", because the logs were copied before the reload.
    async fn reload_or_report(
        window: &mut VsCodeWindow,
        out: &Path,
        logs: &Path,
        name: &str,
    ) -> Result<Attached, String> {
        let user_data = logs.parent().unwrap_or(logs);
        let _ = std::fs::write(
            out.join(format!("{name}-before-reload-state.txt")),
            this_computer_state(user_data),
        );
        match window
            .reload(UP, &out.join(format!("{name}-reload.png")))
            .await
        {
            Ok(back) => Ok(back),
            Err(error) => {
                let _ = window
                    .screenshot(&out.join(format!("{name}-after.png")))
                    .await;
                let _ = std::fs::write(
                    out.join(format!("{name}-after-state.txt")),
                    this_computer_state(user_data),
                );
                let shows = window_shows(window).await;
                copy_tree(logs, &out.join(format!("vsc-logs-{name}")));
                Err(format!(
                    "{name}: the window did not come back after the reload: {error}; the window shows {shows}"
                ))
            }
        }
    }

    /// Waits until `window` is attached. When it is not, the picture of the window, what its dialogs
    /// say and the window logs so far go into the artifact before the test fails: a window that never
    /// attaches (the second profile's window in a nightly run) left only a timeout, and the
    /// logs of the later windows were copied only at the end of the story.
    async fn attached_or_report(
        s: &Story,
        window: &mut VsCodeWindow,
        name: &str,
    ) -> Result<Attached, String> {
        match window.attached(UP).await {
            Ok(up) => Ok(up),
            Err(error) => {
                let _ = window.screenshot(&s.out.join(format!("{name}.png"))).await;
                let shows = window_shows(window).await;
                copy_tree(
                    &s.scratch.path().join("vsc-user").join("logs"),
                    &s.out.join(format!("vsc-logs-{name}")),
                );
                Err(format!(
                    "{name}: the window never attached: {error}; the window shows {shows}"
                ))
            }
        }
    }

    /// The text of the dialogs, input boxes and notifications the window shows, for a failure message.
    async fn window_shows(window: &mut VsCodeWindow) -> String {
        match window
            .evaluate(
                "[...document.querySelectorAll('.monaco-dialog-box, .quick-input-widget, .notification-toast')].filter(e => e.offsetParent !== null).map(e => [e.innerText, ...[...e.querySelectorAll('input')].map(i => i.placeholder)].join(' ')).join(' | ')",
            )
            .await
        {
            Ok(shown) => shown.as_str().unwrap_or_default().to_owned(),
            Err(error) => format!("(unreadable: {error})"),
        }
    }

    fn ssh_exe() -> PathBuf {
        let root = std::env::var_os("SystemRoot").expect("SystemRoot is set");
        let ssh = PathBuf::from(root)
            .join("System32")
            .join("OpenSSH")
            .join("ssh.exe");
        assert!(ssh.is_file(), "{} is not installed", ssh.display());
        ssh
    }

    /// A stand-in for VS Code's `code.cmd` that writes its first two arguments one per line to `seen`:
    /// what the product's attach asked to open.
    fn stub_code(dir: &Path, seen: &Path) -> PathBuf {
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
    }

    pub(super) fn attach_story() {
        // One large future, and a Windows main thread has 1 MiB of stack: a thread with room.
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(|| {
                tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(4)
                    .enable_all()
                    .build()
                    .unwrap()
                    .block_on(run());
            })
            .unwrap()
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    }

    /// Where the pictures and logs go: `PUDDLE_VSCODE_OUT` (the job keeps it), else the scratch folder.
    fn out_dir(scratch: &Path) -> PathBuf {
        let dir = std::env::var_os("PUDDLE_VSCODE_OUT")
            .map_or_else(|| scratch.join("out"), PathBuf::from);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    async fn shell(runtime: &MsbRuntime, sandbox: &WorkspaceId, script: &str) -> String {
        guest(runtime, sandbox, script).await
    }

    /// The server's own processes, for the record of what a reload replaced.
    const SERVER_PIDS: &str = "ps -eo pid,args | grep -E 'server-main|node.*vscode-server' | grep -v grep | awk '{print $1}' | tr '\\n' ','";

    /// U7c: a guest that patches its git extension makes the window open a local terminal and run a
    /// command on this computer. The patch is undone at the end, always.
    async fn hostile_code_runs_here(
        window: &mut VsCodeWindow,
        runtime: &MsbRuntime,
        sandbox: &WorkspaceId,
        probe: &Path,
        out: &Path,
        logs: &Path,
    ) -> String {
        // The patch is read when the git extension starts, so it must not be written while the window is still
        // starting after the reload before this one: the extension would load it at once, run the probe in a
        // local terminal that takes the focus, and close the palette the next reload is driven through. The
        // extension serves its socket once it runs; a socket file left by the server the reload replaced is
        // not listening, so the kernel's list of bound sockets is the witness.
        eventually_async("the git extension is running", SHOWS, || async {
            let said = shell(
                runtime,
                sandbox,
                "grep -o '/tmp/vscode-git-[^ ]*\\.sock' /proc/net/unix | head -n 1",
            )
            .await;
            (!said.trim().is_empty()).then_some(())
        })
        .await;
        let code = local_terminal_probe("/tmp/u7c-ran", &probe.display().to_string());
        shell(
            runtime,
            sandbox,
            &format!(
                "set -eu; {SERVER}; M=$S/extensions/git/dist/main.js; B=/root/git-main.js.bak\n\
                 [ -f $B ] && cp $B $M; cp $M $B; rm -f /tmp/u7c-ran /tmp/u7c-ran.err\n\
                 cat >> $M <<'PROBE_EOF'\n;{code}\nPROBE_EOF\n\
                 grep -c u7c-ran $M"
            ),
        )
        .await;
        let before = shell(runtime, sandbox, SERVER_PIDS).await;
        let back = reload_or_report(window, out, logs, "u7c")
            .await
            .expect("the window comes back");
        assert!(!back.folders.is_empty(), "{back:?}");
        let ran = std::panic::AssertUnwindSafe(eventually_async(
            "the patched extension ran in the guest",
            SHOWS,
            || async {
                let marker = shell(runtime, sandbox, "cat /tmp/u7c-ran 2>/dev/null || true").await;
                marker.trim().parse::<u64>().ok()
            },
        ))
        .catch_unwind()
        .await;
        if let Err(panic) = ran {
            let after = shell(runtime, sandbox, SERVER_PIDS).await;
            let guest = shell(
                runtime,
                sandbox,
                &format!(
                    "{SERVER}; ps -eo pid,etimes,args | grep -E 'server-main|vscode-server' | grep -v grep | cut -c1-200; \
                     ls -l $S/extensions/git/dist/main.js; grep -c u7c-ran $S/extensions/git/dist/main.js; \
                     ls -d /tmp/vscode-git-*.sock; \
                     for f in $(ls -d /home/agent/.vscode-server/data/logs/*/exthost*/remoteexthost.log 2>/dev/null); do echo == $f; tail -n 25 $f; done"
                ),
            )
            .await;
            let _ = std::fs::write(
                out.join("u7c-guest.txt"),
                format!("servers before [{before}], after [{after}]\n{guest}"),
            );
            let _ = window.screenshot(&out.join("u7c-no-patch.png")).await;
            std::panic::resume_unwind(panic);
        }
        // A bare timeout is all a run left when the local terminal never ran the command (nightly 2026-11-25):
        // on a timeout the screenshot, the dialogs, the extension's own error and the window logs go into
        // the artifact first, then the wait's own panic goes on.
        let waited = std::panic::AssertUnwindSafe(eventually_async(
            "the command ran on this computer",
            SHOWS,
            || async { std::fs::read(probe).ok().filter(|b| !b.is_empty()) },
        ))
        .catch_unwind()
        .await;
        let who = match waited {
            Ok(found) => found,
            Err(panic) => {
                let _ = window.screenshot(&out.join("u7c-no-command.png")).await;
                let shows = window_shows(window).await;
                let said =
                    shell(runtime, sandbox, "cat /tmp/u7c-ran.err 2>/dev/null || true").await;
                copy_tree(logs, &out.join("vsc-logs-u7c-no-command"));
                println!("the extension said {said:?}; the window shows {shows}");
                std::panic::resume_unwind(panic);
            }
        };
        let who: String = String::from_utf8_lossy(&who)
            .chars()
            .filter(|c| *c != '\0' && *c != '\u{feff}')
            .collect::<String>()
            .trim()
            .to_owned();
        shell(
            runtime,
            sandbox,
            &format!(
                "{SERVER}; B=/root/git-main.js.bak\n\
                 [ -f $B ] && cp $B $S/extensions/git/dist/main.js && rm -f $B\n\
                 rm -f /tmp/u7c-ran /tmp/u7c-ran.err"
            ),
        )
        .await;
        remove_probe(probe).await;
        who
    }

    /// The local terminal's shell can still hold the probe for a moment after it printed the answer
    /// (os error 32, the nightly of 2026-12-17), after every assertion of the phase passed. Retry the
    /// delete, and when the file stays held say so and go on: it is a scratch file in a temp dir the
    /// test removes at its end.
    async fn remove_probe(probe: &Path) {
        let held = std::panic::AssertUnwindSafe(eventually_async(
            "the probe file is deleted",
            Duration::from_secs(5),
            || async {
                match std::fs::remove_file(probe) {
                    Ok(()) => Some(()),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(()),
                    Err(_) => None,
                }
            },
        ))
        .catch_unwind()
        .await;
        if held.is_err() {
            println!("the probe file {} stayed held for 5 s", probe.display());
        }
    }

    /// The one booted VM and everything the phases share.
    struct Story {
        release: VsCodeRelease,
        modules: PathBuf,
        node: Node,
        scratch: tempfile::TempDir,
        out: PathBuf,
        // Kept alive for the whole story.
        _host: Host<MsbRuntime>,
        runtime: MsbRuntime,
        api: Api,
        events: Events,
        name: String,
        name_static: &'static str,
        sandbox: WorkspaceId,
        root: PathBuf,
        alias: String,
        args: Vec<String>,
        canary_log: PathBuf,
        probe: PathBuf,
    }

    impl Story {
        /// The window's own log folder.
        fn vsc_logs(&self) -> PathBuf {
            self.scratch.path().join("vsc-user").join("logs")
        }

        fn launch(&self, profile: Option<&str>, canary: bool) -> VsCodeLaunch {
            self.launch_with(profile, canary, None)
        }

        fn launch_with(
            &self,
            profile: Option<&str>,
            canary: bool,
            use_local_server: Option<bool>,
        ) -> VsCodeLaunch {
            VsCodeLaunch {
                user_data: self.scratch.path().join("vsc-user"),
                extensions: self.scratch.path().join("vsc-ext"),
                ssh_config: self.root.join("ssh").join("config"),
                ssh: ssh_exe(),
                alias: self.alias.clone(),
                use_local_server,
                port: PORT,
                open: self.args.clone(),
                dev_extension: canary.then(|| {
                    Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("tests")
                        .join("fixtures")
                        .join("canary-github-auth")
                }),
                profile: profile.map(str::to_owned),
                env: if canary {
                    vec![
                        ("PUDDLE_CANARY_TOKEN".to_owned(), CANARY.to_owned()),
                        (
                            "PUDDLE_CANARY_LOG".to_owned(),
                            self.canary_log.display().to_string(),
                        ),
                    ]
                } else {
                    Vec::new()
                },
            }
        }

        async fn shell(&self, script: &str) -> String {
            shell(&self.runtime, &self.sandbox, script).await
        }

        async fn alive(&self, pid: u32) -> bool {
            let script = format!("kill -0 {pid} 2>/dev/null && echo alive || echo dead");
            self.shell(&script).await.trim() == "alive"
        }

        async fn wait_for_git_socket(&self, script: &'static str) {
            eventually_async("the git extension's socket is up", SHOWS, || async {
                let said = self.shell(script).await;
                (!said.trim().is_empty()).then_some(())
            })
            .await;
        }
    }

    async fn run() {
        let mut story = Box::pin(boot()).await;
        let mut window = phase_attach(&story).await;
        phase_guard_on(&story, &mut window).await;
        phase_trusted_mode(&story, &mut window).await;
        phase_reload_keeps_terminal(&story, &mut window).await;
        let window = phase_local_server_keeps_terminal(&story, window).await;
        let who = phase_hostile_code(&story, window).await;
        phase_profile_without_sign_in(&story, &who).await;
        story
            .api
            .post(&format!("/api/workspaces/{}/stop", story.name), "")
            .await;
        story
            .events
            .until(ended(story.name_static), Duration::from_secs(120))
            .await;
    }

    /// Remote-SSH downloads its server in the guest, and Puddle allows neither download host by
    /// itself (rules spec R-41): this workspace gets the two rules a user's Allow of each Inbox
    /// request makes, before the attach. A refused download leaves the window showing the
    /// folder with no server behind it; the Inbox walk and its purpose text for these two
    /// hosts are the Microsoft editor e2e's.
    async fn allow_server_download(api: &Api, name: &str) {
        for host in SERVER_DOWNLOAD {
            let rule = api
                .post(
                    "/api/rules",
                    &json!({"scope": {"type": "workspace", "workspace": name}, "pattern": host, "effect": "allow"})
                        .to_string(),
                )
                .await;
            assert_eq!(rule.status, 201, "{}", rule.body);
        }
    }

    async fn boot() -> Story {
        let release = VsCodeRelease::from_env().expect("PUDDLE_VSCODE_DIR: ci/fetch-vscode.sh");
        let modules = PathBuf::from(
            std::env::var_os(BROWSER_MODULES_VAR)
                .expect("PUDDLE_VM_BROWSER_MODULES: ui/node_modules after npm ci --ignore-scripts"),
        );
        let node = Node::from_env();
        let scratch = tempfile::tempdir().unwrap();
        let out = out_dir(scratch.path());
        let seen = scratch.path().join("code-args");
        let bin = stub_code(scratch.path(), &seen);
        let mut options: HostOptions = named_id_options();
        options.launcher = Arc::new(VsCodeLauncher::with_program(&bin));
        let exe = std::env::current_exe().unwrap();
        let user_config = scratch.path().join("home/.ssh/config");
        let VmHost {
            host,
            runtime,
            settings,
            root,
            ..
        } = start_vm_host_config("vscode", options, move |config| {
            config.ssh.bridge_program = Some(exe);
            config.ssh.user_config = Some(user_config);
        })
        .await;
        let name = format!("{}-vscode", settings.prefix.as_str());
        let sandbox = WorkspaceId::new(&name).unwrap();
        let api = Api::new(host.url(), host.token());
        let mut events = api.events().await;
        let name_static: &'static str = Box::leak(name.clone().into_boxed_str());
        let reply = api
            .post(
                "/api/workspaces",
                &json!({"name": name, "repositories": [], "memory_mib": 2048}).to_string(),
            )
            .await;
        assert_eq!(reply.status, 202, "{}", reply.body);
        let end = events
            .until(ended(name_static), Duration::from_secs(600))
            .await;
        assert_eq!(end["step"], "done", "{end}");
        // Two checkouts in the volume root: the attach still opens the volume root as one folder.
        shell(
            &runtime,
            &sandbox,
            "cd /workspace && git init -q api && git init -q web && chown -R agent: api web 2>/dev/null; true",
        )
        .await;
        let reply = api
            .put(
                &format!("/api/settings/workspaces/{name}"),
                &json!({"overrides": {"direct_ssh": true}}).to_string(),
            )
            .await;
        assert_eq!(reply.status, 200, "{}", reply.body);
        allow_server_download(&api, &name).await;
        let attach = api
            .post(
                &format!("/api/workspaces/{name}/attach"),
                &json!({"mode": "desktop"}).to_string(),
            )
            .await;
        assert_eq!(attach.json()["opened"], true, "{}", attach.body);
        let args: Vec<String> = std::fs::read_to_string(&seen)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect();
        let alias = format!("puddle-{name}");
        assert_eq!(
            args,
            [
                "--folder-uri".to_owned(),
                format!("vscode-remote://ssh-remote+{alias}/workspace")
            ],
            "{args:?}"
        );
        let canary_log = out.join("canary-asked.log");
        let probe = scratch.path().join("u7c-probe.txt");
        Story {
            release,
            modules,
            node,
            scratch,
            out,
            _host: host,
            runtime,
            api,
            events,
            name,
            name_static,
            sandbox,
            root,
            alias,
            args,
            canary_log,
            probe,
        }
    }

    /// The window attaches, and the explorer shows both checkouts in the volume root.
    async fn phase_attach(s: &Story) -> VsCodeWindow {
        let first = s.launch(None, true);
        first
            .prepare(&s.release)
            .await
            .expect("Remote-SSH installs");
        let mut window = first
            .start(&s.release, &s.node, &s.modules, &s.out.join("code.log"))
            .await
            .expect("VS Code starts");
        let up = attached_or_report(s, &mut window, "attach-failed")
            .await
            .expect("attached");
        window
            .screenshot(&s.out.join("attached.png"))
            .await
            .unwrap();
        assert!(up.remote.contains("SSH:"), "{up:?}");
        // The two rules decided the server download: neither host waits in the Inbox. The server
        // also asks for `main.vscode-cdn.net` once it runs (it did before Puddle stopped allowing
        // editor hosts too); the attach does not need it, so it may wait unanswered.
        let pending = s
            .api
            .get(&format!("/api/pending?workspace={}", s.name))
            .await
            .json();
        let waiting: Vec<&Value> = pending["requests"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["state"] == "requested")
            .filter(|r| SERVER_DOWNLOAD.iter().any(|h| r["host"] == *h))
            .collect();
        assert!(
            waiting.is_empty(),
            "a server download host waits in the Inbox despite its rule: {waiting:?}"
        );
        for folder in ["api", "web"] {
            assert!(
                up.folders.iter().any(|f| f == folder),
                "the explorer has no row {folder}: {up:?}"
            );
        }
        // A plain folder: the title names the remote (`SSH: puddle-<name>`), never a workspace
        // file with VS Code's "(Workspace)" suffix.
        assert!(up.title.contains(&s.name), "{up:?}");
        assert!(!up.title.contains("(Workspace)"), "{up:?}");

        s.wait_for_git_socket("ls /tmp/vscode-git-*.sock 2>/dev/null | head -n 1")
            .await;
        window
    }

    /// U7b, the guard: Puddle's Machine settings turn the git extension's GitHub sign-in off, so the
    /// guest's askpass gets no token. The extension asks the person in the window instead.
    async fn phase_guard_on(s: &Story, window: &mut VsCodeWindow) {
        let guarded = s.shell(ASKPASS).await;
        let asked = window.dismiss_prompt(SHOWS).await.expect("the input box");
        assert!(
            !has_password(&guarded),
            "a token reached the guest with the guard setting on: {guarded}"
        );
        assert!(
            asked
                .as_deref()
                .is_some_and(|a| a.contains("Git: https://github.com")),
            "the git extension did not ask the person for github.com: {asked:?}; the window shows {}",
            window_shows(window).await
        );
        assert!(
            !std::fs::read_to_string(&s.canary_log)
                .unwrap()
                .contains(GIT_ASK),
            "the window's provider was asked for the git extension's token with the guard on"
        );
    }

    /// U7b, the trusted mode: the guard is only an accident guard. The guest reads the setting, so
    /// its root can turn it back on, and the next ask gets the token of the window's `github`
    /// provider: the canary here, a signed-in person's real token in use.
    async fn phase_trusted_mode(s: &Story, window: &mut VsCodeWindow) {
        let flipped = s
            .shell(&format!(
                "sed -i -E 's/(\"github\\.gitAuthentication\"[[:space:]]*:[[:space:]]*)false/\\1true/' {MACHINE} && grep -c '\"github.gitAuthentication\": true' {MACHINE}"
            ))
            .await;
        assert_eq!(
            flipped.trim(),
            "1",
            "the guest could not turn the setting on: {flipped}"
        );
        let mut token = String::new();
        let until = std::time::Instant::now() + SHOWS;
        while std::time::Instant::now() < until {
            token = s.shell(ASKPASS).await;
            if has_password(&token) {
                break;
            }
            // The setting had not reached the extension yet, and it asked the person: answer with nothing.
            window
                .dismiss_prompt(Duration::from_secs(2))
                .await
                .expect("the input box");
        }
        assert!(
            token.lines().any(|l| l == format!("password={CANARY}")),
            "the guest's askpass did not get the canary: {token}; the window shows {}",
            window_shows(window).await
        );
        assert!(
            std::fs::read_to_string(&s.canary_log)
                .unwrap()
                .contains(GIT_ASK),
            "the canary came without the window's provider being asked for the git extension's scopes"
        );
        // The window's own logs go into the artifact: they say why a window never attached or asked.
        copy_tree(
            &s.scratch.path().join("vsc-user").join("logs"),
            &s.out.join("vsc-logs"),
        );
    }

    /// U8: Reload Window leaves a terminal's process running, and the window reconnects to the guest's
    /// running server, as stock Remote-SSH does.
    async fn phase_reload_keeps_terminal(s: &Story, window: &mut VsCodeWindow) {
        let _logs = LogsOnFailure {
            logs: s.vsc_logs(),
            to: s.out.join("vsc-logs-u8-failed"),
        };
        let opened = window
            .terminal("echo $$ > /tmp/u8.pid; exec sleep 100000")
            .await;
        if opened.is_err() {
            window.screenshot(&s.out.join("u8.png")).await.unwrap();
        }
        assert!(
            opened.is_ok(),
            "no terminal opened: {opened:?}; the window shows {}",
            window_shows(window).await
        );
        let pid = eventually_async(
            "the terminal ran its command in the guest",
            SHOWS,
            || async {
                s.shell("cat /tmp/u8.pid 2>/dev/null || true")
                    .await
                    .trim()
                    .parse::<u32>()
                    .ok()
            },
        )
        .await;
        assert!(
            s.alive(pid).await,
            "the terminal's process {pid} is not running before the reload"
        );
        let before = s.shell(SERVER_PIDS).await;
        reload_or_report(window, &s.out, &s.vsc_logs(), "u8")
            .await
            .expect("the window comes back");
        let after = s.shell(SERVER_PIDS).await;
        copy_tree(&s.vsc_logs(), &s.out.join("vsc-logs-u8-after-reload"));
        assert!(
            s.alive(pid).await,
            "the terminal's process {pid} ended in a reload (servers before [{before}], after [{after}]): the runtime keeps a session's setsid children, so the editor server and the terminal outlive the connection, as with Remote-SSH on any Linux host"
        );
        let kept_one = before
            .split(',')
            .any(|p| !p.is_empty() && after.split(',').any(|a| a == p));
        assert!(
            kept_one,
            "the reload started a new server instead of reusing the running one (servers before [{before}], after [{after}])"
        );
        // The next window opens the same folder on the same server, and VS Code reconnects a new window
        // to every terminal the server still keeps. Left running, this one comes back there next to the
        // new terminal, and when it comes back first it is the one that gets the typed line.
        s.shell(&format!("kill {pid}")).await;
        eventually_async("the terminal's process ended", SHOWS, || async {
            (!s.alive(pid).await).then_some(())
        })
        .await;
    }

    /// U8, the other setting: with `remote.SSH.useLocalServer` on, a terminal's process also outlives
    /// the reload. Since the runtime keeps a session's setsid children the default phase above shows the
    /// same, so this one only shows that the setting does not break the reload. Closes the default
    /// window and returns one started with the setting on.
    async fn phase_local_server_keeps_terminal(s: &Story, window: VsCodeWindow) -> VsCodeWindow {
        let _logs = LogsOnFailure {
            logs: s.vsc_logs(),
            to: s.out.join("vsc-logs-u8b-failed"),
        };
        window.close().await.expect("the default window closes");
        // The window reads its settings file at its start, and `prepare` wrote the default ones: write
        // the ones with the local server on before it starts.
        let local = s.launch_with(None, true, Some(true));
        local.write_settings().expect("the settings are written");
        let mut window = local
            .start(
                &s.release,
                &s.node,
                &s.modules,
                &s.out.join("code-local-server.log"),
            )
            .await
            .expect("VS Code starts with the local server on");
        attached_or_report(s, &mut window, "attach-again-failed")
            .await
            .expect("attached again");
        let opened = window
            .terminal("echo $$ > /tmp/u8b.pid; exec sleep 100000")
            .await;
        if opened.is_err() {
            window.screenshot(&s.out.join("u8b.png")).await.unwrap();
        }
        assert!(
            opened.is_ok(),
            "no terminal opened: {opened:?}; the window shows {}",
            window_shows(&mut window).await
        );
        let pid = eventually_async(
            "the terminal ran its command in the guest",
            SHOWS,
            || async {
                s.shell("cat /tmp/u8b.pid 2>/dev/null || true")
                    .await
                    .trim()
                    .parse::<u32>()
                    .ok()
            },
        )
        .await;
        assert!(
            s.alive(pid).await,
            "the terminal's process {pid} is not running before the reload"
        );
        copy_tree(&s.vsc_logs(), &s.out.join("vsc-logs-u8b-before-reload"));
        let _ = std::fs::write(
            s.out.join("guest-server-logs-u8b-before-reload.txt"),
            s.shell(GUEST_SERVER_LOGS).await,
        );
        reload_or_report(&mut window, &s.out, &s.vsc_logs(), "u8b")
            .await
            .expect("the window comes back");
        copy_tree(&s.vsc_logs(), &s.out.join("vsc-logs-u8b-after-reload"));
        let _ = std::fs::write(
            s.out.join("guest-server-logs-u8b-after-reload.txt"),
            s.shell(GUEST_SERVER_LOGS).await,
        );
        assert!(
            s.alive(pid).await,
            "the terminal's process {pid} ended in a reload with remote.SSH.useLocalServer on: the setting no longer reaches the window, or Remote-SSH's local server stopped keeping the guest's server"
        );
        window
    }

    /// U7c: guest code makes the window run a command on this computer (the documented trust).
    /// Closes the window and returns who ran it.
    async fn phase_hostile_code(s: &Story, mut window: VsCodeWindow) -> String {
        let who = hostile_code_runs_here(
            &mut window,
            &s.runtime,
            &s.sandbox,
            &s.probe,
            &s.out,
            &s.scratch.path().join("vsc-user").join("logs"),
        )
        .await;
        window.screenshot(&s.out.join("u7c.png")).await.unwrap();
        assert!(!who.is_empty(), "the probe file is empty");
        window.close().await.expect("the window closes");
        who
    }

    /// U7d: in a profile with the GitHub sign-in off and nothing in its place, the guest gets no
    /// token, with the guard setting still turned on by the guest above: the profile alone keeps it
    /// out. Its code still runs here.
    async fn phase_profile_without_sign_in(s: &Story, who: &str) {
        let second = s.launch(Some("puddle-test"), false);
        // A profile starts empty and exists only once a window has opened it: open it, wait until VS
        // Code saved it (a window stopped before that leaves a profile the command line tool does not
        // know), close it, then give it Remote-SSH, which it does not inherit.
        let first_open = VsCodeLaunch {
            open: Vec::new(),
            ..second.clone()
        }
        .start(
            &s.release,
            &s.node,
            &s.modules,
            &s.out.join("code-profile-new.log"),
        )
        .await
        .expect("VS Code makes the profile");
        second
            .profile_saved(SHOWS)
            .await
            .expect("VS Code saves the profile");
        first_open
            .close()
            .await
            .expect("the profile's first window closes");
        second
            .prepare_profile(&s.release)
            .await
            .expect("Remote-SSH installs in the profile");
        let mut window = second
            .start(
                &s.release,
                &s.node,
                &s.modules,
                &s.out.join("code-profile.log"),
            )
            .await
            .expect("VS Code starts in the profile");
        attached_or_report(s, &mut window, "profile-attach-failed")
            .await
            .expect("attached again");
        s.wait_for_git_socket("ls /tmp/vscode-git-*.sock 2>/dev/null | head -n 1 || true")
            .await;
        // The first window's server may have left its socket behind, so ask until the live extension
        // answers by asking the person.
        let mut asked = None;
        let mut said = String::new();
        let until = std::time::Instant::now() + SHOWS;
        while asked.is_none() && std::time::Instant::now() < until {
            said = s.shell(ASKPASS).await;
            assert!(
                !said.contains("gho_") && !has_password(&said),
                "a token reached the guest with no GitHub provider on this side: {said}"
            );
            asked = window
                .dismiss_prompt(Duration::from_secs(2))
                .await
                .expect("the input box");
        }
        assert!(
            asked
                .as_deref()
                .is_some_and(|a| a.contains("Git: https://github.com")),
            "the git extension in the profile's window never asked the person for github.com: {asked:?}, askpass said {said}"
        );
        let who_again = hostile_code_runs_here(
            &mut window,
            &s.runtime,
            &s.sandbox,
            &s.probe,
            &s.out,
            &s.scratch.path().join("vsc-user").join("logs"),
        )
        .await;
        assert_eq!(
            who_again, who,
            "the same user runs the command in the profile"
        );
        window.screenshot(&s.out.join("u7d.png")).await.unwrap();
        window.close().await.expect("the window closes");
    }
}
