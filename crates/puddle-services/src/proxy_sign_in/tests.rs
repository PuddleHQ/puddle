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

#[test]
fn without_a_service_no_question_waits_and_an_answer_changes_nothing() {
    NoProxySignIns.answer("wpad-proxy.test", true);
    NoProxySignIns.forget("wpad-proxy.test");
    assert_eq!(NoProxySignIns.questions(), Vec::<String>::new());
}

#[test]
fn the_fake_ends_a_question_with_its_answer_and_forgets_it_on_request() {
    let fake = FakeProxySignIns::new();
    fake.ask("WPAD-Proxy.test");
    fake.ask("other.test");
    assert_eq!(fake.questions(), ["other.test", "wpad-proxy.test"]);
    fake.answer("wpad-proxy.test", false);
    assert_eq!(fake.questions(), ["other.test"]);
    assert_eq!(fake.answer_in_use("wpad-proxy.test"), Some(false));
    fake.forget("wpad-proxy.test");
    assert_eq!(fake.answer_in_use("wpad-proxy.test"), None);
}
