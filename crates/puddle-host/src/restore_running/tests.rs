// SPDX-License-Identifier: AGPL-3.0-or-later
use puddle_services::doctor::{FakeDoctor, NoDoctor};

use super::*;

fn failing(titles_and_summaries: &[(usize, &str)]) -> DoctorReport {
    let mut report = FakeDoctor::healthy();
    report.ok = false;
    for (at, summary) in titles_and_summaries {
        report.checks[*at].status = DoctorStatus::Fail;
        (*summary).clone_into(&mut report.checks[*at].summary);
    }
    report
}

#[test]
fn a_healthy_report_has_no_failure() {
    assert_eq!(failed(&FakeDoctor::healthy()), None);
}

#[test]
fn a_warning_is_no_failure() {
    let mut report = FakeDoctor::healthy();
    report.checks[0].status = DoctorStatus::Warn;
    assert_eq!(failed(&report), None);
}

#[test]
fn failed_checks_are_named_with_what_they_found() {
    assert_eq!(
        failed(&failing(&[(1, "KVM is missing"), (3, "no answer")])).as_deref(),
        Some("the system check fails (Hypervisor: KVM is missing; Runtime starts: no answer)")
    );
}

#[tokio::test]
async fn the_refusal_is_the_failed_checks_or_nothing() {
    let doctor = FakeDoctor::new();
    assert_eq!(refusal(&doctor).await, None);
    doctor.set(failing(&[(2, "wrong version")]));
    assert_eq!(
        refusal(&doctor).await.as_deref(),
        Some("the system check fails (Bundled runtime: wrong version)")
    );
}

#[tokio::test]
async fn a_check_that_cannot_run_refuses_too() {
    assert_eq!(
        refusal(&NoDoctor).await.as_deref(),
        Some("the system check could not run: the system check is not available in this build")
    );
}
