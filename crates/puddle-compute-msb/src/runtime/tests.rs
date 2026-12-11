// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;
use crate::MsbConfig;

#[test]
fn only_the_relay_race_counts_as_a_boot_race() {
    let boot = |message: &str| MicrosandboxError::BootStart {
        name: "a".into(),
        err: microsandbox_runtime::boot_error::BootError {
            t: "2026-10-06T00:00:00.000Z".into(),
            stage: microsandbox_runtime::boot_error::BootErrorStage::Other,
            reason: None,
            errno: None,
            message: message.into(),
        },
    };
    assert!(is_boot_race(&boot(
        "sandbox process exited (exit code: 0) before agent relay became available"
    )));
    assert!(!is_boot_race(&boot("rootfs mount failed")));
    assert!(!is_boot_race(&MicrosandboxError::Runtime(
        "before agent relay became available".into()
    )));
}

#[test]
fn log_tails_name_each_file_and_keep_the_end() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_path_buf();
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::write(dir.join("b.log"), "0123456789").unwrap();
    std::fs::write(dir.join("a.log"), "hello").unwrap();
    let tail = log_tail(&dir, 4);
    assert_eq!(tail, "--- a.log\nello\n--- b.log\n6789\n");
    assert_eq!(log_tail(&dir.join("missing"), 4), "");
}

#[test]
fn dir_names_keep_directories_and_fail_on_what_they_cannot_read() {
    use std::ffi::OsString;
    let ok = |n: &str, dir: bool| Ok((OsString::from(n), Ok(dir)));
    let names = dir_names(vec![ok("a", true), ok("file", false), ok("b", true)].into_iter());
    assert_eq!(names.unwrap().into_iter().collect::<Vec<_>>(), ["a", "b"]);

    let denied = || std::io::Error::from(std::io::ErrorKind::PermissionDenied);
    let entry_err = dir_names(vec![ok("a", true), Err(denied())].into_iter());
    assert!(
        entry_err
            .unwrap_err()
            .to_string()
            .contains("list stale dirs")
    );
    let type_err = dir_names(vec![Ok((OsString::from("a"), Err(denied())))].into_iter());
    assert!(type_err.is_err());

    // An entry removed between listing and stat is not an error.
    let vanished = || std::io::Error::from(std::io::ErrorKind::NotFound);
    let names = dir_names(
        vec![
            ok("a", true),
            Err(vanished()),
            Ok((OsString::from("b"), Err(vanished()))),
        ]
        .into_iter(),
    );
    assert_eq!(names.unwrap().into_iter().collect::<Vec<_>>(), ["a"]);
}

#[cfg(unix)]
#[test]
fn a_directory_name_that_is_not_utf8_is_listed_so_reconcile_can_call_it_foreign() {
    use std::os::unix::ffi::OsStringExt;
    let bad = std::ffi::OsString::from_vec(vec![0x66, 0xff]);
    let names = dir_names(std::iter::once(Ok((bad, Ok(true))))).unwrap();
    assert_eq!(names.into_iter().collect::<Vec<_>>(), ["f\u{fffd}"]);
}

#[tokio::test]
async fn pruning_a_sandbox_deletes_the_images_its_journal_no_longer_names() {
    let tmp = puddle_test_kit::private_short_tempdir();
    let base = tmp.path().to_path_buf();
    let config = MsbConfig::new(
        base.join("home"),
        base.join("no-msb"),
        base.join("no-libkrunfw"),
        base.join("s"),
    );
    let rt = MsbRuntime::open(config).await.unwrap();
    let dir = rt.sandbox_dir("ws");
    std::fs::create_dir_all(dir.join(".grow-new")).unwrap();
    std::fs::write(dir.join("upper.ext4"), b"old").unwrap();
    std::fs::write(dir.join(".grow-new").join("upper.ext4"), b"new").unwrap();
    let journal =
        serde_json::json!({ "layers": [{ "path": dir.join(".grow-new").join("upper.ext4") }] });
    std::fs::write(dir.join("root-disk.json"), journal.to_string()).unwrap();
    rt.prune_grow_orphans("ws");
    assert!(!dir.join("upper.ext4").exists());
    assert!(dir.join(".grow-new").join("upper.ext4").is_file());
}

#[tokio::test]
async fn open_gives_the_sdk_the_runtime_pair_and_home_as_arguments() {
    let tmp = puddle_test_kit::private_short_tempdir();
    let base = tmp.path().to_path_buf();
    let config = MsbConfig::new(
        base.join("home"),
        base.join("no-msb"),
        base.join("no-libkrunfw"),
        base.join("s"),
    );
    let rt = MsbRuntime::open(config).await.unwrap();

    let resolved = rt.inner.local.config();
    assert_eq!(resolved.home(), base.join("home"));
    assert_eq!(
        resolved.paths.msb.as_deref(),
        Some(base.join("no-msb").as_path())
    );
    assert_eq!(
        resolved.paths.libkrunfw.as_deref(),
        Some(base.join("no-libkrunfw").as_path())
    );
}

#[tokio::test]
async fn create_refuses_a_mount_outside_the_share_or_of_the_wrong_kind_before_any_vm_work() {
    use puddle_compute::{FileMount, SandboxSpec};
    use puddle_types::GuestPath;

    let tmp = puddle_test_kit::private_short_tempdir();
    let base = tmp.path().to_path_buf();
    let share = base.join("home").join("guest-share");
    std::fs::create_dir_all(share.join("tree")).unwrap();
    std::fs::write(share.join("file"), b"x").unwrap();
    std::fs::write(base.join("secret"), b"x").unwrap();
    // flake-ok: a path that must not exist; on Windows it is rooted on the current drive and still does not exist
    let config = MsbConfig::new(base.join("home"), "/no/msb", "/no/libkrunfw", &share);
    let rt = MsbRuntime::open(config).await.unwrap();

    let spec = |mount: FileMount| {
        SandboxSpec::new(
            SandboxName::new("mounts").unwrap(),
            ImageRef::new("debian:12").unwrap(),
        )
        .with_file_mount(mount)
    };
    let guest = || GuestPath::new("/mnt/x").unwrap();
    let refusal = |mount: FileMount| {
        let rt = &rt;
        async move { rt.create(spec(mount)).await.err().unwrap().to_string() }
    };
    let outside = refusal(FileMount::read_only_dir(&base, guest())).await;
    assert!(
        outside.contains("outside the guest-share root"),
        "{outside}"
    );
    let outside = refusal(FileMount::read_only(base.join("secret"), guest())).await;
    assert!(
        outside.contains("outside the guest-share root"),
        "{outside}"
    );
    let wrong = refusal(FileMount::read_only_dir(share.join("file"), guest())).await;
    assert!(wrong.contains("is not a directory"), "{wrong}");
    let wrong = refusal(FileMount::read_only(share.join("tree"), guest())).await;
    assert!(wrong.contains("is not a file"), "{wrong}");
    drop(rt);
}

