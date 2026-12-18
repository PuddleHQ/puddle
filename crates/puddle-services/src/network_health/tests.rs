// SPDX-License-Identifier: AGPL-3.0-or-later
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use puddle_certs::{SOURCES, StoreSnapshot};
use puddle_store::ManualClock;
use puddle_upstream::{
    Config, Destination, FakeOs, Hop, ProxyAddr, ProxyConfig, RejectedRoot, Route,
    RouteSource as Source, Scheme,
};

use super::*;

#[test]
fn a_pac_that_answered_is_reported_whatever_was_detected() {
    for detected in [
        Detected::Pac,
        Detected::Wpad,
        Detected::Static,
        Detected::Direct,
    ] {
        for auto_detect in [false, true] {
            assert_eq!(
                pac_state(detected, Some(true), auto_detect),
                PacState::Answering
            );
        }
    }
}

#[test]
fn a_configured_pac_that_failed_is_unreachable() {
    for auto_detect in [false, true] {
        assert_eq!(
            pac_state(Detected::Pac, Some(false), auto_detect),
            PacState::Unreachable
        );
    }
}

#[test]
fn automatic_detection_that_finds_no_server_is_not_a_failure() {
    for detected in [Detected::Wpad, Detected::Static, Detected::Direct] {
        assert_eq!(pac_state(detected, Some(false), true), PacState::NotUsed);
    }
}

#[test]
fn a_configured_pac_nobody_asked_yet_is_not_asked() {
    assert_eq!(pac_state(Detected::Pac, None, false), PacState::NotAsked);
    assert_eq!(pac_state(Detected::Wpad, None, false), PacState::NotAsked);
    assert_eq!(pac_state(Detected::Static, None, true), PacState::NotAsked);
    assert_eq!(pac_state(Detected::Env, None, true), PacState::NotAsked);
    assert_eq!(pac_state(Detected::Direct, None, true), PacState::NotAsked);
}

#[test]
fn a_fixed_or_absent_proxy_without_automatic_detection_does_not_use_a_pac() {
    for detected in [Detected::Static, Detected::Env, Detected::Direct] {
        assert_eq!(pac_state(detected, None, false), PacState::NotUsed);
    }
}

fn health_of(mode: ModeKind, detected: Detected) -> ProxyHealth {
    ProxyHealth {
        mode,
        detected,
        auto_detect: true,
        pac_url: Some("http://pac.corp/p.pac".into()),
        pac_reachable: Some(true),
        http_proxy: Some(ProxyAddr::new("web.corp", 3128)),
        https_proxy: Some(ProxyAddr::new("secure.corp", 8443)),
        bypass_entries: 3,
        settings_error: Some("one entry unreadable".into()),
        problems: Vec::new(),
        epoch: 4,
        changed_at: Some(UNIX_EPOCH + Duration::from_millis(1_500)),
        dead: vec![UpstreamDead {
            proxy: ProxyAddr::new("dead.corp", 80),
            retry_in: Duration::from_secs(42),
        }],
        routes: Vec::new(),
    }
}

#[test]
fn the_proxy_report_names_the_mode_and_what_was_detected() {
    for (kind, mode) in [
        (ModeKind::System, ProxyMode::System),
        (ModeKind::Direct, ProxyMode::Direct),
        (ModeKind::Manual, ProxyMode::Manual),
    ] {
        assert_eq!(proxy_report(&health_of(kind, Detected::Direct)).mode, mode);
    }
    for (found, detected) in [
        (Detected::Pac, ProxyDetected::Pac),
        (Detected::Wpad, ProxyDetected::Wpad),
        (Detected::Static, ProxyDetected::Static),
        (Detected::Env, ProxyDetected::Env),
        (Detected::Direct, ProxyDetected::Direct),
    ] {
        assert_eq!(
            proxy_report(&health_of(ModeKind::System, found)).detected,
            detected
        );
    }
}

#[test]
fn the_proxy_report_carries_every_field_of_the_snapshot() {
    let report = proxy_report(&health_of(ModeKind::System, Detected::Pac));
    assert!(report.auto_detect);
    assert_eq!(report.pac_url.as_deref(), Some("http://pac.corp/p.pac"));
    assert_eq!(report.pac_state, PacState::Answering);
    assert_eq!(report.http_proxy.as_deref(), Some("web.corp:3128"));
    assert_eq!(report.https_proxy.as_deref(), Some("secure.corp:8443"));
    assert_eq!(report.bypass_entries, 3);
    assert_eq!(
        report.settings_error.as_deref(),
        Some("one entry unreadable")
    );
    assert_eq!(report.epoch, 4);
    assert_eq!(report.last_change_at, Some(1_500));
    assert_eq!(
        report.dead_proxies,
        vec![DeadProxy {
            proxy: "dead.corp:80".into(),
            retry_in_secs: 42
        }]
    );
}

