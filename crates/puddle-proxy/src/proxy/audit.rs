// SPDX-License-Identifier: AGPL-3.0-or-later
//! The audit record of one connection (or one plain-HTTP request on a kept connection), written
//! even when it is cut.

use std::sync::{Arc, Mutex, PoisonError};

use puddle_types::ConnectionEvent;

use crate::counted::ByteCounts;

use super::Proxy;

/// Owns the audit record of one guest connection until it is written.
///
/// The connection's task can end without returning: the agent session ends or the route stops and
/// the task is aborted mid-splice, or the task panics. Dropping the guard still armed then hands
/// the latest snapshot to the connection log, with the bytes that had passed, so every connection
/// leaves one record (06 step 9). [`Self::finish`] writes the final event and disarms it.
pub(crate) struct AuditGuard {
    proxy: Arc<Proxy>,
    counts: Arc<ByteCounts>,
    /// The counts when the record's span began: a request on a kept connection counts its own bytes.
    mark: (u64, u64),
    snapshot: Mutex<Option<ConnectionEvent>>,
}

impl AuditGuard {
    pub(crate) fn new(proxy: &Arc<Proxy>, counts: &Arc<ByteCounts>) -> Self {
        Self {
            proxy: Arc::clone(proxy),
            counts: Arc::clone(counts),
            mark: (0, 0),
            snapshot: Mutex::new(None),
        }
    }

    /// Counts only the bytes after `mark` (read, written).
    pub(crate) fn since(mut self, mark: (u64, u64)) -> Self {
        self.mark = mark;
        self
    }

    /// Replaces the snapshot a cut would write.
    pub(crate) fn snapshot(&self, event: &ConnectionEvent) {
        *self.snapshot.lock().unwrap_or_else(PoisonError::into_inner) = Some(event.clone());
    }

    /// Writes `event` with the byte counts and disarms the guard.
    pub(crate) async fn finish(&self, mut event: ConnectionEvent) {
        self.disarm();
        self.count_into(&mut event);
        self.proxy.record(event).await;
    }

    fn disarm(&self) -> Option<ConnectionEvent> {
        self.snapshot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    fn count_into(&self, event: &mut ConnectionEvent) {
        event.bytes_up = self.counts.read() - self.mark.0;
        event.bytes_down = self.counts.written() - self.mark.1;
    }
}

impl Drop for AuditGuard {
    fn drop(&mut self) {
        if let Some(mut event) = self.disarm() {
            self.count_into(&mut event);
            self.proxy.record_detached(event);
        }
    }
}

#[cfg(test)]
mod tests;
