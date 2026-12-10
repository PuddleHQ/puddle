// SPDX-License-Identifier: AGPL-3.0-or-later
use puddle_types::{
    ConnectionDecision, ConnectionEvent, ConnectionReason, HttpRequestLine, PendingId,
};

use super::super::test_fixtures::{new_pending, request, store};
use super::*;
use crate::users::UserId;

fn attempt(store: &crate::Store, id: PendingId, http: Option<(&str, &str)>, host: &str) {
    let mut event = ConnectionEvent::new(
        &request(host),
        ConnectionDecision::Pending,
        ConnectionReason::NoRule,
    );
    event.pending_id = Some(id);
    event.http = http.map(|(method, target)| HttpRequestLine::new(method, target));
    store.record_connection(&event).unwrap();
}

#[test]
fn requests_are_grouped_by_method_and_path_newest_first_without_the_query() {
    let store = store();
    let id = new_pending(&store, "api.example.com");
    attempt(
        &store,
        id,
        Some(("GET", "/v1/models?key=secret")),
        "api.example.com",
    );
    attempt(&store, id, Some(("POST", "/v1/chat")), "api.example.com");
    attempt(&store, id, Some(("GET", "/v1/models")), "api.example.com");
    attempt(&store, id, None, "api.example.com");
    let got = store.as_user(UserId::OWNER).pending_requests(id).unwrap();
    assert_eq!(got.more, 0);
    let seen: Vec<_> = got
        .groups
        .iter()
        .map(|g| (g.method.as_deref(), g.path.as_deref(), g.count))
        .collect();
    assert_eq!(
        seen,
        [
            (None, None, 1),
            (Some("GET"), Some("/v1/models"), 2),
            (Some("POST"), Some("/v1/chat"), 1),
        ]
    );
}

#[test]
fn another_hosts_and_another_rows_requests_are_left_out() {
    let store = store();
    let id = new_pending(&store, "api.example.com");
    let other = new_pending(&store, "xapi.example.com");
    attempt(&store, other, Some(("GET", "/other")), "xapi.example.com");
    attempt(&store, id, Some(("GET", "/mine")), "api.example.com");
    let got = store.as_user(UserId::OWNER).pending_requests(id).unwrap();
    assert_eq!(got.groups.len(), 1);
    assert_eq!(got.groups[0].path.as_deref(), Some("/mine"));
    assert!(store.as_user(UserId::OWNER).pending_requests(other).is_ok());
}

#[test]
fn only_the_first_groups_are_listed_and_the_rest_counted() {
    let store = crate::store::test_fixtures::store_with(crate::Limits {
        connection_records_per_second: 10_000,
        ..crate::Limits::default()
    })
    .1;
    let id = new_pending(&store, "api.example.com");
    for n in 0..(MAX_REQUEST_GROUPS + 7) {
        attempt(
            &store,
            id,
            Some(("GET", &format!("/p{n}"))),
            "api.example.com",
        );
    }
    let got = store.as_user(UserId::OWNER).pending_requests(id).unwrap();
    assert_eq!(got.groups.len(), MAX_REQUEST_GROUPS);
    assert_eq!(got.more, 7);
}

#[test]
fn a_row_of_another_user_is_unknown() {
    let store = store();
    let id = new_pending(&store, "api.example.com");
    let stranger = UserId::from_stored(99);
    assert!(matches!(
        store.as_user(stranger).pending_requests(id),
        Err(StoreError::UnknownPending(_))
    ));
}

/// A record that carries the row's pending id and port but differs in one other field, so only
/// the filter keeps it out.
fn stray(store: &crate::Store, id: PendingId, edit: impl FnOnce(&mut ConnectionEvent)) {
    let mut event = ConnectionEvent::new(
        &request("api.example.com"),
        ConnectionDecision::Pending,
        ConnectionReason::NoRule,
    );
    event.pending_id = Some(id);
    event.http = Some(HttpRequestLine::new("GET", "/stray"));
    edit(&mut event);
    store.record_connection(&event).unwrap();
}

fn mine_only(store: &crate::Store, id: PendingId) {
    attempt(store, id, Some(("GET", "/mine")), "api.example.com");
    let got = store.as_user(UserId::OWNER).pending_requests(id).unwrap();
    let seen: Vec<_> = got
        .groups
        .iter()
        .map(|g| (g.path.as_deref(), g.count))
        .collect();
    assert_eq!(seen, [(Some("/mine"), 1)]);
}

#[test]
fn a_record_of_another_workspace_is_left_out() {
    let store = store();
    let id = new_pending(&store, "api.example.com");
    let other = puddle_types::WorkspaceId::new("other").unwrap();
    crate::testing::own(&store, &other);
    stray(&store, id, |e| e.workspace = Some(other));
    mine_only(&store, id);
}

#[test]
fn a_record_with_another_outcome_is_left_out() {
    let store = store();
    let id = new_pending(&store, "api.example.com");
    stray(&store, id, |e| {
        e.decision = ConnectionDecision::Allow;
        e.reason = ConnectionReason::Rule;
    });
    mine_only(&store, id);
}

#[test]
fn a_record_of_another_host_is_left_out() {
    let store = store();
    let id = new_pending(&store, "api.example.com");
    stray(&store, id, |e| {
        e.host = puddle_types::Host::parse_normalised("elsewhere.example.org").unwrap();
    });
    mine_only(&store, id);
}

#[test]
fn more_requests_than_one_page_are_all_counted() {
    let store = crate::store::test_fixtures::store_with(crate::Limits {
        connection_records_per_second: 100_000,
        ..crate::Limits::default()
    })
    .1;
    let id = new_pending(&store, "api.example.com");
    let total = PAGE as usize + 1;
    for _ in 0..total {
        attempt(&store, id, Some(("GET", "/same")), "api.example.com");
    }
    let got = store.as_user(UserId::OWNER).pending_requests(id).unwrap();
    assert_eq!(got.groups.len(), 1);
    assert_eq!(got.groups[0].count, total as u64);
}
