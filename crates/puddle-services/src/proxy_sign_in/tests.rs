// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

#[test]
fn the_fake_never_prints_a_stored_password() {
    let fake = FakeProxySignIns::new();
    let proxy = ProxyAddr::new("proxy.corp.example", 8080);
    fake.set(&proxy, "ann", "hunter2-password").unwrap();
    let shown = format!("{fake:?}");
    assert!(!shown.contains("hunter2-password"), "{shown}");
}
