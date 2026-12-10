// SPDX-License-Identifier: AGPL-3.0-or-later
//! The workspace page's terminal finds the tools the workspace manages, as the editor's terminal
//! does. The host's terminal is an interactive login shell on a pty; the editor's is a non-login
//! interactive `bash`. Both run as the session user in a real microVM with the managed tools
//! layer (mise, node from the real node.js site), so the test is named `vm_radar_*` (live third
//! parties: mise's site, GitHub, nodejs.org); the per-pull-request jobs skip it and the weekly
//! `full-test` workflow runs it.
#![expect(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::print_stderr,
    reason = "VM test: a failed step fails the test; what each step said goes to the log"
)]

use puddle_host_test_support::support;
use puddle_host_test_support::vm_support;

use std::time::Duration;

use puddle_compute::{ExecRequest, Runtime as _, Sandbox as _};
use puddle_e2e::lab::WebOptions;
use puddle_services::owned::OwnedWorkspace;
use puddle_services::terminals::{TerminalInput, TerminalLink, TerminalOutput, TerminalService};
use puddle_types::{GuestPath, WorkspaceId};
use serde_json::json;
use support::{Api, ended, named_id_options};
use vm_support::{VmHost, create_workspace_from, guest_as, start_vm_host_platform, web_internet};

/// The hosts mise needs to install node.
const HOSTS: &[&str] = &[
    "mise.jdx.dev",
    "mise-versions.jdx.dev",
    "github.com",
    "release-assets.githubusercontent.com",
    "nodejs.org",
    "tuf-repo-cdn.sigstore.dev",
];

const LIVE_NOTE: &str =
    "live third parties: mise's site, GitHub, nodejs.org; an outage there fails this test";

/// What the shell is asked, in the terminal and in the editor's shell alike. The typed text holds
/// `$` expansions and the answer holds none, so the echo of the typed line cannot satisfy a wait.
const QUESTIONS: &str = "echo \"[path=$PATH]\"; echo \"[tool=$(command -v node)]\"; \
                         echo \"[ran=$(node --version 2>&1)]\"; echo \"[repoenv=$PUDDLE_REPO_ENV]\"";

/// The text between the last `start` and the next `end` of `seen`.
fn between<'a>(seen: &'a str, start: &str, end: &str) -> &'a str {
    let after = seen.rsplit(start).next().unwrap_or_default();
    after.split(end).next().unwrap_or_default().trim()
}

/// Reads the terminal's output until it holds `text`.
async fn terminal_text_until(link: &mut TerminalLink, text: &str) -> String {
    let mut seen = String::new();
    while !seen.contains(text) {
        let item = tokio::time::timeout(Duration::from_secs(120), link.output.recv())
            .await
            .expect("the terminal said nothing in time");
        let Some(TerminalOutput::Bytes(bytes)) = item else {
            return format!("{seen}[the terminal gave {item:?}]");
        };
        seen.push_str(&String::from_utf8_lossy(&bytes));
    }
    seen
}

/// A script as the session user in a login shell, with its code and output in the log.
async fn as_agent(vm: &VmHost, ws: &WorkspaceId, name: &str, script: &str) -> String {
    let (code, out) = guest_as(&vm.runtime, ws, "agent", script, Duration::from_mins(20)).await;
    eprintln!("== {name} (exit {code})\n{out}");
    assert_eq!(code, 0, "{name}: {out}\n({LIVE_NOTE})");
    out
}

/// What the editor's terminal answers: a non-login interactive `bash` of the session user started
/// with the sandbox's own environment, the way the agent starts the editor server. Its environment
/// is left in `/tmp/env-editor.txt`.
async fn editor_terminal(vm: &VmHost, ws: &WorkspaceId) -> String {
    let handle = vm.runtime.get(&ws.sandbox_name()).await.unwrap();
    let script = format!("{QUESTIONS}; env | sort > /tmp/env-editor.txt; exit");
    let out = handle
        .exec(
            ExecRequest::new("bash", ["-i", "-c", script.as_str()])
                .as_user("agent")
                .in_dir(GuestPath::new("/workspace/repo/src").unwrap())
                .with_timeout(Duration::from_mins(2)),
        )
        .await
        .unwrap();
    format!("{}{}", out.stdout_text(), out.stderr_text())
}

