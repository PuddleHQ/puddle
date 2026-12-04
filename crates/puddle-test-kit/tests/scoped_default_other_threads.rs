// SPDX-License-Identifier: AGPL-3.0-or-later
//! A test's own subscriber, installed with `scoped_default`, sees a line another thread, with no
//! subscriber of its own, reached first (see `capture_logs_other_threads.rs` for why). Its own test
//! binary: a second subscriber alive in the same process would hide the drop.

use std::io::Write;

use puddle_test_kit::{CapturedLogs, scoped_default};
use tracing_subscriber::fmt::format::FmtSpan;

fn limit_logged() {
    tracing::warn!("open file limit is low");
}

#[test]
fn a_line_another_thread_reached_first_reaches_a_custom_subscriber() {
    let mut sink = CapturedLogs::default();
    let writer = sink.clone();
    let _guard = scoped_default(
        tracing_subscriber::fmt()
            .with_writer(move || writer.clone())
            .with_span_events(FmtSpan::NONE)
            .with_ansi(false)
            .finish(),
    );
    std::thread::spawn(limit_logged).join().unwrap();
    limit_logged();
    sink.flush().unwrap();
    assert!(
        sink.text().contains("open file limit is low"),
        "{}",
        sink.text()
    );
}
