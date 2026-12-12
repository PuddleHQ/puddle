// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

fn query(pac_url: Option<&str>, auto_detect: bool) -> PacQuery {
    PacQuery {
        pac_url: pac_url.map(str::to_owned),
        auto_detect,
        url: "https://a.test/".into(),
        timeout: Duration::from_secs(5),
    }
}

#[test]
fn a_pac_found_by_wpad_is_never_retried_as_the_signed_in_user() {
    assert_eq!(query(None, true).logon_retry(), None);
}

#[test]
fn a_pac_address_from_the_settings_is_retried_alone_without_wpad() {
    let retry = query(Some("http://pac.corp/p.pac"), true)
        .logon_retry()
        .unwrap();
    assert_eq!(retry.pac_url.as_deref(), Some("http://pac.corp/p.pac"));
    assert!(!retry.auto_detect, "WPAD could answer in its place");
    assert_eq!(retry.url, "https://a.test/");
}