#[tokio::test]
async fn create_refuses_a_checkout_that_breaks_its_rule_or_has_a_route_before_any_vm_work() {
    use puddle_compute::{FileMount, SandboxSpec, VsockRoute};
    use puddle_types::GuestPath;

    let tmp = puddle_test_kit::private_short_tempdir();
    let base = dunce::canonicalize(tmp.path()).unwrap();
    let home = base.join("data").join("msb");
    let share = base.join("data").join("guest-share");
    std::fs::create_dir_all(&share).unwrap();
    let git_dir = |at: &Path| {
        let git = at.join(".git");
        std::fs::create_dir_all(git.join("objects")).unwrap();
        std::fs::create_dir_all(git.join("refs")).unwrap();
        std::fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        git
    };
    let checkout = git_dir(&base.join("api"));
    let in_data = git_dir(&base.join("data").join("settings"));
    let config = MsbConfig::new(&home, "/no/msb", "/no/libkrunfw", &share)
        .with_protected_dir(base.join("data"));
    let rt = MsbRuntime::open(config).await.unwrap();
    let spec = |git: &Path| {
        SandboxSpec::new(
            SandboxName::new("import").unwrap(),
            ImageRef::new("debian:12").unwrap(),
        )
        .with_file_mount(FileMount::checkout(
            git,
            GuestPath::new("/puddle/import/0").unwrap(),
        ))
    };
    let refusal = |spec: SandboxSpec| {
        let rt = &rt;
        async move { rt.create(spec).await.err().unwrap().to_string() }
    };
    let routed = refusal(spec(&checkout).with_route(VsockRoute::new(5000, "/run/p.sock"))).await;
    assert!(
        routed.contains("may only go to a sandbox with no route"),
        "{routed}"
    );
    let inside = refusal(spec(&in_data)).await;
    assert!(inside.contains("lies inside Puddle's folder"), "{inside}");
    let climbing = base.join("api").join("..").join("api").join(".git");
    let climbing = refusal(spec(&climbing)).await;
    assert!(climbing.contains("canonical path"), "{climbing}");
    drop(rt);
}

#[test]
fn the_database_folder_is_listed_with_sizes_and_ages_for_the_evidence_of_a_failed_open() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("db");
    assert!(database_files(&dir, SystemTime::now()).starts_with("cannot be listed"));
    std::fs::create_dir_all(&dir).unwrap();
    assert_eq!(database_files(&dir, SystemTime::now()), "empty");
    std::fs::write(dir.join("msb.db"), [0u8; 10]).unwrap();
    std::fs::write(dir.join("msb.db-journal"), [0u8; 3]).unwrap();
    // A file newer than the clock reading has no age to give.
    assert!(database_files(&dir, SystemTime::UNIX_EPOCH).contains("msb.db 10 B, age unknown"),);
    let later = SystemTime::now() + Duration::from_secs(60);
    let listed = database_files(&dir, later);
    assert!(
        listed.starts_with("msb.db 10 B, 6") && listed.contains("; msb.db-journal 3 B, 6"),
        "{listed}"
    );
}

#[tokio::test]
async fn a_database_that_cannot_open_says_how_long_it_took_and_what_its_folder_holds() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().to_path_buf();
    let home = base.join("home");
    std::fs::create_dir_all(&home).unwrap();
    // A file where msb wants its database folder.
    std::fs::write(home.join("db"), b"not a folder").unwrap();
    // flake-ok: a path that must not exist; on Windows it is rooted on the current drive and still does not exist
    let config = MsbConfig::new(home, "/no/msb", "/no/libkrunfw", base.join("share"));
    let error = MsbRuntime::open(config).await.err().unwrap().to_string();
    assert!(
        error.contains("(after ")
            && error.contains("database folder")
            && error.contains("cannot be listed"),
        "{error}"
    );
}

/// The first migration whose schema change a killed first start left without its history row:
/// it adds `snapshot_id`, the column of the error users saw.
const HALF_APPLIED: &str = "m20260829_000001_split_snapshot_identity";

/// A home whose catalog a first start left half-created: msb created it, then the process was
/// killed after [`HALF_APPLIED`] changed the schema and before its history row was written (and
/// before any later migration recorded itself). Returns the config and the number of history
/// rows left.
async fn half_created_home(base: &Path) -> (MsbConfig, i64) {
    // flake-ok: paths that must not exist; no test here boots a VM
    let config = MsbConfig::new(
        base.join("home"),
        "/no/msb",
        "/no/libkrunfw",
        base.join("s"),
    );
    drop(MsbRuntime::open(config.clone()).await.unwrap());
    let db = rusqlite::Connection::open(config.home.join("db").join("msb.db")).unwrap();
    db.busy_timeout(Duration::from_secs(10)).unwrap();
    db.execute(
        "DELETE FROM seaql_migrations WHERE version >= ?1",
        [HALF_APPLIED],
    )
    .unwrap();
    let left = db
        .query_row("SELECT COUNT(*) FROM seaql_migrations", [], |r| r.get(0))
        .unwrap();
    (config, left)
}

fn history_rows(db: &Path) -> i64 {
    rusqlite::Connection::open(db)
        .unwrap()
        .query_row("SELECT COUNT(*) FROM seaql_migrations", [], |r| r.get(0))
        .unwrap()
}

/// The folders `db.broken-*` in `home`.
fn backups(home: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(home)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("db.broken-"))
        })
        .collect()
}

#[tokio::test]
async fn a_catalog_a_killed_first_start_left_half_created_is_moved_aside_and_made_anew() {
    let tmp = puddle_test_kit::private_short_tempdir();
    let (config, left) = half_created_home(tmp.path()).await;
    let home = config.home.clone();

    let rt = MsbRuntime::open(config).await.unwrap();

    assert!(rt.records().await.unwrap().is_empty());
    let moved = backups(&home);
    assert_eq!(moved.len(), 1, "{moved:?}");
    // The old catalog is kept as it was, beside the new one, which has every migration.
    assert_eq!(history_rows(&moved[0].join("msb.db")), left);
    assert!(history_rows(&home.join("db").join("msb.db")) > left);
}

