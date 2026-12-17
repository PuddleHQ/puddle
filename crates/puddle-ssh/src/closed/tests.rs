// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

const ALL: [Closed; 3] = [
    Closed::DirectSshOff,
    Closed::NotRunning,
    Closed::PuddleStopped,
];

#[test]
fn each_state_says_its_own_reason() {
    assert!(
        Closed::DirectSshOff
            .message()
            .starts_with("direct SSH is off for this workspace")
    );
    assert!(Closed::DirectSshOff.message().contains("Settings"));
    assert!(
        Closed::NotRunning
            .message()
            .starts_with("the workspace is not running")
    );
    assert!(
        Closed::PuddleStopped
            .message()
            .starts_with("Puddle is not running")
    );
}

#[test]
fn a_config_word_round_trips_and_an_unknown_one_is_none() {
    for c in ALL {
        assert_eq!(Closed::from_arg(c.arg()), Some(c));
    }
    assert_eq!(Closed::from_arg("off"), None);
}
