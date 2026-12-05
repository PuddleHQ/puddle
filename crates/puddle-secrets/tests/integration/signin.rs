// SPDX-License-Identifier: AGPL-3.0-or-later
#![expect(clippy::unwrap_used, reason = "test code: a panic is how a test fails")]
//! Signing in on the user's click, against fake `gh` and `git`.

use crate::common;

use std::path::Path;
use std::time::Duration;

use crate::gcm::real_git;
use common::{CANARY, Fakes};
use puddle_secrets::{
    AccountName, HostName, OrgName, SignInError, SignInStart, SignIns, SourceError, SourceSpec,
    StoredId, TokenScope, Tool, ToolPaths, UrlPath,
};
use puddle_test_kit::{eventually, eventually_async};

fn gh_spec() -> SourceSpec {
    SourceSpec::Gh {
        host: HostName::new("github.com").unwrap(),
        account: AccountName::new("me").unwrap(),
    }
}

fn git_spec() -> SourceSpec {
    SourceSpec::GitCredential {
        host: HostName::new("dev.azure.com").unwrap(),
        path: UrlPath::new("acme").unwrap(),
        username: None,
    }
}

const GH_PROMPT: &str = "! First copy your one-time code: ABCD-1234\\nOpen this URL to continue in your web browser: https://github.com/login/device\\n";

async fn wait_for(log: &Path, needle: &str) -> String {
    eventually(
        &format!("{needle:?} in the fake tool's log"),
        Duration::from_secs(5),
        || {
            let text = Fakes::log(log);
            if text.contains(needle) {
                Ok(text)
            } else {
                Err(text)
            }
        },
    )
    .await
}

/// Asks again until the sign-in for `spec` has ended (an open one answers without starting a
/// tool), which is when a tool has been started once more; fails after 20 s of real time.
async fn ask_until_it_starts_again(signin: &SignIns, spec: &SourceSpec, log: &Path, starts: usize) {
    eventually_async(
        "the sign-in never closed",
        Duration::from_secs(20),
        || async {
            let _ = signin.begin(spec).await;
            Fakes::log(log).matches("ARGS ").count() >= starts
        },
    )
    .await;
}

#[tokio::test]
async fn gh_sign_in_reads_the_code_from_the_clipboard_wording_too() {
    // What gh 2.104.0 prints on Windows, where it copies the code to the clipboard.
    let fakes = Fakes::new();
    let gh = fakes.install(
        "gh",
        "[auth login]\nstderr=\\n! One-time code (ABCD-1234) copied to clipboard\\nOpen this URL to continue in your web browser: https://github.com/login/device\\n\nsleep_ms=3000\n",
    );
    let signin = SignIns::new(ToolPaths::new(Some(gh), None));
    let start = signin.begin(&gh_spec()).await.unwrap();
    assert_eq!(start.code.as_deref(), Some("ABCD-1234"));
    assert_eq!(
        start.url.as_deref(),
        Some("https://github.com/login/device")
    );
}

#[tokio::test]
async fn gh_sign_in_hands_back_the_code_and_address_and_runs_nothing_else() {
    let fakes = Fakes::new();
    let gh = fakes.install(
        "gh",
        &format!("[auth login]\nstderr={GH_PROMPT}\nsleep_ms=3000\n"),
    );
    let signin = SignIns::new(ToolPaths::new(Some(gh.clone()), None));
    let start = signin.begin(&gh_spec()).await.unwrap();
    assert_eq!(
        start,
        SignInStart {
            code: Some("ABCD-1234".into()),
            url: Some("https://github.com/login/device".into()),
        }
    );
    let log = Fakes::log(&gh);
    assert!(
        log.contains("ARGS auth login --hostname github.com --web\n"),
        "{log}"
    );
    assert!(log.contains("GH_TOKEN=<unset>"), "{log}");

    // A second click while it is open shows the same code and starts nothing.
    assert_eq!(signin.begin(&gh_spec()).await.unwrap(), start);
    assert_eq!(Fakes::log(&gh).matches("ARGS ").count(), 1);
}

