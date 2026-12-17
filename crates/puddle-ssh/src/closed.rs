// SPDX-License-Identifier: AGPL-3.0-or-later
//! Why a workspace has no SSH way in right now, as the bridge says it to a terminal `ssh`.
//!
//! Puddle's ssh config keeps an entry for every workspace. While the workspace has an endpoint the
//! entry's `ProxyCommand` is `puddle ssh-bridge <endpoint>`; otherwise it is
//! `puddle ssh-bridge --closed <reason>`, which prints [`Closed::message`] on stderr (where `ssh`
//! shows it) and fails, so the user reads the reason instead of `Could not resolve hostname`. No
//! connection is made, so no SSH session and no allow rule exists afterwards.

/// The state that leaves a workspace without a way in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Closed {
    /// The user's direct SSH switch is off for the workspace.
    DirectSshOff,
    /// The switch is on, but the workspace is stopped or not yet started.
    NotRunning,
    /// Puddle has quit; the entry is what it left behind.
    PuddleStopped,
}

impl Closed {
    /// The word the ssh config carries after `--closed`.
    #[must_use]
    pub const fn arg(self) -> &'static str {
        match self {
            Self::DirectSshOff => "direct-ssh-off",
            Self::NotRunning => "not-running",
            Self::PuddleStopped => "puddle-stopped",
        }
    }

    /// The state a config word names.
    #[must_use]
    pub fn from_arg(arg: &str) -> Option<Self> {
        [Self::DirectSshOff, Self::NotRunning, Self::PuddleStopped]
            .into_iter()
            .find(|c| c.arg() == arg)
    }

    /// What the user reads: the reason and the way out, one line.
    #[must_use]
    pub const fn message(self) -> &'static str {
        match self {
            Self::DirectSshOff => {
                "direct SSH is off for this workspace: turn it on in its Settings in Puddle, then connect again"
            }
            Self::NotRunning => {
                "the workspace is not running: start it in Puddle, then connect again"
            }
            Self::PuddleStopped => {
                "Puddle is not running: start Puddle and the workspace, then connect again"
            }
        }
    }
}

#[cfg(test)]
mod tests {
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
}