#[test]
fn each_kind_of_proxy_problem_keeps_its_kind_and_detail() {
    for (kind, expected) in [
        (
            UpstreamKind::UnusableSetting,
            ProxyProblemKind::UnusableSetting,
        ),
        (
            UpstreamKind::ChangesNotNoticed,
            ProxyProblemKind::ChangesNotNoticed,
        ),
    ] {
        let reported = problem(&UpstreamProblem {
            kind,
            detail: "why".into(),
        });
        assert_eq!(reported.kind, expected);
        assert_eq!(reported.detail, "why");
    }
}

#[test]
fn each_way_a_sign_in_ended_is_reported_as_itself_with_its_time() {
    for (outcome, expected) in [
        (SignInOutcome::SignedIn, SignInResult::SignedIn),
        (SignInOutcome::NotRequired, SignInResult::NotRequired),
        (SignInOutcome::Failed, SignInResult::Failed),
        (SignInOutcome::Unsupported, SignInResult::Unsupported),
    ] {
        let reported = attempt(&SignIn {
            proxy: ProxyAddr::new("proxy.corp", 8080),
            scheme: Some("Negotiate".into()),
            outcome,
            detail: Some("because".into()),
            at: UNIX_EPOCH + Duration::from_millis(2_500),
        });
        assert_eq!(reported.result, expected);
        assert_eq!(reported.proxy, "proxy.corp:8080");
        assert_eq!(reported.scheme.as_deref(), Some("Negotiate"));
        assert_eq!(reported.detail.as_deref(), Some("because"));
        assert_eq!(reported.at, 2_500);
    }
}

#[test]
fn each_rule_that_decided_a_route_is_reported_as_itself() {
    for (source, expected) in [
        (Source::Loopback, RouteSource::Loopback),
        (Source::Disabled, RouteSource::Disabled),
        (Source::Manual, RouteSource::Manual),
        (Source::Pac, RouteSource::Pac),
        (Source::PacUnsupported, RouteSource::PacUnsupported),
        (Source::System, RouteSource::System),
        (Source::Env, RouteSource::Env),
        (Source::Bypass, RouteSource::Bypass),
        (Source::NoProxy, RouteSource::NoProxy),
    ] {
        let decided = route(&RouteSample {
            destination: Destination::new(Scheme::Https, "registry.corp", 443),
            route: Route::new(vec![
                Hop::Proxy(ProxyAddr::new("p.corp", 8080)),
                Hop::Direct,
            ])
            .unwrap(),
            source,
        });
        assert_eq!(decided.source, expected);
        assert_eq!(decided.host, "registry.corp");
        assert_eq!(decided.port, 443);
    }
}

fn certificate(
    name: &str,
    ca: Option<&rcgen::Issuer<'_, &rcgen::KeyPair>>,
) -> (Vec<u8>, rcgen::CertificateParams, rcgen::KeyPair) {
    let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, name);
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    params.not_after = rcgen::date_time_ymd(2090, 1, 1);
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = match ca {
        Some(issuer) => params.signed_by(&key, issuer).unwrap(),
        None => params.self_signed(&key).unwrap(),
    };
    (cert.der().to_vec(), params, key)
}

fn two_kinds_of_roots() -> (Vec<u8>, Vec<u8>, CorporateRoots) {
    let (root_der, root_params, root_key) = certificate("Corp Root CA", None);
    let issuer = rcgen::Issuer::from_params(&root_params, &root_key);
    let (issuing_der, ..) = certificate("Corp Issuing CA", Some(&issuer));
    let mut snapshot = StoreSnapshot::new();
    snapshot.add(SOURCES[0], root_der.clone());
    snapshot.add(SOURCES[5], issuing_der.clone());
    let (other_root_der, ..) = certificate("Other Corp Root CA", None);
    snapshot.add(SOURCES[0], other_root_der);
    snapshot.add(SOURCES[0], b"not a certificate".to_vec());
    snapshot.note_unreadable(SOURCES[1], "access denied");
    (
        root_der,
        issuing_der,
        CorporateRoots::select(&snapshot, SystemTime::now()),
    )
}

fn host_health(clock: Arc<ManualClock>) -> HostNetworkHealth {
    let discovery = Discovery::new(FakeOs::new(ProxyConfig::default()), Config::default());
    HostNetworkHealth::new(discovery, clock)
}

#[test]
fn synced_roots_are_counted_by_kind_and_named() {
    let (_, _, roots) = two_kinds_of_roots();
    let clock = Arc::new(ManualClock::new(7_000));
    let health = host_health(clock);
    health.set_roots(Arc::new(roots));
    let report = health
        .build(&health_of(ModeKind::System, Detected::Direct))
        .roots;
    assert!(report.synced);
    assert_eq!(report.synced_at, Some(7_000));
    assert_eq!((report.roots, report.intermediates), (2, 1));
    let kind_of = |subject: &str| {
        report
            .certificates
            .iter()
            .find(|c| c.subject.as_deref() == Some(subject))
            .map(|c| c.kind)
    };
    assert_eq!(kind_of("Corp Root CA"), Some(RootKind::Root));
    assert_eq!(kind_of("Corp Issuing CA"), Some(RootKind::Intermediate));
    assert_eq!(report.skipped.len(), 1);
    assert_eq!(report.unreadable_stores.len(), 1);
    assert!(report.unreadable_stores[0].ends_with("access denied"));
}

