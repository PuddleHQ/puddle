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
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[tokio::test]
    async fn a_blocked_runtime_is_reported_with_how_late_the_timer_woke() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let probe = spawn_with(Duration::from_millis(10), Duration::from_millis(100), {
            let seen = seen.clone();
            move |late| seen.lock().unwrap().push(late)
        });
        // Lets the probe start its first sleep, then holds the only worker past the threshold.
        tokio::task::yield_now().await;
        tokio::time::sleep(Duration::from_millis(1)).await;
        std::thread::sleep(Duration::from_millis(300));
        // flake-ok: a bounded wait for the probe's wake after the block ends
        tokio::time::timeout(Duration::from_secs(10), async {
            while seen.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        probe.abort();
        let late = seen.lock().unwrap()[0];
        assert!(late >= Duration::from_millis(100), "{late:?}");
    }

    #[tokio::test]
    async fn a_free_runtime_reports_nothing() {
        let seen = Arc::new(Mutex::new(0_u32));
        let probe = spawn_with(Duration::from_millis(10), Duration::from_secs(5), {
            let seen = seen.clone();
            move |_| *seen.lock().unwrap() += 1
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        probe.abort();
        assert_eq!(*seen.lock().unwrap(), 0);
    }
}
