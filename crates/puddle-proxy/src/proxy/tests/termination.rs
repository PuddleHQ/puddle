// SPDX-License-Identifier: AGPL-3.0-or-later
use puddle_ca::CaBuilder;

use super::*;
use crate::terminate::{NoInjection, Termination, TerminationSet, Terminations};

fn terminating_proxy() -> Proxy {
    let set = TerminationSet::parse(["github.com", "*.visualstudio.com"]).unwrap();
    let ca = Arc::new(CaBuilder::new("test").build().unwrap());
    let terminations = Arc::new(Terminations::new());
    terminations.insert(
        workspace(),
        Termination::new(set, ca, Arc::new(NoInjection)),
    );
    proxy(Arc::new(StaticPolicy::new()), StaticResolver::new())
        .with_termination(terminations, puddle_upstream::TlsClient::new([]).unwrap())
}

#[test]
fn a_registry_returns_the_termination_set_and_forgets_a_removed_workspace() {
    let set = TerminationSet::parse(["github.com"]).unwrap();
    let ca = Arc::new(CaBuilder::new("test").build().unwrap());
    let terminations = Terminations::new();
    terminations.insert(
        workspace(),
        Termination::new(set, ca, Arc::new(NoInjection)),
    );
    let found = terminations.termination(&workspace()).unwrap();
    assert!(found.set().contains(&host("github.com")));
    assert!(!found.set().contains(&host("example.com")));
    terminations.remove(&workspace());
    assert!(terminations.termination(&workspace()).is_none());
}

#[test]
fn a_termination_config_debug_names_the_type_and_hides_its_fields() {
    let config = TerminationConfig {
        source: Arc::new(Terminations::new()),
        tls: puddle_upstream::TlsClient::new([]).unwrap(),
    };
    assert_eq!(format!("{config:?}"), "TerminationConfig { .. }");
}

fn at(h: &str, port: u16, workspace: WorkspaceId) -> EgressRequest {
    EgressRequest::new(workspace, host(h), port)
}

#[test]
fn a_bound_name_is_never_reported_as_passed_through_whatever_the_client() {
    let proxy = terminating_proxy();
    for from_container in [false, true] {
        assert_eq!(
            proxy
                .seen(&workspace())
                .skipped(&at("github.com", 443, workspace()), from_container),
            None
        );
    }
}

#[test]
fn only_a_bound_name_on_443_for_a_workspace_with_a_termination_is_terminated() {
    let proxy = terminating_proxy();
    let terminated = |h: &str, port: u16| {
        proxy
            .terminating(&at(h, port, workspace()), false)
            .is_some()
    };
    for (h, port) in [
        ("github.com", 443),
        ("dev.visualstudio.com", 443),
        ("a.b.visualstudio.com", 443),
    ] {
        assert!(terminated(h, port), "{h}:{port}");
    }
    for (h, port) in [
        // Another port, plain HTTP and SSH are never decrypted.
        ("github.com", 80),
        ("github.com", 8443),
        ("github.com", 22),
        ("github.com", 444),
        // Names that merely look like bound ones.
        ("api.github.com", 443),
        ("visualstudio.com", 443),
        ("evilgithub.com", 443),
        ("github.com.evil.example", 443),
        ("example.com", 443),
        // An address is never decrypted, even a GitHub one.
        ("140.82.112.3", 443),
        ("::1", 443),
        ("127.0.0.1", 443),
    ] {
        assert!(!terminated(h, port), "{h}:{port}");
    }
    let other = WorkspaceId::new("other").unwrap();
    assert!(
        proxy
            .terminating(&at("github.com", 443, other), false)
            .is_none()
    );
}

#[test]
fn a_proxy_without_a_termination_never_terminates() {
    let plain = proxy(Arc::new(StaticPolicy::new()), StaticResolver::new());
    assert!(plain.terminating(&request("github.com"), false).is_none());
}
