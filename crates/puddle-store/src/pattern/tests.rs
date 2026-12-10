// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;
use proptest::prelude::*;

fn host(s: &str) -> Host {
    Host::parse_normalised(s).unwrap()
}

/// Whether `name` is an entry of the compiled-in public suffix list.
fn is_list_entry(name: &str) -> bool {
    psl::suffix(name.as_bytes()).is_some_and(|s| s.as_bytes() == name.as_bytes() && s.is_known())
}

/// A refusal test names a list entry; after a list update that drops it the input would be
/// refused for another reason (or accepted) and the test would stop covering its arm. Fails
/// with the input named so the update's author sees which test input to replace.
fn assert_still_on_list(name: &str) {
    assert!(
        is_list_entry(name) || puddle_types::is_parent_of_public_suffix(name),
        "`{name}` is no longer a public suffix list entry or a parent of one: a list update \
         dropped it, so pick another input for the test that names it"
    );
}

#[test]
fn r02_exact_rule_matches_identical_host_only() {
    let p = Pattern::parse("api.example.com").unwrap();
    assert_eq!(p.kind(), PatternKind::Exact);
    assert!(p.matches(&host("api.example.com")));
    assert!(!p.matches(&host("x.api.example.com")));
    assert!(!p.matches(&host("example.com")));
    let ip = Pattern::parse("2001:db8::1").unwrap();
    assert!(ip.matches(&host("2001:db8::1")));
    assert!(!ip.matches(&host("2001:db8::2")));
}

#[test]
fn r03_suffix_matches_any_depth_but_not_apex_or_ip() {
    let p = Pattern::parse(".example.com").unwrap();
    assert_eq!(p.kind(), PatternKind::Suffix);
    assert!(p.matches(&host("a.example.com")));
    assert!(p.matches(&host("a.b.c.example.com")));
    assert!(!p.matches(&host("example.com")));
    assert!(!p.matches(&host("badexample.com")));
    assert!(!p.matches(&host("example.com.evil.net")));
    assert!(!p.matches(&host("93.184.216.34")));
    assert_eq!(Pattern::parse("*.example.com").unwrap(), p);
    assert_eq!(p.to_string(), ".example.com");
}

#[test]
fn r03_suffix_of_ip_literal_is_refused() {
    assert_eq!(Pattern::parse(".10.0.0.1"), Err(PatternError::SuffixOfIp));
    assert_eq!(Pattern::parse("*.::1"), Err(PatternError::SuffixOfIp));
}

#[test]
fn r04_public_suffix_patterns_are_refused() {
    for bad in [".com", "*.co.uk", ".localhost", ".uk"] {
        let name = bad.trim_start_matches("*.").trim_start_matches('.');
        // `localhost` is refused through the list's default rule, not an entry of its own.
        if name != "localhost" {
            assert_still_on_list(name);
        }
        assert!(
            matches!(Pattern::parse(bad), Err(PatternError::PublicSuffix(_))),
            "{bad}"
        );
    }
    for ok in [
        ".example.com",
        ".vsblob.vsassets.io",
        ".example.co.uk",
        ".me.github.io",
        ".corp.internal",
    ] {
        assert!(Pattern::parse(ok).is_ok(), "{ok}");
    }
}

#[test]
fn r04_provider_suffix_from_the_private_section_is_accepted_only_when_asked_for() {
    for ok in [
        "*.blob.core.windows.net",
        ".blob.core.windows.net",
        "*.github.io",
        "*.s3.amazonaws.com",
    ] {
        assert_still_on_list(ok.trim_start_matches("*.").trim_start_matches('.'));
        assert!(
            matches!(Pattern::parse(ok), Err(PatternError::ProviderSuffix(_))),
            "{ok}"
        );
        let p = Pattern::parse_provider(ok).unwrap_or_else(|e| panic!("{ok}: {e}"));
        assert_eq!(p.kind(), PatternKind::Suffix);
        assert!(p.is_provider());
    }
    let p = Pattern::parse_provider("*.blob.core.windows.net").unwrap();
    assert_eq!(p.to_string(), ".blob.core.windows.net");
    assert!(p.matches(&host("myaccount.blob.core.windows.net")));
    assert!(!p.matches(&host("blob.core.windows.net")));
    assert!(!p.matches(&host("myaccount.blob.core.windows.net.evil.net")));
    assert!(!p.matches(&host("windows.net")));
    assert!(
        !Pattern::parse("*.myaccount.blob.core.windows.net")
            .unwrap()
            .is_provider()
    );
}

#[test]
fn r04_provider_parse_still_refuses_registry_suffixes_and_their_parents() {
    for bad in ["*.com", ".co.uk"] {
        assert_still_on_list(bad.trim_start_matches("*.").trim_start_matches('.'));
        let err = Pattern::parse_provider(bad).unwrap_err();
        assert!(matches!(err, PatternError::PublicSuffix(_)), "{bad}: {err}");
    }
    for bad in ["*.windows.net", "*.amazonaws.com"] {
        assert_still_on_list(bad.trim_start_matches("*.").trim_start_matches('.'));
        let err = Pattern::parse_provider(bad).unwrap_err();
        assert!(matches!(err, PatternError::BroadSuffix(_)), "{bad}: {err}");
    }
}

#[test]
fn r04_provider_refusal_names_the_accepted_form() {
    let msg = Pattern::parse("*.blob.core.windows.net")
        .unwrap_err()
        .to_string();
    assert!(msg.contains("*.myaccount.blob.core.windows.net"), "{msg}");
}

#[test]
fn r04_refusal_names_the_problem_and_the_accepted_form() {
    let msg = Pattern::parse("*.com").unwrap_err().to_string();
    assert!(
        msg.contains("public suffix") && msg.contains("*.example."),
        "{msg}"
    );
}

