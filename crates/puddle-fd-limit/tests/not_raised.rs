// SPDX-License-Identifier: AGPL-3.0-or-later
//! A child of a process that never raised its limit is left as it is (one test per binary: the
//! raise is a per-process fact).
#![cfg(unix)]

use std::process::Command;

#[test]
fn a_child_of_a_process_that_never_raised_its_limit_inherits_the_one_it_has() {
    let soft_limit = |command: &mut Command| {
        let out = command.args(["-c", "ulimit -Sn"]).output().unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    let plain = soft_limit(&mut Command::new("sh"));
    let mut command = Command::new("sh");
    puddle_fd_limit::start_children_at_original_limit(&mut command);
    assert_eq!(soft_limit(&mut command), plain);
}
