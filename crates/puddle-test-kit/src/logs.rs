// SPDX-License-Identifier: AGPL-3.0-or-later
//! The log lines the code under test wrote, for tests of a path whose only visible effect is one
//! line (a peer that dropped, a stream that ended with an error).

use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use tracing::Dispatch;
use tracing::subscriber::{DefaultGuard, NoSubscriber};

/// The text logged so far; clones share it.
#[derive(Clone, Default)]
pub struct CapturedLogs(Arc<Mutex<Vec<u8>>>);

impl CapturedLogs {
    /// Everything logged since [`capture_logs`], one line per event.
    #[must_use]
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap_or_else(PoisonError::into_inner)).into_owned()
    }
}

impl std::io::Write for CapturedLogs {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Records events at debug level and above on the calling thread until the guard is dropped. A
/// `#[tokio::test]` runs all its tasks on that thread; a multi-thread runtime would not be seen.
#[must_use]
pub fn capture_logs() -> (CapturedLogs, DefaultGuard) {
    // tracing caches per log line whether any subscriber wants it. While only one subscriber is
    // registered in the process, it asks only the thread that reaches the line first: a parallel
    // test's thread, with no subscriber, would mark the line unwanted and this capture would never
    // see it. A second subscriber that lives as long as the process makes tracing ask every live
    // subscriber, so the line stays wanted while a capture wants it (tracing-core
    // `Dispatchers::has_just_one`).
    static ALWAYS_REGISTERED: OnceLock<Dispatch> = OnceLock::new();
    ALWAYS_REGISTERED.get_or_init(|| Dispatch::new(NoSubscriber::default()));
    let captured = CapturedLogs::default();
    let writer = captured.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_writer(move || writer.clone())
        .with_ansi(false)
        .finish();
    (captured, tracing::subscriber::set_default(subscriber))
}

#[cfg(test)]
mod tests;
