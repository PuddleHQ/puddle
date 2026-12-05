// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

/// An id the workbench of code-server 4.141 made itself: the folder name of the cached copy it
/// wrote for this multi-root file, opened at this window address.
const SEEN_URI: &str = "vscode-remote://r45854849579-1-wcs.localhost:43021/workspace/.puddle/editor/r45854849579-1-wcs.code-workspace";
const SEEN_ID: &str = "-ed3fb80";

#[test]
fn the_id_is_the_one_the_workbench_gave_the_same_file() {
    assert_eq!(workspace_id(SEEN_URI), SEEN_ID);
}

#[test]
fn a_positive_hash_has_no_sign_and_no_padding() {
    // hash("a") = (149417 * 31) + 97, wrapped to 32 bits.
    assert_eq!(workspace_id("a"), format!("{:x}", 149_417_i32 * 31 + 97));
}

#[test]
fn the_uri_is_written_as_the_workbench_writes_it() {
    assert_eq!(
        workspace_uri(
            "W.localhost:43021",
            "/workspace/.puddle/editor/w.code-workspace"
        )
        .as_deref(),
        Some("vscode-remote://w.localhost:43021/workspace/.puddle/editor/w.code-workspace")
    );
    assert_eq!(
        workspace_uri("w.localhost:1", "/a b/c.code-workspace"),
        None
    );
    assert_eq!(
        workspace_uri("w.localhost:1", "relative.code-workspace"),
        None
    );
    assert_eq!(workspace_uri("", "/w.code-workspace"), None);
}

fn server(file: &Path, authority: Option<&str>) -> EditorServer {
    let server =
        EditorServer::new("/data", "/workspace", 300).with_workspace_file(file.to_str().unwrap());
    match authority {
        Some(authority) => server.with_window_authority(authority),
        None => server,
    }
}

/// The editor runs in the Linux guest, so the multi-root file's path is a POSIX path whatever the
/// host running the test is; the tests name one literally instead of building it from a temp dir.
const GUEST_FILE: &str = "/home/agent/w.code-workspace";

#[test]
fn store_writes_the_file_text_under_the_windows_id() {
    let dir = tempfile::tempdir().unwrap();
    let user_data = dir.path().join("user-data");
    std::fs::create_dir(&user_data).unwrap();
    let authority = "w.localhost:43021";
    let text = "{\n\t\"folders\": [{\"path\": \"/workspace/api\"}]\n}\n";

    store(&user_data, authority, GUEST_FILE, text).unwrap();

    let uri = format!("vscode-remote://{authority}{GUEST_FILE}");
    let entry = user_data
        .join(WORKSPACES_CACHE)
        .join(workspace_id(&uri))
        .join(ENTRY_FILE);
    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&entry).unwrap()).unwrap();
    assert_eq!(written, serde_json::json!({ "content": text }));
}

#[test]
fn fill_writes_nothing_without_a_window_address_or_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let user_data = dir.path().join("user-data");
    std::fs::create_dir(&user_data).unwrap();
    let file = dir.path().join("w.code-workspace");

    fill(&server(&file, Some("w.localhost:1")), &user_data);
    std::fs::write(&file, "{}").unwrap();
    fill(&server(&file, None), &user_data);

    assert!(!user_data.join("User").exists());
}

#[test]
fn fill_reads_the_file_and_stores_its_text() {
    let dir = tempfile::tempdir().unwrap();
    let user_data = dir.path().join("user-data");
    std::fs::create_dir(&user_data).unwrap();
    let text = "{\"folders\": [{\"path\": \"/workspace/api\"}]}";
    let server = EditorServer::new("/data", "/workspace", 300)
        .with_workspace_file(GUEST_FILE)
        .with_window_authority("w.localhost:1");

    try_fill(&server, &user_data, |file| {
        assert_eq!(file, GUEST_FILE);
        Ok(text.to_owned())
    })
    .unwrap();

    let entry = entry_path(&user_data, "w.localhost:1", GUEST_FILE).unwrap();
    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(entry).unwrap()).unwrap();
    assert_eq!(written, serde_json::json!({ "content": text }));
}

