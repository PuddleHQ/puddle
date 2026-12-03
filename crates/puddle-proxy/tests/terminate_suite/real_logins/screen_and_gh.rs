// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

/// Claude Code's login is also a screen of the interactive program, so it runs on a terminal made
/// by `script`, and the keys are sent as each screen shows up.
struct Screen {
    seen: Arc<Mutex<String>>,
    keys: tokio::process::ChildStdin,
    _child: tokio::process::Child,
}

impl Screen {
    fn start(tools: &Tools, program: &Path) -> Self {
        let mut command = tools.command(Path::new("script"));
        command
            .arg("-qec")
            .arg(program)
            .arg("/dev/null")
            .env("COLUMNS", "120")
            .env("LINES", "40");
        let mut child = command.spawn().unwrap();
        let keys = child.stdin.take().unwrap();
        let mut output = child.stdout.take().unwrap();
        let seen = Arc::new(Mutex::new(String::new()));
        let sink = Arc::clone(&seen);
        tokio::spawn(async move {
            let mut buf = vec![0_u8; 16 * 1024];
            while let Ok(n) = tokio::io::AsyncReadExt::read(&mut output, &mut buf).await {
                if n == 0 {
                    break;
                }
                sink.lock()
                    .unwrap()
                    .push_str(&String::from_utf8_lossy(buf.get(..n).unwrap_or_default()));
            }
        });
        Self {
            seen,
            keys,
            _child: child,
        }
    }

    /// The raw terminal output as plain text: the program moves the cursor with `ESC [ n G` instead
    /// of printing a space between words, so that sequence becomes a space and every other escape
    /// sequence is dropped.
    fn plain(raw: &str) -> String {
        let mut out = String::new();
        let mut chars = raw.chars().peekable();
        while let Some(c) = chars.next() {
            if c != '\u{1b}' {
                out.push(c);
                continue;
            }
            if chars.peek() == Some(&'[') {
                chars.next();
                let mut last = ' ';
                for next in chars.by_ref() {
                    last = next;
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
                if last == 'G' {
                    out.push(' ');
                }
            } else {
                chars.next();
            }
        }
        out
    }

    /// Waits for `text` to appear on the screen after the last key, then sends `keys`.
    async fn wait_then_send(&mut self, text: &str, keys: &str) {
        let seen = Arc::clone(&self.seen);
        puddle_test_kit::eventually(
            &format!("{text:?} on the screen"),
            Duration::from_secs(60),
            || {
                let screen = Self::plain(&seen.lock().unwrap());
                screen
                    .contains(text)
                    .then_some(())
                    .ok_or_else(|| screen.clone())
            },
        )
        .await;
        self.seen.lock().unwrap().clear();
        // A paste and the Enter after it must arrive apart, or the Enter is part of the paste.
        tokio::time::sleep(Duration::from_millis(500)).await;
        if !keys.is_empty() {
            self.keys.write_all(keys.as_bytes()).await.unwrap();
            self.keys.flush().await.unwrap();
        }
    }
}

/// The real Claude Code logs in from its first-run screens (theme, login method, pasted code) on
/// the platform host, and the real tokens stay out of its credentials file.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn claude_code_logs_in_from_its_login_screen_with_stand_ins_only() {
    let Some(claude) = on_path("claude") else {
        tool_missing("claude");
        return;
    };
    if on_path("script").is_none() {
        tool_missing("script");
        return;
    }
    let tools = Tools::new(false).await;
    let mut screen = Screen::start(&tools, &claude);
    screen.wait_then_send("Choose the text style", "\r").await;
    screen.wait_then_send("Select login method", "\r").await;
    screen
        .wait_then_send("Paste code here", "fakecode#fakestate")
        .await;
    // The screen masks the pasted code except its last six characters.
    screen.wait_then_send("************estate", "\r").await;
    screen.wait_then_send("Login successful", "").await;

    // The exchange is the one the profile assumes: a JSON `POST /v1/oauth/token` on the platform host.
    let exchanges: Vec<Recorded> = tools
        .server("platform.claude.com")
        .recorded()
        .into_iter()
        .filter(|r| r.method == "POST")
        .collect();
    assert_eq!(exchanges.len(), 1, "{exchanges:?}");
    assert_eq!(path_of(&exchanges[0]), "/v1/oauth/token");
    assert!(
        exchanges[0]
            .header("content-type")
            .is_some_and(|c| c.starts_with("application/json"))
    );
    let sent: Value = serde_json::from_slice(&exchanges[0].body).unwrap();
    assert_eq!(sent["grant_type"], "authorization_code");
    assert_eq!(sent["code"], "fakecode");
    assert!(
        tools
            .server("console.anthropic.com")
            .recorded()
            .iter()
            .all(|r| path_of(r) != "/v1/oauth/token"),
        "the tool used the console host"
    );

    let credentials = tools.home.path().join(".claude/.credentials.json");
    let saved: Value =
        serde_json::from_str(&std::fs::read_to_string(&credentials).unwrap()).unwrap();
    let oauth = &saved["claudeAiOauth"];
    let access = oauth["accessToken"].as_str().unwrap();
    let refresh = oauth["refreshToken"].as_str().unwrap();
    assert!(
        access.starts_with("sk-ant-oat01-") && access != ACCESS,
        "{access}"
    );
    assert!(
        refresh.starts_with("sk-ant-ort01-") && refresh != REFRESH,
        "{refresh}"
    );
    tools.assert_no_real_token_in_the_workspace();
    assert_eq!(*tools.notices.0.lock().unwrap(), []);

