// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

fn id(s: &str) -> WorkspaceId {
    WorkspaceId::new(s).unwrap()
}

fn file() -> (tempfile::TempDir, RunningAtQuit) {
    let dir = tempfile::tempdir().unwrap();
    let file = RunningAtQuit::new(dir.path().join("running-at-quit.json"));
    (dir, file)
}

#[test]
fn what_is_saved_is_taken_once() {
    let (dir, file) = file();
    let running = BTreeSet::from([id("acme"), id("blue")]);
    file.save(&running);
    assert!(dir.path().join("running-at-quit.json").exists());
    assert_eq!(file.take(), running);
    // A start that took the list deleted it: a crash after it restores nothing.
    assert!(!dir.path().join("running-at-quit.json").exists());
    assert_eq!(file.take(), BTreeSet::new());
}

#[test]
fn saving_nothing_removes_the_file_and_no_file_takes_nothing() {
    let (dir, file) = file();
    assert_eq!(file.take(), BTreeSet::new());
    file.save(&BTreeSet::from([id("acme")]));
    file.save(&BTreeSet::new());
    assert!(!dir.path().join("running-at-quit.json").exists());
    assert_eq!(file.take(), BTreeSet::new());
}

#[test]
fn a_save_that_fails_does_not_panic_and_leaves_what_is_there() {
    let (dir, file) = file();
    let path = dir.path().join("running-at-quit.json");
    std::fs::create_dir(&path).unwrap();
    std::fs::write(path.join("keep"), "x").unwrap();
    file.save(&BTreeSet::from([id("acme")]));
    file.save(&BTreeSet::new());
    assert!(path.join("keep").exists());
}

#[test]
fn a_broken_or_foreign_file_takes_nothing_and_is_deleted() {
    let (dir, file) = file();
    let path = dir.path().join("running-at-quit.json");
    for body in [
        "not json",
        r#"{"version":2,"running":["acme"]}"#,
        r#"{"version":1}"#,
        r#"{"running":[]}"#,
    ] {
        std::fs::write(&path, body).unwrap();
        assert_eq!(file.take(), BTreeSet::new(), "{body}");
        assert!(!path.exists(), "{body}");
    }
}

#[test]
fn an_entry_that_is_no_workspace_id_is_dropped_and_the_others_kept() {
    let (dir, file) = file();
    std::fs::write(
        dir.path().join("running-at-quit.json"),
        r#"{"version":1,"running":["acme","Not An Id!"]}"#,
    )
    .unwrap();
    assert_eq!(file.take(), BTreeSet::from([id("acme")]));
}

#[test]
fn a_list_that_cannot_be_read_takes_nothing_and_leaves_what_is_there() {
    let (dir, file) = file();
    let path = dir.path().join("running-at-quit.json");
    std::fs::create_dir(&path).unwrap();
    assert_eq!(file.take(), BTreeSet::new());
    assert!(path.is_dir());
}
