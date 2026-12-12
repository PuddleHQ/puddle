// SPDX-License-Identifier: AGPL-3.0-or-later
//! One named test (or more) per rule of `docs/spec/rules.md`, through the store's public API.
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test helpers outside #[test] functions fail the test by panicking"
)]

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use proptest::prelude::*;
use puddle_store::testing::own;
use puddle_store::{
    Actor, AuditCursor, AuditFilter, AuditRecord, Cover, Effect, Limits, ManualClock, NewRule,
    Pattern, PatternChoice, PatternError, PendingState, Precedence, Resolution, RuleEdit, Scope,
    ScopeChoice, Store, StoreError, Sweeper,
};
use puddle_test_kit::eventually;
use puddle_types::{
    BlockReason, ConnectionDecision, ConnectionEvent, ConnectionLog, ConnectionOrigin,
    ConnectionReason, Decision, EgressRequest, Host, HttpRequestLine, PatternKind, PendingId,
    PendingOutcome, Policy, RuleId, SuffixAllows, UserSetId, WorkspaceId,
};
use serde_json::{Value, json};

const T0: u64 = 1_800_000_000_000;
const DAY: u64 = 24 * 60 * 60 * 1000;

fn fixture() -> (Arc<ManualClock>, Store) {
    fixture_with(Limits::default())
}

fn fixture_with(limits: Limits) -> (Arc<ManualClock>, Store) {
    let clock = Arc::new(ManualClock::new(T0));
    let store = Store::open_in_memory(clock.clone(), limits).unwrap();
    own_workspaces(&store);
    (clock, store)
}

/// The workspaces these tests use, each the owner's.
fn own_workspaces(store: &Store) {
    for name in ["a", "b", "c"] {
        own(store, &sb(name));
    }
}

fn sb(id: &str) -> WorkspaceId {
    WorkspaceId::new(id).unwrap()
}

fn req(workspace: &str, host: &str, port: u16) -> EgressRequest {
    EgressRequest::new(sb(workspace), Host::parse_normalised(host).unwrap(), port)
}

fn decide(store: &Store, workspace: &str, host: &str) -> Decision {
    store
        .decide(&req(workspace, host, 443), SuffixAllows::Count)
        .unwrap()
}

fn rule(scope: Option<&str>, pattern: &str, effect: Effect) -> NewRule {
    NewRule {
        scope: scope.map_or(Scope::Global, |s| Scope::Workspace(sb(s))),
        pattern: Pattern::parse_provider(pattern).unwrap(),
        effect,
        expires_at: None,
        created_by: Actor::Cli,
    }
}

fn add(store: &Store, scope: Option<&str>, pattern: &str, effect: Effect) -> RuleId {
    store
        .as_user(puddle_store::UserId::OWNER)
        .add_rule(&rule(scope, pattern, effect))
        .unwrap()
        .id
}

fn new_pending(decision: Decision) -> PendingId {
    match decision {
        Decision::Pending(PendingOutcome::New(id)) => id,
        other => panic!("expected a new pending row, got {other:?}"),
    }
}

fn audit(store: &Store) -> Vec<Value> {
    store
        .audit_lines(0, 100_000)
        .unwrap()
        .into_iter()
        .map(|(_, line)| serde_json::from_str(&line).unwrap())
        .collect()
}

fn audit_of(store: &Store, kind: &str) -> Vec<Value> {
    audit(store)
        .into_iter()
        .filter(|v| v["type"] == kind)
        .collect()
}

fn allowed_by(decision: Decision) -> Option<RuleId> {
    match decision {
        Decision::Allow { rule_id, .. } => Some(rule_id),
        _ => None,
    }
}

// §2 Matching

#[test]
fn r01_fresh_install_has_no_rules_and_every_request_goes_pending() {
    let (_, store) = fixture();
    assert_eq!(
        store.rules_every_user(&puddle_store::testing::all_users()),
        vec![]
    );
    for host in ["example.com", "localhost", "10.0.0.1", "github.com"] {
        assert!(matches!(
            decide(&store, "a", host),
            Decision::Pending(PendingOutcome::New(_))
        ));
    }
}

#[test]
fn r02_exact_rule_matches_identical_host_on_any_port() {
    let (_, store) = fixture();
    let id = add(&store, None, "api.example.com", Effect::Allow);
    for port in [80, 443, 8443] {
        let d = store
            .decide(&req("a", "api.example.com", port), SuffixAllows::Count)
            .unwrap();
        assert_eq!(allowed_by(d), Some(id));
    }
    assert!(matches!(
        decide(&store, "a", "v2.api.example.com"),
        Decision::Pending(_)
    ));
}

#[test]
fn r03_suffix_rule_matches_below_but_not_the_apex_nor_ips() {
    let (_, store) = fixture();
    let id = add(&store, None, "*.example.com", Effect::Allow);
    assert_eq!(
        store.rules_every_user(&puddle_store::testing::all_users())[0]
            .pattern
            .to_string(),
        ".example.com"
    );
    assert_eq!(allowed_by(decide(&store, "a", "a.b.example.com")), Some(id));
    assert!(matches!(
        decide(&store, "a", "example.com"),
        Decision::Pending(_)
    ));
    assert!(matches!(
        decide(&store, "a", "notexample.com"),
        Decision::Pending(_)
    ));
}

#[test]
fn r04_suffix_must_be_longer_than_a_public_suffix() {
    for bad in [".com", "*.co.uk", ".uk"] {
        assert!(matches!(
            Pattern::parse(bad),
            Err(PatternError::PublicSuffix(_))
        ));
    }
    let (_, store) = fixture();
    let id = new_pending(decide(&store, "a", "www.example.co.uk"));
    let audit_before = audit(&store).len();
    let mut too_wide = Resolution::allow();
    too_wide.pattern = PatternChoice::Suffix("co.uk".into());
    let err = store
        .as_user(puddle_store::UserId::OWNER)
        .resolve_pending(id, &too_wide, Actor::Ui)
        .unwrap_err();
    assert!(matches!(
        err,
        StoreError::Pattern(PatternError::PublicSuffix(_))
    ));
    assert_eq!(store.pending(id).unwrap().state, PendingState::Requested);
    assert_eq!(audit(&store).len(), audit_before);
}

#[test]
fn r04_a_provider_suffix_rule_is_added_and_decides_its_accounts() {
    let (_, store) = fixture();
    add(&store, Some("a"), "*.blob.core.windows.net", Effect::Allow);
    assert!(matches!(
        decide(&store, "a", "myaccount.blob.core.windows.net"),
        Decision::Allow { .. }
    ));
    assert!(matches!(
        decide(&store, "a", "blob.core.windows.net"),
        Decision::Pending(_)
    ));
    assert!(matches!(
        decide(&store, "a", "myaccount.blob.core.windows.net.evil.example"),
        Decision::Pending(_)
    ));
}

#[test]
fn r04_a_provider_suffix_rule_is_refused_outside_one_workspace() {
    let (_, store) = fixture();
    let owner = store.as_user(puddle_store::UserId::OWNER);
    let global = rule(None, "*.blob.core.windows.net", Effect::Allow);
    assert!(matches!(
        owner.add_rule(&global),
        Err(StoreError::Pattern(PatternError::ProviderSuffix(_)))
    ));
    // Moving a workspace rule to every workspace is refused the same way.
    let id = add(&store, Some("a"), "*.blob.core.windows.net", Effect::Allow);
    let edit = RuleEdit {
        scope: Scope::Global,
        pattern: Pattern::parse_provider("*.blob.core.windows.net").unwrap(),
        effect: Effect::Allow,
        expires_at: None,
        precedence: None,
    };
    assert!(matches!(
        store.update_rule(id, &edit, Actor::Cli),
        Err(StoreError::Pattern(PatternError::ProviderSuffix(_)))
    ));
    // Parents of list entries and registry suffixes stay refused for the confirmed form too.
    for bad in ["*.windows.net", "*.com"] {
        assert!(Pattern::parse_provider(bad).is_err(), "{bad}");
    }
}

#[test]
fn r05_another_workspaces_rules_never_apply() {
    let (_, store) = fixture();
    add(&store, Some("b"), "example.com", Effect::Allow);
    let global = add(&store, None, "global.example", Effect::Allow);
    assert!(matches!(
        decide(&store, "a", "example.com"),
        Decision::Pending(_)
    ));
    assert!(matches!(
        decide(&store, "b", "example.com"),
        Decision::Allow { .. }
    ));
    assert_eq!(
        allowed_by(decide(&store, "a", "global.example")),
        Some(global)
    );
}

#[test]
fn r06_most_specific_wins_then_workspace_then_deny() {
    let (_, store) = fixture();
    let global_deny = add(&store, None, ".example.com", Effect::Deny);
    let workspace_allow = add(&store, Some("a"), ".example.com", Effect::Allow);
    let exact_deny = add(&store, Some("a"), "bad.example.com", Effect::Deny);
    let exact_allow = add(&store, Some("a"), "bad.example.com", Effect::Allow);
    assert_eq!(
        allowed_by(decide(&store, "a", "x.example.com")),
        Some(workspace_allow)
    );
    assert_eq!(
        decide(&store, "b", "x.example.com"),
        Decision::Deny {
            rule_id: global_deny,
            pattern: PatternKind::Suffix
        }
    );
    assert_eq!(
        decide(&store, "a", "bad.example.com"),
        Decision::Deny {
            rule_id: exact_deny,
            pattern: PatternKind::Exact
        }
    );
    store.delete_rule(exact_deny, Actor::Cli).unwrap();
    assert_eq!(
        allowed_by(decide(&store, "a", "bad.example.com")),
        Some(exact_allow)
    );
    // A broader workspace allow never overrides a narrower global deny.
    let narrow_deny = add(&store, None, ".api.example.com", Effect::Deny);
    assert_eq!(
        decide(&store, "a", "v1.api.example.com"),
        Decision::Deny {
            rule_id: narrow_deny,
            pattern: PatternKind::Suffix
        }
    );
}

#[test]
fn r07_expired_rule_never_matches_even_before_the_sweeper() {
    let (clock, store) = fixture();
    let mut temp = rule(None, "example.com", Effect::Allow);
    temp.expires_at = Some(T0 + 1000);
    let id = store
        .as_user(puddle_store::UserId::OWNER)
        .add_rule(&temp)
        .unwrap()
        .id;
    clock.set(T0 + 999);
    assert_eq!(allowed_by(decide(&store, "a", "example.com")), Some(id));
    clock.set(T0 + 1000);
    assert!(matches!(
        decide(&store, "a", "example.com"),
        Decision::Pending(_)
    ));
    // The sweeper hasn't run: the rule is still stored.
    assert_eq!(
        store
            .rules_every_user(&puddle_store::testing::all_users())
            .len(),
        1
    );
}

#[test]
fn r07_expiry_in_the_past_is_refused() {
    let (_, store) = fixture();
    let mut stale = rule(None, "example.com", Effect::Allow);
    stale.expires_at = Some(T0);
    assert!(matches!(
        store.as_user(puddle_store::UserId::OWNER).add_rule(&stale),
        Err(StoreError::ExpiryNotInFuture)
    ));
    let id = add(&store, None, "example.com", Effect::Allow);
    assert!(matches!(
        store.set_rule_expiry(id, Some(T0 - 1), Actor::Cli),
        Err(StoreError::ExpiryNotInFuture)
    ));
}

