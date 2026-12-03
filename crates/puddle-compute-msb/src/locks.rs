// SPDX-License-Identifier: AGPL-3.0-or-later
//! Async locks by key: one per sandbox name and one per volume name, so a check and the act it
//! guards (a volume's holder check and the boot that takes it, a record check and the removal of
//! its directory) cannot interleave with another call on the same name.

use std::collections::BTreeMap;
use std::sync::{Arc, PoisonError};

use tokio::sync::{Mutex, OwnedMutexGuard};

/// The lock key of a sandbox name.
pub(crate) fn sandbox_key(name: &str) -> String {
    format!("sandbox:{name}")
}

/// The lock key of a volume name. Sorts after every sandbox key.
pub(crate) fn volume_key(name: &str) -> String {
    format!("volume:{name}")
}

/// The keyed locks of one runtime.
#[derive(Debug, Default)]
pub(crate) struct KeyedLocks {
    locks: std::sync::Mutex<BTreeMap<String, Arc<Mutex<()>>>>,
}

/// The locks one call holds; dropping it releases them.
pub(crate) type Held = Vec<OwnedMutexGuard<()>>;

impl KeyedLocks {
    /// Waits for every key, taking them in sorted order so two calls with overlapping key sets
    /// cannot wait on each other. A call that holds locks and later asks for more asks only for
    /// keys that sort after the ones it holds (sandbox keys before volume keys).
    pub(crate) async fn lock(&self, keys: impl IntoIterator<Item = String>) -> Held {
        let mut keys: Vec<String> = keys.into_iter().collect();
        keys.sort();
        keys.dedup();
        let mutexes: Vec<Arc<Mutex<()>>> = {
            let mut map = self.locks.lock().unwrap_or_else(PoisonError::into_inner);
            // An entry nobody holds or waits on is dropped, so the map stays as small as the
            // calls in flight.
            map.retain(|_, m| Arc::strong_count(m) > 1);
            keys.into_iter()
                .map(|k| Arc::clone(map.entry(k).or_default()))
                .collect()
        };
        let mut guards = Vec::with_capacity(mutexes.len());
        for m in mutexes {
            guards.push(m.lock_owned().await);
        }
        guards
    }

    /// How many keys the map still holds (a test reads it).
    #[cfg(test)]
    fn len(&self) -> usize {
        self.locks.lock().unwrap().len()
    }
}

#[cfg(test)]
mod tests;
