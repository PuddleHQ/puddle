// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

#[test]
fn a_workspace_gets_the_default_root_disk_or_the_size_it_was_grown_to_when_that_is_more() {
    assert_eq!(root_disk_size(None), DiskSize::gib(16));
    assert_eq!(root_disk_size(Some(4_096)), DiskSize::gib(16));
    assert_eq!(root_disk_size(Some(16_384)), DiskSize::gib(16));
    assert_eq!(root_disk_size(Some(40_960)), DiskSize::mib(40_960));
}

fn release(dir: &Path, version: &str) -> PathBuf {
    let release = dir.join("release");
    std::fs::create_dir_all(release.join("bin")).unwrap();
    std::fs::write(release.join("bin/code-server"), "#!/bin/sh\n").unwrap();
    std::fs::write(
        release.join("code-server.json"),
        format!("{{\"version\": \"{version}\"}}"),
    )
    .unwrap();
    release
}

/// An installed release: `code-server.json` naming an archive of `files`, as `cargo xtask
/// code-server` writes it.
fn packed_release(dir: &Path, version: &str, files: &[(&str, &str, u32)]) -> PathBuf {
    let release = dir.join("packed");
    std::fs::create_dir_all(&release).unwrap();
    let archive = code_server_archive::tests::pack(&release.join("code-server.tar.zst"), files);
    let manifest = serde_json::json!({
        "version": version,
        "archive": {
            "file": archive.file,
            "sha256": archive.sha256,
            "files": archive.files,
            "bytes": archive.bytes,
        },
    });
    std::fs::write(release.join("code-server.json"), manifest.to_string()).unwrap();
    release
}

const PACKED: [(&str, &str, u32); 2] = [
    ("bin/code-server", "#!/bin/sh\n", 0o755),
    ("lib/node", "node", 0o755),
];

/// The names in `dir`, sorted.
fn names(dir: &Path) -> Vec<String> {
    let mut left: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    left
}

#[test]
fn an_archived_release_is_unpacked_once_and_again_only_when_the_archive_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let share = tmp.path().join("share");
    std::fs::create_dir(&share).unwrap();
    let release = packed_release(tmp.path(), "4.1.0", &PACKED);
    let target = install_code_server(&release, &share).unwrap();
    assert_eq!(target, share.join("code-server"));
    assert_eq!(names(&target), [".puddle-installed", "bin", "lib"]);
    assert_eq!(
        std::fs::read_to_string(target.join("bin/code-server")).unwrap(),
        "#!/bin/sh\n"
    );
    assert_eq!(names(&share), ["code-server"]);
    // The same archive: nothing to do.
    std::fs::write(target.join("sentinel"), "x").unwrap();
    let (_, copy) = begin_code_server_install(&release, &share).unwrap();
    assert!(copy.is_none());
    // Another archive of the same version (a changed patch list): unpacked again.
    let changed = packed_release(
        &tmp.path().join("changed"),
        "4.1.0",
        &[("bin/code-server", "#!/bin/sh\nexit 0\n", 0o755)],
    );
    install_code_server(&changed, &share).unwrap();
    assert!(!target.join("sentinel").exists() && !target.join("lib").exists());
    assert_eq!(names(&share), ["code-server"]);
}

#[test]
fn a_damaged_archive_fails_the_install_and_leaves_no_half_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let share = tmp.path().join("share");
    std::fs::create_dir(&share).unwrap();
    let release = packed_release(tmp.path(), "4.1.0", &PACKED);
    let archive = release.join("code-server.tar.zst");
    let mut bytes = std::fs::read(&archive).unwrap();
    bytes.truncate(bytes.len() - 8);
    std::fs::write(&archive, bytes).unwrap();
    let err = install_code_server(&release, &share)
        .unwrap_err()
        .to_string();
    assert!(err.contains("is damaged"), "{err}");
    assert_eq!(names(&share), Vec::<String>::new());
    // A good archive at the next start installs.
    let good = packed_release(&tmp.path().join("good"), "4.1.0", &PACKED);
    install_code_server(&good, &share).unwrap();
    assert_eq!(names(&share), ["code-server"]);
}