#[tokio::test]
async fn a_half_created_catalog_that_holds_a_record_is_left_where_it_is() {
    let tmp = puddle_test_kit::private_short_tempdir();
    let (config, _) = half_created_home(tmp.path()).await;
    let home = config.home.clone();
    let db = home.join("db").join("msb.db");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute(
            "INSERT INTO sandbox (name, config, status, ephemeral) VALUES ('ws', '{}', 'Stopped', 0)",
            [],
        )
        .unwrap();

    let error = MsbRuntime::open(config).await.err().unwrap().to_string();

    assert!(
        error.contains("duplicate column name: snapshot_id")
            && error.contains("the database was left as it is: it holds records (1 in sandbox)")
            && error.contains("database folder"),
        "{error}"
    );
    assert_eq!(backups(&home), Vec::<PathBuf>::new());
    let kept: i64 = rusqlite::Connection::open(&db)
        .unwrap()
        .query_row("SELECT COUNT(*) FROM sandbox", [], |r| r.get(0))
        .unwrap();
    assert_eq!(kept, 1);
}

#[tokio::test]
async fn a_catalog_whose_records_cannot_be_counted_or_that_cannot_be_moved_stays() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let db = home.join("db");
    std::fs::create_dir_all(&db).unwrap();
    std::fs::write(db.join("msb.db"), b"not a database").unwrap();
    let backup = catalog::backup_dir(&home, SystemTime::UNIX_EPOCH);
    assert_eq!(backup, home.join("db.broken-0"));
    let error = catalog::move_aside(&home, &backup)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("records could not be counted"), "{error}");
    assert!(db.join("msb.db").is_file() && !backup.exists());

    // An empty catalog, and a folder already where it would go.
    std::fs::remove_file(db.join("msb.db")).unwrap();
    rusqlite::Connection::open(db.join("msb.db"))
        .unwrap()
        .execute_batch(
            "CREATE TABLE seaql_migrations (version TEXT); CREATE TABLE sandbox (id INTEGER)",
        )
        .unwrap();
    std::fs::create_dir_all(backup.join("taken")).unwrap();
    let error = catalog::move_aside(&home, &backup)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("could not be moved aside"), "{error}");
    assert!(db.join("msb.db").is_file());
}

#[test]
fn only_the_duplicate_column_error_counts_as_a_half_created_catalog() {
    assert!(catalog::is_half_created(
        "error returned from database: (code: 1) duplicate column name: snapshot_id"
    ));
    assert!(!catalog::is_half_created("database is locked"));
}

#[test]
fn every_sdk_status_maps_one_to_one() {
    let pairs = [
        (SdkStatus::Created, WorkspaceStatus::Created),
        (SdkStatus::Starting, WorkspaceStatus::Starting),
        (SdkStatus::Running, WorkspaceStatus::Running),
        (SdkStatus::Draining, WorkspaceStatus::Draining),
        (SdkStatus::Paused, WorkspaceStatus::Paused),
        (SdkStatus::Stopped, WorkspaceStatus::Stopped),
        (SdkStatus::Crashed, WorkspaceStatus::Crashed),
    ];
    for (sdk, ours) in pairs {
        assert_eq!(status(sdk), ours);
    }
}

fn wanted(pairs: &[(&str, &str)]) -> GuestEnv {
    let mut env = GuestEnv::new();
    for (k, v) in pairs {
        env.set(k, v).unwrap();
    }
    env
}

fn stored(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

#[test]
fn the_same_variables_make_no_patch() {
    let patch = EnvPatch::between(&stored(&[("A", "1")]), &wanted(&[("A", "1")]));
    assert!(patch.is_empty());
}

#[test]
fn a_changed_added_and_dropped_variable_each_show_in_the_patch() {
    let patch = EnvPatch::between(
        &stored(&[("KEPT", "same"), ("CHANGED", "old"), ("GONE", "1")]),
        &wanted(&[("KEPT", "same"), ("CHANGED", "new"), ("ADDED", "yes")]),
    );
    assert_eq!(patch.remove, ["GONE"]);
    let mut set = patch.set;
    set.sort();
    assert_eq!(
        set,
        [
            ("ADDED".to_owned(), "yes".to_owned()),
            ("CHANGED".to_owned(), "new".to_owned())
        ]
    );
}

#[test]
fn log_tails_escape_control_characters_a_guest_wrote() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        tmp.path().join("agent.log"),
        b"ok\n\x1b[2Jscreen\rback\ttab\x00nul\n",
    )
    .unwrap();
    let tail = log_tail(tmp.path(), 4096);
    assert_eq!(
        tail,
        "--- agent.log\nok\n\\u{1b}[2Jscreen\\rback\ttab\\u{0}nul\n\n"
    );
}

#[test]
fn a_log_tail_of_a_large_file_is_its_last_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    let mut big = vec![b'x'; 3 << 20];
    big.extend_from_slice(b"the end");
    std::fs::write(tmp.path().join("big.log"), &big).unwrap();
    assert_eq!(log_tail(tmp.path(), 7), "--- big.log\nthe end\n");
    assert_eq!(log_tail(tmp.path(), 0), "--- big.log\n\n");
}

async fn private_runtime() -> (MsbRuntime, tempfile::TempDir) {
    private_runtime_with(|config| config).await
}

async fn private_runtime_with(
    change: impl FnOnce(MsbConfig) -> MsbConfig,
) -> (MsbRuntime, tempfile::TempDir) {
    let tmp = puddle_test_kit::private_short_tempdir();
    let base = tmp.path().to_path_buf();
    // flake-ok: paths that must not exist; no test here boots a VM
    let config = MsbConfig::new(
        base.join("home"),
        "/no/msb",
        "/no/libkrunfw",
        base.join("s"),
    );
    (MsbRuntime::open(change(config)).await.unwrap(), tmp)
}

async fn waits<T>(future: impl Future<Output = T>) -> bool {
    tokio::time::timeout(Duration::from_millis(200), future)
        .await
        .is_err()
}