#[test]
fn r08_changes_apply_to_the_next_request_without_restart() {
    let (_, store) = fixture();
    assert!(matches!(
        decide(&store, "a", "example.com"),
        Decision::Pending(_)
    ));
    let id = add(&store, Some("a"), "example.com", Effect::Allow);
    assert_eq!(allowed_by(decide(&store, "a", "example.com")), Some(id));
    let updated = store.set_rule_expiry(id, Some(T0 + 10), Actor::Ui).unwrap();
    assert_eq!(updated.expires_at, Some(T0 + 10));
    store.delete_rule(id, Actor::Ui).unwrap();
    assert!(matches!(
        decide(&store, "a", "example.com"),
        Decision::Pending(PendingOutcome::New(_))
    ));
}

#[test]
fn extending_an_expired_rule_closes_the_requests_it_decides_again() {
    let (clock, store) = fixture();
    let mut short = rule(Some("a"), "example.com", Effect::Allow);
    short.expires_at = Some(T0 + 5);
    let id = store
        .as_user(puddle_store::UserId::OWNER)
        .add_rule(&short)
        .unwrap()
        .id;
    clock.advance(10);
    let waiting = new_pending(decide(&store, "a", "example.com"));
    let other_workspace = new_pending(decide(&store, "b", "example.com"));
    store.set_rule_expiry(id, None, Actor::Ui).unwrap();
    let state = |pending: PendingId| store.pending(pending).unwrap().state;
    assert_eq!(state(waiting), PendingState::Allowed);
    assert_eq!(state(other_workspace), PendingState::Requested);
}

#[test]
fn an_unchanged_expiry_writes_no_record_and_sends_no_event() {
    let (_, store) = fixture();
    let id = add(&store, Some("a"), "example.com", Effect::Allow);
    store.set_rule_expiry(id, None, Actor::Ui).unwrap();
    assert_eq!(audit_of(&store, "rule_updated").len(), 0);
    store.set_rule_expiry(id, Some(T0 + 10), Actor::Ui).unwrap();
    store.set_rule_expiry(id, Some(T0 + 10), Actor::Ui).unwrap();
    assert_eq!(audit_of(&store, "rule_updated").len(), 1);
}

#[test]
fn r08_concurrent_decisions_never_see_half_a_change() {
    // An approve creates a rule and closes rows in one change. A decider racing it sees either
    // the old world (pending, the row still open) or the new one (allowed), never an allow while
    // the row is still open.
    let (_, store) = fixture();
    let store = Arc::new(store);
    let id = new_pending(decide(&store, "a", "example.com"));
    let done = Arc::new(AtomicBool::new(false));
    let deciders: Vec<_> = (0..4)
        .map(|_| {
            let (store, done) = (Arc::clone(&store), Arc::clone(&done));
            std::thread::spawn(move || {
                let mut saw_allow = false;
                while !done.load(Ordering::SeqCst) {
                    match decide(&store, "a", "example.com") {
                        Decision::Allow { .. } => {
                            saw_allow = true;
                            let row = store.pending(id).unwrap();
                            assert_eq!(row.state, PendingState::Allowed);
                        }
                        Decision::Pending(PendingOutcome::Repeat(p)) => {
                            assert!(!saw_allow, "pending after allow");
                            assert_eq!(p, id);
                        }
                        other => panic!("unexpected {other:?}"),
                    }
                }
            })
        })
        .collect();
    store
        .as_user(puddle_store::UserId::OWNER)
        .resolve_pending(id, &Resolution::allow(), Actor::Ui)
        .unwrap();
    assert!(matches!(
        decide(&store, "a", "example.com"),
        Decision::Allow { .. }
    ));
    done.store(true, Ordering::SeqCst);
    for t in deciders {
        t.join().unwrap();
    }
}

#[test]
fn r09_decision_says_how_it_matched() {
    let (_, store) = fixture();
    let suffix = add(&store, None, ".example.com", Effect::Allow);
    let exact = add(&store, None, "bad.example.org", Effect::Deny);
    assert_eq!(
        decide(&store, "a", "x.example.com"),
        Decision::Allow {
            rule_id: suffix,
            pattern: PatternKind::Suffix
        }
    );
    assert_eq!(
        decide(&store, "a", "bad.example.org"),
        Decision::Deny {
            rule_id: exact,
            pattern: PatternKind::Exact
        }
    );
    let id = new_pending(decide(&store, "a", "new.example.net"));
    assert_eq!(
        decide(&store, "a", "new.example.net"),
        Decision::Pending(PendingOutcome::Repeat(id))
    );
}

#[test]
fn policy_trait_is_implemented_by_the_store() {
    let (_, store) = fixture();
    let policy: &dyn Policy = &store;
    let d = policy
        .decide(&req("a", "example.com", 443), SuffixAllows::Count)
        .unwrap();
    assert!(matches!(d, Decision::Pending(PendingOutcome::New(_))));
}

// §3 Pending requests

#[test]
fn r10_unmatched_request_is_recorded_with_first_and_last_seen() {
    let (clock, store) = fixture();
    let id = new_pending(decide(&store, "a", "example.com"));
    clock.advance(5000);
    decide(&store, "a", "example.com");
    let row = store.pending(id).unwrap();
    assert_eq!(
        (row.workspace.as_str(), row.host.to_string(), row.port),
        ("a", "example.com".to_owned(), 443)
    );
    assert_eq!((row.first_seen, row.last_seen), (T0, T0 + 5000));
    assert_eq!(row.state, PendingState::Requested);
    assert_eq!(audit_of(&store, "pending_created").len(), 1);
}

#[test]
fn the_first_program_to_ask_stays_on_the_row_and_in_its_audit_record() {
    let (_, store) = fixture();
    let by = |program: Option<&str>| {
        let request = req("a", "example.com", 443)
            .with_program(program.and_then(puddle_types::Program::sanitise));
        store.decide(&request, SuffixAllows::Count).unwrap()
    };
    let id = new_pending(by(None));
    assert_eq!(store.pending(id).unwrap().program, None);
    // A later attempt fills a missing name, and then nothing replaces it.
    by(Some("pip"));
    by(Some("curl"));
    by(None);
    let row = store.pending(id).unwrap();
    assert_eq!(row.attempts, 4);
    assert_eq!(row.program.map(|p| p.to_string()).as_deref(), Some("pip"));

    // A new row names its first program in the audit record; one with none omits the key.
    let named = new_pending(
        store
            .decide(
                &req("a", "named.example", 443)
                    .with_program(puddle_types::Program::sanitise("node")),
                SuffixAllows::Count,
            )
            .unwrap(),
    );
    let created = audit_of(&store, "pending_created");
    let program_of = |id: PendingId| {
        created
            .iter()
            .find(|r| r["pending"]["id"] == id.get())
            .map(|r| r["pending"]["program"].clone())
    };
    assert_eq!(program_of(named), Some(json!("node")));
    assert_eq!(program_of(id), Some(Value::Null));
}

