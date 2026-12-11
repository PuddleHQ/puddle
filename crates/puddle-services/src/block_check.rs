// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the workspace proxy refuses before it asks the rules, for the Rules page's "Would this be
//! allowed?" check: the [`BlockCheck`] trait the route calls, [`NoBlockCheck`] for a build
//! without a proxy, and [`FakeBlockCheck`] for tests and the UI fixture.

#[cfg(any(test, feature = "testing"))]
use std::collections::BTreeMap;
#[cfg(any(test, feature = "testing"))]
use std::sync::{Mutex, PoisonError};

use futures_util::future::BoxFuture;
use puddle_types::{BlockReason, Host, WorkspaceId};

/// Asks the proxy's own guard; the answer changes nothing and records nothing.
pub trait BlockCheck: Send + Sync {
    /// Why a request of `workspace` to `host:port` is refused whatever the rules say: a local
    /// address whose toggle is off, or one of Puddle's own endpoints. `None` when the proxy
    /// goes on to ask the rules.
    fn blocked(&self, workspace: &WorkspaceId, host: &Host, port: u16) -> Option<BlockReason>;

    /// Why the proxy would refuse the name `host` after the rules allowed it, because it
    /// resolves only to addresses the guard blocks. Resolves the name, so the caller asks
    /// only for a name the rules allow. `None` when a lookup fails or is slow, and by default.
    fn blocked_when_resolved<'a>(
        &'a self,
        _workspace: &'a WorkspaceId,
        _host: &'a Host,
        _port: u16,
    ) -> BoxFuture<'a, Option<BlockReason>> {
        Box::pin(std::future::ready(None))
    }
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
    resolved: Mutex<BTreeMap<String, BlockReason>>,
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

    /// A check that refuses `host` for `reason` only once it is resolved.
    #[must_use]
    pub fn resolving_to(self, host: &str, reason: BlockReason) -> Self {
        self.resolved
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

    fn blocked_when_resolved<'a>(
        &'a self,
        _: &'a WorkspaceId,
        host: &'a Host,
        _: u16,
    ) -> BoxFuture<'a, Option<BlockReason>> {
        let found = self
            .resolved
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&host.to_string())
            .copied();
        Box::pin(std::future::ready(found))
    }
}

#[cfg(test)]
mod tests;
