// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

static LOGS: std::sync::OnceLock<Arc<Mutex<Vec<u8>>>> = std::sync::OnceLock::new();

#[derive(Clone)]
struct LogWriter(Arc<Mutex<Vec<u8>>>);

impl io::Write for LogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogWriter {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// What `PUDDLE_LOG=trace` logs in this test binary: the production filter, so Puddle's crates at
/// trace and every dependency at info.
static SCOPED_LOGS: std::sync::OnceLock<Arc<Mutex<Vec<u8>>>> = std::sync::OnceLock::new();

/// A subscriber that writes what `PUDDLE_LOG=trace` would log into `sink`.
pub(crate) fn scoped_trace_subscriber(
    sink: &Arc<Mutex<Vec<u8>>>,
) -> impl tracing::Subscriber + Send + Sync + 'static {
    use tracing_subscriber::Layer as _;
    use tracing_subscriber::layer::SubscriberExt as _;
    tracing_subscriber::registry().with(
        tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .with_writer(LogWriter(Arc::clone(sink)))
            .with_filter(puddle_log::ScopedFilter::parse("trace").unwrap()),
    )
}

/// Starts capturing the log lines of this test binary (once), twice over: every line of every
/// crate at TRACE ([`captured_logs`], the strictest search for a leak), and what
/// `PUDDLE_LOG=trace` prints ([`captured_scoped_logs`]).
pub(crate) fn capture_logs() {
    use tracing_subscriber::Layer as _;
    use tracing_subscriber::layer::SubscriberExt as _;
    use tracing_subscriber::util::SubscriberInitExt as _;
    let logs = LOGS.get_or_init(|| Arc::new(Mutex::new(Vec::new())));
    let scoped = SCOPED_LOGS.get_or_init(|| Arc::new(Mutex::new(Vec::new())));
    let _ = tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(LogWriter(Arc::clone(logs)))
                .with_filter(tracing_subscriber::filter::LevelFilter::TRACE),
        )
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(LogWriter(Arc::clone(scoped)))
                .with_filter(puddle_log::ScopedFilter::parse("trace").unwrap()),
        )
        .try_init();
}

fn text_of(logs: Option<&Arc<Mutex<Vec<u8>>>>) -> String {
    logs.map(|logs| {
        String::from_utf8_lossy(&logs.lock().unwrap_or_else(PoisonError::into_inner)).into_owned()
    })
    .unwrap_or_default()
}

/// Everything logged so far, every crate at TRACE.
pub(crate) fn captured_logs() -> String {
    text_of(LOGS.get())
}

/// Everything `PUDDLE_LOG=trace` would have printed so far.
pub(crate) fn captured_scoped_logs() -> String {
    text_of(SCOPED_LOGS.get())
}

// ---------------------------------------------------------------------------------------------
// Loopback TCP bridges into the guest's route, for clients that are separate programs.
