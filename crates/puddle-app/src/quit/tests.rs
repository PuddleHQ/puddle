// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

#[test]
fn a_second_launch_during_the_start_is_told_the_app_is_starting() {
    let notice = Phase::Starting.second_start_notice().unwrap();
    assert_eq!(notice.title, "Puddle is starting");
    assert_eq!(notice.body, "");
    assert_eq!(notice.request, None);
}

#[test]
fn a_second_launch_during_the_quit_is_told_to_wait_and_start_again() {
    let notice = Phase::Quitting.second_start_notice().unwrap();
    assert_eq!(notice.title, "Puddle is still quitting");
    assert_eq!(notice.body, "Start it again once it has closed.");
}

#[test]
fn a_second_launch_while_running_stays_quiet() {
    assert!(Phase::Running.second_start_notice().is_none());
}

#[test]
fn a_new_app_is_starting_and_not_hurried() {
    let quit = Quit::default();
    assert_eq!(quit.phase(), Phase::Starting);
    assert!(!quit.is_hurried());
    quit.set_phase(Phase::Quitting);
    quit.hurry();
    assert_eq!(quit.phase(), Phase::Quitting);
    assert!(quit.is_hurried());
}

#[test]
fn a_hurried_quit_skips_the_extension_host_wait() {
    assert_eq!(extension_host_wait(true), Duration::ZERO);
    assert_eq!(extension_host_wait(false), QUIT_CLEANUP_WAIT);
}
