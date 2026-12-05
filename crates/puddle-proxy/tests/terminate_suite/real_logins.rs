// SPDX-License-Identifier: AGPL-3.0-or-later
//! The real Claude Code, `gh` and GitHub Copilot command-line tools logging in through the proxy
//! and the real login capture, against fake servers that speak the three logins' wire formats.
//! No account is involved and nothing leaves the machine.
//!
//! These prove what the tests with hand-written requests cannot: that each tool accepts the
//! stand-ins it is given, keeps working with them (an API call, a refresh, Git's credential
//! helper) and never holds a real token. The tools are the user's own installs: a test skips when
//! its tool is not found, unless `PUDDLE_REQUIRE_LOGIN_TOOLS` is set. `claude` and `gh` come from
//! the path, Copilot CLI from `PUDDLE_COPILOT_BIN` (its VS Code shim installs the real program on
//! first use, so the path alone is not enough). One test drives Claude Code's login screen on a
//! terminal made by `script`. Unix only.
#![cfg(unix)]
#![expect(
    clippy::print_stderr,
    clippy::unwrap_used,
    reason = "a skipped test says so; helpers outside #[test] functions fail the test by panicking"
)]
use crate::terminate_support;

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use puddle_logins::{LoginNotices, Logins, Problem, Profile, builtin};
use puddle_proxy::{InjectDecision, StandIns};
use puddle_secrets::MemoryStore;
use puddle_types::WorkspaceId;
use serde_json::{Value, json};
use terminate_support::{
    FakeServer, Flaw, Guest, Handler, Pki, Recorded, Reply, Rig, RigBuilder, TestInjector,
    captured_logs,
};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::task::JoinHandle;

const ACCESS: &str =
    "sk-ant-oat01-CANARYrealaccess0123456789abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOP";
const REFRESH: &str =
    "sk-ant-ort01-CANARYrealrefresh0123456789abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKL";
const ACCESS_2: &str =
    "sk-ant-oat01-CANARYsecondaccess0123456789abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJ";
const REFRESH_2: &str =
    "sk-ant-ort01-CANARYsecondrefresh0123456789abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGH";
const API_KEY: &str = "sk-ant-api03-CANARYrealapikey0123456789abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKL-end-of-the-key";
const GITHUB: &str = "gho_CANARYrealgithub0123456789abcdefgh";
const SHA: &str = "1111111111111111111111111111111111111111";
const REALS: [&str; 6] = [ACCESS, REFRESH, ACCESS_2, REFRESH_2, API_KEY, GITHUB];

const HOSTS: [&str; 8] = [
    "platform.claude.com",
    "console.anthropic.com",
    "api.anthropic.com",
    "claude.ai",
    "github.com",
    "api.github.com",
    "api.individual.githubcopilot.com",
    "telemetry.individual.githubcopilot.com",
];

#[derive(Default)]
struct Notices(Mutex<Vec<Problem>>);

impl LoginNotices for Notices {
    fn problem(&self, _: &WorkspaceId, _: &Profile, problem: Problem) {
        self.0.lock().unwrap().push(problem);
    }
}

fn tool_missing(what: &str) -> bool {
    assert!(
        std::env::var_os("PUDDLE_REQUIRE_LOGIN_TOOLS").is_none(),
        "PUDDLE_REQUIRE_LOGIN_TOOLS is set but {what} was not found"
    );
    eprintln!("skipped: {what} not found");
    true
}

fn on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

fn json_reply(value: &Value) -> Reply {
    let body = value.to_string();
    Reply::raw(format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    ))
}

fn form_reply(body: &str) -> Reply {
    Reply::raw(format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/x-www-form-urlencoded; charset=utf-8\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    ))
}

fn not_found() -> Reply {
    Reply::status(404, "content-type: application/json\r\n", "{}")
}

fn path_of(request: &Recorded) -> &str {
    request.target.split('?').next().unwrap_or_default()
}

