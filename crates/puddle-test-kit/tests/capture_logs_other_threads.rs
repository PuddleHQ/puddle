// SPDX-License-Identifier: AGPL-3.0-or-later
//! A log line is captured even when another thread, with no capture of its own, reached that line
//! first. tracing caches per line whether anyone wants it, and with a single capture alive it asks
//! only the thread that got there first. A line a parallel test hit first was then dropped for
//! every test, and the test that waited for it failed (develop ci, 2026-12-04).
//!
//! Its own test binary: a second capture alive in the same process would hide the drop.

use puddle_test_kit::capture_logs;

fn editor_server_changed() {
    tracing::info!("editor server changed");
}

#[test]
fn a_line_another_thread_reached_first_is_still_captured() {
    let (log, _guard) = capture_logs();
    std::thread::spawn(editor_server_changed).join().unwrap();
    editor_server_changed();
    assert!(
        log.text().contains("editor server changed"),
        "{}",
        log.text()
    );
}
