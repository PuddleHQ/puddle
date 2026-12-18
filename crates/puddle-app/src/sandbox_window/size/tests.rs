// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

fn size(width: f64, height: f64, maximized: bool) -> EditorSize {
    EditorSize {
        width,
        height,
        maximized,
    }
}

#[test]
fn a_window_never_resized_opens_at_1400_by_900_not_maximized() {
    assert_eq!(EditorSize::default(), size(1400.0, 900.0, false));
    assert_eq!(DEFAULT_SIZE, (1400.0, 900.0));
}

#[test]
fn the_size_file_sits_beside_the_workspaces_data_folders() {
    assert_eq!(
        file_for(Path::new("/data/webview/demo")),
        PathBuf::from("/data/webview/editor-window.json")
    );
    assert_eq!(
        file_for(Path::new("/")),
        PathBuf::from("/editor-window.json")
    );
}

#[test]
fn a_saved_size_reads_back_exactly() {
    let saved = size(1024.0, 768.0, true);
    assert_eq!(EditorSize::parse(&saved.render()), Some(saved));
    assert_eq!(
        EditorSize::parse(r#"{"width":800,"height":600,"maximized":false}"#),
        Some(size(800.0, 600.0, false))
    );
}

#[test]
fn text_that_is_not_a_size_reads_as_none() {
    for text in [
        "",
        "{",
        "[]",
        r#"{"width":800,"height":600}"#,
        r#"{"width":800,"maximized":false}"#,
        r#"{"height":600,"maximized":false}"#,
        r#"{"width":0,"height":600,"maximized":false}"#,
        r#"{"width":800,"height":-1,"maximized":false}"#,
        r#"{"width":"800","height":600,"maximized":false}"#,
        r#"{"width":800,"height":600,"maximized":"yes"}"#,
    ] {
        assert_eq!(EditorSize::parse(text), None, "{text}");
    }
}

#[test]
fn a_size_larger_than_the_monitor_opens_at_the_monitor_size() {
    let fitted = size(3000.0, 2000.0, false).fitted(Some((1920.0, 1040.0)));
    assert_eq!(fitted, size(1920.0, 1040.0, false));
}

#[test]
fn each_side_is_fitted_on_its_own_and_the_flag_is_kept() {
    assert_eq!(
        size(3000.0, 700.0, true).fitted(Some((1920.0, 1040.0))),
        size(1920.0, 700.0, true)
    );
    assert_eq!(
        size(1000.0, 2000.0, false).fitted(Some((1920.0, 1040.0))),
        size(1000.0, 1040.0, false)
    );
}

#[test]
fn a_size_that_fits_the_monitor_is_not_changed() {
    let kept = size(1100.0, 650.0, false);
    assert_eq!(kept.fitted(Some((1920.0, 1040.0))), kept);
    assert_eq!(kept.fitted(None), kept);
}

#[test]
fn a_tiny_size_opens_at_the_smallest_size_and_a_tiny_monitor_wins() {
    assert_eq!(
        size(10.0, 20.0, false).fitted(None),
        size(400.0, 300.0, false)
    );
    assert_eq!(
        size(10.0, 20.0, false).fitted(Some((1920.0, 1040.0))),
        size(400.0, 300.0, false)
    );
    assert_eq!(
        size(900.0, 900.0, false).fitted(Some((320.0, 240.0))),
        size(320.0, 240.0, false)
    );
}

#[test]
fn a_resize_keeps_the_logical_size() {
    let start = size(1400.0, 900.0, false);
    assert_eq!(
        start.after_resize((2000, 1500), 2.0, false, false),
        size(1000.0, 750.0, false)
    );
    assert_eq!(
        start.after_resize((1001, 701), 1.0, false, false),
        size(1001.0, 701.0, false)
    );
}

#[test]
fn maximizing_keeps_the_size_from_before_and_sets_the_flag() {
    let before = size(1000.0, 750.0, false);
    assert_eq!(
        before.after_resize((1920, 1040), 1.0, true, false),
        size(1000.0, 750.0, true)
    );
}

#[test]
fn restoring_after_maximized_takes_the_new_size_and_clears_the_flag() {
    let maximized = size(1000.0, 750.0, true);
    assert_eq!(
        maximized.after_resize((1200, 800), 1.0, false, false),
        size(1200.0, 800.0, false)
    );
}

#[test]
fn a_minimized_window_or_a_stub_size_changes_nothing() {
    let kept = size(1000.0, 750.0, true);
    assert_eq!(kept.after_resize((160, 28), 1.0, false, true), kept);
    assert_eq!(kept.after_resize((0, 600), 1.0, false, false), kept);
    assert_eq!(kept.after_resize((800, 0), 1.0, false, false), kept);
    assert_eq!(kept.after_resize((800, 600), 0.0, false, false), kept);
    assert_eq!(kept.after_resize((800, 600), -1.0, false, false), kept);
}

#[test]
fn a_size_saved_is_the_one_loaded() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("nested").join(FILE_NAME);
    let saved = size(1111.0, 777.0, true);
    save(&file, &saved).unwrap();
    assert_eq!(load(&file), saved);
    assert!(!file.with_extension("json.part").exists());
    let newer = size(900.0, 600.0, false);
    save(&file, &newer).unwrap();
    assert_eq!(load(&file), newer);
}

#[test]
fn no_file_or_a_damaged_one_loads_the_default() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join(FILE_NAME);
    assert_eq!(load(&file), EditorSize::default());
    std::fs::write(&file, "not json").unwrap();
    assert_eq!(load(&file), EditorSize::default());
}

#[test]
fn a_size_that_cannot_be_written_is_an_error() {
    let folder = tempfile::tempdir().unwrap();
    let blocker = folder.path().join("blocker");
    std::fs::write(&blocker, "").unwrap();
    assert!(save(&blocker.join(FILE_NAME), &EditorSize::default()).is_err());
    assert!(
        save(Path::new(""), &EditorSize::default()).is_err(),
        "an empty path has no folder to make and no file to write"
    );
}