#[tokio::test]
async fn a_sign_in_whose_tool_has_finished_is_closed_and_can_be_started_again() {
    // The tool answers and exits at once: nothing is left to wait for, so the sign-in closes.
    let fakes = Fakes::new();
    let gh = fakes.install("gh", &format!("[auth login]\nstderr={GH_PROMPT}\n"));
    let signin = SignIns::new(ToolPaths::new(Some(gh.clone()), None));
    signin.begin(&gh_spec()).await.unwrap();
    ask_until_it_starts_again(&signin, &gh_spec(), &gh, 2).await;
}

#[tokio::test]
async fn an_open_sign_in_ends_with_its_window_and_can_be_started_again() {
    let fakes = Fakes::new();
    let gh = fakes.install(
        "gh",
        &format!("[auth login]\nstderr={GH_PROMPT}\nsleep_ms=600000\n"),
    );
    let signin =
        SignIns::new(ToolPaths::new(Some(gh.clone()), None)).with_window(Duration::from_secs(300));
    signin.begin(&gh_spec()).await.unwrap();
    // Inside the window a second click starts nothing.
    signin.begin(&gh_spec()).await.unwrap();
    assert_eq!(Fakes::log(&gh).matches("ARGS ").count(), 1);

    // The task that times the window starts when the test first yields, and its deadline is
    // taken from the clock as it is then: let it start before the clock is paused and moved.
    tokio::task::yield_now().await;
    // The tool's output is real IO, so the clock is paused only for the window itself, and moved
    // by hand: a sleep on a paused clock waits for the runtime to look idle, which it did not do
    // on Windows (the test hung).
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(301)).await;
    tokio::time::resume();
    // Killing the tool and clearing the entry takes a little real time.
    ask_until_it_starts_again(&signin, &gh_spec(), &gh, 2).await;
    assert_eq!(Fakes::log(&gh).matches("ARGS ").count(), 2);
}

#[tokio::test]
async fn gh_that_shows_no_usable_code_is_reported_not_guessed() {
    let fakes = Fakes::new();
    let quiet = fakes.install("gh", "[auth login]\nexit=1\n");
    let err = SignIns::new(ToolPaths::new(Some(quiet), None))
        .begin(&gh_spec())
        .await
        .unwrap_err();
    assert_eq!(err, SignInError::NoPrompt(Tool::Gh, String::new()));

    // An address on another host is not shown to the user; what gh said last is the reason given.
    let fakes = Fakes::new();
    let elsewhere = fakes.install(
        "gh",
        "[auth login]\nstderr=! First copy your one-time code: ABCD-1234\\nOpen this URL to continue in your web browser: https://evil.example/login\\n\n",
    );
    let err = SignIns::new(ToolPaths::new(Some(elsewhere), None))
        .begin(&gh_spec())
        .await
        .unwrap_err();
    let SignInError::NoPrompt(Tool::Gh, last) = err else {
        panic!("{err:?}");
    };
    assert!(last.contains("evil.example"), "{last}");
}

#[tokio::test]
async fn gh_that_fails_says_what_it_said_last() {
    let fakes = Fakes::new();
    // The last line has colour codes, which must not reach a message.
    let failing = fakes.install(
        "gh",
        "[auth login]\nstderr=error connecting to github.com\\n\u{1b}[31mx509: certificate signed by unknown authority\u{1b}[0m\\n\nexit=1\n",
    );
    let err = SignIns::new(ToolPaths::new(Some(failing), None))
        .begin(&gh_spec())
        .await
        .unwrap_err();
    assert_eq!(
        err.to_string(),
        "gh did not show a sign-in code: [31mx509: certificate signed by unknown authority[0m"
    );
}

#[tokio::test]
async fn a_missing_tool_and_a_pasted_token_have_their_own_answers() {
    let none = SignIns::new(ToolPaths::new(None, None));
    assert_eq!(
        none.begin(&gh_spec()).await.unwrap_err(),
        SignInError::Source(SourceError::ToolMissing(Tool::Gh))
    );
    assert_eq!(
        none.begin(&git_spec()).await.unwrap_err(),
        SignInError::Source(SourceError::ToolMissing(Tool::Git))
    );
    let stored = SourceSpec::Stored {
        id: StoredId::new("abc").unwrap(),
        scope: TokenScope {
            host: HostName::new("dev.azure.com").unwrap(),
            org: Some(OrgName::new("acme").unwrap()),
        },
    };
    assert_eq!(
        none.begin(&stored).await.unwrap_err(),
        SignInError::NothingToSignIn
    );
}