#[test]
fn fill_writes_nothing_when_the_file_is_missing_and_fails_on_other_read_errors() {
    let dir = tempfile::tempdir().unwrap();
    let user_data = dir.path().join("user-data");
    std::fs::create_dir(&user_data).unwrap();
    let server = EditorServer::new("/data", "/workspace", 300)
        .with_workspace_file(GUEST_FILE)
        .with_window_authority("w.localhost:1");

    try_fill(&server, &user_data, |_| Err(io::ErrorKind::NotFound.into())).unwrap();
    assert!(!user_data.join("User").exists());

    let err = try_fill(&server, &user_data, |_| {
        Err(io::ErrorKind::PermissionDenied.into())
    })
    .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    assert!(!user_data.join("User").exists());
}

#[test]
fn store_replaces_a_copy_of_an_older_file() {
    let dir = tempfile::tempdir().unwrap();
    let user_data = dir.path().join("user-data");
    std::fs::create_dir(&user_data).unwrap();
    store(&user_data, "w.localhost:1", GUEST_FILE, "{\"folders\": []}").unwrap();

    store(
        &user_data,
        "w.localhost:1",
        GUEST_FILE,
        "{\"folders\": [{\"path\": \"/workspace\"}]}",
    )
    .unwrap();

    let uri = format!("vscode-remote://w.localhost:1{GUEST_FILE}");
    let entry = entry_path(&user_data, "w.localhost:1", GUEST_FILE).unwrap();
    assert!(entry.ends_with(format!("{}/{ENTRY_FILE}", workspace_id(&uri))));
    assert!(
        std::fs::read_to_string(entry)
            .unwrap()
            .contains("/workspace\\\"")
    );
}

#[test]
fn a_multi_root_file_that_cannot_be_read_is_logged_and_leaves_no_copy() {
    let (logs, _guard) = puddle_test_kit::capture_logs();
    let dir = tempfile::tempdir().unwrap();
    let user_data = dir.path().join("user-data");
    std::fs::create_dir(&user_data).unwrap();
    // A folder where the file should be: reading it fails with something other than "not found".
    fill(&server(dir.path(), Some("w.localhost:1")), &user_data);
    assert!(!user_data.join("User").exists());
    let text = logs.text();
    assert!(text.contains("was not written"), "{text}");
}

#[test]
fn a_file_name_the_workbench_would_escape_gets_no_copy() {
    let dir = tempfile::tempdir().unwrap();
    let user_data = dir.path().join("user-data");
    std::fs::create_dir(&user_data).unwrap();
    store(
        &user_data,
        "w.localhost:1",
        "/with space/w.code-workspace",
        "{}",
    )
    .unwrap();
    assert!(!user_data.join("User").exists());
}

#[cfg(unix)]
#[test]
fn a_copy_that_already_holds_the_text_is_left_alone() {
    use std::os::unix::fs::MetadataExt as _;
    let dir = tempfile::tempdir().unwrap();
    let user_data = dir.path().join("user-data");
    std::fs::create_dir(&user_data).unwrap();
    store(&user_data, "w.localhost:1", GUEST_FILE, "{}").unwrap();
    let entry = entry_path(&user_data, "w.localhost:1", GUEST_FILE).unwrap();
    // A rewrite replaces the file with a new one, which has another inode.
    let before = std::fs::metadata(&entry).unwrap().ino();
    store(&user_data, "w.localhost:1", GUEST_FILE, "{}").unwrap();
    assert_eq!(std::fs::metadata(&entry).unwrap().ino(), before);
    store(&user_data, "w.localhost:1", GUEST_FILE, "{\"folders\": []}").unwrap();
    assert_ne!(std::fs::metadata(&entry).unwrap().ino(), before);
}