#[test]
fn r04_a_provider_suffix_above_other_list_entries_stays_refused() {
    let parent = "accesspoint.s3-global.amazonaws.com";
    assert_still_on_list(parent);
    assert!(puddle_types::is_parent_of_public_suffix(parent));
    let err = Pattern::parse_provider(&format!("*.{parent}")).unwrap_err();
    assert!(
        matches!(err, PatternError::BroadSuffix(ref b) if b == parent),
        "{err}"
    );
}

#[test]
fn r04_a_provider_suffix_that_is_itself_a_list_entry_with_entries_below_stays_refused() {
    // `appspot.com` is itself a private-section suffix and the list has entries below it.
    let base = "appspot.com";
    assert_still_on_list(base);
    assert!(is_list_entry(base));
    assert!(puddle_types::is_parent_of_public_suffix(base));
    let err = Pattern::parse_provider("*.appspot.com").unwrap_err();
    assert!(matches!(err, PatternError::BroadSuffix(_)), "{err}");
}

#[test]
fn r04_registrable_bases_with_public_suffixes_below_are_refused() {
    for bad in [".windows.net", "*.core.windows.net", "*.amazonaws.com"] {
        assert_still_on_list(bad.trim_start_matches("*.").trim_start_matches('.'));
        let err = Pattern::parse(bad).unwrap_err();
        assert!(matches!(err, PatternError::BroadSuffix(_)), "{bad}: {err}");
        assert!(err.to_string().contains("exact host name"), "{err}");
    }
    let err = Pattern::parse(".blob.core.windows.net").unwrap_err();
    assert!(matches!(err, PatternError::ProviderSuffix(_)), "{err}");
    assert!(Pattern::parse("example.com").is_ok());
    assert!(Pattern::parse("*.example.com").is_ok());
}

#[test]
fn invalid_hosts_are_refused() {
    assert!(matches!(
        Pattern::parse("Example.com"),
        Err(PatternError::Host(_))
    ));
    assert!(matches!(
        Pattern::parse("*.*.example.com"),
        Err(PatternError::Host(_))
    ));
    assert!(matches!(Pattern::parse(""), Err(PatternError::Host(_))));
}

#[test]
fn suffix_covering_checks_the_host() {
    let h = host("a.b.example.com");
    assert_eq!(
        Pattern::suffix_covering(&h, "example.com")
            .unwrap()
            .to_string(),
        ".example.com"
    );
    assert!(Pattern::suffix_covering(&h, "*.b.example.com").is_ok());
    assert!(matches!(
        Pattern::suffix_covering(&h, "other.com"),
        Err(PatternError::NotASuffixOf { .. })
    ));
    assert!(matches!(
        Pattern::suffix_covering(&h, ".a.b.example.com"),
        Err(PatternError::NotASuffixOf { .. })
    ));
    assert!(matches!(
        Pattern::suffix_covering(&h, "com"),
        Err(PatternError::PublicSuffix(_))
    ));
    assert_eq!(
        Pattern::suffix_covering(&host("10.0.0.1"), "example.com"),
        Err(PatternError::SuffixOfIp)
    );
}

#[test]
fn specificity_orders_exact_then_longer_suffix() {
    let exact = Pattern::parse("a.b.example.com").unwrap();
    let long = Pattern::parse(".b.example.com").unwrap();
    let short = Pattern::parse(".example.com").unwrap();
    assert!(exact.specificity() > long.specificity());
    assert!(long.specificity() > short.specificity());
}

#[test]
fn r04_suffix_offer_is_accepted_only_for_a_registrable_domain_the_store_would_take() {
    assert!(suffix_offer_accepted(&host("a.example.com")));
    assert!(suffix_offer_accepted(&host("example.co.uk")));
    assert!(!suffix_offer_accepted(&host("www.amazonaws.com")));
    assert!(!suffix_offer_accepted(&host("10.1.2.3")));
    assert!(!suffix_offer_accepted(&host("com")));
}

#[test]
fn r18_registrable_domain_groups() {
    assert_eq!(
        registrable_domain(&host("a.b.example.co.uk")),
        "example.co.uk"
    );
    assert_eq!(registrable_domain(&host("example.com")), "example.com");
    assert_eq!(registrable_domain(&host("com")), "com");
    assert_eq!(registrable_domain(&host("10.1.2.3")), "10.1.2.3");
}

proptest! {
    #[test]
    fn suffix_matches_exactly_the_names_below_it(
        base in "[a-z]{1,8}\\.example",
        head in proptest::collection::vec("[a-z0-9]{1,6}", 0..4),
    ) {
        let pattern = Pattern::parse(&format!(".{base}")).unwrap();
        let name = if head.is_empty() { base } else { format!("{}.{base}", head.join(".")) };
        prop_assert_eq!(pattern.matches(&host(&name)), !head.is_empty());
    }

    #[test]
    fn parse_never_panics(s in ".{0,80}") {
        let _ = Pattern::parse(&s);
    }
}

#[test]
fn r04_a_provider_suffix_that_is_itself_above_other_list_entries_is_broad() {
    // `appspot.com` is a private-section entry and `*.appspot.com`'s children (`r.appspot.com`)
    // are list entries too: a rule for it would cover names anyone can register.
    let base = "appspot.com";
    assert!(puddle_types::is_parent_of_public_suffix(base));
    assert!(psl::domain(base.as_bytes()).is_none());
    assert!(matches!(
        Pattern::parse_provider(&format!("*.{base}")),
        Err(PatternError::BroadSuffix(b)) if b == base
    ));
    assert!(matches!(
        Pattern::parse(&format!("*.{base}")),
        Err(PatternError::ProviderSuffix(b)) if b == base
    ));
}
