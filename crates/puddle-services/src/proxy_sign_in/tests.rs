// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

#[test]
fn without_a_service_nothing_is_kept_and_a_change_is_refused() {
    let proxy = ProxyAddr::new("proxy.corp", 8080);
    assert!(NoProxySignIns.set(&proxy, "ann", "pw").is_err());
    assert!(NoProxySignIns.remove(&proxy).is_err());
}
