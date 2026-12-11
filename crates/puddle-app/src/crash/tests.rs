// SPDX-License-Identifier: AGPL-3.0-or-later
use std::time::Duration;

use super::*;

fn report(message: &str) -> Report {
    Report {
        version: "1.2.3".to_owned(),
        platform: "linux x86_64".to_owned(),
        thread: "main".to_owned(),
        location: "src/shell.rs:10:5".to_owned(),
        message: message.to_owned(),
        backtrace: "0: puddle_app::run".to_owned(),
    }
}

#[test]
fn the_file_says_what_crashed_and_that_nothing_was_sent() {
    let text = report("boom").render();
    assert!(text.contains("nothing was sent anywhere"), "{text}");
    for line in [
        "version:  1.2.3",
        "platform: linux x86_64",
        "thread:   main",
        "at:       src/shell.rs:10:5",
        "message:  boom",
        "0: puddle_app::run",
    ] {
        assert!(text.contains(line), "{line} missing from {text}");
    }
}

#[test]
fn a_report_is_written_into_a_folder_that_did_not_exist() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join(FOLDER);
    let path = write(
        &folder,
        &report("boom"),
        UNIX_EPOCH + Duration::from_secs(5),
    )
    .unwrap();
    assert_eq!(path.parent().unwrap(), folder);
    let name = path.file_name().unwrap().to_str().unwrap().to_owned();
    assert!(name.starts_with("crash-00000000000005000-"), "{name}");
    assert!(fs::read_to_string(path).unwrap().contains("message:  boom"));
}

#[test]
fn only_the_newest_files_are_kept_and_other_files_are_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("notes.txt"), "mine").unwrap();
    for second in 0..(KEEP as u64 + 3) {
        write(
            dir.path(),
            &report(&format!("crash {second}")),
            UNIX_EPOCH + Duration::from_secs(second),
        )
        .unwrap();
    }
    let mut names: Vec<String> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names.len(), KEEP + 1, "{names:?}");
    assert!(names.contains(&"notes.txt".to_owned()));
    let oldest_kept = names.iter().find(|n| n.starts_with("crash-")).unwrap();
    assert!(
        oldest_kept.starts_with("crash-00000000000003000-"),
        "{oldest_kept}"
    );
}

#[test]
fn a_second_report_in_the_same_millisecond_of_one_process_is_refused_not_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let at = UNIX_EPOCH + Duration::from_secs(1);
    write(dir.path(), &report("first"), at).unwrap();
    let err = write(dir.path(), &report("second"), at).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
}

#[test]
fn pruning_a_folder_that_is_gone_does_nothing() {
    prune(&tempfile::tempdir().unwrap().path().join("gone"), 1);
}

#[test]
fn a_start_up_failure_is_written_where_the_user_can_find_it() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("not-yet");
    let path = write_startup_error(&folder, "the backend didn't start: port taken").unwrap();
    assert_eq!(path, folder.join(STARTUP_ERROR_FILE));
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("Puddle did not start"), "{text}");
    assert!(
        text.contains("the backend didn't start: port taken"),
        "{text}"
    );
}

#[test]
fn a_later_start_up_failure_replaces_the_earlier_one() {
    let dir = tempfile::tempdir().unwrap();
    write_startup_error(dir.path(), "first").unwrap();
    let path = write_startup_error(dir.path(), "second").unwrap();
    let text = fs::read_to_string(path).unwrap();
    assert!(text.contains("second") && !text.contains("first"), "{text}");
}

#[test]
fn the_message_names_the_reason_and_the_file() {
    let shown = startup_message("port taken", Some(Path::new("/data/startup-error.txt")));
    assert!(
        shown.contains("port taken") && shown.contains("/data/startup-error.txt"),
        "{shown}"
    );
    let without = startup_message("port taken", None);
    assert!(
        without.contains("port taken") && !without.contains("startup-error"),
        "{without}"
    );
}

#[test]
fn a_crash_file_goes_to_the_fallback_when_the_folder_cannot_be_written() {
    let dir = tempfile::tempdir().unwrap();
    let blocker = dir.path().join("blocker");
    fs::write(&blocker, "").unwrap();
    let fallback = dir.path().join("fallback");
    let now = SystemTime::now();
    let path = write_with_fallback(&blocker.join("data"), &fallback, &report("boom"), now).unwrap();
    assert!(path.starts_with(&fallback), "{}", path.display());
}

#[cfg(unix)]
#[test]
fn a_start_up_error_is_not_written_through_a_folder_someone_else_planted_in_the_fallback_place() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("victim");
    fs::create_dir(&target).unwrap();
    let planted = dir.path().join("puddle-crash");
    std::os::unix::fs::symlink(&target, &planted).unwrap();
    let written = write_startup_error_or_fallback(None, &planted, "boom");
    assert_eq!(written, None);
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0);

    // A folder that already exists is not trusted either, whoever owns it.
    let precreated = dir.path().join("precreated");
    fs::create_dir(&precreated).unwrap();
    assert_eq!(
        write_startup_error_or_fallback(None, &precreated, "boom"),
        None
    );
    assert_eq!(fs::read_dir(&precreated).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn the_fallback_folder_is_new_and_for_this_user_only() {
    use std::os::unix::fs::PermissionsExt;
    let first = fallback_dir();
    let second = fallback_dir();
    assert_ne!(first, second, "each use gets a folder of its own");
    let dir = tempfile::tempdir().unwrap();
    let fallback = dir.path().join("fallback");
    let written = write_startup_error_or_fallback(None, &fallback, "boom").unwrap();
    assert_eq!(written, fallback.join(STARTUP_ERROR_FILE));
    let mode = fs::metadata(&fallback).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
}

#[test]
fn the_panic_notice_names_the_crash_file_or_says_there_is_none() {
    let with = panic_message(Some(Path::new("/data/crashes/crash-1.txt")));
    assert!(
        with.contains("Puddle crashed") && with.contains("/data/crashes/crash-1.txt"),
        "{with}"
    );
    let without = panic_message(None);
    assert!(
        without.contains("Puddle crashed") && !without.contains("crash-"),
        "{without}"
    );
}

#[test]
fn what_this_module_writes_is_what_the_next_launch_reads() {
    let data = tempfile::tempdir().unwrap();
    let path = write(
        &data.path().join(FOLDER),
        &report("boom"),
        UNIX_EPOCH + Duration::from_secs(5),
    )
    .unwrap();
    // Another process id than the one that wrote it: this is the launch after.
    let other = std::process::id() + 1;
    assert_eq!(
        puddle_log::pending_crash_notice(data.path(), other),
        Some(puddle_log::CrashNotice {
            kind: puddle_log::CrashKind::Crash,
            at_ms: 5000,
            detail: None,
        })
    );
    assert_eq!(
        puddle_log::pending_crash_notice(data.path(), std::process::id()),
        None
    );
    assert_eq!(puddle_log::crash_files(data.path()), [path]);

    write_startup_error(data.path(), "the data folder is locked\nsecond line").unwrap();
    let notice = puddle_log::pending_crash_notice(data.path(), other).unwrap();
    assert_eq!(notice.kind, puddle_log::CrashKind::StartupError);
    assert_eq!(notice.detail.as_deref(), Some("the data folder is locked"));
}
