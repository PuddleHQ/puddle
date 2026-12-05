// SPDX-License-Identifier: AGPL-3.0-or-later
//! Shared setup of the VM tests: the adapter on the VM harness's private msb home. Test-only:
//! `puddle-compute-msb` lists this crate under `[dev-dependencies]`. The helpers live in a library so
//! that every one is `pub` and none is dead in a test binary that uses a different subset.
#![forbid(unsafe_code)]
#![expect(
    clippy::missing_panics_doc,
    reason = "helpers fail the test that called them by panicking"
)]
#![expect(
    clippy::must_use_candidate,
    missing_docs,
    reason = "test helpers: the names and signatures carry the meaning, and a dropped result fails the test"
)]
#![expect(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "a failed setup fails the test"
)]

use std::time::Duration;

use puddle_ipc::Listener;
use tokio::io::AsyncReadExt;

pub mod mount_attack;
mod vm;

pub use vm::*;

/// How long a connection may take to send its line and close before the collector reports it.
const LINE_READ_BOUND: Duration = Duration::from_secs(5);

/// How long the collector keeps accepting after the stop signal, so a connection already queued
/// on the endpoint is not lost.
const DRAIN_IDLE: Duration = Duration::from_millis(250);

/// Collects the first line of each connection that reaches an endpoint, until the test says it
/// is done.
pub struct LineCollector {
    stop: tokio::sync::oneshot::Sender<()>,
    task: tokio::task::JoinHandle<Result<Vec<String>, String>>,
}

impl LineCollector {
    /// Signals that the senders are finished (the sandboxes are stopped) and returns the lines
    /// in arrival order. Connections queued before the signal are still taken.
    ///
    /// # Errors
    ///
    /// When a connection did not send and close within its bound, or the accept itself failed: a
    /// short or missing line then says so instead of passing for what the sender sent.
    pub async fn finish(self) -> Result<Vec<String>, String> {
        let _ = self.stop.send(());
        self.task
            .await
            .map_err(|e| format!("collector task: {e}"))?
    }
}

/// Accepts connections on `listener` until [`LineCollector::finish`] and keeps the first line
/// of each. There is no idle bound: the VMs boot for a time that varies, so only the test knows
/// when no more can come.
pub fn collect_lines(listener: Listener) -> LineCollector {
    collect_lines_within(listener, LINE_READ_BOUND)
}

fn collect_lines_within(mut listener: Listener, read_bound: Duration) -> LineCollector {
    let (stop, mut stopped) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        let mut lines = Vec::new();
        let mut problems = Vec::new();
        let mut draining = false;
        loop {
            let conn = if draining {
                match tokio::time::timeout(DRAIN_IDLE, listener.accept()).await {
                    Ok(conn) => conn,
                    Err(_) => break,
                }
            } else {
                tokio::select! {
                    // The signal first: a connection already queued is then taken as a drained one.
                    biased;
                    _ = &mut stopped => {
                        draining = true;
                        continue;
                    }
                    conn = listener.accept() => conn,
                }
            };
            let mut conn = match conn {
                Ok(conn) => conn,
                Err(e) => {
                    problems.push(format!("accept failed: {e}"));
                    break;
                }
            };
            let mut buf = Vec::new();
            match tokio::time::timeout(read_bound, conn.read_to_end(&mut buf)).await {
                Ok(Ok(_)) => {}
                Ok(Err(e)) => problems.push(format!("read failed after {buf:?}: {e}")),
                Err(_) => problems.push(format!(
                    "read timed out after {read_bound:?} with {:?} received",
                    String::from_utf8_lossy(&buf)
                )),
            }
            lines.push(String::from_utf8_lossy(&buf).trim_end().to_owned());
        }
        if problems.is_empty() {
            Ok(lines)
        } else {
            Err(format!("{problems:#?}; lines so far: {lines:?}"))
        }
    });
    LineCollector { stop, task }
}

#[cfg(test)]
mod tests;