#[tokio::test]
async fn git_sign_in_lets_the_helper_open_its_window_then_keeps_the_answer() {
    let fakes = Fakes::new();
    let git = fakes.install(
        "git",
        &format!(
            "[credential fill]\nstdout=protocol=https\\nhost=dev.azure.com\\npath=acme\\nusername=me\\npassword={CANARY}\\n\n\
             [credential approve]\nexit=0\n"
        ),
    );
    let signin = SignIns::new(ToolPaths::new(None, Some(git.clone())));
    assert_eq!(
        signin.begin(&git_spec()).await.unwrap(),
        SignInStart::default()
    );
    // The fake writes a run's ARGS, STDIN and ENV lines one after another: the approve's last line
    // (its ENV, the only one with `never`) says the whole record is there.
    let log = wait_for(&git, "GCM_INTERACTIVE=never").await;
    // The fill may open a window; the approve may not, and it carries the answer.
    let approve_args = "ARGS -c credential.useHttpPath=true credential approve";
    let fill = log.split(approve_args).next().unwrap();
    assert!(
        fill.contains("credential.useHttpPath=true credential fill"),
        "{log}"
    );
    assert!(fill.contains("GCM_INTERACTIVE=true"), "{log}");
    let approve = log.split(approve_args).nth(1).unwrap();
    assert!(approve.contains("GCM_INTERACTIVE=never"), "{log}");
    assert!(approve.contains(&format!("password={CANARY}")), "{log}");
}

#[tokio::test]
async fn git_sign_in_does_not_keep_an_answer_for_another_target_and_says_so() {
    let fakes = Fakes::new();
    let git = fakes.install(
        "git",
        "[credential fill]\nstdout=protocol=https\\nhost=github.com\\npath=other\\nusername=me\\npassword=x\\n\n",
    );
    let signin = SignIns::new(ToolPaths::new(None, Some(git.clone())));
    let err = signin.begin(&git_spec()).await.unwrap_err();
    assert_eq!(
        err,
        SignInError::Ended(
            Tool::Git,
            "the helper answered for another host or path".into()
        )
    );
    // The sign-in stays open until its task has ended, and the task would run any `credential
    // approve` before then: asking again returns the old answer until it has, and starts again after.
    eventually_async(
        "the sign-in never closed",
        Duration::from_secs(20),
        || async { signin.begin(&git_spec()).await.is_err() },
    )
    .await;
    let log = Fakes::log(&git);
    assert_eq!(log.matches("credential fill").count(), 2, "{log}");
    assert!(!log.contains("credential approve"), "{log}");
}

#[tokio::test]
async fn git_sign_in_asks_for_the_account_when_the_credential_names_one() {
    let fakes = Fakes::new();
    let git = fakes.install("git", "[credential fill]\nexit=1\n");
    let named = SourceSpec::GitCredential {
        host: HostName::new("github.com").unwrap(),
        path: UrlPath::new("me").unwrap(),
        username: Some(AccountName::new("me").unwrap()),
    };
    SignIns::new(ToolPaths::new(None, Some(git.clone())))
        .begin(&named)
        .await
        .unwrap_err();
    // The account picks its entry for the whole host, so no path is sent.
    let log = Fakes::log(&git);
    assert!(
        log.contains(
            "ARGS credential fill\nSTDIN protocol=https\\nhost=github.com\\nusername=me\\n\\n\n"
        ),
        "{log}"
    );
}

#[tokio::test]
async fn git_that_cannot_answer_in_time_is_reported_with_the_tools_own_words() {
    let fakes = Fakes::new();
    let slow = fakes.install("git", "[credential fill]\nsleep_ms=2000\n");
    let err = SignIns::new(ToolPaths::new(None, Some(slow)))
        .with_window(Duration::from_millis(150))
        .begin(&git_spec())
        .await
        .unwrap_err();
    assert_eq!(
        err,
        SignInError::Ended(Tool::Git, "git did not answer in time".into())
    );
}