#[test]
fn an_unpack_cut_off_by_a_power_loss_is_done_again_at_the_next_start() {
    let tmp = tempfile::tempdir().unwrap();
    let share = tmp.path().join("share");
    // What an interrupted unpack leaves: a partial folder, and the old release with its marker.
    std::fs::create_dir_all(share.join("code-server.partial/bin")).unwrap();
    std::fs::write(share.join("code-server.partial/bin/code-server"), "half").unwrap();
    std::fs::create_dir_all(share.join("code-server")).unwrap();
    std::fs::write(
        share.join("code-server").join(INSTALLED_MARKER),
        "{\"version\": \"4.0.0\"}",
    )
    .unwrap();
    let release = packed_release(tmp.path(), "4.1.0", &PACKED);
    let (target, copy) = begin_code_server_install(&release, &share).unwrap();
    copy.unwrap().run_with(&|_| Ok(u64::MAX)).unwrap();
    assert_eq!(names(&share), ["code-server"]);
    assert_eq!(names(&target), [".puddle-installed", "bin", "lib"]);
    assert_eq!(
        std::fs::read_to_string(target.join("bin/code-server")).unwrap(),
        "#!/bin/sh\n"
    );
}

#[test]
fn an_unpack_without_room_on_the_drive_fails_before_writing_and_counts_the_folder_it_replaces() {
    let tmp = tempfile::tempdir().unwrap();
    let share = tmp.path().join("share");
    std::fs::create_dir(&share).unwrap();
    let release = packed_release(tmp.path(), "4.1.0", &PACKED);
    let full = |_: &Path| Ok(1_000);
    let (_, copy) = begin_code_server_install(&release, &share).unwrap();
    let err = copy.unwrap().run_with(&full).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::StorageFull);
    assert!(err.to_string().contains("prepare the editor"), "{err}");
    assert_eq!(names(&share), Vec::<String>::new());

    // An older release's folder is replaced anyway: removing it first makes the room.
    std::fs::create_dir_all(share.join("code-server")).unwrap();
    std::fs::write(share.join("code-server/old"), "x").unwrap();
    let old = share.join("code-server");
    let room_once_old_is_gone = move |_: &Path| Ok(if old.exists() { 1_000 } else { u64::MAX });
    let (target, copy) = begin_code_server_install(&release, &share).unwrap();
    copy.unwrap().run_with(&room_once_old_is_gone).unwrap();
    assert_eq!(names(&target), [".puddle-installed", "bin", "lib"]);
}

#[test]
fn a_failed_unpack_whose_leftover_cannot_be_removed_still_reports_the_unpack_error() {
    let tmp = tempfile::tempdir().unwrap();
    let share = tmp.path().join("share");
    std::fs::create_dir(&share).unwrap();
    let release = packed_release(tmp.path(), "4.1.0", &PACKED);
    let (_, copy) = begin_code_server_install(&release, &share).unwrap();
    // A file turns up where the unpack makes its folder: the unpack fails, and removing the
    // leftover as a folder fails as well.
    let partial = share.join("code-server.partial");
    let occupied = {
        let partial = partial.clone();
        move |_: &Path| {
            std::fs::write(&partial, "in the way").unwrap();
            Ok(u64::MAX)
        }
    };
    let err = copy.unwrap().run_with(&occupied).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists, "{err}");
    assert!(partial.is_file());
    assert!(!share.join("code-server").exists());
}

#[test]
fn dockers_disk_is_20_gib_at_var_lib_docker() {
    let disk = docker_disk();
    assert_eq!(disk.guest.as_str(), "/var/lib/docker");
    assert_eq!(disk.size, DiskSize::gib(20));
}

#[test]
fn the_release_is_installed_at_one_stable_path_and_reused_when_complete() {
    let tmp = tempfile::tempdir().unwrap();
    let share = tmp.path().join("share");
    std::fs::create_dir(&share).unwrap();
    let release = release(tmp.path(), "4.1.0");
    let target = install_code_server(&release, &share).unwrap();
    assert_eq!(target, share.join("code-server"));
    assert!(target.join("bin/code-server").is_file());
    assert!(target.join(INSTALLED_MARKER).is_file());
    // A second start finds it complete and leaves it alone.
    std::fs::write(target.join("sentinel"), "x").unwrap();
    assert_eq!(install_code_server(&release, &share).unwrap(), target);
    assert!(target.join("sentinel").is_file());
}

