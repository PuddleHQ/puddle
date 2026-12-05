// SPDX-License-Identifier: AGPL-3.0-or-later
use std::io::Write;

use super::*;

#[test]
fn captures_written_bytes_and_flushes() {
    let mut logs = CapturedLogs::default();
    logs.write_all(b"one line\n").unwrap();
    logs.flush().unwrap();
    assert_eq!(logs.text(), "one line\n");
}

#[test]
fn captures_a_logged_event() {
    let (logs, _guard) = capture_logs();
    tracing::debug!("peer dropped");
    assert!(logs.text().contains("peer dropped"));
}

#[test]
fn captured_lines_hold_the_level_message_and_fields() {
    let logs = capture_lines();
    tracing::warn!(path = "/data", "folder is open to others");
    tracing::trace!("every level is kept");
    assert_eq!(
        logs.lines(),
        [
            "WARN folder is open to others path=\"/data\"",
            "TRACE every level is kept"
        ]
    );
}

#[test]
fn only_events_are_captured_whatever_spans_are_around_them() {
    let logs = capture_lines();
    let span = tracing::info_span!("outer", answer = tracing::field::Empty);
    let other = tracing::info_span!("other");
    span.record("answer", 42);
    span.follows_from(&other);
    {
        let _inside = span.enter();
        tracing::warn!(count = 3, "inside");
    }
    tracing::info!("outside");
    assert_eq!(logs.lines(), ["WARN inside count=3", "INFO outside"]);
}
