// SPDX-License-Identifier: AGPL-3.0-or-later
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
    // flake-ok: an absence window: the probe ticks about ten times and must report none
    tokio::time::sleep(Duration::from_millis(100)).await;
    probe.abort();
    assert_eq!(*seen.lock().unwrap(), 0);
}

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn the_host_probe_logs_a_warn_line_with_the_lateness() {
    let log = Captured::default();
    let sink = log.clone();
    let _guard = tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .with_writer(move || sink.clone())
            .with_ansi(false)
            .finish(),
    );
    let probe = spawn();
    // Lets the probe start its first sleep, then holds the only worker past WARN_LATE.
    tokio::task::yield_now().await;
    tokio::time::sleep(Duration::from_millis(1)).await;
    std::thread::sleep(WARN_LATE + Duration::from_millis(200));
    // flake-ok: a bounded wait for the probe's wake after the block ends
    tokio::time::timeout(Duration::from_secs(10), async {
        while log.0.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    probe.abort();
    let text = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(text.contains("WARN"), "{text}");
    assert!(text.contains("the runtime woke a timer late"), "{text}");
    assert!(text.contains("late_ms="), "{text}");
}
