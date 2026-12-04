// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

fn dir(tag: &str) -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(&format!("puddle-msb-logs-{tag}-"))
        .tempdir()
        .unwrap()
}

#[test]
fn keep_copies_the_files_and_tolerates_a_missing_dir() {
    let tmp = dir("keep");
    let d = tmp.path();
    let from = d.join("sb").join("logs");
    std::fs::create_dir_all(from.join("nested")).unwrap();
    std::fs::write(from.join("runtime.log"), b"vmm").unwrap();
    std::fs::write(from.join("kernel.log"), b"").unwrap();
    let to = d.join("kept").join("sb").join("logs");
    keep(&from, &to);
    assert_eq!(std::fs::read(to.join("runtime.log")).unwrap(), b"vmm");
    assert!(to.join("kernel.log").is_file());
    assert!(!to.join("nested").exists());
    let none = d.join("kept").join("never-booted");
    keep(&d.join("missing"), &none);
    assert!(!none.exists());
}

#[test]
fn a_destination_that_cannot_be_made_keeps_nothing_and_does_not_fail() {
    let tmp = dir("blocked");
    let from = tmp.path().join("sb").join("logs");
    std::fs::create_dir_all(&from).unwrap();
    std::fs::write(from.join("runtime.log"), b"vmm").unwrap();
    // a file where the destination's parent folder should be
    let blocker = tmp.path().join("kept");
    std::fs::write(&blocker, b"in the way").unwrap();
    keep(&from, &blocker.join("sb").join("logs"));
    assert!(blocker.is_file());
}