#[tokio::test]
async fn removing_a_sandbox_waits_for_a_create_or_start_of_the_same_name() {
    let (rt, _tmp) = private_runtime().await;
    let name = SandboxName::new("busy").unwrap();
    let held = rt.inner.locks.lock([sandbox_key("busy")]).await;
    assert!(waits(rt.remove(&name)).await);
    assert!(waits(rt.remove_stale_dir(&name)).await);
    // another name is not held up
    let other = SandboxName::new("other").unwrap();
    assert!(matches!(
        rt.remove(&other).await,
        Err(ComputeError::NotFound { .. })
    ));
    drop(held);
    assert!(matches!(
        rt.remove(&name).await,
        Err(ComputeError::NotFound { .. })
    ));
}

#[tokio::test]
async fn create_holds_its_name_and_its_volumes_from_the_holder_check_to_the_boot() {
    use puddle_compute::VolumeMount;
    use puddle_types::GuestPath;

    let (rt, _tmp) = private_runtime().await;
    let spec = SandboxSpec::new(
        SandboxName::new("fresh").unwrap(),
        ImageRef::new("debian:12").unwrap(),
    )
    .with_volume(VolumeMount::named(
        VolumeName::new("data").unwrap(),
        GuestPath::new("/data").unwrap(),
    ));
    let held = rt.inner.locks.lock([volume_key("data")]).await;
    assert!(waits(rt.create(spec.clone())).await);
    drop(held);
    let held = rt.inner.locks.lock([sandbox_key("fresh")]).await;
    assert!(waits(rt.create(spec)).await);
    drop(held);
}

#[tokio::test]
async fn removing_a_volume_waits_for_a_boot_that_takes_it() {
    let (rt, _tmp) = private_runtime().await;
    let name = VolumeName::new("data").unwrap();
    let held = rt.inner.locks.lock([volume_key("data")]).await;
    assert!(waits(rt.remove_volume(&name)).await);
    drop(held);
    assert!(matches!(
        rt.remove_volume(&name).await,
        Err(ComputeError::VolumeNotFound { .. })
    ));
}

#[tokio::test]
async fn a_boot_that_cannot_be_handed_out_is_stopped_and_a_created_one_removed() {
    let calls = std::sync::Mutex::new(Vec::new());
    let step = |what: &'static str, ok: bool| {
        let calls = &calls;
        async move {
            calls.lock().unwrap().push(what);
            if ok {
                Ok(())
            } else {
                Err(runtime("test", &what))
            }
        }
    };
    unwind_boot("a", step("stop", true), Some(step("remove", true))).await;
    unwind_boot("b", step("stop", true), None::<std::future::Ready<_>>).await;
    // a stop that failed leaves the record for the reconcile: removal would be refused anyway
    unwind_boot("c", step("stop", false), Some(step("remove", true))).await;
    // a removal that fails is logged and nothing else happens
    unwind_boot("d", step("stop", true), Some(step("remove", false))).await;
    assert_eq!(
        *calls.lock().unwrap(),
        ["stop", "remove", "stop", "stop", "stop", "remove"]
    );
}

// The tests below run the runtime over msb's real database, with no VM: a sandbox is a row that
// the test writes the way msb would have (name, stored configuration, status).

fn name(n: &str) -> SandboxName {
    SandboxName::new(n).unwrap()
}

fn volume_name(n: &str) -> VolumeName {
    VolumeName::new(n).unwrap()
}

fn config_of(name: &str) -> microsandbox::sandbox::SandboxConfig {
    let mut config = microsandbox::sandbox::SandboxConfig::default();
    config.spec.name = name.into();
    config
}

fn named_mount(volume: &str, guest: &str) -> microsandbox::sandbox::VolumeMount {
    microsandbox::sandbox::VolumeMount::Named {
        name: volume.into(),
        guest: guest.into(),
        create: None,
        options: microsandbox::sandbox::MountOptions::default(),
        stat_virtualization: microsandbox::sandbox::StatVirtualization::Strict,
        host_permissions: microsandbox::sandbox::HostPermissions::Private,
        follow_root_symlinks: false,
    }
}

fn database(rt: &MsbRuntime) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(rt.config().home.join("db").join("msb.db")).unwrap();
    db.busy_timeout(Duration::from_secs(10)).unwrap();
    db
}

/// A row for `name` in `status` ("Stopped", "Running", ...) holding `config` as stored JSON text.
fn seed_text(rt: &MsbRuntime, name: &str, status: &str, config: &str) {
    database(rt)
        .execute(
            "INSERT INTO sandbox (name, config, status, ephemeral) VALUES (?1, ?2, ?3, 0)",
            (name, config, status),
        )
        .unwrap();
}

fn seed(rt: &MsbRuntime, name: &str, status: &str, config: &microsandbox::sandbox::SandboxConfig) {
    seed_text(rt, name, status, &serde_json::to_string(config).unwrap());
}

/// A row for `name` that msb reports as `Running`: a run row for this test's own process, which is
/// alive, so msb does not read the sandbox as stopped. No VM is behind it.
fn seed_running(rt: &MsbRuntime, name: &str, config: &microsandbox::sandbox::SandboxConfig) {
    seed(rt, name, "Running", config);
    database(rt)
        .execute(
            "INSERT INTO run (sandbox_id, pid, status) SELECT id, ?2, 'Running' FROM sandbox WHERE name = ?1",
            (name, std::process::id()),
        )
        .unwrap();
}

async fn stored_config(rt: &MsbRuntime, name: &str) -> microsandbox::sandbox::SandboxConfig {
    rt.record(name).await.unwrap().unwrap().config().unwrap()
}

#[tokio::test]
async fn the_list_names_each_record_with_its_status_routes_volumes_and_owner() {
    let (rt, _tmp) = private_runtime().await;
    let mut ours = config_of("beta");
    ours.spec
        .labels
        .insert(OWNER_LABEL.into(), OWNER_LABEL_VALUE.into());
    ours.spec.mounts = vec![named_mount("data", "/data")];
    ours.spec.vsock = serde_json::from_value(
        serde_json::json!({ "routes": [{ "host_socket": "/run/a.sock", "port": 5000 }] }),
    )
    .unwrap();
    seed(&rt, "beta", "Stopped", &ours);
    seed(&rt, "alpha", "Crashed", &config_of("alpha"));
    seed_text(&rt, "broken", "Stopped", "{ not a configuration");

    let list = rt.list().await.unwrap();
    let names: Vec<_> = list.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["alpha", "beta", "broken"]);
    let [alpha, beta, broken] = &list[..] else {
        panic!("{list:?}")
    };
    assert_eq!(alpha.status, WorkspaceStatus::Crashed);
    assert!(!alpha.puddle_owned && alpha.routes.is_empty());
    assert_eq!(beta.status, WorkspaceStatus::Stopped);
    assert!(beta.puddle_owned);
    assert_eq!(beta.routes, [VsockRoute::new(5000, "/run/a.sock")]);
    assert_eq!(
        beta.volume_mounts,
        [puddle_types::GuestPath::new("/data").unwrap()]
    );
    // a record whose configuration cannot be read is listed, but is not claimed as Puddle's
    assert!(!broken.puddle_owned && broken.routes.is_empty() && broken.volume_mounts.is_empty());
}

