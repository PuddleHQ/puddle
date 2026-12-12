// SPDX-License-Identifier: AGPL-3.0-or-later
//! Who Puddle signs in to with the identity of the logged-on user.
//!
//! A proxy named by the settings (static proxy list, Puddle's own setting, `HTTP(S)_PROXY`, a PAC
//! script address typed in or set by policy) was chosen by the user or the administrator, and is
//! signed in to without asking. A proxy the network announced (WPAD, which Windows tries by
//! default) may belong to anyone on that network, and a sign-in with the user's identity to it is
//! the classic way an NTLM response is captured. Such a proxy is signed in to unasked only when its
//! name is inside a DNS suffix the machine itself holds; for any other the user is asked once and
//! the answer is kept per proxy host.
//!
//! This module is the policy and the memory of the answers. The question itself is the host's:
//! [`Chain::sign_in_questions`](crate::Chain::sign_in_questions) lists what waits for an answer and
//! [`Chain::answer_sign_in`](crate::Chain::answer_sign_in) takes it.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Mutex, PoisonError};

use tokio::sync::broadcast;

use crate::hop::ProxyAddr;
use crate::network::NetworkSnapshot;

/// What may be sent to a proxy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Permit {
    /// Sign in as the user.
    Allowed,
    /// Nothing is sent until the user answers.
    Ask,
    /// The user said no.
    Declined,
}

/// How many new questions a slow receiver of [`SignInConsent::asks`] may fall behind by.
const ASKS: usize = 16;

/// The answers given so far and the proxies that wait for one.
#[derive(Debug)]
pub(crate) struct SignInConsent {
    /// Per proxy host (the port does not change who runs it).
    answers: Mutex<HashMap<String, bool>>,
    waiting: Mutex<BTreeSet<ProxyAddr>>,
    /// A proxy whose host began to wait for an answer.
    asks: broadcast::Sender<ProxyAddr>,
}

impl Default for SignInConsent {
    fn default() -> Self {
        Self {
            answers: Mutex::default(),
            waiting: Mutex::default(),
            asks: broadcast::channel(ASKS).0,
        }
    }
}

impl SignInConsent {
    /// What may be sent to `proxy`. `named_by_settings`: the route came from a source the user or
    /// the administrator set. `network` is read only when it matters.
    pub(crate) fn permit(
        &self,
        proxy: &ProxyAddr,
        named_by_settings: bool,
        suffixes: impl FnOnce() -> Vec<String>,
    ) -> Permit {
        if named_by_settings || inside_suffix(proxy.host(), &suffixes()) {
            return Permit::Allowed;
        }
        let answer = self
            .answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(proxy.host())
            .copied();
        match answer {
            Some(true) => Permit::Allowed,
            Some(false) => Permit::Declined,
            None => Permit::Ask,
        }
    }

    /// `proxy` asked to be signed in to and has no answer: the host should ask the user.
    /// The first port of a host to wait is announced on [`SignInConsent::asks`]; another port of
    /// the same host, or the same proxy again, is not.
    pub(crate) fn wait_for(&self, proxy: &ProxyAddr) {
        let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        let new_host = !waiting.iter().any(|p| p.host() == proxy.host());
        waiting.insert(proxy.clone());
        drop(waiting);
        if new_host {
            // No receiver is fine: the question still waits in the list.
            let _ = self.asks.send(proxy.clone());
        }
    }

    /// A receiver of the proxies whose host began to wait for an answer.
    pub(crate) fn asks(&self) -> broadcast::Receiver<ProxyAddr> {
        self.asks.subscribe()
    }

    /// Forgets the answer for `host`, so its next sign-in asks again.
    pub(crate) fn forget(&self, host: &str) {
        self.answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&host.to_ascii_lowercase());
    }

    /// Keeps the user's answer for every port of the proxy host `host` and stops waiting for it.
    pub(crate) fn answer(&self, host: &str, allow: bool) {
        let host = host.to_ascii_lowercase();
        self.waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|p| p.host() != host);
        self.answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(host, allow);
    }

    /// The proxies that met a sign-in and have no answer yet.
    pub(crate) fn waiting(&self) -> Vec<ProxyAddr> {
        self.waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .cloned()
            .collect()
    }
}

/// The DNS suffixes the machine holds for itself: its primary suffix, the search list (as group
/// policy sets it) and the name-resolution policy namespaces. A connection-specific suffix is not
/// one of them: the network the machine is on hands it out, and that is the party this policy
/// does not trust.
pub(crate) fn machine_suffixes(snapshot: &NetworkSnapshot) -> Vec<String> {
    snapshot
        .dns_namespaces
        .iter()
        .map(|n| {
            n.trim()
                .trim_start_matches("*.")
                .trim_matches('.')
                .to_ascii_lowercase()
        })
        .filter(|n| !n.is_empty())
        .collect()
}

/// `host` is a name under one of `suffixes` (lower case, no dots at the ends). A short name and an
/// address are under none.
pub(crate) fn inside_suffix(host: &str, suffixes: &[String]) -> bool {
    let host = host.trim_end_matches('.');
    suffixes.iter().any(|suffix| {
        host.strip_suffix(suffix.as_str())
            .is_some_and(|rest| rest.len() > 1 && rest.ends_with('.'))
    })
}

#[cfg(test)]
mod tests;
