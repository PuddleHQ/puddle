// SPDX-License-Identifier: AGPL-3.0-or-later
//! The requests behind one pending row: its `connection` audit records, grouped by method and path.

use std::collections::HashMap;

use puddle_types::PendingId;

use super::scoped::UserStore;
use super::{AuditCursor, AuditFilter};
use crate::audit::{AuditOutcome, AuditRecord};
use crate::error::StoreError;

/// Most groups [`UserStore::pending_requests`] returns; the rest are only counted.
pub const MAX_REQUEST_GROUPS: usize = 50;
/// Audit pages of [`PAGE`] records read at most for one row, so a row with a very long history
/// costs a bounded read.
const MAX_PAGES: usize = 10;
const PAGE: u32 = 500;

/// Requests of one pending row that share a method and path (or share having none).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingRequestGroup {
    /// The HTTP method, where the proxy read a request line; `None` for a connection whose
    /// request was not read (HTTPS before an approval).
    pub method: Option<String>,
    /// The path without its query, where `method` is set.
    pub path: Option<String>,
    /// Whether `path` was cut to fit (R-26).
    pub path_truncated: bool,
    /// How many recorded requests this group stands for.
    pub count: u64,
    /// Epoch ms of the latest one.
    pub last_ts: u64,
}

/// The requests behind a pending row, newest group first.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PendingRequests {
    /// At most [`MAX_REQUEST_GROUPS`] groups.
    pub groups: Vec<PendingRequestGroup>,
    /// Groups beyond the cap.
    pub more: u64,
}

impl UserStore<'_> {
    /// The recorded requests behind pending row `id` of this user, grouped by method and path,
    /// newest group first. Records the per-second limit dropped or the sweep merged (R-26) are
    /// not in it, so the counts can be lower than the row's `attempts`.
    ///
    /// # Errors
    /// [`StoreError::UnknownPending`] for a row of another user, or a database error.
    pub fn pending_requests(&self, id: PendingId) -> Result<PendingRequests, StoreError> {
        let row = self.pending(id)?;
        // `audit_query` keeps the read to this user's records, and the loop below keeps only the
        // `connection` records of this row, so neither needs a filter field.
        let filter = AuditFilter {
            workspace: Some(row.workspace.clone()),
            outcome: Some(AuditOutcome::Pending),
            host_contains: Some(row.host.to_string()),
            ..AuditFilter::default()
        };
        let mut groups: Vec<PendingRequestGroup> = Vec::new();
        let mut index: HashMap<(Option<String>, Option<String>), usize> = HashMap::new();
        let mut cursor = AuditCursor::Before(None);
        for _ in 0..MAX_PAGES {
            let page = self.store.audit_query(self.user, &filter, cursor, PAGE)?;
            let Some(&(last, _)) = page.last() else { break };
            for (_, line) in &page {
                let Ok(AuditRecord::Connection(record)) = serde_json::from_str::<AuditRecord>(line)
                else {
                    continue;
                };
                if record.pending_id != Some(id.get()) || record.port != Some(row.port) {
                    continue;
                }
                let key = (record.method.clone(), record.path.clone());
                if let Some(group) = index.get(&key).and_then(|&at| groups.get_mut(at)) {
                    group.count += 1;
                    continue;
                }
                index.insert(key, groups.len());
                groups.push(PendingRequestGroup {
                    method: record.method,
                    path: record.path,
                    path_truncated: record.path_truncated,
                    count: 1,
                    last_ts: record.ts,
                });
            }
            cursor = AuditCursor::Before(Some(last));
        }
        let more = groups.len().saturating_sub(MAX_REQUEST_GROUPS) as u64;
        groups.truncate(MAX_REQUEST_GROUPS);
        Ok(PendingRequests { groups, more })
    }
}

#[cfg(test)]
mod tests;
