// SPDX-License-Identifier: AGPL-3.0-or-later
//! The host's side of the proxy sign-ins: the service the API stores, lists and removes them
//! through. The values live in [`ProxyPasswords`]; a change also makes the chain forget the Basic
//! header it remembered from the old sign-in. It also carries the user's answers to signing in to
//! a proxy the network announced: the API keeps them in the settings, the chain applies them.

use std::collections::BTreeSet;
use std::sync::Arc;

use puddle_api::SettingsRepo;
use puddle_services::wire::StoredSignIn;
use puddle_services::{proxy_sign_in::ProxySignInError, proxy_sign_in::ProxySignInService};
use puddle_types::{Problem, Problems};
use puddle_upstream::{Chain, ProxyAddr};

use crate::{ProxyPasswordError, ProxyPasswords};

/// The stored sign-ins of this host.
pub(crate) struct HostProxySignIns {
    passwords: Arc<ProxyPasswords>,
    chain: Arc<Chain>,
    problems: Arc<Problems>,
}

/// Raises the problem that names the proxies whose sign-in the credential store lost, or ends it
/// when there is none.
pub(crate) fn report_lost(passwords: &ProxyPasswords, problems: &Problems) {
    const LOST: &str = "proxy-sign-in-lost";
    let lost = passwords.lost();
    if lost.is_empty() {
        problems.clear(LOST);
        return;
    }
    let names = lost
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    problems.raise(Problem::new(
        LOST,
        "Puddle lost a company proxy sign-in",
        format!(
            "The credential store no longer holds the sign-in for {names} (a reset or a new vault). Enter it again on the proxy sign-in page, or remove it there."
        ),
    ));
}

impl HostProxySignIns {
    pub(crate) fn new(
        passwords: Arc<ProxyPasswords>,
        chain: Arc<Chain>,
        problems: Arc<Problems>,
    ) -> Self {
        Self {
            passwords,
            chain,
            problems,
        }
    }
}

impl From<ProxyPasswordError> for ProxySignInError {
    fn from(err: ProxyPasswordError) -> Self {
        match err {
            ProxyPasswordError::BadUser => Self::BadUser,
            ProxyPasswordError::BadPassword => Self::BadPassword,
            _ => Self::Store,
        }
    }
}

impl ProxySignInService for HostProxySignIns {
    fn list(&self) -> Vec<StoredSignIn> {
        self.passwords
            .proxies()
            .into_iter()
            .map(|(proxy, user)| StoredSignIn {
                proxy: proxy.to_string(),
                user,
            })
            .collect()
    }

    fn set(&self, proxy: &ProxyAddr, user: &str, password: &str) -> Result<(), ProxySignInError> {
        self.passwords.set(proxy, user, password)?;
        self.chain.forget_basic_headers();
        report_lost(&self.passwords, &self.problems);
        Ok(())
    }

    fn remove(&self, proxy: &ProxyAddr) -> Result<(), ProxySignInError> {
        self.passwords.remove(proxy)?;
        self.chain.forget_basic_headers();
        report_lost(&self.passwords, &self.problems);
        Ok(())
    }

    fn questions(&self) -> Vec<String> {
        let hosts: BTreeSet<String> = self
            .chain
            .sign_in_questions()
            .iter()
            .map(|proxy| proxy.host().to_owned())
            .collect();
        hosts.into_iter().collect()
    }

    fn answer(&self, host: &str, allow: bool) {
        self.chain.answer_sign_in(host, allow);
    }

    fn forget(&self, host: &str) {
        self.chain.forget_sign_in(host);
    }
}

/// Gives `chain` the answers to "sign in to the proxy with your Windows account?" kept in the
/// settings, so a proxy the user already answered for is not asked about again after a restart.
/// Settings that cannot be read leave every announced proxy asking: nothing is signed in to
/// unasked.
pub(crate) fn replay_answers(chain: &Chain, settings: &dyn SettingsRepo) {
    match crate::settings_read::global(settings) {
        Ok(global) => {
            for (host, answer) in &global.consents.proxy_sign_in {
                chain.answer_sign_in(host, answer.allow);
            }
        }
        Err(err) => tracing::warn!(
            error = %err,
            "the proxy sign-in answers were not read; every proxy the network announced asks again"
        ),
    }
}

#[cfg(test)]
mod tests;
