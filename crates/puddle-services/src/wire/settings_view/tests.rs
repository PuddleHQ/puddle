// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

const PAIRS: [(settings::LogLevelChoice, LogLevelChoice); 5] = [
    (settings::LogLevelChoice::Error, LogLevelChoice::Error),
    (settings::LogLevelChoice::Warn, LogLevelChoice::Warn),
    (settings::LogLevelChoice::Info, LogLevelChoice::Info),
    (settings::LogLevelChoice::Debug, LogLevelChoice::Debug),
    (settings::LogLevelChoice::Trace, LogLevelChoice::Trace),
];

#[test]
fn each_log_level_maps_to_its_wire_form() {
    for (stored, wire) in PAIRS {
        assert_eq!(LogLevelChoice::from(stored), wire);
    }
}

#[test]
fn each_wire_log_level_maps_to_its_stored_form() {
    for (stored, wire) in PAIRS {
        assert_eq!(settings::LogLevelChoice::from(wire), stored);
    }
}
