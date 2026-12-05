// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

/// What `claude auth login` prints when it waits for the code the browser page would show.
const CLAUDE_CODE_PASTE_PROMPT: &str = "Paste code here";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn claude_code_logs_in_calls_the_api_and_refreshes_with_stand_ins_only() {
    let Some(claude) = on_path("claude") else {
        tool_missing("claude");
        return;
    };
    let tools = Tools::new(false).await;

    // `claude auth login`, the code pasted on stdin as the browser page would give it.
    let mut login = tools.command(&claude);
    login.args(["auth", "login"]);
    let ran = tools
        .run_pasting(
            login,
            CLAUDE_CODE_PASTE_PROMPT,
            "fakecode#fakestate\n",
            Duration::from_secs(90),
        )
        .await;
    let credentials = tools.home.path().join(".claude/.credentials.json");
    let saved: Value = serde_json::from_str(
        &std::fs::read_to_string(&credentials)
            .unwrap_or_else(|err| panic!("no credentials ({err}): {}", ran.out)),
    )
    .unwrap();
    let oauth = &saved["claudeAiOauth"];
    let access = oauth["accessToken"].as_str().unwrap().to_owned();
    let refresh = oauth["refreshToken"].as_str().unwrap().to_owned();
    assert!(
        access.starts_with("sk-ant-oat01-") && access != ACCESS,
        "{access}"
    );
    assert!(
        refresh.starts_with("sk-ant-ort01-") && refresh != REFRESH,
        "{refresh}"
    );
    assert_eq!(access.len(), ACCESS.len());
    tools.assert_no_real_token_in_the_workspace();
    assert_eq!(*tools.notices.0.lock().unwrap(), []);

    // A call with the access stand-in reaches the API as the real token.
    let mut ask = tools.command(&claude);
    ask.args(["-p", "say hi", "--output-format", "json"]);
    let ran = tools.run(ask, "", Duration::from_secs(90)).await;
    let seen = authorizations(tools.server("api.anthropic.com"));
    assert!(
        seen.contains(&format!("Bearer {ACCESS}")),
        "{seen:?}\n{}",
        ran.out
    );
    assert!(
        !seen.iter().any(|a| a.contains(&access)),
        "the stand-in went out: {seen:?}"
    );

    // An expired access token makes the tool refresh with the refresh stand-in.
    let mut aged = saved.clone();
    aged["claudeAiOauth"]["expiresAt"] = json!(1_000);
    std::fs::write(&credentials, aged.to_string()).unwrap();
    let mut ask = tools.command(&claude);
    ask.args(["-p", "say hi again", "--output-format", "json"]);
    let ran = tools.run(ask, "", Duration::from_secs(90)).await;
    let refreshes: Vec<Value> = tools
        .server("platform.claude.com")
        .recorded()
        .iter()
        .filter_map(|r| serde_json::from_slice::<Value>(&r.body).ok())
        .filter(|b| b["grant_type"] == "refresh_token")
        .collect();
    assert!(!refreshes.is_empty(), "no refresh was made: {}", ran.out);
    assert!(
        refreshes.iter().all(|b| b["refresh_token"] == REFRESH),
        "{refreshes:?}"
    );
    let after: Value =
        serde_json::from_str(&std::fs::read_to_string(&credentials).unwrap()).unwrap();
    assert_eq!(after["claudeAiOauth"]["accessToken"], access.as_str());
    assert_eq!(after["claudeAiOauth"]["refreshToken"], refresh.as_str());
    tools.assert_no_real_token_in_the_workspace();
    let _ = &tools.store;
    let _ = &tools.rig;
}