#[test]
fn another_release_takes_the_same_path_so_sandboxes_of_earlier_runs_still_find_it() {
    let tmp = tempfile::tempdir().unwrap();
    let share = tmp.path().join("share");
    std::fs::create_dir(&share).unwrap();
    let target = install_code_server(&release(tmp.path(), "4.1.0"), &share).unwrap();
    std::fs::write(target.join("from-the-old-release"), "x").unwrap();
    let newer = release(&tmp.path().join("newer"), "4.2.0");
    std::fs::write(newer.join("bin/new-in-4.2"), "x").unwrap();
    assert_eq!(install_code_server(&newer, &share).unwrap(), target);
    assert!(target.join("bin/new-in-4.2").is_file());
    assert!(!target.join("from-the-old-release").exists());
    assert!(
        std::fs::read_to_string(target.join(INSTALLED_MARKER))
            .unwrap()
            .contains("4.2.0")
    );
}

#[test]
fn folders_of_the_old_versioned_layout_go_and_nothing_else() {
    let tmp = tempfile::tempdir().unwrap();
    let share = tmp.path().join("share");
    std::fs::create_dir(&share).unwrap();
    for name in ["code-server-4.1.0", "code-server-4.2.0.partial"] {
        std::fs::create_dir_all(share.join(name).join("bin")).unwrap();
    }
    std::fs::write(share.join("code-server-1.0.0"), "a file, not a release").unwrap();
    std::fs::write(share.join("puddle-agent"), "agent").unwrap();
    let target = install_code_server(&release(tmp.path(), "4.3.0"), &share).unwrap();
    let mut left: Vec<String> = std::fs::read_dir(&share)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(left, ["code-server", "puddle-agent"]);
    assert!(target.is_dir());
}

#[test]
fn cleaning_up_a_missing_folder_does_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    remove_legacy_releases(&tmp.path().join("missing"));
}

#[cfg(unix)]
#[test]
fn a_release_that_cannot_be_removed_is_left_and_the_others_still_go() {
    use std::os::unix::fs::PermissionsExt as _;
    let tmp = tempfile::tempdir().unwrap();
    let stuck = tmp.path().join("code-server-1.0.0");
    std::fs::create_dir_all(stuck.join("inner")).unwrap();
    std::fs::write(stuck.join("inner/file"), "x").unwrap();
    // flake-ok: a folder's mode, nothing is executed
    std::fs::set_permissions(stuck.join("inner"), std::fs::Permissions::from_mode(0o555)).unwrap();
    // Root removes it anyway; the test is for a user the folder's mode binds.
    let binds = std::fs::write(stuck.join("inner/probe"), "").is_err();
    std::fs::create_dir(tmp.path().join("code-server-2.0.0")).unwrap();
    remove_legacy_releases(tmp.path());
    // flake-ok: a folder's mode, nothing is executed
    std::fs::set_permissions(stuck.join("inner"), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(!binds || stuck.join("inner/file").is_file());
    assert!(!tmp.path().join("code-server-2.0.0").exists());
}

#[test]
fn a_half_installed_folder_is_made_again() {
    let tmp = tempfile::tempdir().unwrap();
    let share = tmp.path().join("share");
    std::fs::create_dir_all(share.join("code-server.partial")).unwrap();
    std::fs::create_dir_all(share.join("code-server")).unwrap();
    std::fs::write(share.join("code-server/stale"), "x").unwrap();
    let target = install_code_server(&release(tmp.path(), "4.1.0"), &share).unwrap();
    assert!(!target.join("stale").exists());
    assert!(target.join(INSTALLED_MARKER).is_file());
    assert!(!share.join("code-server.partial").exists());
}

#[test]
fn a_release_without_a_usable_version_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let share = tmp.path().join("share");
    std::fs::create_dir(&share).unwrap();
    let empty = tmp.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    assert!(install_code_server(&empty, &share).is_err());
    for bad in [
        "not json",
        r#"{"version": "../x"}"#,
        r#"{"version": ""}"#,
        "{}",
    ] {
        std::fs::write(empty.join("code-server.json"), bad).unwrap();
        let err = install_code_server(&empty, &share).unwrap_err().to_string();
        assert!(err.contains("no usable version"), "{bad}: {err}");
    }
}

