// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

#[test]
fn outside_windows_every_process_is_the_worker() {
    assert_eq!(supervise().unwrap(), Role::Worker);
}

#[test]
fn a_process_without_the_role_variable_is_not_the_worker() {
    assert!(!is_worker());
}
