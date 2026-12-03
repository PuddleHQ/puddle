// SPDX-License-Identifier: AGPL-3.0-or-later
use rusqlite::Connection;

use super::latest_boot;

/// A database shaped like msb's `run` table (the columns the adapter reads), with `runs` as
/// `(id, sandbox_id)` rows.
fn database(runs: &[(i64, i32)]) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("msb.db");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE run (id INTEGER PRIMARY KEY AUTOINCREMENT, sandbox_id INTEGER NOT NULL, pid INTEGER)",
    )
    .unwrap();
    for (id, sandbox) in runs {
        db.execute(
            "INSERT INTO run (id, sandbox_id) VALUES (?1, ?2)",
            (id, sandbox),
        )
        .unwrap();
    }
    (dir, path)
}

#[test]
fn the_boot_is_the_newest_run_of_that_sandbox() {
    let (_dir, db) = database(&[(1, 7), (2, 8), (3, 7), (4, 8)]);
    assert_eq!(latest_boot(&db, 7).unwrap(), Some(3));
    assert_eq!(latest_boot(&db, 8).unwrap(), Some(4));
}

#[test]
fn a_sandbox_that_never_booted_has_no_boot() {
    let (_dir, db) = database(&[(1, 7)]);
    assert_eq!(latest_boot(&db, 9).unwrap(), None);
}

#[test]
fn a_restart_gives_a_different_boot_even_when_the_pid_repeats() {
    let (_dir, db) = database(&[]);
    let write = Connection::open(&db).unwrap();
    write
        .execute("INSERT INTO run (sandbox_id, pid) VALUES (7, 4242)", [])
        .unwrap();
    let first = latest_boot(&db, 7).unwrap();
    write
        .execute("INSERT INTO run (sandbox_id, pid) VALUES (7, 4242)", [])
        .unwrap();
    assert_ne!(latest_boot(&db, 7).unwrap(), first);
}

#[test]
fn a_missing_database_is_an_error_not_an_empty_answer() {
    let dir = tempfile::tempdir().unwrap();
    assert!(latest_boot(&dir.path().join("none.db"), 1).is_err());
}
