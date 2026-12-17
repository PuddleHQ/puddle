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

#[tokio::test]
async fn the_host_probe_logs_a_warn_line_with_the_lateness() {
    let (logs, _guard) = puddle_test_kit::capture_logs();
    let probe = spawn();
    // Lets the probe start its first sleep, then holds the only worker past WARN_LATE.
    tokio::task::yield_now().await;
    tokio::time::sleep(Duration::from_millis(1)).await;
    std::thread::sleep(WARN_LATE + Duration::from_millis(200));
    // flake-ok: a bounded wait for the probe's wake after the block ends
    tokio::time::timeout(Duration::from_secs(10), async {
        while logs.text().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    probe.abort();
    let text = logs.text();
    assert!(text.contains("WARN"), "{text}");
    assert!(text.contains("the runtime woke a timer late"), "{text}");
    assert!(text.contains("late_ms="), "{text}");
}
