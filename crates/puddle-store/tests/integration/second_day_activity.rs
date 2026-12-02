// SPDX-License-Identifier: AGPL-3.0-or-later
//! A second day on a workspace that already exists: the host the create allowed still allows a
//! push after Puddle was quit and started again, nothing asks for a new approval, and Activity
//! reads as one list across the restart.
#![expect(
    clippy::unwrap_used,
    reason = "test helpers outside #[test] functions fail the test by panicking"
)]

use std::sync::Arc;

use puddle_store::testing::{all_users, own};
use puddle_store::{Actor, AuditCursor, AuditFilter, Effect, Limits, ManualClock, Scope, Store};
use puddle_types::{
    ConnectionDecision, ConnectionEvent, ConnectionOutcome, ConnectionReason, Decision,
    EgressRequest, Host, HttpRequestLine, SuffixAllows, WorkspaceId,
};
use serde_json::Value;

const T0: u64 = 1_800_000_000_000;
const NIGHT: u64 = 14 * 60 * 60 * 1000;
const FORGE: &str = "forge.example";

fn workspace() -> WorkspaceId {
    WorkspaceId::new("qaapi123").unwrap()
}

fn forge() -> Host {
    Host::parse_normalised(FORGE).unwrap()
}

fn request() -> EgressRequest {
    EgressRequest::new(workspace(), forge(), 443)
}

/// What the proxy reports for one Git request to the forge, allowed by `rule`.
fn git_request(rule: puddle_types::RuleId, path: &str, query_service: &str) -> ConnectionEvent {
    let mut event = ConnectionEvent::new(
        &request(),
        ConnectionDecision::Allow,
        ConnectionReason::Rule,
    );
    event.outcome = Some(ConnectionOutcome::Connected);
    event.rule_id = Some(rule);
    event.http = Some(HttpRequestLine::new(
        "GET",
        &format!("{path}?service={query_service}"),
    ));
    event
}

fn open(path: &std::path::Path, clock: &Arc<ManualClock>) -> Store {
    let store = Store::open(path, clock.clone(), Limits::default()).unwrap();
    own(&store, &workspace());
    store
}

/// The whole audit, oldest first, as `(id, parsed line)`.
fn activity(store: &Store) -> Vec<(i64, Value)> {
    store
        .audit_lines(0, 1_000_000)
        .unwrap()
        .into_iter()
        .map(|(id, line)| (id, serde_json::from_str(&line).unwrap()))
        .collect()
}

/// Day one: the create allows the forge, and the evening's clone is recorded. Returns the rule.
fn evening(store: &Store) -> puddle_types::RuleId {
    let made = store
        .allow_hosts_for_create(&workspace(), &[forge()])
        .unwrap();
    let rule = made.first().unwrap().id;
    store
        .record_connection(&git_request(
            rule,
            "/acme/qa-day-api.git/info/refs",
            "git-upload-pack",
        ))
        .unwrap();
    rule
}

#[test]
fn a_push_on_day_two_needs_no_new_approval_and_is_recorded_for_the_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("puddle.db");
    let clock = Arc::new(ManualClock::new(T0));
    let store = open(&path, &clock);
    let rule = evening(&store);
    drop(store);

    // The morning: Puddle starts again, later.
    clock.advance(NIGHT);
    let store = open(&path, &clock);
    let decision = store.decide(&request(), SuffixAllows::Count).unwrap();
    assert!(
        matches!(decision, Decision::Allow { rule_id, .. } if rule_id == rule),
        "the create's rule still allows the forge: {decision:?}"
    );
    assert!(
        store.inbox_every_user(&all_users()).unwrap().is_empty(),
        "no approval waits for the push"
    );
    let rules = store.rules_every_user(&all_users());
    let held = rules.iter().find(|r| r.id == rule).unwrap();
    assert_eq!(held.created_by, Actor::WorkspaceCreate);
    assert_eq!(held.effect, Effect::Allow);
    assert_eq!(held.scope, Scope::Workspace(workspace()));

    store
        .record_connection(&git_request(
            rule,
            "/acme/qa-day-api.git/info/refs",
            "git-receive-pack",
        ))
        .unwrap();
    let last = activity(&store).pop().unwrap().1;
    assert_eq!(last["type"], "connection");
    assert_eq!(last["decision"], "allow");
    assert_eq!(last["workspace_id"], "qaapi123");
    assert_eq!(last["git_operation"], "push");
}

#[test]
fn activity_across_a_restart_has_no_gap_and_no_duplicate() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("puddle.db");
    let clock = Arc::new(ManualClock::new(T0));
    let store = open(&path, &clock);
    let rule = evening(&store);
    let evening_records = activity(&store);
    assert!(evening_records.len() >= 2, "{evening_records:?}");
    drop(store);

    clock.advance(NIGHT);
    let store = open(&path, &clock);
    for service in ["git-upload-pack", "git-receive-pack"] {
        store
            .record_connection(&git_request(
                rule,
                "/acme/qa-day-api.git/info/refs",
                service,
            ))
            .unwrap();
    }
    let both = activity(&store);

    // The evening's records are there unchanged, and the morning's follow with ids that rise by one.
    assert_eq!(both[..evening_records.len()], evening_records[..]);
    assert_eq!(both.len(), evening_records.len() + 2);
    for pair in both.windows(2) {
        assert_eq!(
            pair[1].0,
            pair[0].0 + 1,
            "no gap and no duplicate: {pair:?}"
        );
        assert!(
            pair[1].1["ts"].as_u64() >= pair[0].1["ts"].as_u64(),
            "{pair:?}"
        );
    }
    let first_morning = &both[evening_records.len()].1;
    let last_evening = &evening_records.last().unwrap().1;
    assert!(first_morning["ts"].as_u64() > last_evening["ts"].as_u64());

    // What Activity pages through (newest first) is the same list, each record once.
    let paged = store
        .audit_query_every_user(
            &all_users(),
            &AuditFilter::default(),
            AuditCursor::Before(None),
            1000,
        )
        .unwrap();
    let mut ids: Vec<i64> = paged.iter().map(|(id, _)| *id).collect();
    ids.reverse();
    assert_eq!(ids, both.iter().map(|(id, _)| *id).collect::<Vec<_>>());
}
