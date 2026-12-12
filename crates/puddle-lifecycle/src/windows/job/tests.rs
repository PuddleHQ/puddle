// SPDX-License-Identifier: AGPL-3.0-or-later
use std::os::windows::io::AsHandle;
use std::process::Command;

use super::*;

#[test]
fn this_process_and_its_children_are_in_the_job() {
    contain_this_process().unwrap();
    contain_this_process().unwrap();
    let job = JOB.get().unwrap();
    assert!(job.contains_current_process().unwrap());
    // A child created without flags inherits the job.
    let mut child = Command::new("cmd")
        .args(["/c", "ping", "-n", "3", "127.0.0.1"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let inside = job.contains(child.as_handle()).unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(inside, "child process is not in the job");
    release_kill_on_close().unwrap();
}

#[test]
fn a_program_started_outside_the_job_is_not_in_it() {
    contain_this_process().unwrap();
    let job = JOB.get().unwrap();
    let mut child = puddle_process::command_outside_job("cmd");
    let mut child = child
        .args(["/c", "ping", "-n", "3", "127.0.0.1"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap_or_else(|e| {
            panic!(
                "start outside the job: {e} (raw os error {:?})",
                e.raw_os_error()
            )
        });
    let inside = job.contains(child.as_handle()).unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(!inside, "child process is still in the job");
    release_kill_on_close().unwrap();
}
