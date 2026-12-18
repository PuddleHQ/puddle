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

fn record(
    size: Option<u64>,
    used: Option<u64>,
    at: Option<u64>,
) -> puddle_services::workspaces::WorkspaceRecord {
    let mut r = puddle_services::workspaces::WorkspaceRecord::new(
        puddle_types::WorkspaceId::new("acme").unwrap(),
        puddle_store::UserId::from_stored(1),
        puddle_services::workspaces::DisplayName::parse("acme").unwrap(),
        Vec::new(),
    );
    r.root_disk_size_mib = size;
    r.root_disk_used_mib = used;
    r.root_disk_read_at = at;
    r
}

#[test]
fn a_guest_reading_is_stamped_with_the_time() {
    let mut r = record(Some(4096), Some(900), Some(5));
    super::note_root_disk_reading(&mut r, Some(241), 77);
    assert_eq!(
        (r.root_disk_used_mib, r.root_disk_read_at),
        (Some(241), Some(77))
    );
}

#[test]
fn a_silent_guest_keeps_the_last_figure_and_its_time() {
    let mut r = record(Some(4096), Some(900), Some(5));
    super::note_root_disk_reading(&mut r, None, 77);
    assert_eq!(
        (r.root_disk_used_mib, r.root_disk_read_at),
        (Some(900), Some(5))
    );
}

#[test]
fn no_figure_leaves_no_time() {
    let mut r = record(Some(4096), None, Some(5));
    super::note_root_disk_reading(&mut r, None, 77);
    assert_eq!((r.root_disk_used_mib, r.root_disk_read_at), (None, None));
    let mut r = record(None, Some(900), Some(5));
    super::note_root_disk_reading(&mut r, Some(241), 77);
    assert_eq!((r.root_disk_used_mib, r.root_disk_read_at), (None, None));
}
