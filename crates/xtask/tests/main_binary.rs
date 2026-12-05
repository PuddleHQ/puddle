// SPDX-License-Identifier: AGPL-3.0-or-later
//! The `xtask` program itself: what it prints and how it exits, as `cargo xtask` runs it.

use std::process::Command;

#[test]
fn help_prints_the_usage_on_stdout_and_succeeds() {
    let out = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .arg("help")
        .output()
        .unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains("openapi"), "{stdout}");
    assert_eq!(out.stderr, Vec::<u8>::new());
}

#[test]
fn an_unknown_command_fails_with_the_error_on_stderr() {
    let out = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .arg("no-such-command")
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        stderr.starts_with("xtask: ") && stderr.contains("unknown command no-such-command"),
        "{stderr}"
    );
    assert_eq!(out.stdout, Vec::<u8>::new());
}
