// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

#[test]
fn a_step_reports_its_longest_time_against_its_limit() {
    let h = Headroom::default();
    h.note("setup", Duration::from_mins(30), Duration::from_secs(40));
    h.note("setup", Duration::from_mins(30), Duration::from_secs(90));
    h.note("setup", Duration::from_mins(30), Duration::from_secs(50));
    h.note(
        "request",
        Duration::from_secs(30),
        Duration::from_millis(1500),
    );
    assert_eq!(
        h.lines(),
        [
            "limit setup: longest 90.0 s of 1800 s (5 % used), 3 time(s)",
            "limit request: longest 1.5 s of 30 s (5 % used), 1 time(s)",
        ]
    );
}

#[test]
fn a_run_that_noted_nothing_reports_nothing() {
    assert_eq!(Headroom::default().lines(), Vec::<String>::new());
}
