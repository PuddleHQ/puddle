// SPDX-License-Identifier: AGPL-3.0-or-later
//! A test that runs itself again as a child process, and proof that the child ran it.
//!
//! libtest exits 0 when its filter matches nothing ("running 0 tests"), so a parent that only
//! checks the child's exit status passes without testing anything the moment the filter and the
//! test's real path differ (a test in a module is `module::name`, not `name`). [`rerun`] builds the
//! filter from the real path and [`assert_one_test_passed`] fails unless libtest reports exactly
//! one test passed.

use std::process::{Command, Output};

/// The name libtest gives a test, from the `module_path!()` of the file it is in and its function
/// name: the crate's own name leads `module_path!()` and not libtest's names.
#[must_use]
pub fn test_path(module_path: &str, name: &str) -> String {
    match module_path.split_once("::") {
        Some((_, inside)) => format!("{inside}::{name}"),
        None => name.to_owned(),
    }
}

/// This test binary, started to run only the test `path` (see [`test_path`]) with its output not
/// captured. The caller adds its environment, wrappers and pipes, then checks the result with
/// [`assert_one_test_passed`] (or [`passed_count`] when it reads the output itself).
#[must_use]
pub fn rerun(path: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().expect("this test binary's path"));
    command.args(rerun_args(path));
    command
}

/// The arguments [`rerun`] passes, for a caller that puts a wrapper (`unshare`, `sh -c`) in front.
#[must_use]
pub fn rerun_args(path: &str) -> [&str; 4] {
    ["--exact", path, "--nocapture", "--test-threads=1"]
}

/// The number libtest printed as passed in its final `test result:` line, or `None` when the
/// output has no such line (the child died first, or did not run libtest).
#[must_use]
pub fn passed_count(stdout: &str) -> Option<u64> {
    let line = stdout
        .lines()
        .rev()
        .find(|l| l.trim_start().starts_with("test result:"))?;
    let (_, rest) = line.split_once("test result:")?;
    rest.split(';')
        .find_map(|part| part.trim().strip_suffix("passed"))
        .and_then(|n| n.trim().rsplit(' ').next())
        .and_then(|n| n.parse().ok())
}

/// Panics unless the child exited successfully and libtest reports exactly one test passed.
pub fn assert_one_test_passed(output: &Output) {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let report = format!(
        "--- stdout\n{stdout}\n--- stderr\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.status.success(),
        "the child test failed: {}\n{report}",
        output.status
    );
    assert_eq!(
        passed_count(&stdout),
        Some(1),
        "the child must run exactly one test (a filter that matches nothing exits 0 too)\n{report}"
    );
}

#[cfg(test)]
mod tests;
