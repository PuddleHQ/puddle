// SPDX-License-Identifier: AGPL-3.0-or-later
use puddle_netpolicy::NoSignals;
use puddle_types::UserSetId;

use super::*;

fn row(host: &str, state: PendingState) -> PendingRow {
    PendingRow {
        id: PendingId::from_stored(1),
        workspace: WorkspaceId::new("box").unwrap(),
        host: Host::parse_normalised(host).unwrap(),
        port: 443,
        first_seen: 1,
        last_seen: 1,
        attempts: 1,
        state,
        decided_at: None,
        decided_by: None,
        rule_id: None,
        rule_set: None,
        program: None,
        exact_only: false,
    }
}

#[test]
fn settings_are_read_only_for_an_open_request_to_a_local_destination() {
    let open_local = row("192.168.1.5", PendingState::Requested);
    let open_public = row("example.com", PendingState::Requested);
    let closed_local = row("192.168.1.5", PendingState::Allowed);
    assert!(any_open_local(
        &[open_public.clone(), open_local.clone()],
        &NoSignals
    ));
    assert!(!any_open_local(
        std::slice::from_ref(&open_public),
        &NoSignals
    ));
    assert!(!any_open_local(
        std::slice::from_ref(&closed_local),
        &NoSignals
    ));
    assert!(!any_open_local(&[open_public, closed_local], &NoSignals));
    assert!(!any_open_local(&[], &NoSignals));
    assert!(any_open_local(&[open_local], &NoSignals));
}

#[test]
fn a_rule_beyond_the_requests_workspace_needs_the_global_rules_action() {
    assert_eq!(beyond_the_workspace(ScopeChoice::Workspace), None);
    for scope in [
        ScopeChoice::Global,
        ScopeChoice::Set(UserSetId::from_stored(3)),
    ] {
        assert_eq!(
            beyond_the_workspace(scope),
            Some((Action::ChangeGlobalRules, ResourceRef::Own)),
            "{scope:?}"
        );
    }
}