#[test]
fn r11_repeats_dedupe_onto_the_open_row() {
    let (_, store) = fixture();
    let id = new_pending(decide(&store, "a", "example.com"));
    for _ in 0..3 {
        assert_eq!(
            decide(&store, "a", "example.com"),
            Decision::Pending(PendingOutcome::Repeat(id))
        );
    }
    assert_eq!(store.pending(id).unwrap().attempts, 4);
    // Another port or workspace is another key.
    let other_port = store
        .decide(&req("a", "example.com", 80), SuffixAllows::Count)
        .unwrap();
    assert_ne!(new_pending(other_port), id);
    assert_ne!(new_pending(decide(&store, "b", "example.com")), id);
    assert_eq!(
        store
            .open_pending_every_user(&puddle_store::testing::all_users(), Some(&sb("a")))
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn r11_request_after_the_row_ended_opens_a_new_row() {
    let (clock, store) = fixture();
    let first = new_pending(decide(&store, "a", "example.com"));
    let mut temporary = Resolution::allow();
    temporary.expires_in = Some(Duration::from_secs(60));
    store
        .as_user(puddle_store::UserId::OWNER)
        .resolve_pending(first, &temporary, Actor::Ui)
        .unwrap();
    clock.advance(60_000);
    let second = new_pending(decide(&store, "a", "example.com"));
    assert!(second > first);
}

#[test]
fn r11_undoing_a_decision_deletes_its_rule_and_reopens_the_requests_it_closed() {
    let (clock, store) = fixture();
    let first = new_pending(decide(&store, "a", "one.example.com"));
    clock.advance(1_000);
    let second = new_pending(decide(&store, "a", "two.example.com"));
    decide(&store, "a", "one.example.com");
    let mut wide = Resolution::deny();
    wide.pattern = PatternChoice::Suffix("example.com".into());
    let decided = store
        .as_user(puddle_store::UserId::OWNER)
        .resolve_pending(first, &wide, Actor::Ui)
        .unwrap();
    assert_eq!(decided.also_closed, vec![second]);

    let (rule, reopened) = store.undo_decision(decided.rule.id, Actor::Ui).unwrap();
    assert_eq!(rule.id, decided.rule.id);
    assert_eq!(store.rules(puddle_store::UserId::OWNER).len(), 0);
    // Each comes back as a new row in its old place: same times, same attempt count, open again.
    let mut back: Vec<_> = reopened
        .iter()
        .map(|r| {
            (
                r.host.to_string(),
                r.first_seen,
                r.attempts,
                r.state == PendingState::Requested,
            )
        })
        .collect();
    back.sort();
    assert_eq!(
        back,
        vec![
            ("one.example.com".to_owned(), T0, 2, true),
            ("two.example.com".to_owned(), T0 + 1_000, 1, true),
        ]
    );
    assert!(reopened.iter().all(|r| r.id > second));
    // The closed rows stay as they were (R-12); the host is undecided again.
    assert_eq!(store.pending(first).unwrap().state, PendingState::Denied);
    assert!(matches!(
        decide(&store, "a", "one.example.com"),
        Decision::Pending(PendingOutcome::Repeat(_))
    ));
}

#[test]
fn r11_undoing_does_not_repeat_a_request_that_was_asked_again_meanwhile() {
    let (clock, store) = fixture();
    let first = new_pending(decide(&store, "a", "example.com"));
    let mut temporary = Resolution::allow();
    temporary.expires_in = Some(Duration::from_secs(60));
    let decided = store
        .as_user(puddle_store::UserId::OWNER)
        .resolve_pending(first, &temporary, Actor::Ui)
        .unwrap();
    clock.advance(60_000);
    // The rule lapsed and the workspace asked again, so an open row exists for the host.
    let open = new_pending(decide(&store, "a", "example.com"));
    let (_, reopened) = store.undo_decision(decided.rule.id, Actor::Ui).unwrap();
    assert_eq!(reopened.len(), 0);
    assert_eq!(store.pending(open).unwrap().state, PendingState::Requested);
    assert!(matches!(
        store.undo_decision(decided.rule.id, Actor::Ui),
        Err(StoreError::UnknownRule(_))
    ));
}

#[test]
fn r11_undoing_does_not_reopen_a_request_that_another_rule_decides() {
    let (_, store) = fixture();
    let plain = new_pending(decide(&store, "a", "api.example.com"));
    let local = new_pending(
        store
            .decide(&req("a", "db.corp.example", 5432), SuffixAllows::Ignore)
            .unwrap(),
    );
    let first = store
        .as_user(puddle_store::UserId::OWNER)
        .resolve_pending(plain, &Resolution::allow(), Actor::Ui)
        .unwrap();
    let second = store
        .as_user(puddle_store::UserId::OWNER)
        .resolve_pending(local, &Resolution::allow(), Actor::Ui)
        .unwrap();
    // A wider rule arrives after both rows closed. It decides the plain request again, but a
    // request that needs an exact allow ignores a suffix allow, so it still has to be asked.
    add(&store, None, "*.example.com", Effect::Allow);
    add(&store, None, "*.corp.example", Effect::Allow);

    let (_, reopened) = store.undo_decision(first.rule.id, Actor::Ui).unwrap();
    assert_eq!(reopened.len(), 0);
    let (_, reopened) = store.undo_decision(second.rule.id, Actor::Ui).unwrap();
    assert_eq!(
        reopened
            .iter()
            .map(|r| r.host.to_string())
            .collect::<Vec<_>>(),
        ["db.corp.example"]
    );
    assert!(reopened[0].exact_only);
    assert!(matches!(
        decide(&store, "a", "api.example.com"),
        Decision::Allow { .. }
    ));
}

#[test]
fn r21_undoing_a_global_rule_does_not_reopen_requests_of_a_deleted_workspace() {
    let (_, store) = fixture();
    let gone = new_pending(decide(&store, "a", "example.com"));
    let kept = new_pending(decide(&store, "b", "example.com"));
    let decided = store
        .as_user(puddle_store::UserId::OWNER)
        .resolve_pending(
            gone,
            &Resolution {
                scope: ScopeChoice::Global,
                ..Resolution::allow()
            },
            Actor::Ui,
        )
        .unwrap();
    assert_eq!(decided.also_closed, vec![kept]);
    store.delete_workspace(&sb("a")).unwrap();

    let (_, reopened) = store.undo_decision(decided.rule.id, Actor::Ui).unwrap();
    assert_eq!(
        reopened
            .iter()
            .map(|r| r.workspace.clone())
            .collect::<Vec<_>>(),
        [sb("b")]
    );
    assert_eq!(store.pending(gone).unwrap().state, PendingState::Allowed);
}

#[test]
fn r12_pending_rows_are_immutable_and_ids_never_reused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("puddle.db");
    let clock = Arc::new(ManualClock::new(T0));
    let store = Store::open(&path, clock.clone(), Limits::default()).unwrap();
    own_workspaces(&store);
    let id = new_pending(decide(&store, "a", "example.com"));
    store
        .as_user(puddle_store::UserId::OWNER)
        .resolve_pending(id, &Resolution::deny(), Actor::Cli)
        .unwrap();
    drop(store);

    let conn = rusqlite::Connection::open(&path).unwrap();
    for sql in [
        "UPDATE pending SET host = 'evil.example' WHERE id = 1",
        "UPDATE pending SET workspace_id = 'b' WHERE id = 1",
        "UPDATE pending SET port = 1 WHERE id = 1",
        "UPDATE pending SET first_seen = 0 WHERE id = 1",
        "UPDATE pending SET id = 9 WHERE id = 1",
        "UPDATE pending SET state = 'requested' WHERE id = 1",
        "UPDATE pending SET state = 'allowed' WHERE id = 1",
        "DELETE FROM pending WHERE id = 1",
    ] {
        assert!(conn.execute(sql, []).is_err(), "{sql}");
    }
    drop(conn);

    let store = Store::open(&path, clock, Limits::default()).unwrap();
    let row = store.pending(id).unwrap();
    assert_eq!(
        (row.host.to_string(), row.state),
        ("example.com".to_owned(), PendingState::Denied)
    );
    // Deleted rules' ids aren't reused either.
    let r = store.rules_every_user(&puddle_store::testing::all_users())[0].id;
    store.delete_rule(r, Actor::Cli).unwrap();
    assert!(add(&store, None, "x.example", Effect::Allow) > r);
    let next = new_pending(decide(&store, "a", "other.example"));
    assert!(next > id);
}

#[test]
fn r44_a_workspace_asking_about_many_hosts_is_never_refused_for_the_volume() {
    let (_, store) = fixture();
    // Default limits, one instant: nothing slows or refuses a burst of new hosts.
    for n in 0..300 {
        new_pending(decide(&store, "a", &format!("h{n}.example")));
    }
    new_pending(decide(&store, "b", "h0.example"));
    assert_eq!(
        store
            .open_pending_every_user(&puddle_store::testing::all_users(), Some(&sb("a")))
            .unwrap()
            .len(),
        300
    );
    assert_eq!(audit_of(&store, "pending_suppressed"), Vec::<Value>::new());
}

#[test]
fn r45_open_rows_are_capped_without_refusing_and_room_lists_the_next_request() {
    let limits = Limits {
        max_open_rows: 2,
        ..Limits::default()
    };
    let (_, store) = fixture_with(limits);
    let first = new_pending(decide(&store, "a", "one.example"));
    new_pending(decide(&store, "a", "two.example"));
    // Past the cap a new host gets no row, and the answer is still "waiting", never a deny.
    for host in ["three.example", "four.example"] {
        assert_eq!(
            decide(&store, "a", host),
            Decision::Pending(PendingOutcome::Unlisted)
        );
    }
    assert_eq!(
        store
            .open_pending_every_user(&puddle_store::testing::all_users(), Some(&sb("a")))
            .unwrap()
            .len(),
        2
    );
    // Another workspace has its own room.
    new_pending(decide(&store, "b", "three.example"));
    // A repeat of a listed row costs nothing at the cap.
    for _ in 0..200 {
        assert_eq!(
            decide(&store, "a", "one.example"),
            Decision::Pending(PendingOutcome::Repeat(first))
        );
    }
    // Making room lists the next request that asks.
    store
        .as_user(puddle_store::UserId::OWNER)
        .resolve_pending(first, &Resolution::deny(), Actor::Ui)
        .unwrap();
    new_pending(decide(&store, "a", "three.example"));
    assert_eq!(
        decide(&store, "a", "four.example"),
        Decision::Pending(PendingOutcome::Unlisted)
    );
    assert_eq!(audit_of(&store, "pending_suppressed"), Vec::<Value>::new());
}

#[test]
fn r45_a_hundred_thousand_new_hosts_keep_the_store_bounded_and_the_inbox_fast() {
    let (_, store) = fixture();
    let real = new_pending(decide(&store, "a", "registry.example"));
    let mut listed = 1;
    for n in 0..100_000 {
        match decide(&store, "a", &format!("n{n}.flood.example")) {
            Decision::Pending(PendingOutcome::New(_)) => listed += 1,
            Decision::Pending(PendingOutcome::Unlisted) => {}
            other => panic!("a host asked about for the first time got {other:?}"),
        }
    }
    let cap = usize::try_from(Limits::default().max_open_rows).unwrap();
    assert_eq!(listed, cap);
    let all = puddle_store::testing::all_users();
    let rows = store.open_pending_every_user(&all, Some(&sb("a"))).unwrap();
    let groups = store.inbox_every_user(&all).unwrap();
    // The bar is on the work the read does, counted in SQLite's virtual-machine steps, which no
    // other process on the machine changes. It catches a per-row rescan of the open rows (a
    // correlated lookup per row multiplies the steps by the row count).
    let steps = u64::try_from(store.open_pending_steps(&all, Some(&sb("a"))).unwrap()).unwrap();
    eprintln!("inbox over the capped open rows: {steps} steps");
    // Every row returned took at least one step, so a count that does not cover them is no count.
    assert!(
        steps > rows.len() as u64,
        "{} rows in {steps} steps",
        rows.len()
    );
    assert!(
        steps < 50 * cap as u64,
        "the inbox read took {steps} steps over {cap} rows"
    );
    assert_eq!(rows.len(), cap);
    assert_eq!(groups.iter().map(|g| g.rows.len()).sum::<usize>(), cap);
    // The request that was there first is still waiting and still answerable.
    assert_eq!(store.pending(real).unwrap().state, PendingState::Requested);
    store
        .as_user(puddle_store::UserId::OWNER)
        .resolve_pending(real, &Resolution::allow(), Actor::Ui)
        .unwrap();
    assert_eq!(audit_of(&store, "pending_suppressed"), Vec::<Value>::new());
}

#[test]
fn r14_suffix_allow_is_no_match_when_an_exact_allow_is_required() {
    let (_, store) = fixture();
    let suffix = add(&store, None, ".corp.example", Effect::Allow);
    let deny = add(&store, None, ".secret.corp.example", Effect::Deny);
    let first = decide(&store, "a", "db.corp.example");
    assert_eq!(
        first,
        Decision::Allow {
            rule_id: suffix,
            pattern: PatternKind::Suffix
        }
    );
    // The proxy resolved it to a local address: suffix allows don't count.
    let local = req("a", "db.corp.example", 5432);
    let id = new_pending(store.decide(&local, SuffixAllows::Ignore).unwrap());
    assert_eq!(
        store.pending(id).unwrap().host.to_string(),
        "db.corp.example"
    );
    // Suffix denies still count.
    assert_eq!(
        store
            .decide(&req("a", "x.secret.corp.example", 1), SuffixAllows::Ignore)
            .unwrap(),
        Decision::Deny {
            rule_id: deny,
            pattern: PatternKind::Suffix
        }
    );
    let decided = store
        .as_user(puddle_store::UserId::OWNER)
        .resolve_pending(id, &Resolution::allow(), Actor::Ui)
        .unwrap();
    assert_eq!(
        store.decide(&local, SuffixAllows::Ignore).unwrap(),
        Decision::Allow {
            rule_id: decided.rule.id,
            pattern: PatternKind::Exact
        }
    );
}

#[test]
fn r14_a_row_that_needs_an_exact_allow_is_never_closed_by_a_suffix_allow() {
    let (_, store) = fixture();
    let local = req("a", "db.corp.example", 5432);
    let row = new_pending(store.decide(&local, SuffixAllows::Ignore).unwrap());
    // A suffix approval of another row, a new suffix allow and one switched back on: none of
    // them admits the local address, so none closes the row (R-16 closes only what the rule
    // now decides).
    let other = new_pending(decide(&store, "a", "web.corp.example"));
    store
        .as_user(puddle_store::UserId::OWNER)
        .resolve_pending(
            other,
            &Resolution {
                pattern: PatternChoice::Suffix(".corp.example".into()),
                ..Resolution::allow()
            },
            Actor::Ui,
        )
        .unwrap();
    assert_eq!(store.pending(row).unwrap().state, PendingState::Requested);
    let row_c = new_pending(
        store
            .decide(&req("c", "db.corp.example", 5432), SuffixAllows::Ignore)
            .unwrap(),
    );
    let suffix = add(&store, None, ".corp.example", Effect::Allow);
    assert_eq!(store.pending(row_c).unwrap().state, PendingState::Requested);
    store.set_rule_enabled(suffix, false, Actor::Ui).unwrap();
    store.set_rule_enabled(suffix, true, Actor::Ui).unwrap();
    assert_eq!(store.pending(row_c).unwrap().state, PendingState::Requested);
    assert_eq!(store.pending(row).unwrap().state, PendingState::Requested);
    assert!(
        audit_of(&store, "pending_decided")
            .iter()
            .all(|r| r["pending"]["id"] != row.get()),
        "{:?}",
        audit_of(&store, "pending_decided")
    );
    // The next try of the tool finds the same row, not a new one.
    assert_eq!(
        store.decide(&local, SuffixAllows::Ignore).unwrap(),
        Decision::Pending(PendingOutcome::Repeat(row))
    );
    // A suffix deny counts for it, and so does an exact allow of the name.
    let row_b = new_pending(
        store
            .decide(&req("b", "x.corp.example", 22), SuffixAllows::Ignore)
            .unwrap(),
    );
    let deny = add(&store, Some("b"), ".corp.example", Effect::Deny);
    let closed = store.pending(row_b).unwrap();
    assert_eq!(
        (closed.state, closed.rule_id),
        (PendingState::Denied, Some(deny))
    );
    let exact = add(&store, None, "db.corp.example", Effect::Allow);
    let closed = store.pending(row).unwrap();
    assert_eq!(
        (closed.state, closed.rule_id),
        (PendingState::Allowed, Some(exact))
    );
}

#[test]
fn r16_approving_a_row_that_needs_an_exact_allow_with_a_suffix_or_a_set_is_refused() {
    let (_, store) = fixture();
    let local = req("a", "db.corp.example", 5432);
    let id = new_pending(store.decide(&local, SuffixAllows::Ignore).unwrap());
    assert!(store.pending(id).unwrap().exact_only);
    let suffix = Resolution {
        pattern: PatternChoice::Suffix(".corp.example".into()),
        ..Resolution::allow()
    };
    assert!(matches!(
        store.as_user(puddle_store::UserId::OWNER).resolve_pending(id, &suffix, Actor::Ui),
        Err(StoreError::ExactAllowOnly(refused)) if refused == id
    ));
    let into_set = Resolution {
        scope: ScopeChoice::Set(UserSetId::from_stored(1)),
        ..Resolution::allow()
    };
    assert!(matches!(
        store
            .as_user(puddle_store::UserId::OWNER)
            .resolve_pending(id, &into_set, Actor::Ui),
        Err(StoreError::ExactAllowOnly(_))
    ));
    // Nothing changed: the row is open and no rule exists.
    assert_eq!(store.pending(id).unwrap().state, PendingState::Requested);
    assert_eq!(store.rules(puddle_store::UserId::OWNER).len(), 0);
    // A suffix deny and an exact allow still work.
    let deny = Resolution {
        pattern: PatternChoice::Suffix(".corp.example".into()),
        ..Resolution::deny()
    };
    store
        .as_user(puddle_store::UserId::OWNER)
        .resolve_pending(id, &deny, Actor::Ui)
        .unwrap();
    let other = new_pending(
        store
            .decide(&req("a", "x.third.example", 22), SuffixAllows::Ignore)
            .unwrap(),
    );
    store
        .as_user(puddle_store::UserId::OWNER)
        .resolve_pending(other, &Resolution::allow(), Actor::Ui)
        .unwrap();
    assert_eq!(store.pending(other).unwrap().state, PendingState::Allowed);
    // A row first seen as public is not exact-only and takes a suffix.
    let public = new_pending(decide(&store, "a", "web.other.example"));
    assert!(!store.pending(public).unwrap().exact_only);
    store
        .as_user(puddle_store::UserId::OWNER)
        .resolve_pending(
            public,
            &Resolution {
                pattern: PatternChoice::Suffix(".other.example".into()),
                ..Resolution::allow()
            },
            Actor::Ui,
        )
        .unwrap();
}

#[test]
fn r14_a_row_once_asked_for_an_exact_allow_keeps_needing_one() {
    let (_, store) = fixture();
    // First seen as a public address, then the name resolved to a local one: the row now
    // needs an exact allow, whatever the first try said.
    let row = new_pending(decide(&store, "a", "db.corp.example"));
    assert_eq!(
        store
            .decide(&req("a", "db.corp.example", 443), SuffixAllows::Ignore)
            .unwrap(),
        Decision::Pending(PendingOutcome::Repeat(row))
    );
    add(&store, None, ".corp.example", Effect::Allow);
    assert_eq!(store.pending(row).unwrap().state, PendingState::Requested);
}

#[test]
fn r14_lookup_finds_an_exact_ip_rule_and_never_writes_a_pending_row() {
    let (clock, store) = fixture();
    let ip = add(&store, Some("a"), "192.168.1.20", Effect::Allow);
    let deny = add(&store, None, "192.168.1.21", Effect::Deny);
    let expiring = store
        .as_user(puddle_store::UserId::OWNER)
        .add_rule(&NewRule {
            expires_at: Some(T0 + DAY),
            ..rule(None, "192.168.1.22", Effect::Allow)
        })
        .unwrap()
        .id;
    let lookup = |workspace: &str, host: &str| {
        Policy::lookup(&store, &req(workspace, host, 443), SuffixAllows::Ignore).unwrap()
    };
    assert_eq!(
        lookup("a", "192.168.1.20"),
        Some(Decision::Allow {
            rule_id: ip,
            pattern: PatternKind::Exact
        })
    );
    assert_eq!(
        lookup("a", "192.168.1.21"),
        Some(Decision::Deny {
            rule_id: deny,
            pattern: PatternKind::Exact
        })
    );
    assert_eq!(
        lookup("a", "192.168.1.22"),
        Some(Decision::Allow {
            rule_id: expiring,
            pattern: PatternKind::Exact
        })
    );
    // Another workspace's rule, an unlisted neighbour and an expired rule: no match, no row.
    assert_eq!(lookup("b", "192.168.1.20"), None);
    assert_eq!(lookup("a", "192.168.1.23"), None);
    clock.advance(DAY);
    assert_eq!(lookup("a", "192.168.1.22"), None);
    assert_eq!(
        store
            .open_pending_every_user(&puddle_store::testing::all_users(), None)
            .unwrap()
            .len(),
        0
    );
}

#[test]
fn r15_approve_defaults_to_this_workspace_exact_host_permanent() {
    let (_, store) = fixture();
    let id = new_pending(decide(&store, "a", "api.example.com"));
    let decided = store
        .as_user(puddle_store::UserId::OWNER)
        .resolve_pending(id, &Resolution::allow(), Actor::Ui)
        .unwrap();
    let rule = decided.rule;
    assert_eq!(rule.scope, Scope::Workspace(sb("a")));
    assert_eq!(rule.pattern.to_string(), "api.example.com");
    assert_eq!(rule.effect, Effect::Allow);
    assert_eq!(rule.expires_at, None);
    assert_eq!(rule.source_pending_id, Some(id));
    assert_eq!(rule.created_by, Actor::Ui);
    // Not widened: siblings, the apex and other workspaces are still unknown.
    for (workspace, host) in [
        ("a", "v2.api.example.com"),
        ("a", "example.com"),
        ("b", "api.example.com"),
    ] {
        assert!(matches!(
            decide(&store, workspace, host),
            Decision::Pending(_)
        ));
    }
}

#[test]
fn r15_all_four_choices_are_honoured() {
    let (clock, store) = fixture();
    let id = new_pending(decide(&store, "a", "x.api.example.com"));
    let resolution = Resolution {
        effect: Effect::Deny,
        scope: ScopeChoice::Global,
        pattern: PatternChoice::Suffix("*.example.com".into()),
        expires_in: Some(Duration::from_secs(3600)),
    };
    let decided = store
        .as_user(puddle_store::UserId::OWNER)
        .resolve_pending(id, &resolution, Actor::Api)
        .unwrap();
    assert_eq!(decided.row.state, PendingState::Denied);
    assert_eq!(decided.rule.scope, Scope::Global);
    assert_eq!(decided.rule.pattern.to_string(), ".example.com");
    assert_eq!(decided.rule.expires_at, Some(T0 + 3_600_000));
    assert!(matches!(
        decide(&store, "b", "y.example.com"),
        Decision::Deny { .. }
    ));
    clock.advance(3_600_000);
    assert!(matches!(
        decide(&store, "b", "y.example.com"),
        Decision::Pending(_)
    ));
}

#[test]
fn r15_invalid_choices_are_refused() {
    let (_, store) = fixture();
    let id = new_pending(decide(&store, "a", "x.example.com"));
    let ip = new_pending(decide(&store, "a", "10.0.0.1"));
    let mut other = Resolution::allow();
    other.pattern = PatternChoice::Suffix("other.com".into());
    assert!(matches!(
        store
            .as_user(puddle_store::UserId::OWNER)
            .resolve_pending(id, &other, Actor::Ui),
        Err(StoreError::Pattern(PatternError::NotASuffixOf { .. }))
    ));
    let mut wide = Resolution::allow();
    wide.pattern = PatternChoice::Suffix("example.com".into());
    assert!(matches!(
        store
            .as_user(puddle_store::UserId::OWNER)
            .resolve_pending(ip, &wide, Actor::Ui),
        Err(StoreError::Pattern(PatternError::SuffixOfIp))
    ));
    let mut zero = Resolution::allow();
    zero.expires_in = Some(Duration::ZERO);
    assert!(matches!(
        store
            .as_user(puddle_store::UserId::OWNER)
            .resolve_pending(id, &zero, Actor::Ui),
        Err(StoreError::ExpiryNotInFuture)
    ));
    assert!(matches!(
        store.as_user(puddle_store::UserId::OWNER).resolve_pending(
            id,
            &Resolution::allow(),
            Actor::System
        ),
        Err(StoreError::SystemActor)
    ));
    let mut system_rule = rule(None, "example.com", Effect::Allow);
    system_rule.created_by = Actor::System;
    assert!(matches!(
        store
            .as_user(puddle_store::UserId::OWNER)
            .add_rule(&system_rule),
        Err(StoreError::SystemActor)
    ));
    assert!(matches!(
        store.set_rule_expiry(RuleId::from_stored(1), None, Actor::System),
        Err(StoreError::SystemActor)
    ));
    assert_eq!(
        store.rules_every_user(&puddle_store::testing::all_users()),
        vec![]
    );
}

#[test]
fn r16_a_decision_closes_every_other_row_the_rule_decides() {
    let (_, store) = fixture();
    let target = new_pending(decide(&store, "a", "x.example.com"));
    let same_workspace = new_pending(decide(&store, "a", "y.example.com"));
    let other_workspace = new_pending(decide(&store, "b", "z.example.com"));
    let apex = new_pending(decide(&store, "a", "example.com"));
    let unrelated = new_pending(decide(&store, "a", "example.org"));

    let mut workspace_suffix = Resolution::allow();
    workspace_suffix.pattern = PatternChoice::Suffix("example.com".into());
    let decided = store
        .as_user(puddle_store::UserId::OWNER)
        .resolve_pending(target, &workspace_suffix, Actor::Ui)
        .unwrap();
    assert_eq!(decided.also_closed, vec![same_workspace]);
    let closed = store.pending(same_workspace).unwrap();
    assert_eq!(closed.state, PendingState::Allowed);
    assert_eq!(closed.rule_id, Some(decided.rule.id));
    assert_eq!(closed.decided_by, Some(Actor::Ui));
    for open in [other_workspace, apex, unrelated] {
        assert_eq!(store.pending(open).unwrap().state, PendingState::Requested);
    }

    // A global rule closes the rows it decides in every workspace.
    let c_row = new_pending(decide(&store, "c", "v.example.com"));
    let id = new_pending(decide(&store, "b", "q.example.com"));
    let mut global_deny = Resolution::deny();
    global_deny.scope = ScopeChoice::Global;
    global_deny.pattern = PatternChoice::Suffix("example.com".into());
    let decided = store
        .as_user(puddle_store::UserId::OWNER)
        .resolve_pending(id, &global_deny, Actor::Ui)
        .unwrap();
    let closed: HashSet<_> = decided.also_closed.into_iter().collect();
    assert_eq!(closed, HashSet::from([other_workspace, c_row]));
    assert_eq!(
        store.pending(other_workspace).unwrap().state,
        PendingState::Denied
    );
    assert_eq!(audit_of(&store, "pending_decided").len(), 5);
}

#[test]
fn r65_a_rule_that_is_off_decides_nothing_and_switching_it_on_closes_what_it_decides() {
    let (_, store) = fixture();
    let id = add(&store, Some("a"), "example.com", Effect::Allow);
    store.set_rule_enabled(id, false, Actor::Ui).unwrap();
    let waiting = new_pending(decide(&store, "a", "example.com"));
    assert_eq!(
        store.rules(puddle_store::UserId::OWNER)[0]
            .pattern
            .to_string(),
        "example.com",
        "an off rule keeps its row"
    );
    // On again: the waiting request closes as allowed by that rule.
    store.set_rule_enabled(id, true, Actor::Ui).unwrap();
    let row = store.pending(waiting).unwrap();
    assert_eq!((row.state, row.rule_id), (PendingState::Allowed, Some(id)));
    assert_eq!(allowed_by(decide(&store, "a", "example.com")), Some(id));
    // Off again: the next request waits.
    store.set_rule_enabled(id, false, Actor::Ui).unwrap();
    assert!(matches!(
        decide(&store, "a", "example.com"),
        Decision::Pending(_)
    ));
}

#[test]
fn r65_an_off_rule_lets_the_next_best_rule_decide() {
    let (_, store) = fixture();
    let exact = add(&store, Some("a"), "api.example.com", Effect::Deny);
    let wide = add(&store, None, "*.example.com", Effect::Allow);
    assert!(matches!(
        decide(&store, "a", "api.example.com"),
        Decision::Deny { .. }
    ));
    store.set_rule_enabled(exact, false, Actor::Api).unwrap();
    assert_eq!(
        allowed_by(decide(&store, "a", "api.example.com")),
        Some(wide)
    );
}

#[test]
fn r65_switching_is_recorded_once_per_change_and_refuses_the_system_actor() {
    let (_, store) = fixture();
    let id = add(&store, Some("a"), "example.com", Effect::Allow);
    assert!(matches!(
        store.set_rule_enabled(id, false, Actor::System),
        Err(StoreError::SystemActor)
    ));
    assert!(matches!(
        store.set_rule_enabled(RuleId::from_stored(999), false, Actor::Ui),
        Err(StoreError::UnknownRule(id)) if id == RuleId::from_stored(999)
    ));
    store.set_rule_enabled(id, false, Actor::Ui).unwrap();
    store.set_rule_enabled(id, false, Actor::Ui).unwrap();
    store.set_rule_enabled(id, true, Actor::Cli).unwrap();
    let switched = audit_of(&store, "rule_switched");
    assert_eq!(
        switched.len(),
        2,
        "a switch to the state it has writes nothing"
    );
    assert_eq!(switched[0]["kind"], "rule");
    assert_eq!(switched[0]["id"], id.get());
    assert_eq!(switched[0]["pattern"], "example.com");
    assert_eq!(switched[0]["workspace_id"], "a");
    assert_eq!(switched[0]["enabled"], false);
    assert_eq!(switched[0]["actor"], "ui");
    assert_eq!(switched[1]["enabled"], true);
    assert_eq!(switched[1]["actor"], "cli");
}

#[test]
fn r16_adding_a_rule_directly_closes_the_rows_it_decides() {
    let (_, store) = fixture();
    let row = new_pending(decide(&store, "a", "example.com"));
    let id = add(&store, None, "example.com", Effect::Allow);
    let closed = store.pending(row).unwrap();
    assert_eq!(
        (closed.state, closed.rule_id),
        (PendingState::Allowed, Some(id))
    );
}

#[test]
fn r17_stale_ids_are_refused_and_nothing_changes() {
    let (_, store) = fixture();
    let id = new_pending(decide(&store, "a", "example.com"));
    store
        .as_user(puddle_store::UserId::OWNER)
        .resolve_pending(id, &Resolution::allow(), Actor::Cli)
        .unwrap();
    let before = (
        store.rules_every_user(&puddle_store::testing::all_users()),
        audit(&store).len(),
    );
    let err = store
        .as_user(puddle_store::UserId::OWNER)
        .resolve_pending(id, &Resolution::deny(), Actor::Cli)
        .unwrap_err();
    assert!(matches!(
        err,
        StoreError::PendingNotOpen {
            state: PendingState::Allowed,
            ..
        }
    ));
    assert!(err.to_string().contains("already allowed"), "{err}");
    let err = store
        .as_user(puddle_store::UserId::OWNER)
        .resolve_pending(
            PendingId::from_stored(999),
            &Resolution::allow(),
            Actor::Cli,
        )
        .unwrap_err();
    assert!(matches!(err, StoreError::UnknownPending(id) if id == PendingId::from_stored(999)));
    assert_eq!(
        (
            store.rules_every_user(&puddle_store::testing::all_users()),
            audit(&store).len()
        ),
        before
    );
    assert!(matches!(
        store.delete_rule(RuleId::from_stored(999), Actor::Cli),
        Err(StoreError::UnknownRule(id)) if id == RuleId::from_stored(999)
    ));
}

#[test]
fn r17_success_echoes_exactly_what_was_approved() {
    let (_, store) = fixture();
    let id = new_pending(
        store
            .decide(&req("a", "api.example.com", 8443), SuffixAllows::Count)
            .unwrap(),
    );
    let decided = store
        .as_user(puddle_store::UserId::OWNER)
        .resolve_pending(id, &Resolution::allow(), Actor::Cli)
        .unwrap();
    assert_eq!(
        (
            decided.row.workspace.as_str(),
            decided.row.host.to_string(),
            decided.row.port
        ),
        ("a", "api.example.com".to_owned(), 8443)
    );
    assert_eq!(decided.row.state, PendingState::Allowed);
    assert_eq!(decided.row.rule_id, Some(decided.rule.id));
}

#[test]
fn r18_inbox_groups_by_registrable_domain() {
    let (clock, store) = fixture();
    for host in [
        "a.example.co.uk",
        "b.example.co.uk",
        "example.org",
        "10.0.0.1",
    ] {
        decide(&store, "a", host);
        clock.advance(1);
    }
    decide(&store, "b", "c.example.co.uk");
    let groups = store
        .inbox_every_user(&puddle_store::testing::all_users())
        .unwrap();
    let summary: Vec<_> = groups
        .iter()
        .map(|g| (g.registrable_domain.as_str(), g.rows.len()))
        .collect();
    assert_eq!(
        summary,
        [("example.co.uk", 3), ("10.0.0.1", 1), ("example.org", 1)]
    );
    // Most recent row first within a group.
    assert_eq!(groups[0].rows[0].workspace.as_str(), "b");
}

// §4 Sweeper

#[test]
fn r19_sweeper_deletes_expired_rules_and_records_them_whole() {
    let (clock, store) = fixture();
    let mut temp = rule(Some("a"), ".example.com", Effect::Allow);
    temp.expires_at = Some(T0 + 10);
    let id = store
        .as_user(puddle_store::UserId::OWNER)
        .add_rule(&temp)
        .unwrap()
        .id;
    let keep = add(&store, None, "example.org", Effect::Allow);
    assert_eq!(store.sweep().unwrap().rules_expired, 0);
    clock.advance(10);
    let report = store.sweep().unwrap();
    assert_eq!(report.rules_expired, 1);
    let ids: Vec<_> = store
        .rules_every_user(&puddle_store::testing::all_users())
        .iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(ids, [keep]);
    let records = audit_of(&store, "rule_expired");
    assert_eq!(records.len(), 1);
    let r = &records[0]["rule"];
    assert_eq!(r["id"], id.get());
    assert_eq!(r["pattern"], ".example.com");
    assert_eq!(r["workspace_id"], "a");
    assert_eq!(r["expires_at"], T0 + 10);
}

#[test]
fn r46_open_rows_never_expire_by_age() {
    let (clock, store) = fixture();
    let old = new_pending(decide(&store, "a", "old.example"));
    clock.advance(400 * DAY);
    store.sweep().unwrap();
    assert_eq!(store.pending(old).unwrap().state, PendingState::Requested);
    assert_eq!(audit_of(&store, "pending_expired"), Vec::<Value>::new());
    // It still repeats onto the same row and can still be approved.
    assert_eq!(
        decide(&store, "a", "old.example"),
        Decision::Pending(PendingOutcome::Repeat(old))
    );
    store
        .as_user(puddle_store::UserId::OWNER)
        .resolve_pending(old, &Resolution::allow(), Actor::Ui)
        .unwrap();
}

#[test]
fn r21_workspace_deletion_removes_its_rules_and_expires_its_rows() {
    let (_, store) = fixture();
    add(&store, Some("a"), "example.com", Effect::Allow);
    add(&store, Some("a"), ".example.org", Effect::Deny);
    let global = add(&store, None, "example.net", Effect::Allow);
    let b_rule = add(&store, Some("b"), "example.com", Effect::Allow);
    let a_row = new_pending(decide(&store, "a", "x.example"));
    let b_row = new_pending(decide(&store, "b", "x.example"));
    let deletion = store.delete_workspace(&sb("a")).unwrap();
    assert_eq!((deletion.rules_deleted, deletion.pending_expired), (2, 1));
    let ids: Vec<_> = store
        .rules_every_user(&puddle_store::testing::all_users())
        .iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(ids, [global, b_rule]);
    assert_eq!(store.pending(a_row).unwrap().state, PendingState::Expired);
    assert_eq!(store.pending(b_row).unwrap().state, PendingState::Requested);
    let deleted = audit_of(&store, "rule_deleted");
    assert_eq!(deleted.len(), 2);
    assert!(
        deleted
            .iter()
            .all(|r| r["reason"] == "workspace_deleted" && r["actor"] == "system")
    );
    assert_eq!(
        audit_of(&store, "pending_expired")[0]["reason"],
        "workspace_deleted"
    );
}

#[test]
fn r22_sweeper_deletes_audit_records_older_than_the_retention_and_nothing_else() {
    let (clock, store) = fixture();
    store.set_audit_retention_days(30).unwrap();
    for n in 0..20 {
        clock.advance(1);
        decide(&store, "a", &format!("old{n}.example"));
    }
    let old = audit(&store).len();
    clock.advance(31 * DAY);
    for n in 0..20 {
        clock.advance(1);
        decide(&store, "a", &format!("new{n}.example"));
    }
    let report = store.sweep().unwrap();
    assert_eq!(report.audit_records_pruned, old as u64);
    let lines = audit(&store);
    let trimmed = lines.last().unwrap();
    assert_eq!(trimmed["type"], "audit_trimmed");
    assert_eq!(trimmed["deleted_records"], report.audit_records_pruned);
    let cutoff = T0 + 31 * DAY + 40 - 30 * DAY;
    // Every record left is newer than the cutoff, and the oldest of them is the kept one.
    assert!(lines.iter().all(|l| l["ts"].as_u64().unwrap() >= cutoff));
    assert_eq!(trimmed["oldest_ts_kept"], lines[0]["ts"]);
    assert_eq!(store.sweep().unwrap().audit_records_pruned, 0);
}

#[tokio::test]
async fn sweeper_task_sweeps_at_start_and_shuts_down() {
    let (clock, store) = fixture();
    let mut temp = rule(None, "example.com", Effect::Allow);
    temp.expires_at = Some(T0 + 1);
    store
        .as_user(puddle_store::UserId::OWNER)
        .add_rule(&temp)
        .unwrap();
    clock.advance(1);
    let store = Arc::new(store);
    let sweeper = Sweeper::spawn(Arc::clone(&store), Duration::from_secs(3600));
    eventually(
        "sweeper didn't run its first pass",
        Duration::from_secs(10),
        || {
            store
                .rules_every_user(&puddle_store::testing::all_users())
                .is_empty()
        },
    )
    .await;
    sweeper.shutdown().await;
}

// §5 Audit

#[test]
fn r23_every_stored_line_is_tagged_json_with_nulls_written() {
    let (_, store) = fixture();
    let id = new_pending(decide(&store, "a", "example.com"));
    store
        .as_user(puddle_store::UserId::OWNER)
        .resolve_pending(id, &Resolution::allow(), Actor::Ui)
        .unwrap();
    for (_, line) in store.audit_lines(0, 1000).unwrap() {
        let value: Value = serde_json::from_str(&line).unwrap();
        assert!(value["type"].is_string());
        assert!(value["ts"].is_u64());
        let back: AuditRecord = serde_json::from_str(&line).unwrap();
        assert_eq!(back.to_line().unwrap(), line);
    }
    let created = &audit_of(&store, "rule_created")[0]["rule"];
    assert!(created.get("expires_at").unwrap().is_null());
}

#[test]
fn r24_the_store_writes_each_record_type_it_owns() {
    let (clock, store) = fixture();
    store.set_audit_retention_days(7).unwrap();
    let a = new_pending(decide(&store, "a", "a.example"));
    new_pending(decide(&store, "a", "b.example"));
    let decided = store
        .as_user(puddle_store::UserId::OWNER)
        .resolve_pending(a, &Resolution::allow(), Actor::Ui)
        .unwrap();
    store
        .set_rule_expiry(decided.rule.id, Some(T0 + 5), Actor::Ui)
        .unwrap();
    let other = add(&store, None, "d.example", Effect::Deny);
    store.delete_rule(other, Actor::Cli).unwrap();
    store.record_connection(&connection("a")).unwrap();
    clock.advance(8 * DAY);
    let kinds: HashSet<String> = audit(&store)
        .iter()
        .map(|v| v["type"].as_str().unwrap().to_owned())
        .collect();
    store.sweep().unwrap();
    let mut all = kinds;
    all.extend(
        audit(&store)
            .iter()
            .map(|v| v["type"].as_str().unwrap().to_owned()),
    );
    for kind in [
        "connection",
        "pending_created",
        "pending_decided",
        "rule_created",
        "rule_updated",
        "rule_deleted",
        "audit_trimmed",
    ] {
        assert!(all.contains(kind), "{kind} missing from {all:?}");
    }
}

fn connection(workspace: &str) -> ConnectionEvent {
    let request = EgressRequest::new(
        sb(workspace),
        Host::parse_normalised("api.example.com").unwrap(),
        443,
    );
    let mut event =
        ConnectionEvent::new(&request, ConnectionDecision::Allow, ConnectionReason::Rule);
    event.resolved_ip = Some("93.184.216.34".parse().unwrap());
    event.rule_id = Some(RuleId::from_stored(1));
    event.binding_id = Some("gh".into());
    event.injected = true;
    event.http = Some(HttpRequestLine::new("GET", "/repos"));
    event.bytes_up = 1;
    event.bytes_down = 2;
    event
}

/// A request nobody has answered: no rule matched, the proxy wrote its `connection` record.
fn waiting_connection(workspace: &str, host: &str) -> ConnectionEvent {
    let request = EgressRequest::new(sb(workspace), Host::parse_normalised(host).unwrap(), 443);
    ConnectionEvent::new(
        &request,
        ConnectionDecision::Pending,
        ConnectionReason::NoRule,
    )
}

#[test]
fn r26_a_flood_of_waiting_requests_cannot_push_real_history_out_of_the_audit() {
    const CAP: u64 = 5000;
    let (clock, store) = fixture();
    // Real history written before the flood: a rule, an allowed connection, an answered request.
    let rule = add(&store, Some("a"), "real.example", Effect::Allow);
    store.record_connection(&connection("a")).unwrap();
    let answered = new_pending(decide(&store, "a", "answered.example"));
    store
        .as_user(puddle_store::UserId::OWNER)
        .resolve_pending(answered, &Resolution::deny(), Actor::Ui)
        .unwrap();
    let before = audit(&store).len();
    // 100 000 requests for new names, at the connection record limit (200 a second), with the
    // sweeper's minute passing now and then.
    for n in 0..100_000_u32 {
        let host = format!("n{n}.flood.example");
        decide(&store, "a", &host);
        store
            .record_connection(&waiting_connection("a", &host))
            .unwrap();
        if n % 200 == 199 {
            clock.advance(1000);
        }
        if n % 12_000 == 11_999 {
            store.sweep().unwrap();
        }
    }
    store.sweep().unwrap();
    let waiting = |records: &[Value]| {
        records
            .iter()
            .filter(|r| r["type"] == "connection" && r["decision"] == "pending")
            .count()
    };
    let records = audit(&store);
    assert_eq!(waiting(&records), usize::try_from(CAP).unwrap());
    // What is kept is the newest.
    assert!(
        records
            .iter()
            .any(|r| r["host"] == "n99999.flood.example" && r["type"] == "connection")
    );
    // The merged ones are counted, so nothing is silently lost.
    let merged: u64 = records
        .iter()
        .filter(|r| r["reason"] == "merged")
        .map(|r| r["count"].as_u64().unwrap())
        .sum();
    assert!(merged > 0 && merged + CAP <= 100_000, "{merged}");
    assert!(
        records
            .iter()
            .filter(|r| r["reason"] == "merged")
            .all(|r| r["workspace_id"] == "a" && r["host"].is_null() && r["decision"].is_null())
    );
    // Real history is all still there, and the audit holds a few MB, far under its cap.
    assert!(
        audit_of(&store, "rule_created")
            .iter()
            .any(|r| r["rule"]["id"] == rule.get())
    );
    assert_eq!(audit_of(&store, "pending_decided").len(), 1);
    assert!(
        records
            .iter()
            .any(|r| r["type"] == "connection" && r["reason"] == "rule")
    );
    assert!(records.len() > before);
    assert!(store.audit_bytes().unwrap() < 8 * 1024 * 1024);
    // A second sweep has nothing more to merge.
    assert_eq!(store.sweep().unwrap().waiting_records_merged, 0);
}

#[test]
fn r26_waiting_records_are_capped_per_workspace() {
    let (_, store) = fixture_with(Limits {
        max_waiting_connection_records: 3,
        ..Limits::default()
    });
    for n in 0..5 {
        store
            .record_connection(&waiting_connection("a", &format!("a{n}.example")))
            .unwrap();
    }
    store
        .record_connection(&waiting_connection("b", "b0.example"))
        .unwrap();
    let report = store.sweep().unwrap();
    assert_eq!(report.waiting_records_merged, 2);
    let records = audit_of(&store, "connection");
    let hosts: Vec<_> = records.iter().filter_map(|r| r["host"].as_str()).collect();
    assert!(!hosts.contains(&"a0.example") && !hosts.contains(&"a1.example"));
    assert!(hosts.contains(&"a4.example") && hosts.contains(&"b0.example"));
    let merged: Vec<_> = records.iter().filter(|r| r["reason"] == "merged").collect();
    assert_eq!((merged.len(), merged[0]["count"].as_u64()), (1, Some(2)));
}

#[test]
fn r25_no_secret_reaches_the_audit() {
    const CANARY: &str = "CANARY-r25-9d1e";
    let (_, store) = fixture();
    let mut event = connection("a");
    event.http = Some(HttpRequestLine::new(
        "POST",
        &format!("https://x:{CANARY}@api.example.com/o/a?access_token={CANARY}#{CANARY}"),
    ));
    store.record_connection(&event).unwrap();
    for (_, line) in store.audit_lines(0, 100).unwrap() {
        assert!(!line.contains(CANARY), "{line}");
    }
    let record = &audit_of(&store, "connection")[0];
    assert_eq!(record["path"], "/o/a");
    assert_eq!(record["binding_id"], "gh");
    assert_eq!(record["injected"], true);
}

#[test]
fn r24_the_stand_ins_sent_unswapped_are_named_in_their_record_only() {
    let (_, store) = fixture();
    let mut flagged = connection("a");
    flagged.unswapped_stand_ins = vec!["stand-in:secret:GH_TOKEN".to_owned()];
    store.record_connection(&flagged).unwrap();
    store.record_connection(&connection("b")).unwrap();
    let records = audit_of(&store, "connection");
    let flags: Vec<_> = records
        .iter()
        .map(|r| (r["workspace_id"].clone(), r["unswapped_stand_ins"].clone()))
        .collect();
    assert_eq!(
        flags,
        [
            (json!("a"), json!(["stand-in:secret:GH_TOKEN"])),
            (json!("b"), json!([]))
        ]
    );
}

#[test]
fn the_refused_address_of_an_answer_is_named_in_its_record_only() {
    let (_, store) = fixture();
    let mut mixed = connection("a");
    mixed.refused_address = Some((
        "10.0.0.8".parse().unwrap(),
        BlockReason::LocalToggle(puddle_types::LocalCategory::Private).into(),
    ));
    store.record_connection(&mixed).unwrap();
    store.record_connection(&connection("b")).unwrap();
    let mut ip_denied = connection("c");
    ip_denied.refused_address = Some((
        "10.0.0.9".parse().unwrap(),
        puddle_types::RefusedReason::IpRule,
    ));
    store.record_connection(&ip_denied).unwrap();
    let records = audit_of(&store, "connection");
    let refused: Vec<_> = records
        .iter()
        .map(|r| (r["refused_address"].clone(), r["refused_reason"].clone()))
        .collect();
    assert_eq!(
        refused,
        [
            (json!("10.0.0.8"), json!("toggle:private")),
            (json!(null), json!(null)),
            (json!("10.0.0.9"), json!("ip_rule"))
        ]
    );
}

#[test]
fn r24_the_store_serves_as_the_proxy_connection_log() {
    let (_, store) = fixture();
    let log: &dyn ConnectionLog = &store;
    let mut event = connection("a");
    event.decision = ConnectionDecision::Blocked;
    event.reason = ConnectionReason::Blocked(BlockReason::PuddleEndpoint);
    log.record(&event);
    let records = audit_of(&store, "connection");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["decision"], "blocked");
    assert_eq!(records[0]["reason"], "puddle_endpoint");
    assert_eq!(records[0]["path"], "/repos");
}