fn pkt(text: &str) -> String {
    format!("{:04x}{text}", text.len() + 4)
}

/// Claude Code's token endpoint: the code exchange, then one refresh.
fn claude_token(request: &Recorded, console: bool) -> Reply {
    if path_of(request) == "/v1/oauth/hello" {
        return json_reply(&json!({}));
    }
    let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
    let tokens = |access: &str, refresh: &str| {
        json_reply(&json!({
            "token_type": "Bearer",
            "access_token": access,
            "expires_in": 28800,
            "refresh_token": refresh,
            // A console login has no inference scope and so asks for an API key; a subscription
            // login does not.
            "scope": if console {
                "org:create_api_key user:profile"
            } else {
                "user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload"
            },
            "account": {"uuid": "u-1", "email_address": "standin@example.invalid"},
            "organization": {"uuid": "o-1", "name": "standin-org"},
        }))
    };
    match body.get("grant_type").and_then(Value::as_str) {
        Some("authorization_code") => tokens(ACCESS, REFRESH),
        Some("refresh_token")
            if body.get("refresh_token").and_then(Value::as_str) == Some(REFRESH) =>
        {
            tokens(ACCESS_2, REFRESH_2)
        }
        _ => Reply::status(
            400,
            "content-type: application/json\r\n",
            r#"{"error":"invalid_grant"}"#,
        ),
    }
}

fn claude_api(request: &Recorded) -> Reply {
    match path_of(request) {
        "/api/oauth/profile" => json_reply(&json!({
            "account": {"uuid": "u-1", "email": "standin@example.invalid"},
            "organization": {"uuid": "o-1"},
        })),
        "/api/oauth/claude_cli/roles" => {
            json_reply(&json!({"organization_role": "admin", "workspace_role": null}))
        }
        // The connectivity check of the older tool (2.1.x) before its login screen.
        "/api/hello" => json_reply(&json!({})),
        "/api/oauth/claude_cli/create_api_key" => json_reply(&json!({"raw_key": API_KEY})),
        // The inference call: a bearer that is not one of the real tokens is refused the way the
        // real API refuses it, which is what a tool holding only a stand-in meets after a forget.
        // The console login's own API key is accepted the same way; refusing it made the tool retry
        // the 401 until the test's time limit.
        "/v1/messages" if !is_a_real_bearer(request) && !is_the_api_key(request) => Reply::status(
            401,
            "content-type: application/json\r\n",
            r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#,
        ),
        _ => not_found(),
    }
}

fn is_the_api_key(request: &Recorded) -> bool {
    request.header("x-api-key") == Some(API_KEY)
}

fn is_a_real_bearer(request: &Recorded) -> bool {
    request
        .header("authorization")
        .and_then(|a| a.strip_prefix("Bearer "))
        .is_some_and(|token| REALS.contains(&token))
}

