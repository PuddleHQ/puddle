// SPDX-License-Identifier: AGPL-3.0-or-later
//! The log lines the code under test wrote, for tests of a path whose only visible effect is one
//! line (a peer that dropped, a stream that ended with an error).

use std::fmt::Write as _;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::{DefaultGuard, NoSubscriber};
use tracing::{Dispatch, Event, Level, Metadata, Subscriber};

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
    capture_logs_at(Level::DEBUG)
}

/// [`capture_logs`] at another level: `Level::TRACE` records every event.
#[must_use]
pub fn capture_logs_at(level: Level) -> (CapturedLogs, DefaultGuard) {
    let captured = CapturedLogs::default();
    let writer = captured.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(level)
        .with_writer(move || writer.clone())
        .with_ansi(false)
        .finish();
    (captured, scoped_default(subscriber))
}

/// Makes `subscriber` the calling thread's until the guard is dropped, and keeps every line it
/// wants wanted. A test that needs its own subscriber (a layer, a filter, a silent one) installs it
/// here, never with `tracing::subscriber::set_default`: the ban-log-capture guard in
/// scripts/quality-gate.py fails the hooks gate for that.
///
/// tracing caches per log line whether any subscriber wants it. While only one subscriber is
/// registered in the process, it asks only the thread that reaches the line first: a parallel
/// test's thread, with no subscriber, would mark the line unwanted and this subscriber would never
/// see it. A second subscriber that lives as long as the process makes tracing ask every live
/// subscriber, so the line stays wanted while one of them wants it (tracing-core
/// `Dispatchers::has_just_one`).
#[must_use]
pub fn scoped_default(subscriber: impl Subscriber + Send + Sync + 'static) -> DefaultGuard {
    static ALWAYS_REGISTERED: OnceLock<Dispatch> = OnceLock::new();
    ALWAYS_REGISTERED.get_or_init(|| Dispatch::new(NoSubscriber::default()));
    tracing::subscriber::set_default(subscriber)
}

/// The events logged on this thread while it lives, one string each: `LEVEL message field=value`
/// (the message first, fields in the order they were written), at every level and with no
/// timestamp or target, so a test compares whole lines.
pub struct CapturedLines {
    lines: Arc<Mutex<Vec<String>>>,
    _guard: DefaultGuard,
}

/// Starts a [`CapturedLines`] on the calling thread.
#[must_use]
pub fn capture_lines() -> CapturedLines {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let guard = scoped_default(LineCapture {
        lines: Arc::clone(&lines),
    });
    CapturedLines {
        lines,
        _guard: guard,
    }
}

impl CapturedLines {
    /// The lines logged so far.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        self.lines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

struct LineCapture {
    lines: Arc<Mutex<Vec<String>>>,
}

struct Fields(String);

impl Visit for Fields {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        let _ = if field.name() == "message" {
            write!(self.0, " {value:?}")
        } else {
            write!(self.0, " {}={value:?}", field.name())
        };
    }
}

impl Subscriber for LineCapture {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}

    fn record_follows_from(&self, _: &Id, _: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut fields = Fields(event.metadata().level().to_string());
        event.record(&mut fields);
        self.lines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(fields.0);
    }

    fn enter(&self, _: &Id) {}

    fn exit(&self, _: &Id) {}
}

#[cfg(test)]
mod tests;