#[test]
fn r26_connection_records_are_limited_per_workspace_per_second() {
    let (clock, store) = fixture_with(Limits {
        connection_records_per_second: 3,
        ..Limits::default()
    });
    for _ in 0..5 {
        store.record_connection(&connection("a")).unwrap();
    }
    store.record_connection(&connection("b")).unwrap();
    assert_eq!(audit_of(&store, "connection").len(), 4);
    clock.advance(1000);
    store.record_connection(&connection("a")).unwrap();
    let records = audit_of(&store, "connection");
    let summary: Vec<_> = records
        .iter()
        .filter(|r| r["reason"] == "suppressed")
        .collect();
    assert_eq!(summary.len(), 1);
    assert_eq!(summary[0]["count"], 2);
    assert_eq!(summary[0]["workspace_id"], "a");
    assert!(summary[0]["host"].is_null());
    // A second with excess but no later record is flushed by the sweeper.
    for _ in 0..4 {
        store.record_connection(&connection("b")).unwrap();
    }
    clock.advance(1000);
    store.sweep().unwrap();
    let flushed: Vec<_> = audit_of(&store, "connection")
        .into_iter()
        .filter(|r| r["reason"] == "suppressed" && r["workspace_id"] == "b")
        .collect();
    assert_eq!(flushed.len(), 1);
    assert_eq!(flushed[0]["count"], 1);
}