#[tokio::test]
async fn git_that_ends_at_once_without_an_answer_is_reported() {
    let fakes = Fakes::new();
    let git = fakes.install("git", "[credential fill]\nexit=1\n");
    let err = SignIns::new(ToolPaths::new(None, Some(git)))
        .begin(&git_spec())
        .await
        .unwrap_err();
    assert_eq!(err, SignInError::Ended(Tool::Git, String::new()));
    assert_eq!(err.to_string(), "git ended without signing in");
}

#[tokio::test]
async fn git_that_is_still_running_after_the_early_wait_is_taken_to_wait_on_the_user() {
    let fakes = Fakes::new();
    let git = fakes.install(
        "git",
        &format!(
            "[credential fill]\nsleep_ms=700\nstdout=protocol=https\\nhost=dev.azure.com\\npath=acme\\nusername=me\\npassword={CANARY}\\n\n\
             [credential approve]\nexit=0\n"
        ),
    );
    let signin = SignIns::new(ToolPaths::new(None, Some(git.clone())))
        .with_early_wait(Duration::from_millis(150));
    assert_eq!(
        signin.begin(&git_spec()).await.unwrap(),
        SignInStart::default()
    );
    // The window is still open: a second click returns the same answer and starts nothing.
    assert_eq!(
        signin.begin(&git_spec()).await.unwrap(),
        SignInStart::default()
    );
    assert_eq!(Fakes::log(&git).matches("credential fill").count(), 1);
    let log = wait_for(&git, "credential approve").await;
    assert!(log.contains("credential approve"), "{log}");
}

/// Git drops `path` from an HTTP credential unless `credential.useHttpPath` is on, before any
/// helper sees it. The approve after a sign-in must keep it, as the `fill` did: else the helper
/// stores a host-wide entry (over the user's own one for that host and name) that Puddle's own
/// path-scoped `fill` never finds. Real Git with its `store` helper, in a scratch configuration.
#[tokio::test]
async fn git_sign_in_keeps_the_answer_for_the_path_it_signed_in_to() {
    let fakes = Fakes::new();
    let scratch = tempfile::tempdir().unwrap();
    let store = scratch.path().join("credentials");
    let mine = "https://me:the-users-own@dev.azure.com\n";
    std::fs::write(&store, mine).unwrap();
    let global = scratch.path().join("gitconfig");
    std::fs::write(&global, "").unwrap();
    // Git runs a helper through a shell, which reads backslashes as escapes.
    let store_arg = store.display().to_string().replace('\\', "/");
    let git = fakes.install(
        "git",
        &format!(
            "[credential fill]\nstdout=protocol=https\\nhost=dev.azure.com\\npath=acme\\nusername=me\\npassword={CANARY}\\n\n\
             [credential approve]\nrun={}\nenv=GIT_CONFIG_NOSYSTEM=1\nenv=GIT_CONFIG_GLOBAL={}\n\
             env=GIT_CONFIG_COUNT=1\nenv=GIT_CONFIG_KEY_0=credential.helper\nenv=GIT_CONFIG_VALUE_0=store --file={store_arg}\n",
            real_git().display(),
            global.display(),
        ),
    );
    let signin = SignIns::new(ToolPaths::new(None, Some(git.clone())));
    signin.begin(&git_spec()).await.unwrap();
    wait_for(&git, "credential approve").await;
    let stored = eventually(
        "the helper to store the sign-in",
        Duration::from_secs(10),
        || {
            let text = std::fs::read_to_string(&store).unwrap();
            if text.contains(CANARY) {
                Ok(text)
            } else {
                Err(text)
            }
        },
    )
    .await;
    let lines: Vec<&str> = stored.lines().collect();
    assert!(
        lines.contains(&format!("https://me:{CANARY}@dev.azure.com/acme").as_str()),
        "{stored}"
    );
    assert!(lines.contains(&mine.trim_end()), "{stored}");
}
