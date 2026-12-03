// SPDX-License-Identifier: AGPL-3.0-or-later
//! Property tests for the normaliser and the classifier: they see guest input.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;

use proptest::prelude::*;
use puddle_netpolicy::{
    AddressClass, AddressVerdict, LocalAccess, LocalCategory, NameError, NetPolicy, classify_ip,
    normalise_host,
};
use puddle_types::{Host, WorkspaceId};

/// IPv4 prefixes that are never public unicast (RFC 6890 and the metadata addresses), written
/// out here and not read back from the classifier, so the guard test below has a second source.
const NON_PUBLIC_V4: [(u32, u32); 15] = [
    (0x0000_0000, 8),  // this network, unspecified
    (0x0A00_0000, 8),  // RFC 1918
    (0x6440_0000, 10), // carrier-grade NAT
    (0x7F00_0000, 8),  // loopback
    (0xA9FE_0000, 16), // link-local, cloud metadata
    (0xAC10_0000, 12), // RFC 1918
    (0xC000_0000, 24), // IETF protocol assignments
    (0xC000_0200, 24), // documentation
    (0xC058_6300, 24), // 6to4 relay anycast
    (0xC0A8_0000, 16), // RFC 1918
    (0xC612_0000, 15), // benchmarking
    (0xC633_6400, 24), // documentation
    (0xCB00_7100, 24), // documentation
    (0xE000_0000, 4),  // multicast
    (0xF000_0000, 4),  // reserved, broadcast
];

fn in_table(a: Ipv4Addr) -> bool {
    NON_PUBLIC_V4
        .iter()
        .any(|&(base, len)| (a.to_bits() ^ base) >> (32 - len) == 0)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    /// The guard allows an IPv4 address exactly when it is outside the independent range table.
    #[test]
    fn ipv4_guard_matches_the_range_table(bits in any::<u32>(), port in any::<u16>()) {
        let a = Ipv4Addr::from_bits(bits);
        let workspace = WorkspaceId::new("box").unwrap();
        let guard = NetPolicy::new(Arc::new(LocalAccess::NONE));
        let verdict = guard.check_address(&workspace, SocketAddr::new(IpAddr::V4(a), port));
        prop_assert_eq!(verdict == AddressVerdict::Allow, !in_table(a), "{}", a);
    }

    /// Whatever comes out is a fixed point and passes the shared type's own check.
    #[test]
    fn normal_forms_are_fixed_points(raw in "\\PC{0,60}") {
        if let Ok(target) = normalise_host(&raw) {
            let text = target.host().to_string();
            prop_assert_eq!(Host::parse_normalised(&text), Ok(target.host().clone()));
            prop_assert_eq!(normalise_host(&text), Ok(target));
        }
    }

    /// Hostile bytes never panic, and an accepted name is lower-case ASCII with no space, no
    /// control character and no trailing dot (the normal form the rules compare).
    #[test]
    fn arbitrary_input_is_refused_or_in_normal_form(raw in ".{0,300}") {
        if let Ok(target) = normalise_host(&raw) {
            let text = target.host().to_string();
            prop_assert!(text.is_ascii(), "{text:?}");
            prop_assert!(!text.chars().any(|c| c.is_ascii_uppercase() || c.is_whitespace() || c.is_control()), "{text:?}");
            prop_assert!(!text.ends_with('.'), "{text:?}");
        }
    }

    /// Case never changes the destination, or whether (and why) a name is refused. The error
    /// quotes the input as given, so refusals are compared without it.
    #[test]
    fn ascii_case_is_folded(name in "[a-z][a-z0-9-]{0,20}[a-z0-9](\\.[a-z][a-z0-9]{0,10}){1,3}") {
        let upper = name.to_ascii_uppercase();
        let without_input = |r: Result<_, NameError>| r.map_err(|e| match e {
            NameError::Invalid { reason, .. } => reason.to_owned(),
            other => format!("{other:?}"),
        });
        prop_assert_eq!(without_input(normalise_host(&upper)), without_input(normalise_host(&name)));
    }

    /// Every IP literal is accepted as itself, bracketed or not for IPv6.
    #[test]
    fn ip_literals_round_trip(ip in any::<IpAddr>()) {
        let text = ip.to_string();
        prop_assert_eq!(normalise_host(&text).unwrap().into_host(), Host::from_ip(ip));
        if ip.is_ipv6() {
            prop_assert_eq!(normalise_host(&format!("[{text}]")).unwrap().into_host(), Host::from_ip(ip));
        }
    }

    /// A 32-bit number is never accepted as a name: it is the address it decodes to, refused.
    #[test]
    fn integers_are_refused_as_non_canonical(n in any::<u32>()) {
        let refused = normalise_host(&n.to_string());
        prop_assert_eq!(
            refused,
            Err(NameError::NonCanonicalIp { input: n.to_string(), decoded: Some(Ipv4Addr::from_bits(n)) })
        );
    }

    /// An IPv4 address in IPv4-mapped IPv6 is always in the same class as itself.
    #[test]
    fn mapped_ipv4_classifies_as_the_ipv4_address(a in any::<Ipv4Addr>()) {
        let v4 = classify_ip(IpAddr::V4(a)).category();
        let mapped = classify_ip(IpAddr::V6(a.to_ipv6_mapped())).category();
        prop_assert_eq!(v4, mapped);
        let nat64 = Ipv6Addr::from_bits((0x0064_ff9b_u128 << 96) | u128::from(a.to_bits()));
        prop_assert_eq!(classify_ip(IpAddr::V6(nat64)).category(), v4);
    }

    /// With every toggle off, nothing outside "public" is ever allowed; with the toggles on,
    /// a local address is at most exact-only.
    #[test]
    fn only_public_addresses_pass_without_toggles(ip in any::<IpAddr>(), port in any::<u16>()) {
        let workspace = WorkspaceId::new("box").unwrap();
        let addr = SocketAddr::new(ip, port);
        let off = NetPolicy::new(Arc::new(LocalAccess::NONE));
        let class = classify_ip(ip);
        let verdict = off.check_address(&workspace, addr);
        prop_assert_eq!(verdict == AddressVerdict::Allow, class == AddressClass::Public);
        let all_on = LocalCategory::ALL.into_iter().fold(LocalAccess::NONE, |a, c| a.with_toggle(c, true));
        let on = NetPolicy::new(Arc::new(all_on));
        if let Some(category) = class.category() {
            prop_assert_eq!(on.check_address(&workspace, addr), AddressVerdict::ExactOnly(category));
        }
    }
}
