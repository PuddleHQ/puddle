// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

#[test]
fn the_fake_never_prints_a_stored_password() {
    let fake = FakeProxySignIns::new();
    let proxy = ProxyAddr::new("proxy.corp.example", 8080);
    let password = format!(
        "pw-{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
    );
    fake.set(&proxy, "ann", &password).unwrap();
    let shown = format!("{fake:?}");
    assert!(!shown.contains(&password), "{shown}");
}

#[test]
fn without_a_service_nothing_is_kept_and_a_change_is_refused() {
    let proxy = ProxyAddr::new("proxy.corp", 8080);
    assert!(NoProxySignIns.set(&proxy, "ann", "pw").is_err());
    assert!(NoProxySignIns.remove(&proxy).is_err());
}