    let _ = &tools.store;
    let _ = &tools.rig;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn gh_logs_in_with_the_device_flow_and_its_token_works_for_the_api_and_for_git_through_the_helper()
 {
    let Some(gh) = on_path("gh") else {
        tool_missing("gh");
        return;
    };
    let Some(git) = on_path("git") else {
        tool_missing("git");
        return;
    };
    let tools = Tools::new(false).await;

    let mut login = tools.command(&gh);
    login
        .args([
            "auth",
            "login",
            "--hostname",
            "github.com",
            "--git-protocol",
            "https",
            "--web",
        ])
        .env("GH_PROMPT_DISABLED", "1");
    let ran = tools.run(login, "\n", Duration::from_secs(120)).await;
    assert!(ran.ok, "{}", ran.out);
    let hosts = std::fs::read_to_string(tools.home.path().join(".config/gh/hosts.yml")).unwrap();
    assert!(hosts.contains("oauth_token: gho_"), "{hosts}");
    assert!(!hosts.contains(GITHUB), "the real token is in hosts.yml");
    tools.assert_no_real_token_in_the_workspace();
    assert_eq!(*tools.notices.0.lock().unwrap(), []);

    // The API sees the real token.
    let mut status = tools.command(&gh);
    status.args(["api", "/user"]);
    let ran = tools.run(status, "", Duration::from_secs(60)).await;
    assert!(ran.ok, "{}", ran.out);
    assert!(
        authorizations(tools.server("api.github.com")).contains(&format!("token {GITHUB}")),
        "{:?}",
        authorizations(tools.server("api.github.com"))
    );

    // Git, with `gh auth git-credential` as its helper, sends the real token as the password.
    let helper = format!("!{} auth git-credential", gh.display());
    let mut ls = tools.command(&git);
    ls.args([
        "-c",
        "credential.helper=",
        "-c",
        &format!("credential.helper={helper}"),
        "-c",
        &format!("http.proxy=http://127.0.0.1:{}", tools.port),
        "-c",
        &format!(
            "http.sslCAInfo={}",
            tools.home.path().join("ca.pem").display()
        ),
        "ls-remote",
        "https://github.com/acme/web.git",
    ]);
    let ran = tools.run(ls, "", Duration::from_secs(60)).await;
    assert!(ran.ok && ran.out.contains(SHA), "{}", ran.out);
    tools.assert_no_real_token_in_the_workspace();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn copilot_cli_uses_the_stand_in_from_a_gh_login_on_the_copilot_hosts() {
    let Some(gh) = on_path("gh") else {
        tool_missing("gh");
        return;
    };
    let Some(copilot) = std::env::var_os("PUDDLE_COPILOT_BIN").map(PathBuf::from) else {
        tool_missing("PUDDLE_COPILOT_BIN");
        return;
    };
    let tools = Tools::new(false).await;
    let mut login = tools.command(&gh);
    login
        .args([
            "auth",
            "login",
            "--hostname",
            "github.com",
            "--git-protocol",
            "https",
            "--web",
        ])
        .env("GH_PROMPT_DISABLED", "1");
    assert!(tools.run(login, "\n", Duration::from_secs(120)).await.ok);
    let hosts = std::fs::read_to_string(tools.home.path().join(".config/gh/hosts.yml")).unwrap();
    let stand_in = hosts
        .lines()
        .find_map(|l| l.trim().strip_prefix("oauth_token: "))
        .unwrap()
        .to_owned();
    assert!(stand_in.starts_with("gho_") && stand_in != GITHUB);

    // One GitHub login covers the Copilot service: the same stand-in is the Copilot token.
    let mut ask = tools.command(&copilot);
    ask.args(["-p", "say hi"])
        .env("COPILOT_GITHUB_TOKEN", &stand_in);
    let ran = tools.run(ask, "", Duration::from_secs(90)).await;
    let api = authorizations(tools.server("api.github.com"));
    assert!(
        api.iter().any(|a| a.contains(GITHUB)),
        "{api:?}\n{}",
        ran.out
    );
    let copilot_hosts = authorizations(tools.server("api.individual.githubcopilot.com"));
    assert!(
        copilot_hosts.contains(&format!("Bearer {GITHUB}")),
        "{copilot_hosts:?}\n{}",
        ran.out
    );
    assert!(
        !api.iter()
            .chain(&copilot_hosts)
            .any(|a| a.contains(&stand_in)),
        "the stand-in went out"
    );
    tools.assert_no_real_token_in_the_workspace();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tool_run_never_discovers_a_repository_above_its_home() {
    let tools = Tools::new(false).await;
    // A repository in the folder above the home, as a checkout is above a mutation run's temporary
    // directory: a tool run in the home must not see it.
    let init = std::process::Command::new("git")
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_WORK_TREE")
        .args(["init", "-q"])
        .arg(tools.outer.path())
        .output()
        .unwrap();
    assert!(init.status.success(), "{init:?}");
    let mut found = tools.command(Path::new("git"));
    found.args(["rev-parse", "--show-toplevel"]);
    let found = found.output().await.unwrap();
    assert!(
        !found.status.success(),
        "git found a repository above the home: {}",
        String::from_utf8_lossy(&found.stdout)
    );
}