#[test]
fn beginning_an_install_checks_the_release_and_leaves_the_copy_to_run() {
    let tmp = tempfile::tempdir().unwrap();
    let share = tmp.path().join("share");
    std::fs::create_dir(&share).unwrap();
    let (target, copy) = begin_code_server_install(&release(tmp.path(), "4.1.0"), &share).unwrap();
    assert_eq!(target, share.join("code-server"));
    assert!(!target.exists());
    copy.unwrap().run().unwrap();
    assert!(target.join(INSTALLED_MARKER).is_file());
    let (_, again) = begin_code_server_install(&release(tmp.path(), "4.1.0"), &share).unwrap();
    assert!(again.is_none());
}

#[tokio::test]
async fn a_start_waits_for_the_background_copy_and_a_complete_folder_needs_no_wait() {
    let tmp = tempfile::tempdir().unwrap();
    let share = tmp.path().join("share");
    std::fs::create_dir(&share).unwrap();
    let release = release(tmp.path(), "4.1.0");
    let server = CodeServer::begin(&release, &share).unwrap();
    assert!(server.installing.is_some());
    server.ready().await.unwrap();
    assert!(server.path.join("bin/code-server").is_file());
    assert!(
        CodeServer::begin(&release, &share)
            .unwrap()
            .installing
            .is_none()
    );
}

#[test]
fn the_editor_is_being_prepared_only_while_its_install_runs() {
    let install = Arc::new(Install::default());
    let server = CodeServer {
        path: PathBuf::from("share/code-server"),
        installing: Some(install.clone()),
    };
    assert!(server.preparing());
    install.finish(Err(Arc::new(std::io::Error::other("damaged"))));
    assert!(!server.preparing());
    let complete = CodeServer {
        path: PathBuf::from("share/code-server"),
        installing: None,
    };
    assert!(!complete.preparing());
}

#[tokio::test]
async fn a_copy_that_fails_fails_the_start_that_needs_it_and_not_the_host() {
    let tmp = tempfile::tempdir().unwrap();
    let share = tmp.path().join("share");
    std::fs::create_dir(&share).unwrap();
    std::fs::write(share.join("code-server.partial"), "in the way").unwrap();
    let server = CodeServer::begin(&release(tmp.path(), "4.1.0"), &share).unwrap();
    let err = server.ready().await.unwrap_err().to_string();
    assert!(err.contains("install code-server"), "{err}");
}

#[test]
fn files_are_copied_where_a_link_is_not_possible() {
    let tmp = tempfile::tempdir().unwrap();
    let from = release(tmp.path(), "4.1.0");
    let to = tmp.path().join("copy");
    let no_links = |_: &Path, _: &Path| Err(std::io::Error::other("different disks"));
    link_or_copy_tree(&from, &to, &no_links).unwrap();
    assert_eq!(
        std::fs::read_to_string(to.join("bin/code-server")).unwrap(),
        "#!/bin/sh\n"
    );
}

#[test]
fn the_guest_mount_is_the_path_the_agent_is_told() {
    assert_eq!(
        puddle_boot::CODE_SERVER_GUEST,
        puddle_agent_proto::editor::GUEST_DIR
    );
}

#[tokio::test]
async fn a_taken_stable_route_refuses_the_start_instead_of_giving_a_random_one() {
    // A random route is not the one an earlier sandbox has: it would be made again and lose its
    // root disk. Another process holding the name must stop the start.
    let state = tempfile::tempdir().unwrap();
    let root = IpcRoot::stable(state.path()).unwrap();
    let workspace = WorkspaceId::new("w-acme").unwrap();
    let _holder = root.listen_named(workspace.as_str()).unwrap();
    let err = stable_listener(&root, &workspace).expect_err("the name is taken");
    assert!(
        matches!(
            &err,
            BootInputError::RouteUnavailable {
                source: IpcError::NameTaken { .. },
                ..
            }
        ),
        "{err}"
    );
    assert!(err.to_string().contains("w-acme"), "{err}");
}

#[test]
fn a_start_waiting_for_a_copy_gets_the_outcome_the_copy_ends_with() {
    let install = Arc::new(Install::default());
    assert!(install.outcome().is_none());
    let waiting = {
        let install = install.clone();
        std::thread::spawn(move || install.wait())
    };
    install.finish(Err(Arc::new(std::io::Error::other("the disk is full"))));
    let outcome = waiting.join().unwrap();
    assert_eq!(outcome.unwrap_err().to_string(), "the disk is full");
    assert!(install.outcome().unwrap().is_err());
}
