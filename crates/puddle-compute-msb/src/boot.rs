// SPDX-License-Identifier: AGPL-3.0-or-later
//! Which boot a sandbox record belongs to: the id of msb's latest `run` row for it.
//!
//! msb inserts one `run` row per boot and numbers them from a counter that survives restarts of
//! the sandbox, the host and msb itself. The SDK's record shows only the VM's process id, which
//! the OS reuses, so a stale handle could pass as the new boot. The SDK's database module is
//! private, so the adapter reads the row with a read-only SQLite connection. The fork is pinned,
//! so the table and its two columns are part of what a version bump has to re-check.

use std::path::Path;
use std::time::Duration;

use microsandbox::sandbox::SandboxRecord;
use puddle_compute::ComputeError;
use rusqlite::{Connection, OpenFlags};

use crate::error::runtime;
use crate::runtime::MsbRuntime;

/// One boot of one sandbox: msb's `run.id`, which only grows.
pub(crate) type BootId = i64;

/// How long a read waits for msb to release a write lock on its database.
const BUSY_TIMEOUT: Duration = Duration::from_secs(10);

/// The newest boot of the sandbox row `sandbox_id` in the msb database at `db`, or `None` when it
/// never booted.
pub(crate) fn latest_boot(db: &Path, sandbox_id: i32) -> rusqlite::Result<Option<BootId>> {
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    conn.query_row(
        "SELECT MAX(id) FROM run WHERE sandbox_id = ?1",
        [sandbox_id],
        |row| row.get(0),
    )
}

impl MsbRuntime {
    /// The boot `record` is on, or `None` for a sandbox that never booted.
    ///
    /// # Errors
    ///
    /// [`ComputeError::Runtime`] when msb's database can't be read.
    pub(crate) async fn boot_id(
        &self,
        record: &SandboxRecord,
    ) -> Result<Option<BootId>, ComputeError> {
        let Some(sandbox_id) = record.local_state().map(|l| l.db_id) else {
            return Ok(None);
        };
        let db = self.config().home.join("db").join("msb.db");
        tokio::task::spawn_blocking(move || latest_boot(&db, sandbox_id))
            .await
            .map_err(|e| runtime("read the boot", &e))?
            .map_err(|e| runtime("read the boot", &e))
    }
}

#[cfg(test)]
mod tests;
