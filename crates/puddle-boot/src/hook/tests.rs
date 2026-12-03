// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

#[test]
fn the_report_lists_the_files_the_hook_put_back() {
    let report = BootReport {
        duration: Duration::ZERO,
        stdout: "puddle-boot: sysctls set\npuddle-boot: replaced /etc/a b\n\
                     puddle-boot: replaced /etc/c\npuddle-boot: ready\n"
            .into(),
        ..Default::default()
    };
    assert_eq!(report.replaced_files(), ["/etc/a b", "/etc/c"]);
    assert_eq!(
        BootReport::default().replaced_files(),
        <[String; 0]>::default()
    );
}

#[test]
fn the_report_names_an_entrypoint_that_failed_at_once() {
    let said = |stdout: &str| BootReport {
        duration: Duration::ZERO,
        stdout: stdout.into(),
        ..Default::default()
    };
    assert_eq!(
            said("puddle-boot: entrypoint chained: x\npuddle-boot: entrypoint exited with status 127: x: not found\n")
                .entrypoint_failure(),
            Some("127: x: not found".to_owned())
        );
    assert_eq!(
        said("puddle-boot: entrypoint chained: x\n").entrypoint_failure(),
        None
    );
    assert_eq!(BootReport::default().entrypoint_failure(), None);
}

#[test]
fn the_report_says_when_the_session_user_has_no_sudo() {
    let said = |stdout: &str| BootReport {
        duration: Duration::ZERO,
        stdout: stdout.into(),
        ..Default::default()
    };
    assert!(
        said(
            "puddle-boot: session user agent (uid 1000), no sudo in this image\n\
                 puddle-boot: session user cannot become root: no sudo\n"
        )
        .session_user_has_no_sudo()
    );
    assert!(
        !said("puddle-boot: session user agent (uid 1000), sudo at /usr/bin/sudo\n")
            .session_user_has_no_sudo()
    );
    assert!(
        !said("puddle-boot: session user cannot become root: no sudo, x\n")
            .session_user_has_no_sudo()
    );
    assert!(!BootReport::default().session_user_has_no_sudo());
}

#[test]
fn the_report_names_the_kubernetes_tools_the_hook_found() {
    let said = |stdout: &str| BootReport {
        duration: Duration::ZERO,
        stdout: stdout.into(),
        ..Default::default()
    };
    assert_eq!(
        said("puddle-boot: ready\npuddle-boot: kubernetes tools kind minikube\n")
            .kubernetes_tools(),
        ["kind", "minikube"]
    );
    // A name the hook never looks for is not taken on trust.
    assert_eq!(
        said("puddle-boot: kubernetes tools k3d helm\n").kubernetes_tools(),
        ["k3d"]
    );
    assert_eq!(
        said("puddle-boot: ready\n").kubernetes_tools(),
        <[String; 0]>::default()
    );
    assert_eq!(
        BootReport::default().kubernetes_tools(),
        <[String; 0]>::default()
    );
}

#[test]
fn the_report_names_the_guests_git_version() {
    let said = |stdout: &str| BootReport {
        duration: Duration::ZERO,
        stdout: stdout.into(),
        ..Default::default()
    };
    assert_eq!(
        said("puddle-boot: git version 2.39.5\n").git_version(),
        Some((2, 39))
    );
    assert_eq!(
        said("puddle-boot: git version 2.34.1.windows.1\n").git_version(),
        Some((2, 34))
    );
    assert_eq!(
        said("puddle-boot: git version 2.39.3 (Apple Git-146)\n").git_version(),
        Some((2, 39))
    );
    assert_eq!(
        said("puddle-boot: git version unknown\n").git_version(),
        None
    );
    assert_eq!(said("puddle-boot: ready\n").git_version(), None);
}

#[test]
fn classify_sorts_outcomes() {
    assert_eq!(
        classify(Ok(ExecOutput::new(0, "puddle-boot: ready\n", ""))),
        Ok("puddle-boot: ready\n".into())
    );
    assert_eq!(
        classify(Ok(ExecOutput::new(1, "", "puddle-boot: error: x\n"))),
        Err(BootFailure::Exited {
            code: 1,
            stderr: "puddle-boot: error: x".into()
        })
    );
    assert!(matches!(
        classify(Ok(ExecOutput::new(127, "", "exec: /bin/sh: not found"))),
        Err(BootFailure::NoShell { .. })
    ));
    assert!(matches!(
        classify(Ok(ExecOutput::new(
            127,
            "",
            "bash: /puddle/boot.sh: No such file or directory"
        ))),
        Err(BootFailure::Exited { code: 127, .. })
    ));
    let spawn = ComputeError::Runtime {
        op: "exec",
        message: "spawn /bin/sh: No such file or directory (os error 2)".into(),
    };
    let err = classify(Err(spawn)).unwrap_err();
    assert!(
        err.to_string().contains("no POSIX shell at /bin/sh"),
        "{err}"
    );
    let timeout = ComputeError::ExecTimeout {
        sandbox: "a".into(),
        program: "/bin/sh".into(),
        timeout: Duration::from_secs(1),
    };
    assert_eq!(
        classify(Err(timeout.clone())),
        Err(BootFailure::Exec(timeout))
    );
}

