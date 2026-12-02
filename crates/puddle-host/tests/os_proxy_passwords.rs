// SPDX-License-Identifier: AGPL-3.0-or-later
//! The proxy sign-ins against the real operating system credential store, through entries no real
//! Puddle uses (the prefix has this process's id in it). It runs where a store exists (the Windows
//! job, a desktop session) and says so where it does not, unless `PUDDLE_REQUIRE_OS_CREDENTIAL_STORE`
//! is set (the Windows job sets it): then a missing store fails.

use std::sync::Arc;

use puddle_host::ProxyPasswords;
use puddle_secrets::{ChunkedStore, KeyringStore, SecretStore, StoredId};
use puddle_upstream::{CredentialSource, Credentials, ProxyAddr};

/// Removes the test's entries from the real store when the test ends, passed or failed, so a
/// failure midway leaves nothing under Puddle's name in the developer's keyring.
struct Sweep {
    prefix: String,
    proxy: ProxyAddr,
}

impl Drop for Sweep {
    fn drop(&mut self) {
        let os: Arc<dyn SecretStore> = Arc::new(ChunkedStore::new(KeyringStore::new()));
        let _ = ProxyPasswords::with_prefix(Arc::clone(&os), &self.prefix).remove(&self.proxy);
        if let Ok(list) = StoredId::new(format!("{}list", self.prefix)) {
            let _ = os.delete(&list);
        }
    }
}

#[test]
fn the_os_store_keeps_a_test_owned_proxy_sign_in() {
    if !puddle_secrets::keyring_available() {
        assert!(
            std::env::var_os("PUDDLE_REQUIRE_OS_CREDENTIAL_STORE").is_none(),
            "PUDDLE_REQUIRE_OS_CREDENTIAL_STORE is set but this computer has no credential store that works"
        );
        eprintln!("no OS credential store here; skipped");
        return;
    }
    let prefix = format!("proxy-selftest-{}-", std::process::id());
    let os = || -> Arc<dyn SecretStore> { Arc::new(ChunkedStore::new(KeyringStore::new())) };
    let proxy = ProxyAddr::new("selftest.invalid", 3128);
    let _sweep = Sweep {
        prefix: prefix.clone(),
        proxy: proxy.clone(),
    };
    let password = puddle_types::fixture::canary("os-store");
    let first = ProxyPasswords::with_prefix(os(), &prefix);
    first.set(&proxy, "alice", &password).unwrap();
    let second = ProxyPasswords::with_prefix(os(), &prefix);
    assert_eq!(second.load().unwrap(), 1);
    assert!(
        second.credentials(&proxy).unwrap() == Credentials::new("alice", password),
        "the stored sign-in comes back with its password"
    );
    second.remove(&proxy).unwrap();
    let third = ProxyPasswords::with_prefix(os(), &prefix);
    assert_eq!(third.load().unwrap(), 0);
}
