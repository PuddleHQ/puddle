// SPDX-License-Identifier: AGPL-3.0-or-later
use axum::Router;
use axum::routing::post;
use tokio::net::TcpListener;

use super::*;

#[tokio::test]
async fn a_call_sends_the_method_the_token_and_the_body() {
    let app = Router::new().route(
        "/api/x",
        post(|headers: http::HeaderMap, body: String| async move {
            let auth = headers
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_owned();
            format!("{{\"auth\":\"{auth}\",\"body\":{body}}}")
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let api = Target {
        addr: addr.to_string(),
        token: Some("t0k".to_owned()),
    };
    let (code, body) = call_json(&api, "POST", "/api/x", Some(&json!({"a": 1}))).await;
    assert_eq!(code, 200);
    assert_eq!(body, json!({"auth": "Bearer t0k", "body": {"a": 1}}));
    let (code, _) = call_json(&api, "GET", "/api/x", None).await;
    assert_eq!(code, 405);
}

#[tokio::test]
async fn a_call_to_nothing_is_status_0_with_the_error() {
    let api = Target {
        addr: "127.0.0.1:1".to_owned(),
        token: None,
    };
    let (code, body) = call_json(&api, "GET", "/", None).await;
    assert_eq!(code, 0);
    assert!(body["error"].is_string(), "{body}");
}

#[cfg(target_os = "linux")]
#[test]
fn the_processes_below_a_process_are_found() {
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let below = descendants(std::process::id());
    let pid = child.id();
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(below.contains(&pid), "{pid} not in {below:?}");
    assert!(!below.contains(&std::process::id()));
}

#[test]
fn each_workspace_has_its_scripts_tag() {
    assert_eq!(workload_tag("qa-soak-build"), "build");
    assert_eq!(workload_tag("qa-soak-js"), "js");
    assert_eq!(workload_tag("qa-soak-agent"), "agent");
    assert_eq!(workload_tag("qa-soak-web"), "web");
}

#[test]
fn the_summary_reads_each_hour_and_the_end() {
    let mut s = Series::default();
    for h in 0..=9_u32 {
        s.push(
            1000 + u64::from(h) * 60,
            "proc.puddle.1.rss_kb",
            f64::from(h),
        );
    }
    let sched = Schedule {
        start: 1000,
        active_secs: 480,
        idle_secs: 120,
        hour: 60,
    };
    let text = summary(&s, sched, "0 finding(s)\n");
    assert!(
        text.contains("| proc.puddle.1.rss_kb | 0 | 4 | 8 | 9 |"),
        "{text}"
    );
    assert!(text.contains("0 finding(s)"), "{text}");
}

#[test]
fn a_run_without_the_memory_it_needs_is_blocked() {
    let dir = tempfile::tempdir().unwrap();
    let opts = Options {
        puddle: dir.path().join("no-program"),
        runtime: None,
        agent: None,
        out: dir.path().to_owned(),
        profile: super::super::plan::SMOKE,
        scripts: None,
        ui: None,
        port: 0,
        min_ram_gib: 1 << 20,
        min_disk_gib: 0,
    };
    let err = preflight(&opts).unwrap_err();
    assert!(err.starts_with("BLOCKED"), "{err}");
    let fine = Options {
        min_ram_gib: 0,
        ..opts
    };
    assert_eq!(preflight(&fine), Ok(()));
}

const DAY: Schedule = Schedule {
    start: 1_000_000,
    active_secs: 8 * 3600,
    idle_secs: 4 * 3600,
    hour: 3600,
};

#[test]
fn an_unreadable_metrics_file_is_an_error_not_a_pass() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let err = verdict(dir, &dir.join("metrics.tsv"), DAY, &[]).unwrap_err();
    assert!(err.contains("metrics.tsv"), "{err}");
    assert!(!dir.join("findings.txt").exists());
}

#[test]
fn an_empty_metrics_file_fails_the_run() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::write(dir.join("metrics.tsv"), "").unwrap();
    let outcome = verdict(dir, &dir.join("metrics.tsv"), DAY, &[]).unwrap();
    assert!(outcome.major, "{:?}", outcome.lines);
}

#[tokio::test]
async fn a_task_that_finished_before_the_run_did_is_a_major_note() {
    let mut dead = tokio::spawn(async {});
    (&mut dead).await.unwrap();
    let note = ended_early(&dead, "sampler").expect("a finished task is a note");
    assert_eq!(note.severity, Severity::Major);
    assert!(note.text.contains("sampler"), "{}", note.text);

    let live = tokio::spawn(std::future::pending::<()>());
    assert!(ended_early(&live, "sampler").is_none());
    live.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn a_command_past_its_limit_is_killed_and_reported() {
    let out = limited_output(
        Command::new("sh").args(["-c", "sleep 30"]),
        Duration::from_millis(200),
    )
    .await
    .unwrap();
    assert!(out.is_none());
    let out = limited_output(
        Command::new("sh").args(["-c", "echo hi"]),
        Duration::from_secs(30),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "hi\n");
}

#[cfg(unix)]
#[tokio::test]
async fn a_guest_round_that_sleeps_ends_as_a_timeout() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = dir.path().join("runtime");
    let scripts = dir.path().join("scripts");
    std::fs::create_dir_all(&runtime).unwrap();
    std::fs::create_dir_all(&scripts).unwrap();
    let msb = runtime.join("msb");
    puddle_test_kit::write_executable(&msb, "#!/bin/sh\nsleep 30\n");
    std::fs::write(scripts.join("round.sh"), "true\n").unwrap();
    let opts = Options {
        puddle: dir.path().join("no-program"),
        runtime: Some(runtime),
        agent: None,
        out: dir.path().to_owned(),
        profile: super::super::plan::SMOKE,
        scripts: Some(scripts),
        ui: None,
        port: 0,
        min_ram_gib: 0,
        min_disk_gib: 0,
    };
    let space = Space {
        name: "qa-soak-build",
        id: "x".to_owned(),
    };
    let (code, text) = guest(
        &opts,
        dir.path(),
        &space,
        "round.sh",
        &[],
        Duration::from_millis(300),
    )
    .await;
    assert_eq!(code, GUEST_TIMEOUT_CODE);
    assert!(text.contains("timed out"), "{text}");
}

#[tokio::test]
async fn stopping_a_server_that_was_already_reaped_signals_nobody() {
    let mut child = Command::new("true").spawn().unwrap();
    child.wait().await.unwrap();
    assert_eq!(child.id(), None);
    let serve = Serve {
        child,
        api: Target {
            addr: "127.0.0.1:0".to_owned(),
            token: None,
        },
        took: Duration::ZERO,
    };
    // `kill -TERM 0` here would end this test process with its whole group.
    serve.term();
    assert_eq!(serve.descendants(), Vec::<u32>::new());
}

#[cfg(unix)]
#[test]
fn a_copied_program_has_the_bytes_and_the_mode_of_the_original() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let from = dir.path().join("from");
    let to = dir.path().join("to");
    puddle_test_kit::write_executable_bytes(&from, b"\0\xffbytes");
    copy_program(&from, &to).unwrap();
    assert_eq!(std::fs::read(&to).unwrap(), b"\0\xffbytes");
    assert_eq!(
        std::fs::metadata(&to).unwrap().permissions().mode() & 0o100,
        0o100,
        "the copy is not executable by its owner"
    );
}

#[cfg(unix)]
#[test]
fn a_program_that_cannot_be_copied_is_an_error_naming_both_paths() {
    let dir = tempfile::tempdir().unwrap();
    let err = copy_program(&dir.path().join("missing"), &dir.path().join("to")).unwrap_err();
    let text = err.to_string();
    assert!(text.contains("missing") && text.contains("to"), "{text}");
    assert!(!dir.path().join("to").exists());
}

#[test]
fn lag_warns_in_serve_log_fail_the_run() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::write(dir.join("metrics.tsv"), "").unwrap();
    let lag = "WARN the runtime woke a timer late late_ms=2000\n".repeat(6);
    std::fs::write(dir.join("serve.log"), lag).unwrap();
    let outcome = verdict(dir, &dir.join("metrics.tsv"), DAY, &[]).unwrap();
    assert!(
        outcome
            .lines
            .iter()
            .any(|l| l.starts_with("MAJOR RuntimeLag serve.log: 6 runtime lag")),
        "{:?}",
        outcome.lines
    );
}
