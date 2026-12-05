// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

#[test]
fn both_sides_use_the_16_mib_window() {
    assert_eq!(client_config().max_stream_window_size, STREAM_WINDOW);
    assert_eq!(server_config().max_stream_window_size, STREAM_WINDOW);
    assert_eq!(server_config().accept_backlog, ACCEPT_BACKLOG);
    assert_eq!(server_config().max_stream_count, MAX_STREAMS);
    assert_eq!(server_config().max_send_budget, SEND_BUDGET);
    assert!(server_config().enable_keepalive);
    assert_eq!(server_config().keepalive_interval, KEEPALIVE);
    assert_eq!(SEND_BUDGET, 32 << 20);
}

#[test]
fn a_window_below_the_yamux_minimum_is_raised() {
    assert_eq!(
        client_config_with_window(1).max_stream_window_size,
        256 * 1024
    );
    assert_eq!(
        client_config_with_window(32 << 20).max_stream_window_size,
        32 << 20
    );
}

#[test]
fn the_host_holds_the_window_of_a_stream_the_guest_opened_until_it_is_classified() {
    assert!(server_config().hold_inbound_recv_window);
    assert!(!client_config().hold_inbound_recv_window);
}
