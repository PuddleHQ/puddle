// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

fn suffixes(list: &[&str]) -> Vec<String> {
    list.iter().map(ToString::to_string).collect()
}

#[test]
fn a_name_is_inside_a_suffix_only_below_a_whole_label() {
    let corp = suffixes(&["corp.example"]);
    assert!(inside_suffix("proxy.corp.example", &corp));
    assert!(inside_suffix("a.b.corp.example.", &corp));
    assert!(
        !inside_suffix("corp.example", &corp),
        "the suffix itself is no host under it"
    );
    assert!(!inside_suffix("proxy.evilcorp.example", &corp));
    assert!(!inside_suffix("proxy.corp.example.evil.test", &corp));
    assert!(!inside_suffix("proxy", &corp));
    assert!(!inside_suffix("10.0.0.5", &corp));
    assert!(!inside_suffix("proxy.corp.example", &[]));
}

#[test]
fn only_the_machines_own_namespaces_count_as_its_suffixes() {
    let snapshot = NetworkSnapshot {
        adapters: vec![crate::network::Adapter {
            index: 3,
            name: "Wi-Fi".into(),
            description: String::new(),
            kind: crate::network::AdapterKind::Wireless,
            up: true,
            dns_suffix: Some("handed-out.by.the.network".into()),
            subnets: Vec::new(),
            metric: 25,
        }],
        routes: Vec::new(),
        dns_namespaces: vec![
            "Corp.Example".into(),
            "*.other.example.".into(),
            ".".into(),
            " ".into(),
        ],
    };
    assert_eq!(
        machine_suffixes(&snapshot),
        ["corp.example", "other.example"]
    );
}

#[test]
fn an_answer_is_kept_per_host_and_ends_the_wait() {
    let consent = SignInConsent::default();
    let a = ProxyAddr::new("wpad-proxy.test", 3128);
    let b = ProxyAddr::new("wpad-proxy.test", 8080);
    assert_eq!(consent.permit(&a, false, Vec::new), Permit::Ask);
    assert_eq!(
        consent.waiting(),
        Vec::<ProxyAddr>::new(),
        "asking is the caller's step"
    );
    consent.wait_for(&a);
    assert_eq!(consent.waiting(), std::slice::from_ref(&a));
    consent.answer(b.host(), false);
    assert_eq!(consent.waiting(), Vec::<ProxyAddr>::new());
    assert_eq!(consent.permit(&a, false, Vec::new), Permit::Declined);
    consent.answer(a.host(), true);
    assert_eq!(consent.permit(&b, false, Vec::new), Permit::Allowed);
    assert_eq!(consent.permit(&b, true, Vec::new), Permit::Allowed);
}

#[test]
fn a_host_is_announced_once_when_it_begins_to_wait() {
    let consent = SignInConsent::default();
    let mut asks = consent.asks();
    let a = ProxyAddr::new("wpad-proxy.test", 3128);
    let b = ProxyAddr::new("wpad-proxy.test", 8080);
    let other = ProxyAddr::new("other-proxy.test", 3128);
    consent.wait_for(&a);
    consent.wait_for(&a);
    consent.wait_for(&b);
    consent.wait_for(&other);
    // flake-ok: wait_for sends on the channel before it returns, on this thread
    assert_eq!(asks.try_recv(), Ok(a.clone()));
    // flake-ok: wait_for sends on the channel before it returns, on this thread
    assert_eq!(asks.try_recv(), Ok(other));
    assert!(
        // flake-ok: wait_for sends on the channel before it returns, on this thread
        asks.try_recv().is_err(),
        "another port of a waiting host is not news"
    );
    consent.answer(a.host(), true);
    consent.forget("wpad-proxy.test");
    assert_eq!(consent.permit(&b, false, Vec::new), Permit::Ask);
    consent.wait_for(&b);
    // flake-ok: wait_for sends on the channel before it returns, on this thread
    assert_eq!(asks.try_recv(), Ok(b), "a forgotten host asks again");
}

#[test]
fn forgetting_one_host_keeps_the_others() {
    let consent = SignInConsent::default();
    let a = ProxyAddr::new("wpad-proxy.test", 3128);
    let other = ProxyAddr::new("other-proxy.test", 3128);
    consent.answer(a.host(), false);
    consent.answer(other.host(), true);
    consent.forget("WPAD-Proxy.test");
    assert_eq!(consent.permit(&a, false, Vec::new), Permit::Ask);
    assert_eq!(consent.permit(&other, false, Vec::new), Permit::Allowed);
    consent.answer("WPAD-Proxy.test", true);
    assert_eq!(
        consent.permit(&a, false, Vec::new),
        Permit::Allowed,
        "hosts are kept in lower case"
    );
}