/// GitHub's OAuth endpoints, answering in the format the request's `Accept` asks for. The device
/// flow says "pending" once per login before the token.
fn github_com(request: &Recorded, pending: &Mutex<bool>) -> Reply {
    let json = request
        .header("accept")
        .is_some_and(|accept| accept.contains("json"));
    match path_of(request) {
        "/login/device/code" if json => json_reply(&json!({
            "device_code": "d".repeat(40), "user_code": "ABCD-1234",
            "verification_uri": "https://github.com/login/device", "expires_in": 900, "interval": 1,
        })),
        "/login/device/code" => form_reply(&format!(
            "device_code={}&expires_in=900&interval=1&user_code=ABCD-1234&verification_uri=https%3A%2F%2Fgithub.com%2Flogin%2Fdevice",
            "d".repeat(40)
        )),
        "/login/oauth/access_token" => {
            let mut waiting = pending.lock().unwrap();
            if !*waiting {
                *waiting = true;
                return if json {
                    json_reply(&json!({"error": "authorization_pending"}))
                } else {
                    form_reply("error=authorization_pending&interval=1")
                };
            }
            *waiting = false;
            if json {
                json_reply(
                    &json!({"access_token": GITHUB, "token_type": "bearer", "scope": "repo,gist"}),
                )
            } else {
                form_reply(&format!(
                    "access_token={GITHUB}&scope=repo%2Cread%3Aorg%2Cgist&token_type=bearer"
                ))
            }
        }
        path if path.ends_with("/info/refs") => {
            // Git's Basic credentials carry the user name the helper gave and the token as the
            // password.
            let password = request
                .header("authorization")
                .and_then(|a| a.strip_prefix("Basic "))
                .and_then(|b| {
                    use base64::Engine as _;
                    base64::engine::general_purpose::STANDARD.decode(b).ok()
                })
                .and_then(|d| String::from_utf8(d).ok())
                .and_then(|d| d.split_once(':').map(|(_, password)| password.to_owned()));
            if password.as_deref() != Some(GITHUB) {
                return Reply::status(401, "www-authenticate: Basic realm=\"GitHub\"\r\n", "no");
            }
            let body = format!(
                "{}0000{}0000",
                pkt("# service=git-upload-pack\n"),
                pkt(&format!(
                    "{SHA} refs/heads/main\0side-band-64k ofs-delta agent=test\n"
                ))
            );
            Reply::raw(format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/x-git-upload-pack-advertisement\r\ncontent-length: {}\r\n\r\n{body}",
                body.len()
            ))
        }
        _ => not_found(),
    }
}

fn github_api(request: &Recorded) -> Reply {
    let scopes = "X-OAuth-Scopes: gist, read:org, repo\r\n";
    let with_scopes = |body: &Value| {
        let text = body.to_string();
        Reply::raw(format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n{scopes}content-length: {}\r\n\r\n{text}",
            text.len()
        ))
    };
    match path_of(request) {
        "/" => with_scopes(&json!({})),
        "/user" => with_scopes(&json!({"login": "standin-user", "id": 1, "type": "User"})),
        "/graphql" => with_scopes(&json!({"data": {"viewer": {"login": "standin-user"}}})),
        "/copilot_internal/user" => json_reply(&json!({
            "login": "standin-user", "copilot_plan": "individual", "chat_enabled": true,
            "endpoints": {
                "api": "https://api.individual.githubcopilot.com",
                "telemetry": "https://telemetry.individual.githubcopilot.com",
            },
        })),
        _ => not_found(),
    }
}

