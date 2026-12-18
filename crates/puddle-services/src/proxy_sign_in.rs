// SPDX-License-Identifier: AGPL-3.0-or-later
//! The sign-ins Puddle holds for company proxies that ask for a user name and password: the
//! [`ProxySignInService`] trait the routes and the network-health report call, [`NoProxySignIns`]
//! for a build without it, and [`FakeProxySignIns`] for tests and the UI fixture.
//!
//! The values live in the operating system's credential store (see the proxy spec); nothing here
//! returns a password.

#[cfg(any(test, feature = "testing"))]
use std::collections::{BTreeMap, BTreeSet};
#[cfg(any(test, feature = "testing"))]
use std::sync::{Mutex, PoisonError};

use puddle_upstream::ProxyAddr;

use crate::wire::StoredSignIn;

/// Why a sign-in could not be stored or removed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ProxySignInError {
    /// The user name is empty, too long, or has a colon or a line break in it.
    #[error("the user name is empty, too long, or has a colon or a line break in it")]
    BadUser,
    /// The password is empty or has a line break in it.
    #[error("the password is empty or has a line break in it")]
    BadPassword,
    /// The operating system's credential store did not do what was asked (it may be locked).
    #[error("the operating system's credential store did not answer; unlock it and try again")]
    Store,
    /// The service is not wired in this build (503).
    #[error("{0}")]
    Unavailable(String),
}

/// What the proxy sign-in screens ask of the host. The methods may block on the credential store,
/// so callers run them off the async threads.
pub trait ProxySignInService: Send + Sync {
    /// The stored sign-ins, sorted by proxy; never a password.
    fn list(&self) -> Vec<StoredSignIn>;

    /// Stores `user` and `password` for `proxy`, replacing an earlier sign-in.
    ///
    /// # Errors
    /// [`ProxySignInError`] for a value Basic cannot carry or a store that failed; nothing changes
    /// then.
    fn set(&self, proxy: &ProxyAddr, user: &str, password: &str) -> Result<(), ProxySignInError>;

    /// Forgets the sign-in for `proxy`; one that is not stored is fine.
    ///
    /// # Errors
    /// [`ProxySignInError::Store`] when the store failed.
    fn remove(&self, proxy: &ProxyAddr) -> Result<(), ProxySignInError>;

    /// The proxy hosts the network announced that asked for a sign-in and wait for the user's
    /// answer before anything identifying the user is sent to them; sorted.
    fn questions(&self) -> Vec<String>;

    /// Takes the user's answer for the proxy host `host` into use at once (the caller keeps it in
    /// the settings).
    fn answer(&self, host: &str, allow: bool);

    /// Takes the answer for `host` back: its next sign-in asks again.
    fn forget(&self, host: &str);
}

/// The service when none is wired in: nothing is stored and nothing can be.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoProxySignIns;

impl ProxySignInService for NoProxySignIns {
    fn list(&self) -> Vec<StoredSignIn> {
        Vec::new()
    }

    fn set(&self, _: &ProxyAddr, _: &str, _: &str) -> Result<(), ProxySignInError> {
        Err(unavailable())
    }

    fn remove(&self, _: &ProxyAddr) -> Result<(), ProxySignInError> {
        Err(unavailable())
    }

    fn questions(&self) -> Vec<String> {
        Vec::new()
    }

    fn answer(&self, _: &str, _: bool) {}

    fn forget(&self, _: &str) {}
}

fn unavailable() -> ProxySignInError {
    ProxySignInError::Unavailable("proxy sign-in is not available in this build yet".into())
}

#[cfg(any(test, feature = "testing"))]
/// An in-memory service for tests and the UI fixture. It applies the same value rules as the
/// host and keeps the password, which a test reads back through [`FakeProxySignIns::password`].
#[derive(Default)]
pub struct FakeProxySignIns {
    state: Mutex<BTreeMap<ProxyAddr, (String, String)>>,
    failing: Mutex<bool>,
    /// Hosts waiting for an answer, and the answers taken into use.
    questions: Mutex<(BTreeSet<String>, BTreeMap<String, bool>)>,
}

#[cfg(any(test, feature = "testing"))]
impl std::fmt::Debug for FakeProxySignIns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeProxySignIns").finish_non_exhaustive()
    }
}

#[cfg(any(test, feature = "testing"))]
impl FakeProxySignIns {
    /// A fake with nothing stored.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Makes every later `set` and `remove` fail as a locked credential store would.
    pub fn fail_store(&self, failing: bool) {
        *self.failing.lock().unwrap_or_else(PoisonError::into_inner) = failing;
    }

    /// The password stored for `proxy`, for a test that checks it was kept.
    #[must_use]
    pub fn password(&self, proxy: &ProxyAddr) -> Option<String> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(proxy)
            .map(|(_, password)| password.clone())
    }

    /// Makes `host` wait for an answer, as a proxy the network announced does when it asks for
    /// a sign-in.
    pub fn ask(&self, host: &str) {
        self.questions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .0
            .insert(host.to_ascii_lowercase());
    }

    /// The answer in use for `host`, for a test that checks it reached the proxy chain.
    #[must_use]
    pub fn answer_in_use(&self, host: &str) -> Option<bool> {
        self.questions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .1
            .get(host)
            .copied()
    }

    fn store_down(&self) -> bool {
        *self.failing.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(any(test, feature = "testing"))]
impl ProxySignInService for FakeProxySignIns {
    fn list(&self) -> Vec<StoredSignIn> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(proxy, (user, _))| StoredSignIn {
                proxy: proxy.to_string(),
                user: user.clone(),
            })
            .collect()
    }

    fn set(&self, proxy: &ProxyAddr, user: &str, password: &str) -> Result<(), ProxySignInError> {
        if user.is_empty() || user.len() > 256 || user.contains([':', '\n', '\r']) {
            return Err(ProxySignInError::BadUser);
        }
        if password.is_empty() || password.contains(['\n', '\r']) {
            return Err(ProxySignInError::BadPassword);
        }
        if self.store_down() {
            return Err(ProxySignInError::Store);
        }
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(proxy.clone(), (user.to_owned(), password.to_owned()));
        Ok(())
    }

    fn remove(&self, proxy: &ProxyAddr) -> Result<(), ProxySignInError> {
        if self.store_down() {
            return Err(ProxySignInError::Store);
        }
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(proxy);
        Ok(())
    }

    fn questions(&self) -> Vec<String> {
        let questions = self
            .questions
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        questions.0.iter().cloned().collect()
    }

    fn answer(&self, host: &str, allow: bool) {
        let mut questions = self
            .questions
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        questions.0.remove(host);
        questions.1.insert(host.to_owned(), allow);
    }

    fn forget(&self, host: &str) {
        self.questions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .1
            .remove(host);
    }
}

#[cfg(test)]
mod tests;