#[tokio::test]
async fn a_sandbox_is_only_reached_while_it_runs() {
    let (rt, _tmp) = private_runtime().await;
    seed(&rt, "down", "Stopped", &config_of("down"));
    seed_running(&rt, "up", &config_of("up"));
    assert!(matches!(
        rt.get(&name("none")).await,
        Err(ComputeError::NotFound { .. })
    ));
    assert!(matches!(
        rt.get(&name("down")).await,
        Err(ComputeError::InvalidState {
            op: "connect to",
            status: WorkspaceStatus::Stopped,
            ..
        })
    ));
    // a row that says Running with no VM behind it: msb cannot connect, and says which sandbox
    // (msb on Linux finds no agent socket and calls it stopped; msb on Windows finds no agent
    // pipe and reports a runtime error, which names the sandbox through the adapter)
    let err = rt.get(&name("up")).await.unwrap_err();
    assert!(!matches!(err, ComputeError::NotFound { .. }), "{err:?}");
    assert!(err.to_string().contains("\"up\""), "{err}");
}

#[tokio::test]
async fn a_start_is_refused_by_name_before_msb_is_asked_to_boot() {
    let (rt, _tmp) = private_runtime().await;
    rt.create_volume(VolumeSpec {
        name: volume_name("data"),
        size: puddle_compute::DiskSize::mib(256),
    })
    .await
    .unwrap();
    let mut with_data = config_of("mine");
    with_data.spec.mounts = vec![named_mount("data", "/data")];
    seed(&rt, "mine", "Stopped", &with_data);
    let mut other = config_of("other");
    other.spec.mounts = vec![named_mount("data", "/data")];
    seed_running(&rt, "other", &other);
    let mut gone = config_of("lost");
    gone.spec.mounts = vec![named_mount("never-made", "/data")];
    seed(&rt, "lost", "Stopped", &gone);
    let mut outside = config_of("outside");
    outside.spec.mounts = vec![microsandbox::sandbox::VolumeMount::Bind {
        host: PathBuf::from("/etc"),
        guest: "/g".into(),
        options: microsandbox::sandbox::MountOptions::default(),
        stat_virtualization: microsandbox::sandbox::StatVirtualization::Strict,
        host_permissions: microsandbox::sandbox::HostPermissions::Private,
        follow_root_symlinks: false,
        quota_mib: None,
    }];
    seed(&rt, "outside", "Stopped", &outside);
    seed_text(&rt, "unreadable", "Stopped", "{ not a configuration");

    assert!(matches!(
        rt.start(&name("none")).await,
        Err(ComputeError::NotFound { .. })
    ));
    assert!(matches!(
        rt.start(&name("other")).await,
        Err(ComputeError::InvalidState {
            op: "start",
            status: WorkspaceStatus::Running,
            ..
        })
    ));
    assert!(matches!(
        rt.start(&name("outside")).await,
        Err(ComputeError::InvalidSpec { .. })
    ));
    assert!(matches!(
        rt.start(&name("lost")).await,
        Err(ComputeError::VolumeNotFound { .. })
    ));
    match rt.start(&name("mine")).await {
        Err(ComputeError::VolumeInUse { volume, holder }) => {
            assert_eq!((volume.as_str(), holder.as_str()), ("data", "other"));
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        rt.start(&name("unreadable")).await,
        Err(ComputeError::Runtime { .. })
    ));
}

#[tokio::test]
async fn a_start_msb_cannot_carry_out_is_an_error_naming_the_sandbox() {
    let (rt, _tmp) = private_runtime().await;
    seed(&rt, "plain", "Stopped", &config_of("plain"));
    let err = rt.start(&name("plain")).await.unwrap_err();
    assert!(err.to_string().contains("plain"), "{err}");
    assert_eq!(
        rt.list().await.unwrap()[0].status,
        WorkspaceStatus::Stopped,
        "the record stays for the next try"
    );
}

#[tokio::test]
async fn a_stopped_sandbox_is_removed_with_its_logs_kept_and_a_live_one_is_refused() {
    let keep = puddle_test_kit::private_tempdir();
    let kept = keep.path().to_path_buf();
    let (rt, _tmp) = private_runtime_with(|c| c.with_keep_logs_dir(kept.clone())).await;
    seed(&rt, "done", "Stopped", &config_of("done"));
    seed_running(&rt, "live", &config_of("live"));
    let logs = rt.sandbox_dir("done").join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("runtime.log"), "last words").unwrap();

    assert!(matches!(
        rt.remove(&name("live")).await,
        Err(ComputeError::InvalidState {
            op: "remove",
            status: WorkspaceStatus::Running,
            ..
        })
    ));
    rt.remove(&name("done")).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(kept.join("done").join("logs").join("runtime.log")).unwrap(),
        "last words"
    );
    let left: Vec<_> = rt
        .list()
        .await
        .unwrap()
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert_eq!(left, ["live"]);
}

#[tokio::test]
async fn a_kill_of_a_sandbox_with_no_vm_returns_and_one_that_is_not_there_is_not_found() {
    let (rt, _tmp) = private_runtime().await;
    seed(&rt, "down", "Stopped", &config_of("down"));
    rt.kill(&name("down")).await.unwrap();
    assert!(matches!(
        rt.kill(&name("none")).await,
        Err(ComputeError::NotFound { .. })
    ));
}

