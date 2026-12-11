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

const ACCENT_PAIRS: [(settings::AccentColour, AccentColour); 8] = [
    (settings::AccentColour::Red, AccentColour::Red),
    (settings::AccentColour::Orange, AccentColour::Orange),
    (settings::AccentColour::Yellow, AccentColour::Yellow),
    (settings::AccentColour::Green, AccentColour::Green),
    (settings::AccentColour::Teal, AccentColour::Teal),
    (settings::AccentColour::Blue, AccentColour::Blue),
    (settings::AccentColour::Purple, AccentColour::Purple),
    (settings::AccentColour::Pink, AccentColour::Pink),
];

#[test]
fn each_accent_colour_maps_to_its_wire_form() {
    for (stored, wire) in ACCENT_PAIRS {
        assert_eq!(AccentColour::from(stored), wire);
    }
}

#[test]
fn each_wire_accent_colour_maps_to_its_stored_form() {
    for (stored, wire) in ACCENT_PAIRS {
        assert_eq!(settings::AccentColour::from(wire), stored);
    }
}
