// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the workspace proxy refuses before it asks the rules, for the Rules page's "Would this be
//! allowed?" check: the [`BlockCheck`] trait the route calls, [`NoBlockCheck`] for a build
//! without a proxy, and [`FakeBlockCheck`] for tests and the UI fixture.

#[cfg(any(test, feature = "testing"))]
use std::collections::BTreeMap;
#[cfg(any(test, feature = "testing"))]
use std::sync::{Mutex, PoisonError};

use puddle_types::{BlockReason, Host, WorkspaceId};

/// Asks the proxy's own guard; the answer changes nothing and records nothing.
pub trait BlockCheck: Send + Sync {
    /// Why a request of `workspace` to `host:port` is refused whatever the rules say: a local
    /// address whose toggle is off, or one of Puddle's own endpoints. `None` when the proxy
    /// goes on to ask the rules.
    fn blocked(&self, workspace: &WorkspaceId, host: &Host, port: u16) -> Option<BlockReason>;
}

/// The check when no proxy is wired in: nothing is blocked.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoBlockCheck;

impl BlockCheck for NoBlockCheck {
    fn blocked(&self, _: &WorkspaceId, _: &Host, _: u16) -> Option<BlockReason> {
        None
    }
}

#[cfg(any(test, feature = "testing"))]
/// A check for tests and the UI fixture: the hosts given are blocked for every workspace and port.
#[derive(Debug, Default)]
pub struct FakeBlockCheck {
    blocked: Mutex<BTreeMap<String, BlockReason>>,
}

#[cfg(any(test, feature = "testing"))]
impl FakeBlockCheck {
    /// A check that refuses `host` for `reason`.
    #[must_use]
    pub fn with(self, host: &str, reason: BlockReason) -> Self {
        self.blocked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(host.to_owned(), reason);
        self
    }
}

#[cfg(any(test, feature = "testing"))]
impl BlockCheck for FakeBlockCheck {
    fn blocked(&self, _: &WorkspaceId, host: &Host, _: u16) -> Option<BlockReason> {
        self.blocked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&host.to_string())
            .copied()
    }
}

#[cfg(test)]
mod tests {
    use puddle_types::LocalCategory;

    use super::*;

    fn ask(check: &dyn BlockCheck, host: &str) -> Option<BlockReason> {
        let host = Host::parse_normalised(host).unwrap();
        check.blocked(&WorkspaceId::new("box").unwrap(), &host, 443)
    }

    #[test]
    fn no_check_blocks_nothing() {
        assert_eq!(ask(&NoBlockCheck, "localhost"), None);
    }

    #[test]
    fn the_fake_blocks_only_the_hosts_it_was_given() {
        let fake = FakeBlockCheck::default().with(
            "localhost",
            BlockReason::LocalToggle(LocalCategory::Loopback),
        );
        assert_eq!(
            ask(&fake, "localhost"),
            Some(BlockReason::LocalToggle(LocalCategory::Loopback))
        );
        assert_eq!(ask(&fake, "example.com"), None);
    }
}