/// A forgotten login ends where the user sees it: the tool that held stand-ins is not signed in any
/// more (its next call fails with an authentication error), and the only thing the server ever
/// sees after the forget is the stand-in the tool holds, never the real token the store held.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn claude_code_after_the_login_is_forgotten_fails_to_authenticate_and_sends_only_its_stand_in()
 {
    let Some(claude) = on_path("claude") else {
        tool_missing("claude");
        return;
    };
    let tools = Tools::new(false).await;
    let mut login = tools.command(&claude);
    login.args(["auth", "login"]);
    tools
        .run_pasting(
            login,
            CLAUDE_CODE_PASTE_PROMPT,
            "fakecode#fakestate\n",
            Duration::from_secs(90),
        )
        .await;
    let credentials = tools.home.path().join(".claude/.credentials.json");
    let saved: Value =
        serde_json::from_str(&std::fs::read_to_string(&credentials).unwrap()).unwrap();
    let stand_in = saved["claudeAiOauth"]["accessToken"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(stand_in, ACCESS);

    // While the login is kept, a call is swapped to the real token and the API takes it.
    let mut ask = tools.command(&claude);
    ask.args(["-p", "say hi", "--output-format", "json"]);
    let ran = tools.run(ask, "", Duration::from_secs(90)).await;
    let before = authorizations(tools.server("api.anthropic.com"));
    assert!(
        before.contains(&format!("Bearer {ACCESS}")),
        "{before:?}\n{}",
        ran.out
    );

    // Forget it: the real tokens leave the store and nothing is swapped any more.
    assert_eq!(tools.logins.forget("claude").await, Ok(true));
    let api_before = before.len();
    let refreshes_before = tools.server("platform.claude.com").recorded().len();
    let refresh_stand_in = saved["claudeAiOauth"]["refreshToken"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut ask = tools.command(&claude);
    ask.args(["-p", "say hi after the forget", "--output-format", "json"]);
    let ran = tools.run(ask, "", Duration::from_secs(90)).await;
    eprintln!("after the forget: ok={} {}", ran.ok, ran.out);
    // Everything the servers were sent after the forget: the bearer of each API call and the refresh
    // token of each refresh. The tool holds only stand-ins, and they now go out as they are.
    let mut sent: Vec<String> = authorizations(tools.server("api.anthropic.com"))
        .into_iter()
        .skip(api_before)
        .collect();
    sent.extend(
        tools
            .server("platform.claude.com")
            .recorded()
            .iter()
            .skip(refreshes_before)
            .filter_map(|r| serde_json::from_slice::<Value>(&r.body).ok())
            .filter_map(|b| b["refresh_token"].as_str().map(str::to_owned)),
    );
    assert!(
        sent.iter()
            .any(|s| s.contains(&stand_in) || s.contains(&refresh_stand_in)),
        "the servers never saw the tool's stand-in after the forget: {sent:?}\n{}",
        ran.out
    );
    assert!(
        !sent
            .iter()
            .any(|s| REALS.iter().any(|real| s.contains(real))),
        "a real token went out after the forget: {sent:?}"
    );
    assert!(
        !ran.ok,
        "the tool still answered after the forget: {}",
        ran.out
    );
    assert!(
        ran.out.contains("Failed to authenticate")
            || ran.out.contains("authentication_error")
            || ran.out.contains("/login"),
        "the failure is not an authentication failure: {}",
        ran.out
    );
    tools.assert_no_real_token_in_the_workspace();
    let _ = &tools.store;
    let _ = &tools.rig;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn claude_code_console_login_keeps_the_api_key_it_creates_and_sends_it_only_as_the_real_key()
{
    let Some(claude) = on_path("claude") else {
        tool_missing("claude");
        return;
    };
    let tools = Tools::new(true).await;
    let mut login = tools.command(&claude);
    login.args(["auth", "login"]);
    let ran = tools
        .run_pasting(
            login,
            CLAUDE_CODE_PASTE_PROMPT,
            "fakecode#fakestate\n",
            Duration::from_secs(90),
        )
        .await;
    assert!(
        tools
            .server("api.anthropic.com")
            .recorded()
            .iter()
            .any(|r| r.target.contains("create_api_key")),
        "the tool did not ask for an API key: {}",
        ran.out
    );
    // The tool kept the end of the key it was given, which is the end of the real key too, and
    // nothing more of it anywhere.
    let config = std::fs::read_to_string(tools.home.path().join(".claude.json")).unwrap();
    assert!(config.contains(&API_KEY[API_KEY.len() - 20..]), "{config}");
    tools.assert_no_real_token_in_the_workspace();
    assert_eq!(*tools.notices.0.lock().unwrap(), []);

    // A call made with it carries the real key.
    let mut ask = tools.command(&claude);
    ask.args(["-p", "say hi", "--output-format", "json"]);
    let ran = tools.run(ask, "", Duration::from_secs(90)).await;
    let keys: Vec<String> = tools
        .server("api.anthropic.com")
        .recorded()
        .iter()
        .filter_map(|r| r.header("x-api-key").map(str::to_owned))
        .collect();
    assert!(keys.contains(&API_KEY.to_owned()), "{keys:?}\n{}", ran.out);
    assert_eq!(
        keys.iter()
            .filter(|k| k.starts_with("sk-ant-api03-") && *k != API_KEY)
            .count(),
        0
    );
    tools.assert_no_real_token_in_the_workspace();
}
