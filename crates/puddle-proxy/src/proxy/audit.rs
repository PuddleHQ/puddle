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
    cut: Mutex<Option<CutFill>>,
}

/// What a cut adds to the snapshot: the connection's progress that only its own task can tell.
type CutFill = Box<dyn Fn(&mut ConnectionEvent) + Send + Sync>;

impl AuditGuard {
    pub(crate) fn new(proxy: &Arc<Proxy>, counts: &Arc<ByteCounts>) -> Self {
        Self {
            proxy: Arc::clone(proxy),
            counts: Arc::clone(counts),
            mark: (0, 0),
            snapshot: Mutex::new(None),
            cut: Mutex::new(None),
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

    /// Sets how a cut completes the snapshot, for a connection whose decrypted or Git-over-SSH
    /// session holds what it did until it ends (the refusal, the limit, the connect result, the
    /// credentials). The fill reads that state when the guard drops; the finished path applies
    /// the same mapping itself, so the two cannot disagree.
    pub(crate) fn on_cut(&self, fill: impl Fn(&mut ConnectionEvent) + Send + Sync + 'static) {
        *self.cut.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(fill));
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
            let fill = self
                .cut
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            if let Some(fill) = fill {
                fill(&mut event);
            }
            self.count_into(&mut event);
            self.proxy.record_detached(event);
        }
    }
}

#[cfg(test)]
mod tests;
