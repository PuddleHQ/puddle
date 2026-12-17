// SPDX-License-Identifier: AGPL-3.0-or-later
//! Says when the host's runtime woke a timer much later than asked.
//!
//! One worker that blocks (a file-backed page fault while guests write their disks is the known
//! case) can leave the runtime's I/O and timer driver unpolled, so every timer and socket of the
//! host stalls with it. Nothing else records that: a task that sleeps a short while and finds
//! the sleep took over a second longer turns it into one warn line, so a long soak's log shows
//! how often and how long the runtime stood still. It changes nothing else.

use std::time::Duration;

use tokio::time::Instant;

/// How often the probe sleeps.
pub(crate) const PROBE_PERIOD: Duration = Duration::from_millis(100);

/// A wake this much later than asked is logged.
pub(crate) const WARN_LATE: Duration = Duration::from_secs(1);

/// Sleeps [`PROBE_PERIOD`] over and over until the returned task is aborted, and warns on each
/// wake that is [`WARN_LATE`] or more late.
pub(crate) fn spawn() -> tokio::task::JoinHandle<()> {
    spawn_with(PROBE_PERIOD, WARN_LATE, |late| {
        tracing::warn!(
            late_ms = u64::try_from(late.as_millis()).unwrap_or(u64::MAX),
            "the runtime woke a timer late: a worker was blocked and the whole runtime stood still"
        );
    })
}

fn spawn_with(
    period: Duration,
    warn_late: Duration,
    on_late: impl Fn(Duration) + Send + 'static,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let from = Instant::now();
            tokio::time::sleep(period).await;
            let late = from.elapsed().saturating_sub(period);
            if late >= warn_late {
                on_late(late);
            }
        }
    })
}

#[cfg(test)]
mod tests;
