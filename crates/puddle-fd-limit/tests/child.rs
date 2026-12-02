// SPDX-License-Identifier: AGPL-3.0-or-later
//! A child of a process that raised its limit starts with the limit the process started with
//! (one test per binary: the limit is per process).
#![cfg(unix)]

use std::process::Command;

use puddle_fd_limit::Reach;
use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};

#[test]
fn a_child_starts_with_the_soft_limit_the_process_started_with_while_the_process_keeps_the_raise() {
    let soft_limit_seen_by = |command: &mut Command| {
        let out = command.args(["-c", "ulimit -Sn"]).output().unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    let hard = getrlimit(Resource::Nofile).maximum;
    let low = Rlimit {
        current: Some(1024),
        maximum: hard,
    };
    setrlimit(Resource::Nofile, low).expect("lower the soft open-file limit to 1024");
    let limit = puddle_fd_limit::raise_open_file_limit(Reach::Soft);
    assert!(
        limit.soft > Some(1024) || hard.is_some_and(|h| h <= 1024),
        "{limit}"
    );

    // Without the hook the child inherits the raised limit (what the finding reported).
    let inherited = soft_limit_seen_by(&mut Command::new("sh"));
    assert_eq!(
        inherited,
        limit
            .soft
            .map_or_else(|| "unlimited".into(), |s| s.to_string())
    );

    let mut command = Command::new("sh");
    puddle_fd_limit::start_children_at_original_limit(&mut command);
    assert_eq!(soft_limit_seen_by(&mut command), "1024");

    // The process itself keeps what it raised.
    assert_eq!(getrlimit(Resource::Nofile).current, limit.soft);
}