#[tokio::test]
async fn memory_cpus_and_variables_are_stored_for_the_next_start() {
    let (rt, _tmp) = private_runtime().await;
    let mut config = config_of("box");
    config.spec.env = vec![
        microsandbox::sandbox::EnvVar {
            key: "KEEP".into(),
            value: "1".into(),
        },
        microsandbox::sandbox::EnvVar {
            key: "DROP".into(),
            value: "2".into(),
        },
    ];
    seed(&rt, "box", "Stopped", &config);
    let box_ = name("box");

    rt.set_memory(&box_, MemoryMib::new(768).unwrap())
        .await
        .unwrap();
    rt.set_cpus(&box_, CpuCount::new(3).unwrap()).await.unwrap();
    rt.set_env(&box_, &wanted(&[("KEEP", "1"), ("NEW", "3")]))
        .await
        .unwrap();
    // nothing to change: the stored record is left alone
    rt.set_env(&box_, &wanted(&[("KEEP", "1"), ("NEW", "3")]))
        .await
        .unwrap();

    let config = stored_config(&rt, "box").await;
    assert_eq!(config.spec.resources.memory_mib, 768);
    assert_eq!(config.spec.resources.cpus, 3);
    let env: Vec<_> = config
        .spec
        .env
        .iter()
        .map(|v| (v.key.as_str(), v.value.as_str()))
        .collect();
    assert_eq!(env, [("KEEP", "1"), ("NEW", "3")]);

    // msb has no root disk to plan for on a row it never booted; the call says so and names the sandbox
    let err = rt
        .grow_root_disk(&box_, puddle_compute::DiskSize::gib(8))
        .await
        .unwrap_err();
    assert!(!matches!(err, ComputeError::NotFound { .. }), "{err:?}");

    for result in [
        rt.set_memory(&name("none"), MemoryMib::new(512).unwrap())
            .await,
        rt.set_cpus(&name("none"), CpuCount::new(1).unwrap()).await,
        rt.set_env(&name("none"), &wanted(&[])).await,
        rt.grow_root_disk(&name("none"), puddle_compute::DiskSize::gib(8))
            .await
            .map(|_| ()),
    ] {
        assert!(matches!(result, Err(ComputeError::NotFound { .. })));
    }
}

#[tokio::test]
async fn volumes_are_made_listed_looked_up_and_removed_with_their_holder_named() {
    let (rt, _tmp) = private_runtime().await;
    let spec = |n: &str, mib: u32| VolumeSpec {
        name: volume_name(n),
        size: puddle_compute::DiskSize::mib(mib),
    };
    assert!(matches!(
        rt.create_volume(spec("zero", 0)).await,
        Err(ComputeError::InvalidSpec { .. })
    ));
    let made = rt.create_volume(spec("data", 256)).await.unwrap();
    assert_eq!(made.name, "data");
    assert_eq!(made.size, puddle_compute::DiskSize::mib(256));
    assert_eq!((made.used, made.holder), (None, None));
    assert!(matches!(
        rt.create_volume(spec("data", 256)).await,
        Err(ComputeError::VolumeExists { .. })
    ));
    rt.create_volume(spec("another", 512)).await.unwrap();

    assert_eq!(rt.volume(&volume_name("nope")).await.unwrap(), None);
    let found = rt.volume(&volume_name("data")).await.unwrap().unwrap();
    assert_eq!(found.size, puddle_compute::DiskSize::mib(256));
    assert_eq!(found.holder, None);
    let names: Vec<_> = rt
        .list_volumes()
        .await
        .unwrap()
        .into_iter()
        .map(|v| v.name)
        .collect();
    assert_eq!(names, ["another", "data"]);

    let mut holder = config_of("holder");
    holder.spec.mounts = vec![named_mount("data", "/data")];
    seed_running(&rt, "holder", &holder);
    let held = rt.volume(&volume_name("data")).await.unwrap().unwrap();
    assert_eq!(held.holder.as_deref(), Some("holder"));
    assert!(matches!(
        rt.remove_volume(&volume_name("data")).await,
        Err(ComputeError::VolumeInUse { .. })
    ));
    assert!(matches!(
        rt.remove_volume(&volume_name("nope")).await,
        Err(ComputeError::VolumeNotFound { .. })
    ));
    rt.remove_volume(&volume_name("another")).await.unwrap();
    assert_eq!(rt.list_volumes().await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_create_stops_at_the_first_thing_that_is_wrong_with_the_name_or_the_volumes() {
    use puddle_compute::VolumeMount;
    let (rt, _tmp) = private_runtime().await;
    let spec =
        |n: &str| SandboxSpec::new(name(n), ImageRef::new("127.0.0.1:1/none:latest").unwrap());
    let guest = || puddle_types::GuestPath::new("/data").unwrap();
    seed(&rt, "taken", "Stopped", &config_of("taken"));
    std::fs::create_dir_all(rt.sandbox_dir("leftover")).unwrap();
    rt.create_volume(VolumeSpec {
        name: volume_name("data"),
        size: puddle_compute::DiskSize::mib(256),
    })
    .await
    .unwrap();
    let mut holder = config_of("holder");
    holder.spec.mounts = vec![named_mount("data", "/data")];
    seed_running(&rt, "holder", &holder);

    assert!(matches!(
        rt.create(spec("taken")).await,
        Err(ComputeError::AlreadyExists { .. })
    ));
    assert!(matches!(
        rt.create(spec("leftover")).await,
        Err(ComputeError::StaleDir { .. })
    ));
    assert!(matches!(
        rt.create(spec("a").with_volume(VolumeMount::named(volume_name("missing"), guest())))
            .await,
        Err(ComputeError::VolumeNotFound { .. })
    ));
    let sized = VolumeMount::named(volume_name("data"), guest())
        .ensure_size(puddle_compute::DiskSize::mib(1024));
    assert!(matches!(
        rt.create(spec("b").with_volume(sized)).await,
        Err(ComputeError::VolumeSizeMismatch {
            existing_mib: 256,
            requested_mib: 1024,
            ..
        })
    ));
    assert!(matches!(
        rt.create(spec("c").with_volume(VolumeMount::named(volume_name("data"), guest())))
            .await,
        Err(ComputeError::VolumeInUse { .. })
    ));
}

#[tokio::test]
async fn an_image_that_cannot_be_pulled_fails_a_create_and_a_pull_by_name() {
    // a root that is not a certificate fails the registry client at once, so no test waits on a network
    let (rt, _tmp) =
        private_runtime_with(|c| c.with_registry_roots(["not a certificate".to_owned()])).await;
    let image = ImageRef::new("127.0.0.1:1/none:latest").unwrap();
    let err = rt.pull_image(&image).await.unwrap_err();
    assert!(
        matches!(&err, ComputeError::ImagePull { image, .. } if image == "127.0.0.1:1/none:latest"),
        "{err:?}"
    );
    let seen = std::sync::Mutex::new(0_u32);
    let report = |_: puddle_compute::PullProgress| *seen.lock().unwrap() += 1;
    let err = rt.pull_image_reporting(&image, &report).await.unwrap_err();
    assert!(matches!(err, ComputeError::ImagePull { .. }), "{err:?}");
    let err = rt
        .create(SandboxSpec::new(name("fresh"), image))
        .await
        .unwrap_err();
    assert!(matches!(err, ComputeError::ImagePull { .. }), "{err:?}");
    assert_eq!(rt.list().await.unwrap().len(), 0);
}

#[tokio::test]
async fn a_folder_without_a_record_is_stale_and_removable_and_one_with_a_record_is_not() {
    let keep = puddle_test_kit::private_tempdir();
    let kept = keep.path().to_path_buf();
    let (rt, _tmp) = private_runtime_with(|c| c.with_keep_logs_dir(kept.clone())).await;
    assert_eq!(rt.stale_dirs().await.unwrap(), Vec::<String>::new());
    seed(&rt, "live", "Stopped", &config_of("live"));
    std::fs::create_dir_all(rt.sandbox_dir("live")).unwrap();
    let logs = rt.sandbox_dir("ghost").join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("runtime.log"), "left behind").unwrap();
    std::fs::write(rt.sandbox_dir("a-file"), "not a folder").unwrap();

    assert_eq!(rt.stale_dirs().await.unwrap(), ["ghost"]);
    assert!(matches!(
        rt.remove_stale_dir(&name("live")).await,
        Err(ComputeError::NotFound { .. })
    ));
    assert!(matches!(
        rt.remove_stale_dir(&name("a-file")).await,
        Err(ComputeError::NotFound { .. })
    ));
    rt.remove_stale_dir(&name("ghost")).await.unwrap();
    assert!(!rt.sandbox_dir("ghost").exists());
    assert_eq!(
        std::fs::read_to_string(kept.join("ghost").join("logs").join("runtime.log")).unwrap(),
        "left behind"
    );
    assert_eq!(rt.stale_dirs().await.unwrap(), Vec::<String>::new());
}

#[tokio::test]
async fn the_probe_reads_the_version_from_the_runtime_binary_and_refuses_one_without() {
    // this test's own binary is an executable with no version section
    let exe = std::env::current_exe().unwrap();
    let (rt, _tmp) =
        private_runtime_with(|c| MsbConfig::new(c.home, &exe, &exe, c.guest_share)).await;
    let err = rt.probe().await.unwrap_err();
    assert!(err.to_string().contains("has no embedded version"), "{err}");
    let (rt, _tmp) = private_runtime().await;
    let err = rt.probe().await.unwrap_err();
    assert!(
        matches!(err, ComputeError::Runtime { op: "probe", .. }),
        "{err:?}"
    );
}

#[tokio::test]
async fn the_boot_of_a_record_is_its_newest_run_and_none_before_the_first() {
    let (rt, _tmp) = private_runtime().await;
    seed(&rt, "box", "Stopped", &config_of("box"));
    let record = rt.record("box").await.unwrap().unwrap();
    assert_eq!(rt.boot_id(&record).await.unwrap(), None);
    let db = database(&rt);
    for _ in 0..2 {
        db.execute(
            "INSERT INTO run (sandbox_id, pid, status) SELECT id, 1, 'Terminated' FROM sandbox WHERE name = 'box'",
            [],
        )
        .unwrap();
    }
    let second = rt.boot_id(&record).await.unwrap();
    assert_eq!(second, Some(2));
    // msb's run table is gone from under the handle: the read fails and says what it was reading.
    // (Not by deleting the file: Windows refuses to delete a database msb holds open.)
    db.execute("ALTER TABLE run RENAME TO run_gone", [])
        .unwrap();
    let err = rt.boot_id(&record).await.unwrap_err();
    assert!(err.to_string().contains("read the boot"), "{err}");
}

#[tokio::test]
async fn a_lost_boot_race_is_logged_and_its_logs_kept() {
    let keep = puddle_test_kit::private_tempdir();
    let kept = keep.path().to_path_buf();
    let (rt, _tmp) = private_runtime_with(|c| c.with_keep_logs_dir(kept.clone())).await;
    let logs = rt.sandbox_dir("racer").join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("runtime.log"), "vmm exited").unwrap();
    rt.log_boot_race(
        "start",
        &name("racer"),
        &MicrosandboxError::Runtime("before agent relay became available".into()),
    );
    assert!(
        kept.join("racer")
            .join("logs")
            .join("runtime.log")
            .is_file()
    );
}