fn puddle_connection() -> ConnectionEvent {
    ConnectionEvent::puddle(
        Host::parse_normalised("registry-1.docker.io").unwrap(),
        443,
        ConnectionDecision::Allow,
        ConnectionReason::PuddleRequest,
    )
}

#[test]
fn r24_a_puddle_connection_has_an_origin_and_no_workspace() {
    let (_, store) = fixture();
    let mut event = puddle_connection();
    event.upstream = Some("PROXY proxy.corp:3128".into());
    event.bytes_down = 4096;
    store.record_connection(&event).unwrap();
    store.record_connection(&connection("a")).unwrap();
    let records = audit_of(&store, "connection");
    assert_eq!(records[0]["origin"], "puddle");
    assert!(records[0]["workspace_id"].is_null());
    assert_eq!(records[0]["reason"], "puddle_request");
    assert_eq!(records[0]["upstream"], "PROXY proxy.corp:3128");
    assert_eq!(records[0]["bytes_down"], 4096);
    assert_eq!(records[1]["origin"], "workspace");
    assert_eq!(records[1]["workspace_id"], "a");
    let found = |origin| {
        let filter = AuditFilter {
            origin: Some(origin),
            ..AuditFilter::default()
        };
        store
            .audit_query_every_user(
                &puddle_store::testing::all_users(),
                &filter,
                AuditCursor::After(0),
                10,
            )
            .unwrap()
            .len()
    };
    assert_eq!(
        (
            found(ConnectionOrigin::Puddle),
            found(ConnectionOrigin::Workspace)
        ),
        (1, 1)
    );
}