struct Tools {
    rig: Rig,
    home: tempfile::TempDir,
    /// The folder the home sits in: the ceiling for git's search for a repository.
    outer: tempfile::TempDir,
    port: u16,
    servers: Vec<(&'static str, FakeServer)>,
    notices: Arc<Notices>,
    store: Arc<MemoryStore>,
    logins: Arc<Logins>,
    _guest: Guest,
    _bridge: JoinHandle<()>,
}

/// What one run of a tool printed.
struct Ran {
    ok: bool,
    out: String,
}

impl Tools {
    async fn new(console: bool) -> Self {
        let pki = Pki::new();
        let pending = Arc::new(Mutex::new(false));
        let mut servers = Vec::new();
        let mut rig = RigBuilder::new(&pki);
        let mut bound = Vec::new();
        for host in HOSTS {
            let handler: Handler = match host {
                "platform.claude.com" | "console.anthropic.com" => {
                    Arc::new(move |r: &Recorded| claude_token(r, console))
                }
                "api.anthropic.com" => Arc::new(|r: &Recorded| claude_api(r)),
                "github.com" => {
                    let pending = Arc::clone(&pending);
                    Arc::new(move |r: &Recorded| github_com(r, &pending))
                }
                "api.github.com" => Arc::new(|r: &Recorded| github_api(r)),
                _ => Arc::new(|r: &Recorded| {
                    if path_of(r) == "/models" {
                        json_reply(&json!({"data": []}))
                    } else {
                        not_found()
                    }
                }),
            };
            let server = FakeServer::tls(pki.server_config(host, Flaw::None), handler).await;
            rig = rig.name(host, server.addr);
            bound.push(host);
            servers.push((host, server));
        }
        let store = Arc::new(MemoryStore::new());
        let notices = Arc::new(Notices::default());
        let registry = Arc::new(StandIns::new());
        let logins = Arc::new(Logins::new(
            WorkspaceId::new("box").unwrap(),
            true,
            builtin(),
            Arc::clone(&registry),
            store.clone(),
            notices.clone(),
            puddle_logins::Marker::none(),
        ));
        let rig = rig
            .bound(bound.clone())
            .allow(bound)
            .injector(TestInjector::new(|_| InjectDecision::PassThrough))
            .stand_ins(&registry)
            .exchanges(logins.clone())
            .build();
        let guest = rig.guest();
        let (port, bridge) = guest.proxy_port().await;
        let outer = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir_in(outer.path()).unwrap();
        std::fs::write(home.path().join("ca.pem"), rig.ca.certificate().pem()).unwrap();
        Self {
            rig,
            home,
            outer,
            port,
            servers,
            notices,
            store,
            logins,
            _guest: guest,
            _bridge: bridge,
        }
    }

    fn server(&self, host: &str) -> &FakeServer {
        &self
            .servers
            .iter()
            .find(|(name, _)| *name == host)
            .unwrap()
            .1
    }