#[test]
fn stderr_keeps_its_end() {
    let long = format!("{}é{}", "a".repeat(STDERR_LIMIT), "the error");
    let t = tail(&long);
    assert!(t.starts_with("..."));
    assert!(t.ends_with("the error"));
    assert!(t.len() <= STDERR_LIMIT + 3);
    assert_eq!(tail("short"), "short");
    // Exactly the limit is kept whole; one byte more is cut.
    // A cut that lands inside a character moves on to the next boundary.
    let straddling = format!("a\u{e9}{}", "b".repeat(8191));
    assert_eq!(tail(&straddling), format!("...{}", "b".repeat(8191)));
    assert_eq!(STDERR_LIMIT, 8192);
    let exact = "a".repeat(8192);
    assert_eq!(tail(&exact), exact);
    assert_eq!(tail(&format!("b{exact}")), format!("...{exact}"));
}

#[test]
fn hook_settings() {
    let h = BootHook::default()
        .with_timeout(Duration::from_secs(1))
        .with_ready_wait(Duration::from_secs(2));
    assert_eq!(h.timeout, Duration::from_secs(1));
    assert_eq!(h.ready_wait, Duration::from_secs(2));
    assert_eq!(BootHook::new().timeout, BootHook::DEFAULT_TIMEOUT);
}

#[test]
fn hostile_left_files_name_only_merged_files_once_with_a_cut_clean_reason() {
    use std::fmt::Write as _;
    let docker = "/root/.docker/config.json";
    let long = format!("bad\x1b[2J\rfaked{}", "x".repeat(10 * 1024));
    let mut stdout = String::new();
    for i in 0..1000 {
        let _ = writeln!(stdout, "puddle-boot: /tmp/forged-{i} left as it is: {long}");
        let _ = writeln!(stdout, "puddle-boot: {docker} left as it is: {i} {long}");
    }
    let report = BootReport {
        stdout,
        merged: vec![docker.to_owned(), "/etc/ssh/ssh_config".to_owned()],
        ..Default::default()
    };
    let left = report.left_files();
    assert_eq!(left.len(), 1);
    let (path, why) = &left[0];
    assert_eq!(*path, docker);
    assert!(why.starts_with("0 bad?[2J?faked"), "{why}");
    assert_eq!(why.chars().count(), MAX_LEFT_REASON_CHARS);
    assert_eq!(BootReport::default().left_files(), []);
}

#[test]
fn a_cut_stderr_says_so_in_the_failure() {
    let mut out = ExecOutput::new(1, "", "puddle-boot: error: x\n");
    out.stderr_truncated = true;
    assert_eq!(
        classify(Ok(out)),
        Err(BootFailure::Exited {
            code: 1,
            stderr: "puddle-boot: error: x\n(the rest of the output was cut)".into()
        })
    );
}

#[test]
fn the_boot_hook_request_caps_its_output() {
    let plan = BootPlan::builder(&puddle_compute::ImageConfig::default())
        .no_agent()
        .build()
        .unwrap();
    assert_eq!(
        plan.exec_request(Duration::from_secs(1)).max_output,
        Some(BootPlan::HOOK_MAX_OUTPUT)
    );
}

#[test]
fn hostile_replaced_and_entrypoint_lines_are_cut_and_clean() {
    let long = "x".repeat(MAX_LEFT_REASON_CHARS + 50);
    let report = BootReport {
        stdout: format!(
            "puddle-boot: replaced /etc/a\x1b[2Jb\npuddle-boot: entrypoint exited with status 1: \x07{long}\n"
        ),
        ..Default::default()
    };
    assert_eq!(report.replaced_files(), ["/etc/a?[2Jb"]);
    let failure = report.entrypoint_failure().unwrap();
    assert!(failure.starts_with("1: ?x"));
    assert_eq!(failure.chars().count(), MAX_LEFT_REASON_CHARS);
    assert!(!failure.chars().any(char::is_control));
}

#[test]
fn a_runtime_error_that_is_not_a_missing_program_stays_an_exec_failure() {
    let other = ComputeError::Runtime {
        op: "exec",
        message: "the VM went away".into(),
    };
    assert_eq!(classify(Err(other.clone())), Err(BootFailure::Exec(other)));
    assert!(spawn_not_found("spawn x: No such file or directory"));
    assert!(spawn_not_found("x: NOT FOUND"));
    assert!(!spawn_not_found("the VM went away"));
}

#[test]
fn a_failed_boot_says_whether_its_sandbox_may_still_run() {
    let stop = || {
        Some(Box::new(ComputeError::Runtime {
            op: "stop",
            message: "vm stuck".into(),
        }))
    };
    let failure = || {
        Box::new(BootFailure::Exited {
            code: 1,
            stderr: String::new(),
        })
    };
    let hook = |stop_error| BootError::Hook {
        sandbox: "a".into(),
        failure: failure(),
        stop_error,
    };
    let not_kept = |stop_error| BootError::NotKept {
        sandbox: "a".into(),
        reason: "shutting down".into(),
        stop_error,
    };
    assert!(hook(stop()).left_running());
    assert!(not_kept(stop()).left_running());
    assert!(!hook(None).left_running());
    assert!(!not_kept(None).left_running());

    assert_eq!(
        hook(None).to_string(),
        "workspace \"a\" failed its boot hook and was stopped: boot hook exited with status 1: "
    );
    assert_eq!(
        not_kept(stop()).to_string(),
        "workspace \"a\" was not taken over and could not be stopped either (runtime failed to stop: vm stuck), so it may still be running: shutting down"
    );
}
