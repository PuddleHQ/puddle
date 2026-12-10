// SPDX-License-Identifier: AGPL-3.0-or-later
//! A catalog that a first start left half-created, moved aside so a new one can be made.
//!
//! msb up to the fork's 0.8.4-puddle.3 created a new catalog without a transaction. A first start
//! that stopped part-way (the process killed, a crash, power lost) left one migration's schema
//! change without its history row, and every later open applied that migration again and failed
//! with "duplicate column name". Such a catalog never finished opening, so nothing ever wrote a
//! record to it, and moving it aside loses nothing. A catalog that holds any record is left as it
//! is: that is not the state a stopped first start leaves.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags};

/// What SQLite says when a migration adds a column that is already there.
const HALF_CREATED: &str = "duplicate column name";

/// Tables msb writes without a user action: the migration history and the one-row lock that
/// guards an upgrade.
const BOOKKEEPING: [&str; 2] = ["seaql_migrations", "maintenance_lease"];

/// How often, and how far apart, the move is tried: on Windows the connections of the failed
/// open can still hold the files for a moment after it returned.
const MOVE_TRIES: u32 = 10;
const MOVE_WAIT: Duration = Duration::from_millis(200);

/// Whether `error`, from opening the catalog, is the one a half-created catalog gives.
pub(super) fn is_half_created(error: &str) -> bool {
    error.contains(HALF_CREATED)
}

/// Where the catalog folder of `home` goes when it is moved aside at `now`.
pub(super) fn backup_dir(home: &Path, now: SystemTime) -> PathBuf {
    let secs = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    home.join(format!("db.broken-{secs}"))
}

/// Moves the catalog folder `home/db` to `backup` when its catalog holds no records. `Err` says,
/// in words for the user, why the folder stays where it is.
pub(super) async fn move_aside(home: &Path, backup: &Path) -> Result<(), String> {
    let dir = home.join("db");
    let held = records(&dir.join("msb.db")).map_err(|e| {
        format!("Puddle left the database as it is: its records could not be counted ({e})")
    })?;
    if !held.is_empty() {
        let held: Vec<String> = held.iter().map(|(t, n)| format!("{n} in {t}")).collect();
        return Err(format!(
            "Puddle left the database as it is: it holds records ({})",
            held.join(", ")
        ));
    }
    let mut tries = 1;
    loop {
        match std::fs::rename(&dir, backup) {
            Ok(()) => return Ok(()),
            Err(_) if tries < MOVE_TRIES => {
                tries += 1;
                tokio::time::sleep(MOVE_WAIT).await;
            }
            Err(e) => {
                return Err(format!(
                    "Puddle could not move the database aside to {} ({e})",
                    backup.display()
                ));
            }
        }
    }
}

/// Each table of the catalog at `db` that holds rows, with its row count, leaving out
/// [`BOOKKEEPING`]. Reads only.
fn records(db: &Path) -> rusqlite::Result<Vec<(String, i64)>> {
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let tables = conn
        .prepare(
            "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%' \
             ORDER BY name",
        )?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut held = Vec::new();
    for table in tables {
        if BOOKKEEPING.contains(&table.as_str()) {
            continue;
        }
        let quoted = table.replace('"', "\"\"");
        let count: i64 =
            conn.query_row(&format!("SELECT COUNT(*) FROM \"{quoted}\""), [], |row| {
                row.get(0)
            })?;
        if count > 0 {
            held.push((table, count));
        }
    }
    Ok(held)
}