    fn command(&self, program: &Path) -> Command {
        let home = self.home.path();
        let ca = home.join("ca.pem");
        let proxy = format!("http://127.0.0.1:{}", self.port);
        // The mutation run caps each test process's heap (`ulimit -d`, scripts/cap-test-memory.sh) at a
        // soft limit that tests with a runaway loop need, but a real tool is no test code: Claude Code
        // (Bun) reserves about 1 GiB of address space at start and aborts under the cap (`memory
        // allocation of 81 bytes failed`). The shell lifts the soft limit for the tool alone.
        let mut command = Command::new("/bin/sh");
        command
            .args([
                "-c",
                "ulimit -S -d unlimited 2>/dev/null; exec \"$0\" \"$@\"",
            ])
            .arg(program)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("TERM", "dumb")
            .env("HTTPS_PROXY", &proxy)
            .env("https_proxy", &proxy)
            .env("SSL_CERT_FILE", &ca)
            .env("NODE_EXTRA_CA_CERTS", &ca)
            .env("GIT_SSL_CAINFO", &ca)
            .env("GH_BROWSER", "true")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            // The home may sit inside a repository (the mutation run puts the temporary directory
            // under the checkout, whose config carries the CI token as an `extraheader` for
            // github.com): git must not look above it.
            .env("GIT_CEILING_DIRECTORIES", home.parent().unwrap_or(home))
            .env("DO_NOT_TRACK", "1")
            // A tool that finds no session bus starts its own (`dbus-launch`) and, with gnome-keyring
            // installed, a keyring daemon behind it that waits for a prompt nobody answers: `gh auth login`
            // then hangs instead of writing hosts.yml. A bus address that goes nowhere keeps every tool
            // on its file store, whatever keyring the machine has.
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent/no-session-bus")
            .current_dir(home)
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    async fn run(&self, mut command: Command, stdin: &str, limit: Duration) -> Ran {
        let mut child = command.spawn().unwrap();
        let mut input = child.stdin.take().unwrap();
        let text = stdin.to_owned();
        tokio::spawn(async move {
            let _ = input.write_all(text.as_bytes()).await;
            // Left open: a tool that waits for more input is cut off by the time limit.
            tokio::time::sleep(Duration::from_secs(300)).await;
            drop(input);
        });
        match tokio::time::timeout(limit, child.wait_with_output()).await {
            Ok(Ok(output)) => Ran {
                ok: output.status.success(),
                out: format!(
                    "{}{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                ),
            },
            Ok(Err(err)) => Ran {
                ok: false,
                out: err.to_string(),
            },
            Err(_) => Ran {
                ok: false,
                out: "timed out".to_owned(),
            },
        }
    }

    /// Runs a tool that asks for a pasted code, and pastes `code` only once its output shows
    /// `prompt`. Claude Code 2.1.220 drops what is on its stdin when the login starts: a code
    /// written at once is lost and the tool waits for it until the time limit.
    async fn run_pasting(
        &self,
        mut command: Command,
        prompt: &str,
        code: &str,
        limit: Duration,
    ) -> Ran {
        let mut child = command.spawn().unwrap();
        let mut input = child.stdin.take().unwrap();
        let seen = Arc::new(Mutex::new(String::new()));
        let readers = [
            collect_into(child.stdout.take().unwrap(), Arc::clone(&seen)),
            collect_into(child.stderr.take().unwrap(), Arc::clone(&seen)),
        ];
        let started = tokio::time::Instant::now();
        puddle_test_kit::eventually(
            &format!("the tool prints {prompt:?} before it is given the code"),
            limit,
            || {
                let out = seen.lock().unwrap().clone();
                if out.contains(prompt) {
                    Ok(())
                } else {
                    Err(out)
                }
            },
        )
        .await;
        // A tool that has already exited closes the pipe: its output and status say what happened.
        let _ = input.write_all(code.as_bytes()).await;
        let _ = input.flush().await;
        let outcome = tokio::time::timeout(limit.saturating_sub(started.elapsed()), async {
            let status = child.wait().await;
            for reader in readers {
                let _ = reader.await;
            }
            status
        })
        .await;
        let out = seen.lock().unwrap().clone();
        match outcome {
            Ok(Ok(status)) => Ran {
                ok: status.success(),
                out,
            },
            Ok(Err(err)) => Ran {
                ok: false,
                out: err.to_string(),
            },
            Err(_) => Ran {
                ok: false,
                out: format!("timed out after the code was pasted: {out}"),
            },
        }
    }

    /// Every file under the tool's home, as text (binary files are skipped).
    fn home_text(&self) -> String {
        fn walk(dir: &Path, out: &mut String) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, out);
                } else if let Ok(text) = std::fs::read_to_string(&path) {
                    let _ = write!(out, "\n--- {}\n{text}", path.display());
                }
            }
        }
        let mut out = String::new();
        walk(self.home.path(), &mut out);
        out
    }

    /// Nothing of a real token is anywhere the workspace can read it, or in a log.
    fn assert_no_real_token_in_the_workspace(&self) {
        let home = self.home_text();
        for real in REALS {
            assert!(!home.contains(real), "{real} is in the tool's home");
            assert!(!captured_logs().contains(real), "{real} is in a log");
        }
    }
}

/// Appends everything a tool's pipe gives to `seen` as it arrives.
fn collect_into<R>(mut pipe: R, seen: Arc<Mutex<String>>) -> JoinHandle<()>
where
    R: tokio::io::AsyncRead + Send + Unpin + 'static,
{
    use tokio::io::AsyncReadExt as _;
    tokio::spawn(async move {
        let mut chunk = Vec::new();
        while let Ok(n) = pipe.read_buf(&mut chunk).await {
            if n == 0 {
                break;
            }
            seen.lock()
                .unwrap()
                .push_str(&String::from_utf8_lossy(&chunk));
            chunk.clear();
        }
    })
}

fn authorizations(server: &FakeServer) -> Vec<String> {
    server
        .recorded()
        .iter()
        .filter_map(|r| r.header("authorization").map(str::to_owned))
        .collect()
}

// ------------------------------------------------------------------------------------------

mod claude_code;
mod screen_and_gh;