#[expect(clippy::too_many_lines, reason = "one story, read top to bottom")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn vm_radar_terminal_of_the_workspace_page_finds_the_tools_the_editor_terminal_finds() {
    let net = web_internet(&[], WebOptions::default(), named_id_options()).await;
    let vm = start_vm_host_platform("termtools", net.options.clone(), &net.platform, |_| {}).await;
    let api = Api::new(vm.host.url(), vm.host.token());
    let ws = create_workspace_from(&vm, &api, "termtools", HOSTS, json!({})).await;
    let mount = "/workspace";

    // A root mise.toml with node and a checkout below it with its own file that has `[env]`; the
    // next start fetches mise and installs node by itself, as it does for a user.
    as_agent(
        &vm,
        &ws,
        "files",
        &format!(
            "set -e; cd {mount}; printf '[tools]\\nnode = \"22\"\\n' > mise.toml; \
             mkdir -p repo/src; printf '[env]\\nPUDDLE_REPO_ENV = \"yes\"\\n' > repo/mise.toml"
        ),
    )
    .await;
    let name: &'static str = Box::leak(ws.as_str().to_owned().into_boxed_str());
    let mut events = api.events().await;
    api.post(&format!("/api/workspaces/{name}/stop"), "").await;
    events.until(ended(name), Duration::from_secs(120)).await;
    api.post(&format!("/api/workspaces/{name}/start"), "").await;
    let end = events.until(ended(name), Duration::from_secs(600)).await;
    assert_eq!(end["step"], "done", "{end}");
    as_agent(
        &vm,
        &ws,
        "wait for the tools",
        &format!(
            "for i in $(seq 1 120); do test -x {mount}/.puddle/mise/data/installs/node/22/bin/node && exit 0; sleep 5; done; \
             echo 'the start did not install node'; exit 1"
        ),
    )
    .await;
    let reply = api
        .put(
            &format!("/api/workspaces/{name}/start-folder"),
            &json!({ "path": "repo/src" }).to_string(),
        )
        .await;
    assert_eq!(reply.json()["exists"], true, "{}", reply.body);

    // The workspace page's terminal: the host's own SSH connection, a login shell on a pty.
    let size = puddle_services::terminals::TerminalSize::new(100, 30).unwrap();
    let handle = OwnedWorkspace::for_test(puddle_store::UserId::OWNER, &ws);
    let service = vm.host.workspaces();
    let mut link = TerminalService::open(service, &handle, size).await.unwrap();
    let typed = format!("{QUESTIONS}; env | sort > /tmp/env-login.txt; echo end=$((20 + 22))\r");
    link.input
        .send(TerminalInput::Bytes(typed.into_bytes()))
        .await
        .unwrap();
    let seen = terminal_text_until(&mut link, "end=42").await;
    eprintln!("== terminal\n{seen}");
    let terminal_tool = between(&seen, "[tool=", "]").to_owned();
    let terminal_ran = between(&seen, "[ran=", "]").to_owned();
    let terminal_path = between(&seen, "[path=", "]").to_owned();

    let editor = editor_terminal(&vm, &ws).await;
    eprintln!("== editor terminal\n{editor}");
    let editor_tool = between(&editor, "[tool=", "]").to_owned();
    let editor_path = between(&editor, "[path=", "]").to_owned();
    let diff = vm_support::guest(
        &vm.runtime,
        &ws,
        "diff /tmp/env-login.txt /tmp/env-editor.txt; true",
    )
    .await;
    let report = format!(
        "terminal: {seen:?}\neditor: {editor:?}\nenvironment diff (terminal, then editor):\n{diff}"
    );

    eprintln!("== environment diff (terminal, then editor)\n{diff}");
    assert!(
        editor_tool.contains("/mise/") && !editor_tool.is_empty(),
        "the editor's terminal finds node: {report}"
    );
    assert!(
        terminal_tool.contains("/mise/"),
        "the workspace page's terminal finds node: {report}"
    );
    assert!(terminal_ran.starts_with("v22."), "{report}");
    assert_eq!(between(&seen, "[repoenv=", "]"), "yes", "{report}");
    let shims = format!("{mount}/.puddle/mise/data/shims");
    assert!(
        terminal_path.contains(&shims),
        "the managed tools are on the terminal's PATH: {report}"
    );
    let _ = editor_path;

    link.input
        .send(TerminalInput::Bytes(b"exit\r".to_vec()))
        .await
        .unwrap();
    let down = vm.host.shutdown().await;
    assert!(down.sandboxes.all_stopped(), "{down:?}");
}