#[test]
fn roots_not_yet_read_are_reported_as_not_synced() {
    let health = host_health(Arc::new(ManualClock::new(1)));
    let report = health
        .build(&health_of(ModeKind::System, Detected::Direct))
        .roots;
    assert!(!report.synced);
    assert_eq!(report.synced_at, None);
    assert_eq!((report.roots, report.intermediates), (0, 0));
}

#[test]
fn certificates_the_tls_client_left_out_are_named_only_when_they_were_synced() {
    let (root_der, _, roots) = two_kinds_of_roots();
    let health = host_health(Arc::new(ManualClock::new(1)));
    health.set_tls_left_out(
        &[
            RejectedRoot {
                der: root_der.clone().into(),
                reason: "refused".into(),
            },
            RejectedRoot {
                der: b"another certificate".to_vec().into(),
                reason: "not usable".into(),
            },
        ],
        &roots,
    );
    let left_out = health
        .build(&health_of(ModeKind::System, Detected::Direct))
        .roots
        .left_out_of_tls;
    assert_eq!(left_out.len(), 2);
    assert_eq!(left_out[0].subject.as_deref(), Some("Corp Root CA"));
    assert_eq!(
        left_out[0].fingerprint,
        puddle_certs::Fingerprint::of(&root_der).to_string()
    );
    assert_eq!(left_out[0].reason, "refused");
    assert_eq!(left_out[1].subject, None);
    assert_eq!(left_out[1].reason, "not usable");
}

#[test]
fn the_pull_proxy_is_reported_as_off_direct_or_through_the_company_proxy() {
    let health = host_health(Arc::new(ManualClock::new(1)));
    let pull = |state| {
        health.set_pull_proxy(state);
        health
            .build(&health_of(ModeKind::System, Detected::Direct))
            .pull_proxy
    };
    let report = |active, via_upstream| PullProxyReport {
        active,
        via_upstream,
    };
    assert_eq!(pull(PullProxyState::ViaUpstream), report(true, true));
    assert_eq!(pull(PullProxyState::Direct), report(true, false));
    assert_eq!(pull(PullProxyState::Off), report(false, false));
}

#[test]
fn the_debug_form_names_the_type_and_shows_nothing_else() {
    let health = host_health(Arc::new(ManualClock::new(1)));
    assert_eq!(format!("{health:?}"), "HostNetworkHealth { .. }");
}

#[test]
fn the_fake_names_its_type_and_shows_nothing_else_when_debug_printed() {
    let fake = FakeNetworkHealth::new(Arc::new(ManualClock::new(1)));
    assert_eq!(format!("{fake:?}"), "FakeNetworkHealth { .. }");
}

#[tokio::test]
async fn a_network_change_is_forwarded_and_the_forwarder_ends_with_its_discovery() {
    let discovery = Discovery::new(FakeOs::new(ProxyConfig::default()), Config::default());
    let before = *discovery.subscribe().borrow();
    let sink = Arc::new(puddle_types::CollectingSink::default());
    let forwarder = forward_network_changes(&discovery, sink.clone());
    discovery.bump_epoch();
    drop(discovery);
    forwarder.await.unwrap();
    assert_eq!(
        sink.events(),
        vec![Event::NetworkChanged { epoch: before + 1 }]
    );
}

#[tokio::test]
async fn a_proxy_that_waits_for_the_sign_in_answer_is_forwarded_by_host_until_the_chain_is_gone() {
    use puddle_upstream::{
        BasicAuth, Behaviour, ChainConfig, Credentials, FakeProxy, Form, Request,
    };
    let secret = puddle_types::fixture::password("right");
    let proxy = FakeProxy::start(Behaviour::Basic {
        user: "svc".into(),
        password: secret.clone(),
    })
    .await;
    // Found by auto-detect: the network's word, so the chain asks before it signs in.
    let os = FakeOs::new(ProxyConfig {
        auto_detect: true,
        ..ProxyConfig::default()
    });
    let hop = Hop::Proxy(proxy.proxy_addr());
    os.set_pac(move |_| Ok(vec![hop.clone()]));
    let chain = Chain::with_config(
        Discovery::new(os, Config::default()),
        Arc::new(BasicAuth::new().with_default(Credentials::new("svc", &secret))),
        ChainConfig::default()
            .with_timeouts(Duration::from_millis(500), Duration::from_millis(400)),
    );
    let sink = Arc::new(puddle_types::CollectingSink::default());
    let forwarder = forward_proxy_sign_in_asks(&chain, sink.clone());
    let dest = Destination::new(Scheme::Https, "registry.corp.test", 443);
    chain
        .connect(&Request::new(&dest, Form::Tunnel, &[]).name_ok(true))
        .await
        .unwrap_err();
    drop(chain);
    tokio::time::timeout(Duration::from_secs(5), forwarder)
        .await
        .expect("the forwarder stops when the chain is gone")
        .unwrap();
    assert_eq!(
        sink.events(),
        vec![Event::ProxySignInAsked {
            host: proxy.proxy_addr().host().to_owned(),
        }]
    );
}