#[test]
fn r24_a_record_written_before_origin_existed_reads_as_a_workspace_connection() {
    let (_, store) = fixture();
    store.record_connection(&connection("a")).unwrap();
    let (_, line) = store.audit_lines(0, 1).unwrap().remove(0);
    let mut value: Value = serde_json::from_str(&line).unwrap();
    assert!(value.as_object_mut().unwrap().remove("origin").is_some());
    let old = serde_json::to_string(&value).unwrap();
    let record: AuditRecord = serde_json::from_str(&old).unwrap();
    assert_eq!(record.origin(), Some(ConnectionOrigin::Workspace));
    assert_eq!(record.workspace_id(), Some("a"));
}

#[test]
fn r26_puddle_connection_records_are_limited_on_their_own() {
    let (clock, store) = fixture_with(Limits {
        connection_records_per_second: 2,
        ..Limits::default()
    });
    for _ in 0..4 {
        store.record_connection(&puddle_connection()).unwrap();
    }
    // A workspace keeps its own allowance.
    store.record_connection(&connection("a")).unwrap();
    assert_eq!(audit_of(&store, "connection").len(), 3);
    clock.advance(1000);
    store.sweep().unwrap();
    let summary: Vec<_> = audit_of(&store, "connection")
        .into_iter()
        .filter(|r| r["reason"] == "suppressed")
        .collect();
    assert_eq!(summary.len(), 1);
    assert_eq!(summary[0]["count"], 2);
    assert_eq!(summary[0]["origin"], "puddle");
    assert!(summary[0]["workspace_id"].is_null());
}