#[tokio::test]
async fn the_debug_form_of_the_runtime_shows_its_config_and_hides_its_handles() {
    let (runtime, _tmp) = private_runtime().await;
    let shown = format!("{runtime:?}");
    assert!(shown.starts_with("MsbRuntime { config: "), "{shown}");
    assert!(shown.ends_with(".. }"), "{shown}");
}

#[tokio::test]
async fn the_probe_reports_the_version_the_runtime_binary_carries() {
    use object::write::{Object, StandardSection};
    use object::{Architecture, BinaryFormat, Endianness, SectionKind};

    let mut object = Object::new(BinaryFormat::Elf, Architecture::X86_64, Endianness::Little);
    let text = object.section_id(StandardSection::Text);
    object.append_section_data(text, &[0xc3], 1);
    let version = object.add_section(
        Vec::new(),
        puddle_runtime::VERSION_SECTION.into(),
        SectionKind::ReadOnlyData,
    );
    object.append_section_data(version, b"0.7.7-puddle.1", 1);
    let tmp = puddle_test_kit::private_tempdir();
    let msb = tmp.path().join("msb");
    std::fs::write(&msb, object.write().unwrap()).unwrap();
    let (rt, _own) =
        private_runtime_with(|c| MsbConfig::new(c.home, &msb, "/no/libkrunfw", c.guest_share))
            .await;
    assert_eq!(rt.probe().await.unwrap().runtime_version, "0.7.7-puddle.1");
}

#[tokio::test]
async fn a_registry_proxy_in_the_config_reaches_the_sdk_context() {
    let (rt, _tmp) = private_runtime_with(|c| c.with_registry_proxy("http://127.0.0.1:9")).await;
    assert!(rt.config().registry_proxy.is_some());
}

#[tokio::test]
async fn a_name_msb_keeps_for_its_own_recovery_cannot_be_looked_up() {
    let (rt, _tmp) = private_runtime().await;
    let err = rt.record(".msb-retained-x").await.unwrap_err();
    assert!(
        err.to_string()
            .contains("retained for replacement recovery"),
        "{err}"
    );
}

