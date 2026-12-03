// SPDX-License-Identifier: AGPL-3.0-or-later
use super::{assert_one_test_passed, passed_count, rerun, rerun_args, test_path};

/// The test the parents below run in a child; it passes when run alone.
#[test]
fn the_test_a_child_reruns() {}

fn rerun_output(path: &str) -> std::process::Output {
    rerun(path).output().unwrap()
}

#[test]
fn a_child_that_runs_exactly_one_test_is_accepted() {
    let path = test_path(module_path!(), "the_test_a_child_reruns");
    assert_eq!(path, "child_test::tests::the_test_a_child_reruns");
    assert_one_test_passed(&rerun_output(&path));
}

#[test]
#[should_panic(expected = "the child must run exactly one test")]
fn a_filter_that_matches_nothing_is_rejected_although_the_child_exits_zero() {
    // The bare name, without its module: libtest finds no test, prints "running 0 tests", exits 0.
    let output = rerun_output("the_test_a_child_reruns");
    assert!(
        output.status.success(),
        "the premise: a vacuous child exits 0"
    );
    assert_one_test_passed(&output);
}

#[test]
#[should_panic(expected = "the child test failed")]
fn a_child_that_exits_with_an_error_is_rejected() {
    let mut output = rerun_output(&test_path(module_path!(), "the_test_a_child_reruns"));
    output.status = failing_status();
    assert_one_test_passed(&output);
}

#[cfg(unix)]
fn failing_status() -> std::process::ExitStatus {
    std::process::Command::new("false").status().unwrap()
}

#[cfg(windows)]
fn failing_status() -> std::process::ExitStatus {
    std::process::Command::new("cmd")
        .args(["/C", "exit 1"])
        .status()
        .unwrap()
}

#[test]
fn the_passed_count_is_read_from_the_result_line() {
    let ok = |n: u64, filtered: u64| {
        format!(
            "running {n} tests\ntest result: ok. {n} passed; 0 failed; 0 ignored; 0 measured; {filtered} filtered out; finished in 0.00s\n"
        )
    };
    assert_eq!(passed_count(&ok(0, 9)), Some(0));
    assert_eq!(passed_count(&ok(1, 9)), Some(1));
    assert_eq!(passed_count(&ok(11, 0)), Some(11));
    assert_eq!(passed_count("the child died before libtest finished"), None);
}

#[test]
fn a_test_path_drops_the_crate_and_keeps_the_modules() {
    assert_eq!(test_path("tests", "a"), "a");
    assert_eq!(test_path("fake_host::churn", "a"), "churn::a");
    assert_eq!(test_path("puddle_app::tray::tests", "a"), "tray::tests::a");
    assert_eq!(rerun_args("x::y")[1], "x::y");
}
