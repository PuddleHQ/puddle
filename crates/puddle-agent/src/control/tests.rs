// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

#[test]
fn a_message_too_long_for_a_line_is_dropped_and_a_normal_one_is_kept() {
    let long = AgentMessage::entrypoint_exited(1, "x".repeat(10_000));
    assert_eq!(line_of(&long), None);
    let short = AgentMessage::capture_ready();
    assert_eq!(line_of(&short), Some(short.to_line().unwrap()));
}
