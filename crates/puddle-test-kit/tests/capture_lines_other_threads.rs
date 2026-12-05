// SPDX-License-Identifier: AGPL-3.0-or-later
//! `capture_lines` sees a line another thread, with no capture of its own, reached first (see
//! `capture_logs_other_threads.rs` for why). Its own test binary: a second capture alive in the same
//! process would hide the drop.

use puddle_test_kit::capture_lines;

fn prune_finished() {
    tracing::info!(rows = 3, "audit rows pruned");
}

#[test]
fn a_line_another_thread_reached_first_is_still_captured() {
    let logs = capture_lines();
    std::thread::spawn(prune_finished).join().unwrap();
    prune_finished();
    assert_eq!(logs.lines(), ["INFO audit rows pruned rows=3"]);
}
