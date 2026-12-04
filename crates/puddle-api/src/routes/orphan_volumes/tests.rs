// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

fn disk() -> WorkspaceId {
    WorkspaceId::new("disk").unwrap()
}

#[test]
fn only_the_last_restore_to_end_may_take_back_the_owner_record() {
    let restores = RestoresInFlight::default();
    let (first, second) = (restores.enter(&disk()), restores.enter(&disk()));
    first.note_recorded();
    // The first one ends while the second still runs: the record is the second one's to keep.
    assert_eq!(
        first.leave(|recorded, last| (recorded, last)),
        (true, false)
    );
    // The record was written by a restore that has gone, and the last one is told so.
    assert_eq!(
        second.leave(|recorded, last| (recorded, last)),
        (true, true)
    );
    // Nothing is left of the disk once all ended: a later restore starts afresh.
    assert_eq!(
        restores
            .enter(&disk())
            .leave(|recorded, last| (recorded, last)),
        (false, true)
    );
}

#[test]
fn a_restore_that_succeeds_stops_counting() {
    let restores = RestoresInFlight::default();
    drop(restores.enter(&disk()));
    assert!(restores.0.lock().unwrap().is_empty());
}

#[test]
fn the_owner_record_goes_only_when_unlisted_recorded_and_last() {
    // (still unlisted, a restore wrote the row, last to end) -> the row is taken back
    let cases = [
        ((false, false, false), false),
        ((false, false, true), false),
        ((false, true, false), false),
        ((false, true, true), false),
        ((true, false, false), false),
        ((true, false, true), false),
        ((true, true, false), false),
        ((true, true, true), true),
    ];
    for ((unlisted, recorded, last), expected) in cases {
        assert_eq!(
            takes_back_the_owner(unlisted, recorded, last),
            expected,
            "unlisted {unlisted}, recorded {recorded}, last {last}"
        );
    }
}
