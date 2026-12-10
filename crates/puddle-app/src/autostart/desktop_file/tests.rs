// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;
use crate::autostart::{Applied, apply, command_for};

fn file_text(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("puddle.desktop")).unwrap()
}

#[test]
fn turning_it_on_writes_the_autostart_file_and_off_removes_it() {
    let dir = tempfile::tempdir().unwrap();
    let entry = DesktopFile::in_dir(&dir.path().join("autostart"));
    let exe = Path::new("/opt/puddle/puddle-app");
    assert_eq!(apply(&entry, true, exe).unwrap(), Applied::Written);
    let text = file_text(&dir.path().join("autostart"));
    assert!(text.starts_with("[Desktop Entry]\n"));
    assert!(text.contains("\nType=Application\n"));
    assert!(text.contains("\nExec=\"/opt/puddle/puddle-app\" --at-login\n"));
    assert_eq!(entry.command().unwrap(), Some(command_for(exe)));
    assert_eq!(apply(&entry, true, exe).unwrap(), Applied::Unchanged);
    assert_eq!(apply(&entry, false, exe).unwrap(), Applied::Removed);
    assert!(!dir.path().join("autostart/puddle.desktop").exists());
}

#[test]
fn a_moved_program_rewrites_the_file_and_leaves_no_temporary_file() {
    let dir = tempfile::tempdir().unwrap();
    let entry = DesktopFile::in_dir(dir.path());
    apply(&entry, true, Path::new("/old/puddle-app")).unwrap();
    let applied = apply(&entry, true, Path::new("/new/puddle-app")).unwrap();
    assert_eq!(applied, Applied::Written);
    assert!(file_text(dir.path()).contains("Exec=\"/new/puddle-app\" --at-login\n"));
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, ["puddle.desktop"]);
}

#[test]
fn no_file_is_no_entry_and_removing_it_is_no_error() {
    let dir = tempfile::tempdir().unwrap();
    let entry = DesktopFile::in_dir(&dir.path().join("never-made"));
    assert_eq!(entry.command().unwrap(), None);
    entry.clear().unwrap();
    assert_eq!(
        apply(&entry, false, Path::new("/x")).unwrap(),
        Applied::Unchanged
    );
}

#[test]
fn a_path_with_spaces_is_quoted_and_special_characters_are_escaped_per_the_spec() {
    let dir = tempfile::tempdir().unwrap();
    let entry = DesktopFile::in_dir(dir.path());
    // flake-ok: command text only, never opened on disk
    let exe = Path::new("/home/a b/My $App/100%/q\"`\\/puddle-app");
    apply(&entry, true, exe).unwrap();
    assert!(file_text(dir.path()).contains(
        "Exec=\"/home/a b/My \\\\$App/100%%/q\\\\\"\\\\`\\\\\\\\/puddle-app\" --at-login\n"
    ));
    assert_eq!(entry.command().unwrap(), Some(command_for(exe)));
    assert_eq!(apply(&entry, true, exe).unwrap(), Applied::Unchanged);
}

#[test]
fn a_file_with_no_exec_line_reads_as_an_entry_that_apply_replaces() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("puddle.desktop"), "[Desktop Entry]\n").unwrap();
    let entry = DesktopFile::in_dir(dir.path());
    assert_eq!(entry.command().unwrap(), Some(String::new()));
    let exe = Path::new("/p/puddle-app");
    assert_eq!(apply(&entry, true, exe).unwrap(), Applied::Written);
    assert_eq!(entry.command().unwrap(), Some(command_for(exe)));
}

#[test]
fn a_folder_that_cannot_be_made_says_what_failed() {
    let dir = tempfile::tempdir().unwrap();
    let blocker = dir.path().join("file");
    std::fs::write(&blocker, "").unwrap();
    let entry = DesktopFile::in_dir(&blocker.join("autostart"));
    let err = entry.set("\"/p\" --at-login").unwrap_err();
    assert!(
        err.to_string()
            .starts_with("the start-at-sign-in entry could not be written")
    );
}

#[test]
fn the_user_folder_follows_the_config_home_then_the_home_folder() {
    // Absolute on every system the tests run on (`/cfg` is not absolute on Windows); compared as
    // values, never opened.
    let base = tempfile::tempdir().unwrap();
    let (cfg, home) = (base.path().join("cfg"), base.path().join("home"));
    let var = |v: &Path| Some(OsString::from(v));
    let dir = |c, h| DesktopFile::from_env(c, h).dir;
    assert_eq!(dir(var(&cfg), var(&home)), Some(cfg.join("autostart")));
    assert_eq!(
        dir(Some(OsString::from("relative")), var(&home)),
        Some(home.join(".config").join("autostart"))
    );
    assert_eq!(dir(None, Some(OsString::new())), None);
    let none = DesktopFile::from_env(None, None);
    assert!(none.set("x").is_err());
    assert_eq!(none.command().unwrap(), None);
    none.clear().unwrap();
}

#[test]
fn the_current_users_entry_uses_the_session_folders() {
    let expected = DesktopFile::from_env(
        std::env::var_os("XDG_CONFIG_HOME"),
        std::env::var_os("HOME"),
    );
    assert_eq!(DesktopFile::user().dir, expected.dir);
    // Building the system entry reads and writes nothing.
    assert_eq!(std::sync::Arc::strong_count(&crate::autostart::system()), 1);
}

#[test]
fn a_file_that_cannot_be_read_or_removed_says_what_failed() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("puddle.desktop")).unwrap();
    let entry = DesktopFile::in_dir(dir.path());
    assert!(
        entry
            .command()
            .unwrap_err()
            .to_string()
            .starts_with("the start-at-sign-in entry could not be read")
    );
    assert!(
        entry
            .clear()
            .unwrap_err()
            .to_string()
            .starts_with("the start-at-sign-in entry could not be removed")
    );
}

#[test]
fn text_that_is_not_a_quoted_program_is_kept_as_it_is() {
    for text in ["puddle --at-login", "\"unterminated", "x\" --at-login"] {
        assert_eq!(exec_from_command(text), text);
    }
    for text in ["puddle --at-login", "\"unterminated"] {
        assert_eq!(command_from_exec(text), text);
    }
}
