// SPDX-License-Identifier: AGPL-3.0-or-later
use serde_json::json;

use super::*;

#[test]
fn a_ready_page_gives_its_result_and_its_console() {
    let outcome = parse_reply(
        "{\"ok\":true,\"result\":{\"n\":3},\"console\":[\"log: hi\"],\"pageErrors\":[]}",
    )
    .expect("answer");
    assert_eq!(outcome.result, json!({"n": 3}));
    assert_eq!(outcome.console, ["log: hi"]);
    assert_eq!(outcome.page_errors, Vec::<String>::new());
}

#[test]
fn a_failed_page_names_the_reason_the_console_and_the_page_errors() {
    let err = parse_reply(
            "{\"ok\":false,\"error\":\"waiting failed\",\"console\":[\"error: boom\"],\"pageErrors\":[\"Error: x\"]}",
        )
        .expect_err("not ok");
    let text = err.to_string();
    assert!(text.contains("waiting failed"), "{text}");
    assert!(text.contains("error: boom"), "{text}");
    assert!(text.contains("Error: x"), "{text}");
}

#[test]
fn an_unreadable_answer_is_an_error_not_a_pass() {
    let err = parse_reply("{not json").expect_err("bad json");
    assert!(err.to_string().contains("unreadable"), "{err}");
}

/// Unix only: the stand-in for node is a shell script that ignores node's arguments.
#[cfg(unix)]
mod process {
    use std::time::Duration;

    use serde_json::json;

    use super::super::Driver;
    use crate::browser::Node;
    use crate::env::tests::TempDir;

    fn spawn(script: &str, grace: Duration) -> (TempDir, Driver) {
        let dir = TempDir::new("driver");
        let program = dir.path().join("fake-node.sh");
        puddle_test_kit::write_executable(&program, script);
        let driver = Driver::spawn(
            &Node::new(&program),
            "",
            &[],
            grace,
            "test client",
            "closing",
        )
        .expect("spawn");
        (dir, driver)
    }

    const SEQ_OF: &str = "seq=$(printf '%s' \"$line\" | sed 's/.*\"seq\":\\([0-9]*\\).*/\\1/')";

    #[tokio::test]
    async fn a_late_answer_does_not_answer_the_next_call() {
        // The first answer comes a second late; the second command is answered at once after it.
        let script = format!(
            "#!/bin/sh\nn=0\nwhile read line; do\n{SEQ_OF}\nn=$((n+1))\n[ $n -eq 1 ] && sleep 1\necho \"{{\\\"ok\\\":true,\\\"seq\\\":$seq,\\\"result\\\":$n}}\"\ndone\n"
        );
        let (_dir, mut driver) = spawn(&script, Duration::from_millis(100));
        let err = driver
            .call(&json!({"op": "first"}), Duration::from_millis(100))
            .await
            .expect_err("times out");
        assert!(err.to_string().contains("test client"), "{err}");
        let second = driver
            .call(&json!({"op": "second"}), Duration::from_secs(5))
            .await
            .expect("second answer");
        assert_eq!(second.result, json!(2));
    }

    #[tokio::test]
    async fn an_answer_to_a_command_never_sent_is_an_error() {
        let script =
            "#!/bin/sh\nwhile read line; do\necho '{\"ok\":true,\"seq\":99,\"result\":1}'\ndone\n";
        let (_dir, mut driver) = spawn(script, Duration::from_secs(2));
        let err = driver
            .call(&json!({"op": "x"}), Duration::from_secs(5))
            .await
            .expect_err("out of sequence");
        assert!(err.to_string().contains("only 1 was sent"), "{err}");
    }

    #[tokio::test]
    async fn a_driver_that_fills_its_stderr_is_not_blocked() {
        let script = format!(
            "#!/bin/sh\nwhile read line; do\n{SEQ_OF}\nhead -c 1048576 /dev/zero | tr '\\0' x >&2\necho \"{{\\\"ok\\\":true,\\\"seq\\\":$seq,\\\"result\\\":1}}\"\ndone\n"
        );
        let (_dir, mut driver) = spawn(&script, Duration::from_secs(2));
        let outcome = driver
            .call(&json!({"op": "noisy"}), Duration::from_secs(5))
            .await
            .expect("answer after a megabyte of stderr");
        assert_eq!(outcome.result, json!(1));
    }

    fn alive(pid: &str) -> bool {
        std::process::Command::new("kill")
            .args(["-0", pid])
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    #[tokio::test]
    async fn dropping_a_driver_ends_the_processes_it_started() {
        let dir = TempDir::new("group");
        let pidfile = dir.path().join("child.pid");
        let script = format!(
            "#!/bin/sh\nsleep 300 &\necho $! > '{}'\nwait\n",
            pidfile.display()
        );
        let (_keep, driver) = spawn(&script, Duration::from_secs(1));
        let pid = puddle_test_kit::eventually(
            "the driver's child wrote its pid",
            Duration::from_secs(10),
            || {
                std::fs::read_to_string(&pidfile)
                    .ok()
                    .map(|t| t.trim().to_owned())
                    .filter(|t| !t.is_empty())
            },
        )
        .await;
        assert!(alive(&pid));
        drop(driver);
        puddle_test_kit::eventually(
            "the driver's child ended with the driver",
            Duration::from_secs(5),
            || !alive(&pid),
        )
        .await;
    }
}
