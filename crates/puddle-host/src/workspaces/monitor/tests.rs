// SPDX-License-Identifier: AGPL-3.0-or-later

use super::root_disk_used;

#[test]
fn the_guests_figure_wins_over_the_last_one() {
    assert_eq!(root_disk_used(Some(4096), Some(241), Some(900)), Some(241));
}

#[test]
fn the_last_figure_stays_while_the_guest_says_nothing() {
    assert_eq!(root_disk_used(Some(4096), None, Some(900)), Some(900));
}

#[test]
fn no_figure_at_all_is_none() {
    assert_eq!(root_disk_used(Some(4096), None, None), None);
}

#[test]
fn an_unknown_size_leaves_no_figure() {
    assert_eq!(root_disk_used(None, Some(241), Some(900)), None);
}

#[test]
fn a_figure_is_at_most_the_size() {
    assert_eq!(root_disk_used(Some(4096), Some(5000), None), Some(4096));
    assert_eq!(root_disk_used(Some(4096), Some(4096), None), Some(4096));
    assert_eq!(root_disk_used(Some(4096), Some(4095), None), Some(4095));
    assert_eq!(root_disk_used(Some(4096), None, Some(5000)), Some(4096));
}
