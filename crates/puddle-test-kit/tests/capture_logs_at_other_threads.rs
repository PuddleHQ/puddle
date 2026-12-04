// SPDX-License-Identifier: AGPL-3.0-or-later
//! `capture_logs_at` sees a line another thread, with no capture of its own, reached first (see
//! `capture_logs_other_threads.rs` for why). Its own test binary: a second capture alive in the same
//! process would hide the drop.

use puddle_test_kit::capture_logs_at;
use tracing::Level;

fn runtime_check_logged() {
    tracing::trace!("runtime check ran");
}

#[test]
fn a_trace_line_another_thread_reached_first_is_still_captured() {
    let (log, _guard) = capture_logs_at(Level::TRACE);
    std::thread::spawn(runtime_check_logged).join().unwrap();
    runtime_check_logged();
    assert!(log.text().contains("runtime check ran"), "{}", log.text());
}