#[tokio::test]
async fn more_sandboxes_than_one_page_are_all_listed() {
    let (rt, _tmp) = private_runtime().await;
    let count = usize::try_from(microsandbox::sandbox::MAX_SANDBOX_LIST_LIMIT).unwrap() + 5;
    let db = database(&rt);
    let config = serde_json::to_string(&config_of("x")).unwrap();
    db.execute_batch("BEGIN").unwrap();
    for i in 0..count {
        db.execute(
            "INSERT INTO sandbox (name, config, status, ephemeral) VALUES (?1, ?2, 'Stopped', 0)",
            (format!("box-{i:03}"), &config),
        )
        .unwrap();
    }
    db.execute_batch("COMMIT").unwrap();
    let listed = rt.list().await.unwrap();
    assert_eq!(listed.len(), count);
    assert_eq!(listed[0].name, "box-000");
    assert_eq!(listed[count - 1].name, format!("box-{:03}", count - 1));
}

#[tokio::test]
async fn the_volume_check_passes_for_a_volume_nobody_else_holds() {
    let (rt, _tmp) = private_runtime().await;
    rt.create_volume(VolumeSpec {
        name: volume_name("data"),
        size: puddle_compute::DiskSize::mib(256),
    })
    .await
    .unwrap();
    let mut mine = config_of("mine");
    mine.spec.mounts = vec![named_mount("data", "/data")];
    seed_running(&rt, "mine", &mine);
    // another sandbox is refused (the holder runs); the holder itself is not
    rt.check_volumes("free", &[("data".into(), None)])
        .await
        .unwrap_err();
    rt.check_volumes("mine", &[("data".into(), None)])
        .await
        .unwrap();
    rt.check_volumes("mine", &[("data".into(), Some(256))])
        .await
        .unwrap();
    // a sized volume that is not there yet is made by the boot, so the check lets it through
    rt.check_volumes("mine", &[("later".into(), Some(256))])
        .await
        .unwrap();
}

#[tokio::test]
async fn a_volume_catalog_msb_cannot_read_fails_each_volume_call_by_name() {
    let (rt, _tmp) = private_runtime().await;
    database(&rt).execute_batch("DROP TABLE volume").unwrap();
    let data = volume_name("data");
    let is_runtime = |e: ComputeError| matches!(e, ComputeError::Runtime { .. });
    assert!(is_runtime(
        rt.check_volumes("a", &[("data".into(), None)])
            .await
            .unwrap_err()
    ));
    assert!(is_runtime(rt.volume(&data).await.unwrap_err()));
    assert!(is_runtime(rt.remove_volume(&data).await.unwrap_err()));
    assert!(matches!(
        rt.list_volumes().await.unwrap_err(),
        ComputeError::Runtime { .. }
    ));
    assert!(matches!(
        rt.create_volume(VolumeSpec {
            name: data,
            size: puddle_compute::DiskSize::mib(256)
        })
        .await
        .unwrap_err(),
        ComputeError::Runtime { .. }
    ));
}

#[tokio::test]
async fn a_volume_too_small_to_format_is_refused_by_msb_with_its_name() {
    let (rt, _tmp) = private_runtime().await;
    let err = rt
        .create_volume(VolumeSpec {
            name: volume_name("tiny"),
            size: puddle_compute::DiskSize::mib(1),
        })
        .await
        .unwrap_err();
    assert!(
        matches!(&err, ComputeError::Runtime { op: "create volume", message } if message.contains("too small")),
        "{err:?}"
    );
}

#[tokio::test]
async fn a_checkout_is_judged_by_the_configs_rule() {
    let (rt, tmp) = private_runtime().await;
    let not_git = tmp.path().join("plain-folder");
    std::fs::create_dir_all(&not_git).unwrap();
    assert!(matches!(
        rt.check_checkout(&not_git),
        Err(ComputeError::InvalidSpec { .. })
    ));
}

#[tokio::test]
async fn a_sandboxes_folder_that_cannot_be_listed_is_an_error_not_an_empty_list() {
    let (rt, _tmp) = private_runtime().await;
    // a file where the folder of every sandbox belongs
    let dir = rt.inner.sandboxes_dir.clone();
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::write(&dir, "not a folder").unwrap();
    let err = rt.stale_dirs().await.unwrap_err();
    assert!(err.to_string().contains("list stale dirs"), "{err}");
}

#[cfg(unix)]
#[test]
fn a_log_file_nobody_can_read_is_left_out_of_the_tail() {
    use std::os::unix::fs::PermissionsExt as _;
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("a.log"), "readable").unwrap();
    let locked = tmp.path().join("b.log");
    std::fs::write(&locked, "locked").unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let tail = log_tail(tmp.path(), 100);
    // root reads any file, so there the second one shows too
    assert!(tail.starts_with("--- a.log\nreadable\n"), "{tail}");
    assert_eq!(
        tail.contains("--- b.log"),
        rustix::process::geteuid().is_root()
    );
}

#[tokio::test]
async fn disk_use_reads_one_sandboxes_root_disk_and_one_volumes_image() {
    let (rt, _tmp) = private_runtime().await;
    rt.create_volume(VolumeSpec {
        name: volume_name("data"),
        size: puddle_compute::DiskSize::mib(256),
    })
    .await
    .unwrap();
    let dir = rt.sandbox_dir("ws");
    std::fs::create_dir_all(&dir).unwrap();
    let upper = std::fs::File::create(dir.join("upper.ext4")).unwrap();
    upper.set_len(5 * 1024 * 1024).unwrap();
    drop(upper);

    let got = rt
        .disk_use(&name("ws"), &volume_name("data"))
        .await
        .unwrap();

    assert_eq!(
        got.root_disk.unwrap().size,
        puddle_compute::DiskSize::mib(5)
    );
    let image = rt
        .context()
        .volumes()
        .get("data")
        .await
        .unwrap()
        .disk_path()
        .unwrap();
    let expected = puddle_fs::allocated_bytes(&image).unwrap();
    assert_eq!(got.volume_used, Some(crate::volume::used_mib(expected)));
}

#[tokio::test]
async fn disk_use_of_a_sandbox_and_a_volume_with_no_files_has_no_figures() {
    let (rt, _tmp) = private_runtime().await;

    let got = rt
        .disk_use(&name("ws"), &volume_name("gone"))
        .await
        .unwrap();

    assert_eq!(got.root_disk, None);
    assert_eq!(got.volume_used, None);
}
