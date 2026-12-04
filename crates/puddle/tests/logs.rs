// SPDX-License-Identifier: AGPL-3.0-or-later
//! `puddle logs bundle` run as a user would: the path is printed and the file is a gzip archive;
//! a path that cannot be written is a message on stderr, exit code 1 and no file.
#![expect(
    clippy::unwrap_used,
    reason = "test helpers outside #[test] fns fail the test by panicking"
)]

use std::process::{Command, Output};

fn bundle(data: &std::path::Path, output: &std::path::Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_puddle"))
        .args(["logs", "bundle", "--data-dir"])
        .arg(data)
        .arg("--output")
        .arg(output)
        .output()
        .unwrap()
}

#[test]
fn the_bundle_is_written_and_its_path_printed() {
    let root = tempfile::tempdir().unwrap();
    let out = root.path().join("bundle.tar.gz");
    let result = bundle(root.path(), &out);
    assert_eq!(result.status.code(), Some(0), "{result:?}");
    let stdout = String::from_utf8(result.stdout).unwrap();
    assert!(
        stdout.starts_with(&format!("log bundle written to {}", out.display())),
        "{stdout}"
    );
    let bytes = std::fs::read(&out).unwrap();
    assert_eq!(bytes.get(..2), Some(&[0x1f, 0x8b][..]), "not a gzip file");
}

#[test]
fn a_path_that_cannot_be_written_fails_with_a_message_and_leaves_no_file() {
    let root = tempfile::tempdir().unwrap();
    let out = root.path().join("missing-folder").join("bundle.tar.gz");
    let result = bundle(root.path(), &out);
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    assert_eq!(result.stdout, b"");
    let stderr = String::from_utf8(result.stderr).unwrap();
    assert!(
        stderr.starts_with(&format!("puddle: cannot write {}", out.display())),
        "{stderr}"
    );
    assert!(!out.exists());
}