#[test]
fn r26_every_line_fits_the_cap() {
    let (_, store) = fixture();
    let mut event = connection("a");
    event.http = Some(HttpRequestLine::new(
        "\u{1}".repeat(3000),
        &format!("/{}", "\u{85}".repeat(5000)),
    ));
    event.binding_id = Some("x".repeat(5000));
    store.record_connection(&event).unwrap();
    for (_, line) in store.audit_lines(0, 10).unwrap() {
        assert!(line.len() <= puddle_store::MAX_LINE_BYTES);
        let value: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(value["path_truncated"], true);
    }
}

// Persistence and the property tests the task asks for.

#[test]
fn rules_and_rows_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("puddle.db");
    let clock = Arc::new(ManualClock::new(T0));
    let store = Store::open(&path, clock.clone(), Limits::default()).unwrap();
    own_workspaces(&store);
    let id = add(&store, Some("a"), ".example.com", Effect::Allow);
    let row = new_pending(decide(&store, "a", "example.org"));
    drop(store);
    let store = Store::open(&path, clock, Limits::default()).unwrap();
    assert_eq!(allowed_by(decide(&store, "a", "x.example.com")), Some(id));
    assert_eq!(
        decide(&store, "a", "example.org"),
        Decision::Pending(PendingOutcome::Repeat(row))
    );
}

#[test]
fn a_database_from_a_newer_puddle_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("puddle.db");
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.pragma_update(None, "user_version", puddle_store::SCHEMA_VERSION + 1)
        .unwrap();
    drop(conn);
    let clock = Arc::new(ManualClock::new(T0));
    assert!(matches!(
        Store::open(&path, clock, Limits::default()),
        Err(StoreError::SchemaTooNew { .. })
    ));
}

#[derive(Debug, Clone)]
enum Step {
    Request { host: u8, port: u8 },
    Approve { row: u8 },
    Advance { ms: u32 },
    Sweep,
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        4 => (0..4u8, 0..2u8).prop_map(|(host, port)| Step::Request { host, port }),
        1 => (0..8u8).prop_map(|row| Step::Approve { row }),
        1 => (0..3_000_000u32).prop_map(|ms| Step::Advance { ms }),
        1 => Just(Step::Sweep),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// R-11 and R-12: whatever happens, there is at most one open row per key, ids only grow,
    /// and a decided row never reopens.
    #[test]
    fn dedupe_keeps_one_open_row_per_key(steps in proptest::collection::vec(step(), 1..40)) {
        let (clock, store) = fixture();
        let mut ids: Vec<PendingId> = Vec::new();
        for s in steps {
            match s {
                Step::Request { host, port } => {
                    let r = req("a", &format!("h{host}.example"), 440 + u16::from(port));
                    if let Decision::Pending(PendingOutcome::New(id)) = store.decide(&r, SuffixAllows::Count).unwrap() {
                        prop_assert!(ids.last().is_none_or(|last| id > *last));
                        ids.push(id);
                    }
                }
                Step::Approve { row } => {
                    if let Some(id) = ids.get(usize::from(row)) {
                        let mut temporary = Resolution::allow();
                        temporary.expires_in = Some(Duration::from_secs(1000));
                        let _ = store.as_user(puddle_store::UserId::OWNER).resolve_pending(*id, &temporary, Actor::Ui);
                    }
                }
                Step::Advance { ms } => clock.advance(u64::from(ms)),
                Step::Sweep => { store.sweep().unwrap(); }
            }
            let open = store.open_pending_every_user(&puddle_store::testing::all_users(), None).unwrap();
            let keys: HashSet<_> = open.iter().map(|r| (r.host.to_string(), r.port)).collect();
            prop_assert_eq!(keys.len(), open.len());
        }
        for id in ids {
            let row = store.pending(id).unwrap();
            prop_assert!(row.attempts >= 1);
            prop_assert!(row.last_seen >= row.first_seen);
        }
    }

    /// R-7: a rule decides exactly while `now < expires_at`, with or without a sweep.
    #[test]
    fn expiry_is_exact_to_the_millisecond(
        lifetime in 1..10_000u64,
        at in 0..20_000u64,
        sweep in any::<bool>(),
    ) {
        let (clock, store) = fixture();
        let mut temp = rule(Some("a"), "example.com", Effect::Allow);
        temp.expires_at = Some(T0 + lifetime);
        let id = store.as_user(puddle_store::UserId::OWNER).add_rule(&temp).unwrap().id;
        clock.set(T0 + at);
        if sweep {
            store.sweep().unwrap();
        }
        let allowed = allowed_by(decide(&store, "a", "example.com")) == Some(id);
        prop_assert_eq!(allowed, at < lifetime);
    }
}

fn add_at(store: &Store, pattern: &str, effect: Effect, precedence: u8) -> RuleId {
    store
        .as_user(puddle_store::UserId::OWNER)
        .add_rule_with_precedence(
            &rule(None, pattern, effect),
            Precedence::new(precedence).unwrap(),
        )
        .unwrap()
        .id
}

fn precedence_of(store: &Store, id: RuleId) -> u8 {
    store
        .rules(puddle_store::UserId::OWNER)
        .into_iter()
        .find(|r| r.id == id)
        .unwrap()
        .precedence
        .get()
}

