// SPDX-License-Identifier: AGPL-3.0-or-later
use std::sync::Arc;

use super::*;
use crate::clock::ManualClock;
use crate::{Limits, Store};

fn open(path: &Path) -> Result<Store, StoreError> {
    Store::open(path, Arc::new(ManualClock::new(0)), Limits::default())
}

fn refused(path: &Path) -> StoreError {
    match open(path) {
        Err(err) => err,
        Ok(_) => panic!("{} opened", path.display()),
    }
}

fn made(dir: &Path) -> PathBuf {
    let db = dir.join("puddle.db");
    drop(open(&db).unwrap());
    db
}

fn damaged(err: StoreError) -> (PathBuf, Option<PathBuf>, String) {
    match err {
        StoreError::DatabaseDamaged {
            path,
            backup,
            detail,
        } => (path, backup, detail),
        other => panic!("not the damaged-database error: {other}"),
    }
}

/// Merges the log into the file, so the bytes of `db` alone are the database.
fn settled(db: &Path) {
    let conn = rusqlite::Connection::open(db).unwrap();
    conn.pragma_update(None, "wal_checkpoint", "TRUNCATE")
        .unwrap();
}

#[test]
fn a_truncated_file_is_reported_as_damaged_and_left_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let db = made(dir.path());
    settled(&db);
    let bytes = std::fs::read(&db).unwrap();
    let cut = &bytes[..bytes.len() / 2];
    std::fs::write(&db, cut).unwrap();
    for sidecar in ["-wal", "-shm"] {
        drop(std::fs::remove_file(
            dir.path().join(format!("puddle.db{sidecar}")),
        ));
    }
    let (path, backup, _) = damaged(refused(&db));
    assert_eq!(path, db);
    assert_eq!(backup, None);
    assert_eq!(
        std::fs::read(&db).unwrap(),
        cut,
        "the file is not rewritten"
    );
}

#[test]
fn a_file_with_a_flipped_header_byte_is_reported_as_damaged() {
    let dir = tempfile::tempdir().unwrap();
    let db = made(dir.path());
    settled(&db);
    let mut bytes = std::fs::read(&db).unwrap();
    bytes[0] ^= 0xff;
    std::fs::write(&db, &bytes).unwrap();
    for sidecar in ["-wal", "-shm"] {
        drop(std::fs::remove_file(
            dir.path().join(format!("puddle.db{sidecar}")),
        ));
    }
    let (path, _, detail) = damaged(refused(&db));
    assert_eq!(path, db);
    assert_eq!(detail, "file is not a database");
    assert_eq!(
        std::fs::read(&db).unwrap(),
        bytes,
        "the file is not rewritten"
    );
}

#[test]
fn a_flipped_byte_in_the_schema_page_is_reported_as_damaged() {
    let dir = tempfile::tempdir().unwrap();
    let db = made(dir.path());
    settled(&db);
    let mut bytes = std::fs::read(&db).unwrap();
    // Page 1 holds the schema table: its b-tree page type byte follows the 100-byte header.
    bytes[100] = 0xff;
    std::fs::write(&db, &bytes).unwrap();
    for sidecar in ["-wal", "-shm"] {
        drop(std::fs::remove_file(
            dir.path().join(format!("puddle.db{sidecar}")),
        ));
    }
    let (_, _, detail) = damaged(refused(&db));
    assert_eq!(detail, "database disk image is malformed");
}

#[test]
fn another_open_failure_is_not_called_damage() {
    let dir = tempfile::tempdir().unwrap();
    let err = refused(&dir.path().join("missing-folder").join("puddle.db"));
    assert!(matches!(err, StoreError::Database(_)), "{err}");
}

#[test]
fn the_newest_backup_by_modification_time_is_named() {
    let dir = tempfile::tempdir().unwrap();
    let db = made(dir.path());
    let older = dir.path().join("puddle.db.pre-v9");
    let newer = dir.path().join("puddle.db.pre-v10");
    let safety = dir.path().join("safety-copies").join("20261115T225500Z");
    std::fs::create_dir_all(&safety).unwrap();
    let in_safety = safety.join("puddle.db");
    for (file, age) in [(&older, 300), (&in_safety, 200), (&newer, 100)] {
        std::fs::write(file, "copy").unwrap();
        let when = SystemTime::now() - std::time::Duration::from_secs(age);
        std::fs::File::options()
            .write(true)
            .open(file)
            .unwrap()
            .set_modified(when)
            .unwrap();
    }
    // Not a copy: a version that is not a number, and a folder with no database in it.
    std::fs::write(dir.path().join("puddle.db.pre-vX"), "no").unwrap();
    std::fs::create_dir_all(dir.path().join("safety-copies").join("empty")).unwrap();
    assert_eq!(newest_backup(&db), Some(newer));

    std::fs::File::options()
        .write(true)
        .open(&in_safety)
        .unwrap()
        .set_modified(SystemTime::now() + std::time::Duration::from_secs(60))
        .unwrap();
    assert_eq!(newest_backup(&db), Some(in_safety));
}

#[test]
fn no_backup_is_none() {
    let dir = tempfile::tempdir().unwrap();
    let db = made(dir.path());
    assert_eq!(newest_backup(&db), None);
}

#[test]
fn the_text_names_the_file_the_damage_the_backup_and_the_way_back() {
    let text = describe(
        Path::new("/data/puddle.db"),
        Some(Path::new("/data/puddle.db.pre-v4")),
        "file is not a database",
    );
    assert_eq!(
        text,
        "the database /data/puddle.db is damaged (file is not a database). Puddle did not change \
         or delete it. The newest backup Puddle knows of is /data/puddle.db.pre-v4. To go back to \
         a backup: stop Puddle, move puddle.db, puddle.db-wal and puddle.db-shm aside, copy the \
         backup's puddle.db into the data folder and start Puddle (\"Restore by hand\" in \
         docs/backup.md)"
    );
    let none = describe(Path::new("/data/puddle.db"), None, "x");
    assert!(
        none.contains("Puddle knows of no backup of it; use a backup folder you made earlier"),
        "{none}"
    );
}
