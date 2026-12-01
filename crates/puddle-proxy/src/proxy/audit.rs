// SPDX-License-Identifier: AGPL-3.0-or-later
//! The audit record of one `CONNECT` connection, written even when the connection is cut.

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
    snapshot: Mutex<Option<ConnectionEvent>>,
    cut: Mutex<Option<CutFill>>,
}

/// What a cut adds to the snapshot: the connection's progress that only its own task can tell.
type CutFill = Box<dyn Fn(&mut ConnectionEvent) + Send + Sync>;

impl AuditGuard {
    pub(super) fn new(proxy: &Arc<Proxy>, counts: &Arc<ByteCounts>) -> Self {
        Self {
            proxy: Arc::clone(proxy),
            counts: Arc::clone(counts),
            snapshot: Mutex::new(None),
            cut: Mutex::new(None),
        }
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
    pub(super) async fn finish(&self, mut event: ConnectionEvent) {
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
        event.bytes_up = self.counts.read();
        event.bytes_down = self.counts.written();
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