#[test]
fn r59_a_rule_has_precedence_five_unless_it_is_given_another() {
    let (_, store) = fixture();
    let plain = add(&store, None, "plain.example.com", Effect::Allow);
    let high = add_at(&store, "high.example.com", Effect::Deny, 9);
    assert_eq!(
        (precedence_of(&store, plain), precedence_of(&store, high)),
        (5, 9)
    );
    // The record of the rule names its precedence.
    let created = audit_of(&store, "rule_created");
    let named: Vec<(String, u64)> = created
        .iter()
        .map(|r| {
            (
                r["rule"]["pattern"].as_str().unwrap().to_owned(),
                r["rule"]["precedence"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        named,
        vec![
            ("plain.example.com".into(), 5),
            ("high.example.com".into(), 9)
        ]
    );
}

#[test]
fn r59_a_rule_stored_before_precedence_existed_reads_as_five() {
    let record = json!({
        "id": 1, "scope": "global", "workspace_id": null, "pattern_kind": "exact",
        "pattern": "old.example", "effect": "allow", "expires_at": null, "created_at": 1,
        "created_by": "cli", "source_pending_id": null
    });
    let wire: puddle_store::RuleWire = serde_json::from_value(record).unwrap();
    assert_eq!(wire.precedence, 5);
}

#[test]
fn r60_a_higher_precedence_beats_a_more_specific_rule_through_the_store() {
    let (_, store) = fixture();
    // An exact allow at 5 loses to a suffix deny at 7.
    add(&store, Some("a"), "api.example.com", Effect::Allow);
    let deny = add_at(&store, "*.example.com", Effect::Deny, 7);
    assert!(matches!(
        decide(&store, "a", "api.example.com"),
        Decision::Deny { rule_id, .. } if rule_id == deny
    ));
    // The same two at the same precedence: the more specific allow wins.
    let (_, store) = fixture();
    let allow = add(&store, Some("a"), "api.example.com", Effect::Allow);
    add(&store, None, "*.example.com", Effect::Deny);
    assert_eq!(
        allowed_by(decide(&store, "a", "api.example.com")),
        Some(allow)
    );
}

#[test]
fn a_precedence_outside_one_to_nine_is_refused() {
    for bad in [0u8, 10, 200] {
        assert!(matches!(
            Precedence::new(bad),
            Err(StoreError::PrecedenceOutOfRange(n)) if n == i64::from(bad)
        ));
    }
}

// §1 Editing a rule in place (R-65 and the rule list's S3)

/// What an edit that keeps everything but the pattern, effect and scope says.
fn edit_of(rule: &puddle_store::Rule) -> RuleEdit {
    RuleEdit {
        scope: rule.scope.clone(),
        pattern: rule.pattern.clone(),
        effect: rule.effect,
        expires_at: rule.expires_at,
        precedence: None,
    }
}

fn stored(store: &Store, id: RuleId) -> puddle_store::Rule {
    store
        .rules(puddle_store::UserId::OWNER)
        .into_iter()
        .find(|r| r.id == id)
        .unwrap()
}

#[test]
fn an_edited_rule_keeps_its_identity_and_decides_from_the_next_request() {
    let (clock, store) = fixture();
    let id = add(&store, Some("a"), "example.com", Effect::Allow);
    store.set_rule_enabled(id, false, Actor::Cli).unwrap();
    clock.advance(1000);
    let before = stored(&store, id);
    let mut edit = edit_of(&before);
    edit.pattern = Pattern::parse(".example.org").unwrap();
    edit.effect = Effect::Deny;
    edit.scope = Scope::Global;
    edit.expires_at = Some(T0 + DAY);
    let after = store.update_rule(id, &edit, Actor::Ui).unwrap();
    assert_eq!(after.id, id);
    assert_eq!(after.pattern.to_string(), ".example.org");
    assert_eq!(after.effect, Effect::Deny);
    assert_eq!(after.scope, Scope::Global);
    assert_eq!(after.expires_at, Some(T0 + DAY));
    // What an edit never touches.
    assert_eq!(after.created_at, before.created_at);
    assert_eq!(after.created_by, before.created_by);
    assert_eq!(after.user, before.user);
    assert!(!after.enabled, "an off rule stays off");
    assert_eq!(after.precedence, before.precedence);
    assert_eq!(stored(&store, id), after);
    // The old host no longer matches; the new one is denied for every workspace.
    assert!(matches!(
        decide(&store, "a", "example.com"),
        Decision::Pending(_)
    ));
    store.set_rule_enabled(id, true, Actor::Cli).unwrap();
    assert!(matches!(
        decide(&store, "b", "www.example.org"),
        Decision::Deny { .. }
    ));
}

#[test]
fn an_edit_writes_one_rule_updated_record_with_before_and_after_and_none_when_nothing_changed() {
    let (_, store) = fixture();
    let id = add(&store, Some("a"), "example.com", Effect::Allow);
    let same = edit_of(&stored(&store, id));
    store.update_rule(id, &same, Actor::Ui).unwrap();
    assert_eq!(audit_of(&store, "rule_updated").len(), 0, "a no-op edit");
    let mut edit = same;
    edit.effect = Effect::Deny;
    store.update_rule(id, &edit, Actor::Ui).unwrap();
    let records = audit_of(&store, "rule_updated");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["actor"], "ui");
    assert_eq!(records[0]["before"]["effect"], "allow");
    assert_eq!(records[0]["rule"]["effect"], "deny");
    assert_eq!(records[0]["rule"]["id"], id.get());
}

#[test]
fn an_edit_closes_the_waiting_requests_it_now_decides_and_leaves_the_others() {
    let (_, store) = fixture();
    let id = add(&store, Some("a"), "kept.example.com", Effect::Allow);
    let waiting = new_pending(decide(&store, "a", "new.example.org"));
    let other_workspace = new_pending(decide(&store, "b", "new.example.org"));
    let unrelated = new_pending(decide(&store, "a", "unrelated.test"));
    let mut edit = edit_of(&stored(&store, id));
    edit.pattern = Pattern::parse(".example.org").unwrap();
    edit.effect = Effect::Deny;
    store.update_rule(id, &edit, Actor::Ui).unwrap();
    let state = |pending: PendingId| store.pending(pending).unwrap().state;
    assert_eq!(state(waiting), PendingState::Denied);
    assert_eq!(state(other_workspace), PendingState::Requested);
    assert_eq!(state(unrelated), PendingState::Requested);
}

#[test]
fn an_edit_moves_a_rule_into_a_rule_set_and_takes_its_default_precedence_only_when_named() {
    let (_, store) = fixture();
    let owner = puddle_store::UserId::OWNER;
    let set = match store
        .create_rule_set(owner, "Docs", "", None, Actor::Ui)
        .unwrap()
        .id
    {
        puddle_types::RuleSetId::User(id) => id,
        other => panic!("{other:?}"),
    };
    let id = add(&store, Some("a"), "example.com", Effect::Allow);
    let mut edit = edit_of(&stored(&store, id));
    edit.scope = Scope::Set(set);
    let moved = store.update_rule(id, &edit, Actor::Ui).unwrap();
    assert_eq!(moved.scope, Scope::Set(set));
    assert_eq!(moved.precedence, Precedence::default(), "left out keeps it");
    edit.precedence = Some(Precedence::new(8).unwrap());
    assert_eq!(
        store.update_rule(id, &edit, Actor::Ui).unwrap().precedence,
        Precedence::new(8).unwrap()
    );
}

#[test]
fn an_edit_that_names_something_that_is_not_there_or_not_allowed_changes_nothing() {
    let (_, store) = fixture();
    let id = add(&store, Some("a"), "example.com", Effect::Allow);
    let before = stored(&store, id);
    let base = edit_of(&before);
    let refused = |edit: &RuleEdit, actor| store.update_rule(id, edit, actor);
    let mut past = base.clone();
    past.expires_at = Some(T0);
    assert!(matches!(
        refused(&past, Actor::Ui),
        Err(StoreError::ExpiryNotInFuture)
    ));
    let mut stranger = base.clone();
    stranger.scope = Scope::Workspace(sb("nobody"));
    assert!(matches!(
        refused(&stranger, Actor::Ui),
        Err(StoreError::UnknownWorkspace(_))
    ));
    let mut no_set = base.clone();
    no_set.scope = Scope::Set(UserSetId::from_stored(404));
    assert!(matches!(
        refused(&no_set, Actor::Ui),
        Err(StoreError::UnknownRuleSet(_))
    ));
    assert!(matches!(
        refused(&base, Actor::System),
        Err(StoreError::SystemActor)
    ));
    assert!(matches!(
        store.update_rule(RuleId::from_stored(999), &base, Actor::Ui),
        Err(StoreError::UnknownRule(id)) if id == RuleId::from_stored(999)
    ));
    assert_eq!(stored(&store, id), before);
    assert_eq!(audit_of(&store, "rule_updated").len(), 0);
}

#[test]
fn r72_a_wildcard_lists_the_rules_it_covers_and_absorbs_the_redundant_ones_in_one_record() {
    let (_, store) = fixture();
    let a = add(&store, None, "a.example.com", Effect::Allow);
    let nested = add(&store, None, "*.b.example.com", Effect::Allow);
    let denied = add(&store, None, "c.example.com", Effect::Deny);
    let other_scope = add(&store, Some("a"), "d.example.com", Effect::Allow);
    let elsewhere = add(&store, None, "a.example.org", Effect::Allow);
    let wide = add(&store, None, "*.example.com", Effect::Allow);
    let (_, covered) = store.rule_covers(wide).unwrap();
    let listed: Vec<(RuleId, Cover)> = covered.iter().map(|c| (c.rule.id, c.cover)).collect();
    assert_eq!(
        listed,
        vec![
            (a, Cover::Redundant),
            (nested, Cover::Redundant),
            (denied, Cover::Stays)
        ]
    );
    let before = audit(&store).len();

    let (rule, removed) = store
        .absorb_rules(wide, &[a, nested, a], Actor::Ui)
        .unwrap();
    assert_eq!(rule.id, wide);
    let ids: Vec<RuleId> = removed.iter().map(|r| r.id).collect();
    assert_eq!(ids, vec![a, nested]);
    let left: Vec<RuleId> = store
        .rules(puddle_store::UserId::OWNER)
        .iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(left, vec![denied, other_scope, elsewhere, wide]);
    let records = audit(&store);
    assert_eq!(records.len(), before + 1, "one record for the absorb");
    let record = records.last().unwrap();
    assert_eq!(record["type"], "rules_absorbed");
    assert_eq!(record["rule"]["pattern"], ".example.com");
    assert_eq!(record["actor"], "ui");
    assert_eq!(
        record["removed"],
        json!([
            {"id": a.get(), "pattern": "a.example.com"},
            {"id": nested.get(), "pattern": ".b.example.com"}
        ])
    );
    // The wildcard decides what the removed rules decided.
    assert!(allowed_by(decide(&store, "a", "a.example.com")).is_some_and(|id| id == wide));
    assert!(matches!(
        decide(&store, "a", "c.example.com"),
        Decision::Deny { .. }
    ));
}

#[test]
fn r72_an_absorb_naming_a_rule_that_is_not_redundant_removes_nothing() {
    let (_, store) = fixture();
    let a = add(&store, None, "a.example.com", Effect::Allow);
    let denied = add(&store, None, "c.example.com", Effect::Deny);
    let other_scope = add(&store, Some("a"), "d.example.com", Effect::Allow);
    let wide = add(&store, None, "*.example.com", Effect::Allow);
    let before = audit(&store).len();
    for refused in [denied, other_scope, RuleId::from_stored(999_999), wide] {
        let err = store
            .absorb_rules(wide, &[a, refused], Actor::Ui)
            .unwrap_err();
        assert!(
            matches!(err, StoreError::NotRedundant(id) if id == refused),
            "{err:?}"
        );
    }
    assert!(matches!(
        store.absorb_rules(RuleId::from_stored(999_999), &[a], Actor::Ui),
        Err(StoreError::UnknownRule(_))
    ));
    let too_many = vec![a; puddle_store::MAX_ABSORBED + 1];
    assert!(matches!(
        store.absorb_rules(wide, &too_many, Actor::Ui),
        Err(StoreError::TooManyAbsorbed(65))
    ));
    assert_eq!(store.rules(puddle_store::UserId::OWNER).len(), 4);
    assert_eq!(audit(&store).len(), before);
    let (_, removed) = store.absorb_rules(wide, &[], Actor::Ui).unwrap();
    assert_eq!(removed, vec![]);
    assert_eq!(
        audit(&store).len(),
        before,
        "an empty absorb writes no record"
    );
    let at_limit = vec![a; puddle_store::MAX_ABSORBED];
    let (_, removed) = store.absorb_rules(wide, &at_limit, Actor::Ui).unwrap();
    assert_eq!(removed.len(), 1, "exactly the limit is still allowed");
}
