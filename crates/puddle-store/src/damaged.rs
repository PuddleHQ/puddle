// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the store says when SQLite finds `puddle.db` damaged at start: which file, which backup is
//! the newest Puddle knows of, and the way back. Nothing here writes, renames or deletes.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use rusqlite::ErrorCode;

use crate::error::StoreError;
use crate::schema::backup_name_prefix;

/// The folder below the data folder that holds one folder per restore's safety copy.
const SAFETY_COPIES: &str = "safety-copies";

/// The database file's name inside a safety copy (a backup folder names it the same).
const COPY_DATABASE: &str = "puddle.db";

/// `err` as [`StoreError::DatabaseDamaged`] when SQLite reported the file as corrupt or not a
/// database, else `err` as it was.
pub(crate) fn classify(db: &Path, err: StoreError) -> StoreError {
    let StoreError::Database(rusqlite::Error::SqliteFailure(failure, message)) = &err else {
        return err;
    };
    if !matches!(
        failure.code,
        ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase
    ) {
        return err;
    }
    let detail = message.clone().unwrap_or_else(|| failure.to_string());
    StoreError::DatabaseDamaged {
        path: db.to_owned(),
        backup: newest_backup(db),
        detail,
    }
}

/// The newest file Puddle itself made a copy of `db` in, by modification time: the copies it makes
/// before a schema upgrade (`<file>.pre-v<N>` beside the file) and the safety copies a restore
/// makes (`safety-copies/<time>/puddle.db` in the same folder). A backup folder the user made
/// with `puddle backup` is somewhere Puddle does not know.
fn newest_backup(db: &Path) -> Option<PathBuf> {
    let dir = db
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let prefix = backup_name_prefix(db);
    let mut found: Vec<(SystemTime, PathBuf)> = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_copy = name
            .strip_prefix(&prefix)
            .is_some_and(|version| version.parse::<u32>().is_ok());
        if is_copy {
            found.extend(stamped(entry.path()));
        }
    }
    for entry in std::fs::read_dir(dir.join(SAFETY_COPIES))
        .into_iter()
        .flatten()
        .flatten()
    {
        found.extend(stamped(entry.path().join(COPY_DATABASE)));
    }
    found.into_iter().max().map(|(_, path)| path)
}

/// `path` with its modification time, when it is a file.
fn stamped(path: PathBuf) -> Option<(SystemTime, PathBuf)> {
    let meta = std::fs::metadata(&path)
        .ok()
        .filter(std::fs::Metadata::is_file)?;
    Some((meta.modified().ok()?, path))
}

/// The text of [`StoreError::DatabaseDamaged`].
pub(crate) fn describe(path: &Path, backup: Option<&Path>, detail: &str) -> String {
    let newest = backup.map_or_else(
        || {
            "Puddle knows of no backup of it; use a backup folder you made earlier if you have one"
                .to_owned()
        },
        |backup| format!("The newest backup Puddle knows of is {}", backup.display()),
    );
    format!(
        "the database {} is damaged ({detail}). Puddle did not change or delete it. {newest}. \
         To go back to a backup: stop Puddle, move puddle.db, puddle.db-wal and puddle.db-shm \
         aside, copy the backup's puddle.db into the data folder and start Puddle (\"Restore by \
         hand\" in docs/backup.md)",
        path.display()
    )
}

#[cfg(test)]
mod tests;
