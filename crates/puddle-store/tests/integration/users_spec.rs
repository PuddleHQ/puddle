// SPDX-License-Identifier: AGPL-3.0-or-later
//! Several users in one store: each user's rules, rule sets, switches, rules on method and path,
//! identities, Git defaults, environment and audit records belong to them alone, and the rules of
//! one user never decide a request of another user's workspace.
#![expect(
    clippy::unwrap_used,
    reason = "test helpers outside #[test] functions fail the test by panicking"
)]

use std::collections::BTreeSet;
use std::sync::Arc;

use puddle_store::testing::{all_users, break_database, own};
use puddle_store::{
    Actor, AuditCursor, AuditFilter, Author, Coverage, CredentialBinding, EnvDraft, EnvName,
    EnvScope, IdentityDraft, Limits, ManualClock, NewRequestRule, NewRule, NewWorkspaceOp, Owner,
    Pattern, PatternChoice, Precedence, RepoRef, RepoToggles, Resolution, Scope, ScopeChoice,
    SshAgentAnswer, SshAgentAskStart, Store, StoreError, SwitchChange, SystemPlan, SystemReason,
    UserId, UserName, WorkspaceOpKind, WorkspaceOpOutcome,
};
use puddle_types::{AccountName, HostName, SourceSpec};
use puddle_types::{
    CollectingSink, Decision, EgressRequest, Event, Host, Methods, PathPattern, PendingId,
    PendingOutcome, RuleSetId, SuffixAllows, WorkspaceId,
};

const T0: u64 = 1_800_000_000_000;

/// A store with the owner's workspace `mine` and Ann's workspace `anns`.
fn fixture() -> (Store, UserId, Arc<CollectingSink>) {
    let events = Arc::new(CollectingSink::default());
    let store = Store::open_in_memory(Arc::new(ManualClock::new(T0)), Limits::default())
        .unwrap()
        .with_events(events.clone());
    let ann = store.add_user(&UserName::new("Ann").unwrap()).unwrap().id;
    own(&store, &ws("mine"));
    store.set_workspace_owner(&ws("anns"), ann).unwrap();
    (store, ann, events)
}

fn ws(id: &str) -> WorkspaceId {
    WorkspaceId::new(id).unwrap()
}

fn host(name: &str) -> Host {
    Host::parse_normalised(name).unwrap()
}

fn decide(store: &Store, workspace: &str, name: &str) -> Decision {
    store
        .decide(
            &EgressRequest::new(ws(workspace), host(name), 443),
            SuffixAllows::Count,
        )
        .unwrap()
}

fn allows(store: &Store, workspace: &str, name: &str) -> bool {
    matches!(
        decide(store, workspace, name),
        Decision::Allow { .. } | Decision::SetAllow { .. }
    )
}

fn rule(scope: Scope, pattern: &str, effect: puddle_store::Effect) -> NewRule {
    NewRule {
        scope,
        pattern: Pattern::parse(pattern).unwrap(),
        effect,
        expires_at: None,
        created_by: Actor::Api,
    }
}

fn allow(scope: Scope, pattern: &str) -> NewRule {
    rule(scope, pattern, puddle_store::Effect::Allow)
}

fn draft(label: &str) -> IdentityDraft {
    let host = HostName::new("github.com").unwrap();
    let owners: BTreeSet<Owner> = [Owner::new("someone").unwrap()].into();
    IdentityDraft {
        label: label.to_owned(),
        author: Author::new(label, "me@example.com").unwrap(),
        credentials: vec![
            CredentialBinding::new(
                &host,
                SourceSpec::Gh {
                    host: host.clone(),
                    account: AccountName::new("me").unwrap(),
                },
                Coverage::new(owners, false).unwrap(),
            )
            .unwrap(),
        ],
    }
}

#[test]
fn a_global_rule_decides_only_the_workspaces_of_the_user_who_made_it() {
    let (store, ann, _) = fixture();
    store
        .as_user(UserId::OWNER)
        .add_rule(&allow(Scope::Global, "owners.example"))
        .unwrap();
    let anns = store
        .as_user(ann)
        .add_rule(&allow(Scope::Global, "anns.example"))
        .unwrap();
    assert_eq!(anns.user, ann);
    assert!(allows(&store, "mine", "owners.example"));
    assert!(allows(&store, "anns", "anns.example"));
    assert!(matches!(
        decide(&store, "anns", "owners.example"),
        Decision::Pending(_)
    ));
    assert!(matches!(
        decide(&store, "mine", "anns.example"),
        Decision::Pending(_)
    ));
    assert_eq!(store.rules(ann), vec![anns]);
    assert!(
        store
            .rules(UserId::OWNER)
            .iter()
            .all(|r| r.user == UserId::OWNER)
    );
}

#[test]
fn a_rule_for_another_users_workspace_or_set_is_refused_as_unknown() {
    let (store, ann, _) = fixture();
    let err = store
        .as_user(ann)
        .add_rule(&allow(Scope::Workspace(ws("mine")), "x.example"))
        .unwrap_err();
    assert!(matches!(err, StoreError::UnknownWorkspace(w) if w == ws("mine")));
    let owners_set = store
        .create_rule_set(UserId::OWNER, "Mine", "", None, Actor::Api)
        .unwrap();
    let RuleSetId::User(set) = owners_set.id else {
        unreachable!()
    };
    let err = store
        .as_user(ann)
        .add_rule(&allow(Scope::Set(set), "x.example"))
        .unwrap_err();
    assert!(matches!(err, StoreError::UnknownRuleSet(_)));
    // The owner does not write into ann's workspace either; ann does, and the rule is hers.
    let err = store
        .as_user(UserId::OWNER)
        .add_rule(&allow(Scope::Workspace(ws("anns")), "y.example"))
        .unwrap_err();
    assert!(matches!(err, StoreError::UnknownWorkspace(w) if w == ws("anns")));
    let made = store
        .as_user(ann)
        .add_rule(&allow(Scope::Workspace(ws("anns")), "y.example"))
        .unwrap();
    assert_eq!(made.user, ann);
}

#[test]
fn approving_for_every_workspace_makes_a_rule_of_the_workspaces_user() {
    let (store, ann, _) = fixture();
    let Decision::Pending(PendingOutcome::New(id)) = decide(&store, "anns", "api.example") else {
        unreachable!()
    };
    let decided = store
        .as_user(ann)
        .resolve_pending(
            id,
            &Resolution {
                effect: puddle_store::Effect::Allow,
                pattern: PatternChoice::Exact,
                scope: ScopeChoice::Global,
                expires_in: None,
            },
            Actor::Api,
        )
        .unwrap();
    assert_eq!(
        (decided.rule.scope, decided.rule.user),
        (Scope::Global, ann)
    );
    assert!(allows(&store, "anns", "api.example"));
    assert!(matches!(
        decide(&store, "mine", "api.example"),
        Decision::Pending(_)
    ));
}

#[test]
fn a_workspace_with_no_user_has_no_rules_until_its_user_is_recorded() {
    let (store, ann, _) = fixture();
    store
        .as_user(UserId::OWNER)
        .add_rule(&allow(Scope::Global, "owners.example"))
        .unwrap();
    assert!(matches!(
        store.decide(
            &EgressRequest::new(ws("late"), host("owners.example"), 443),
            SuffixAllows::Count
        ),
        Err(StoreError::UnknownWorkspace(w)) if w == ws("late")
    ));
    store.set_workspace_owner(&ws("late"), ann).unwrap();
    assert!(!allows(&store, "late", "owners.example"));
}

#[test]
fn rule_sets_and_switches_are_one_users() {
    let (store, ann, _) = fixture();
    let owners = store
        .create_rule_set(UserId::OWNER, "Work", "", None, Actor::Api)
        .unwrap();
    // The same name is free for another user.
    let anns = store
        .create_rule_set(ann, "Work", "", None, Actor::Api)
        .unwrap();
    let RuleSetId::User(anns_id) = anns.id else {
        unreachable!()
    };
    store
        .as_user(ann)
        .add_rule(&allow(Scope::Set(anns_id), "set.example"))
        .unwrap();
    let ids = |user| -> Vec<RuleSetId> {
        store
            .rule_sets(user)
            .unwrap()
            .into_iter()
            .map(|s| s.id)
            .filter(|id| matches!(id, RuleSetId::User(_)))
            .collect()
    };
    assert_eq!(ids(UserId::OWNER), vec![owners.id]);
    assert_eq!(ids(ann), vec![anns.id]);
    assert!(matches!(
        store.rule_set(UserId::OWNER, anns.id),
        Err(StoreError::UnknownRuleSet(_))
    ));
    assert!(matches!(
        store.delete_rule_set(UserId::OWNER, anns_id, Actor::Api),
        Err(StoreError::UnknownRuleSet(_))
    ));
    assert!(matches!(
        store.update_rule_set(UserId::OWNER, anns_id, "x", "", None, Actor::Api),
        Err(StoreError::UnknownRuleSet(_))
    ));
    // Ann's set (on by default) allows only for Ann.
    assert!(allows(&store, "anns", "set.example"));
    assert!(!allows(&store, "mine", "set.example"));
    // The owner switching a built-in set on for every workspace changes only the owner's.
    let github = RuleSetId::BuiltIn("github");
    let waiting = |workspace: &str| match decide(&store, workspace, "github.com") {
        Decision::Pending(PendingOutcome::New(id)) => id,
        other => unreachable!("{other:?}"),
    };
    let (owners_request, anns_request) = (waiting("mine"), waiting("anns"));
    let closed = store
        .switch_rule_set(UserId::OWNER, github, None, Some(true), Actor::Api)
        .unwrap();
    // Only the owner's request is closed, and only it is reported.
    assert_eq!(closed, vec![owners_request]);
    assert_eq!(
        store.pending(anns_request).unwrap().state,
        puddle_store::PendingState::Requested
    );
    assert!(allows(&store, "mine", "github.com"));
    assert!(!allows(&store, "anns", "github.com"));
    let github_for = |user| store.rule_set(user, github).unwrap().global;
    assert_eq!(
        (github_for(UserId::OWNER), github_for(ann)),
        (Some(true), None)
    );
    assert!(matches!(
        store.switch_rule_set(ann, github, Some(&ws("mine")), Some(true), Actor::Api),
        Err(StoreError::UnknownWorkspace(_))
    ));
    store
        .switch_rule_set(ann, github, Some(&ws("anns")), Some(true), Actor::Api)
        .unwrap();
    assert!(allows(&store, "anns", "github.com"));
    assert_eq!(
        store.rule_set(ann, github).unwrap().overrides,
        vec![(ws("anns"), true)]
    );
    assert_eq!(
        store.rule_set(UserId::OWNER, github).unwrap().overrides,
        Vec::new()
    );
}

#[test]
fn rules_on_method_and_path_apply_to_their_users_workspaces_only() {
    let (store, ann, _) = fixture();
    let new = |workspace: Option<&str>| NewRequestRule {
        workspace: workspace.map(ws),
        host: puddle_types::HostPattern::parse_normalised("api.example").unwrap(),
        methods: Methods::parse(["DELETE"]).unwrap(),
        path: PathPattern::parse("/x").unwrap(),
        created_by: Actor::Api,
        precedence: Precedence::DEFAULT,
    };
    let owners = store
        .as_user(UserId::OWNER)
        .add_request_rule(&new(None))
        .unwrap();
    let anns = store.as_user(ann).add_request_rule(&new(None)).unwrap();
    let ids = |workspace: &str| -> Vec<puddle_types::RequestRuleId> {
        store
            .request_rules_for(&ws(workspace))
            .unwrap()
            .iter()
            .map(|r| r.id)
            .collect()
    };
    assert_eq!(ids("mine"), vec![owners.id]);
    assert_eq!(ids("anns"), vec![anns.id]);
    assert_eq!(store.request_rules(ann, None).unwrap(), vec![anns]);
    assert!(matches!(
        store.as_user(ann).add_request_rule(&new(Some("mine"))),
        Err(StoreError::UnknownWorkspace(_))
    ));
}

#[test]
fn identities_and_git_defaults_are_one_users() {
    let (store, ann, _) = fixture();
    let owners = store.create_identity(UserId::OWNER, draft("Work")).unwrap();
    // Ann's first identity is her default, and the label is free for her.
    let anns = store.create_identity(ann, draft("Work")).unwrap();
    assert!(owners.is_default && anns.is_default);
    assert_eq!(store.identities(ann).unwrap(), vec![anns.clone()]);
    assert!(matches!(
        store.identity(ann, owners.id),
        Err(StoreError::UnknownIdentity(_))
    ));
    assert!(matches!(
        store.delete_identity(ann, owners.id),
        Err(StoreError::UnknownIdentity(_))
    ));
    assert!(matches!(
        store.set_workspace_identities(&ws("anns"), &[owners.id]),
        Err(StoreError::UnknownIdentity(_))
    ));
    assert_eq!(
        store
            .set_workspace_identities(&ws("anns"), &[anns.id])
            .unwrap()
            .identities,
        vec![anns]
    );
    // The push list is on by default; Ann turns hers off.
    store.set_git_defaults(ann, Some(false), None).unwrap();
    assert!(!store.workspace_git(&ws("anns")).unwrap().only_push_listed);
    assert!(store.workspace_git(&ws("mine")).unwrap().only_push_listed);
    assert!(store.git_defaults(UserId::OWNER).unwrap().only_push_listed);
}

#[test]
fn the_global_environment_is_one_users() {
    let (store, ann, _) = fixture();
    let name = EnvName::new("COLOUR").unwrap();
    store
        .set_env(
            UserId::OWNER,
            &EnvScope::Global,
            &name,
            EnvDraft::plain("blue").unwrap(),
        )
        .unwrap();
    store
        .set_env(
            ann,
            &EnvScope::Global,
            &name,
            EnvDraft::plain("red").unwrap(),
        )
        .unwrap();
    let value = |workspace: &str| {
        let rows = store.workspace_env(&ws(workspace)).unwrap();
        assert_eq!(rows.len(), 1);
        format!("{:?}", rows[0].entry.value)
    };
    assert!(value("mine").contains("blue"));
    assert!(value("anns").contains("red"));
    let started = store
        .env_for_start(&ws("anns"), &mut |_| Ok(String::new()))
        .unwrap();
    assert!(format!("{started:?}").contains("red"));
    assert!(matches!(
        store.env_entries(ann, &EnvScope::Workspace(ws("mine"))),
        Err(StoreError::UnknownWorkspace(_))
    ));
    assert!(matches!(
        store.delete_env(UserId::OWNER, &EnvScope::Workspace(ws("anns")), &name),
        Err(StoreError::UnknownWorkspace(_))
    ));
    store.delete_env(ann, &EnvScope::Global, &name).unwrap();
    assert_eq!(
        store
            .env_entries(UserId::OWNER, &EnvScope::Global)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn audit_records_and_their_events_reach_the_user_they_belong_to() {
    let (store, ann, events) = fixture();
    let _ = events.take();
    let made = store
        .as_user(ann)
        .add_rule(&allow(Scope::Global, "anns.example"))
        .unwrap();
    let appended: Vec<Event> = events
        .take()
        .into_iter()
        .filter(|e| matches!(e, Event::AuditAppended { .. }))
        .collect();
    let page = |user| {
        store
            .audit_query_every_user(
                &all_users(),
                &AuditFilter {
                    user: Some(user),
                    ..AuditFilter::default()
                },
                AuditCursor::Before(None),
                10,
            )
            .unwrap()
    };
    let anns = page(ann);
    assert_eq!(anns.len(), 1);
    assert!(anns[0].1.contains("anns.example"));
    assert_eq!(
        appended,
        vec![Event::AuditAppended {
            id: anns[0].0,
            user: ann.get(),
        }]
    );
    assert!(
        page(UserId::OWNER)
            .iter()
            .all(|(_, line)| !line.contains("anns.example"))
    );
    // Deleting it is recorded for Ann too.
    store.delete_rule(made.id, Actor::Api).unwrap();
    assert_eq!(page(ann).len(), 2);
    assert!(events.take().iter().all(|e| match e {
        Event::AuditAppended { user, .. } => *user == ann.get(),
        _ => true,
    }));
}

#[test]
fn one_change_with_records_of_two_users_tells_each_of_them() {
    let (store, ann, events) = fixture();
    assert!(matches!(
        decide(&store, "anns", "open-vsx.org"),
        Decision::Pending(_)
    ));
    assert!(matches!(
        decide(&store, "mine", "open-vsx.org"),
        Decision::Pending(_)
    ));
    let _ = events.take();
    // System managed is the install's: it closes both users' requests in one change.
    let closed = store
        .set_system_managed(&SystemPlan {
            everywhere: [SystemReason::CodeServer].into(),
            ..SystemPlan::default()
        })
        .unwrap();
    assert_eq!(closed.len(), 2);
    let mut users: Vec<i64> = events
        .take()
        .into_iter()
        .filter_map(|e| match e {
            Event::AuditAppended { user, .. } => Some(user),
            _ => None,
        })
        .collect();
    users.sort_unstable();
    assert_eq!(users, vec![UserId::OWNER.get(), ann.get()]);
}

/// Every list read takes the user it lists for and holds that user's things alone; a workspace
/// with no recorded user is in nobody's list (only the reads for the install's own jobs, named
/// `*_every_user`, see it).
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one list read after another, one story"
)]
fn every_list_read_keeps_to_one_user_and_a_workspace_with_no_user_to_nobody() {
    let (store, ann, _) = fixture();
    for workspace in ["mine", "anns"] {
        assert!(matches!(
            decide(&store, workspace, &format!("{workspace}.example")),
            Decision::Pending(_)
        ));
    }
    // A workspace with no user gets no decision and leaves no row anyone could list.
    let stray = store.decide(
        &EgressRequest::new(ws("stray"), host("stray.example"), 443),
        SuffixAllows::Count,
    );
    assert!(matches!(stray, Err(StoreError::UnknownWorkspace(w)) if w == ws("stray")));
    let workspaces = |rows: Vec<puddle_store::PendingRow>| -> BTreeSet<String> {
        rows.into_iter().map(|r| r.workspace.to_string()).collect()
    };
    let set =
        |names: &[&str]| -> BTreeSet<String> { names.iter().map(|n| (*n).to_owned()).collect() };
    assert_eq!(
        workspaces(store.open_pending(UserId::OWNER, None).unwrap()),
        set(&["mine"])
    );
    assert_eq!(
        workspaces(store.open_pending(ann, None).unwrap()),
        set(&["anns"])
    );
    assert_eq!(
        workspaces(store.open_pending(ann, Some(&ws("mine"))).unwrap()),
        set(&[])
    );
    assert_eq!(
        workspaces(store.open_pending(ann, Some(&ws("anns"))).unwrap()),
        set(&["anns"])
    );
    assert_eq!(
        workspaces(store.open_pending_every_user(&all_users(), None).unwrap()),
        set(&["mine", "anns"])
    );
    let inbox = |groups: Vec<puddle_store::InboxGroup>| -> BTreeSet<String> {
        groups
            .into_iter()
            .flat_map(|g| g.rows)
            .map(|r| r.workspace.to_string())
            .collect()
    };
    assert_eq!(inbox(store.inbox(ann).unwrap()), set(&["anns"]));
    assert_eq!(inbox(store.inbox(UserId::OWNER).unwrap()), set(&["mine"]));
    assert_eq!(
        inbox(store.inbox_every_user(&all_users()).unwrap()),
        set(&["mine", "anns"])
    );

    // Rules on method and path: Ann's, for her workspace only.
    let new = |workspace: Option<&str>| NewRequestRule {
        workspace: workspace.map(ws),
        host: puddle_types::HostPattern::parse_normalised("api.example").unwrap(),
        methods: Methods::parse(["DELETE"]).unwrap(),
        path: PathPattern::parse("/x").unwrap(),
        created_by: Actor::Api,
        precedence: Precedence::DEFAULT,
    };
    let owners_rule = store
        .as_user(UserId::OWNER)
        .add_request_rule(&new(Some("mine")))
        .unwrap();
    let anns_global = store.as_user(ann).add_request_rule(&new(None)).unwrap();
    let anns_own = store
        .as_user(ann)
        .add_request_rule(&new(Some("anns")))
        .unwrap();
    let ids = |rules: Vec<puddle_store::RequestRule>| -> Vec<puddle_types::RequestRuleId> {
        rules.iter().map(|r| r.id).collect()
    };
    assert_eq!(
        ids(store.request_rules(ann, None).unwrap()),
        [anns_global.id, anns_own.id]
    );
    assert_eq!(
        ids(store.request_rules(ann, Some(&ws("anns"))).unwrap()),
        [anns_global.id, anns_own.id]
    );
    assert_eq!(
        ids(store.request_rules(ann, Some(&ws("mine"))).unwrap()),
        Vec::<puddle_types::RequestRuleId>::new()
    );
    assert_eq!(
        ids(store.request_rules(ann, Some(&ws("stray"))).unwrap()),
        Vec::<puddle_types::RequestRuleId>::new()
    );
    assert_eq!(
        ids(store.request_rules(UserId::OWNER, None).unwrap()),
        [owners_rule.id]
    );
    assert_eq!(
        ids(store.request_rules_every_user(&all_users()).unwrap()),
        [owners_rule.id, anns_global.id, anns_own.id]
    );
    assert_eq!(store.request_rule_owner(anns_own.id).unwrap(), Some(ann));
    assert_eq!(
        store.request_rule_owner(owners_rule.id).unwrap(),
        Some(UserId::OWNER)
    );
    assert_eq!(
        store
            .request_rule_owner(puddle_types::RequestRuleId::from_stored(999_999))
            .unwrap(),
        None
    );

    // Host rules: Ann's alone, and whose a rule is by its id.
    let rule = |workspace: &str, pattern: &str| NewRule {
        scope: Scope::Workspace(ws(workspace)),
        pattern: Pattern::parse(pattern).unwrap(),
        effect: puddle_store::Effect::Allow,
        expires_at: None,
        created_by: Actor::Api,
    };
    let owners_host = store
        .as_user(UserId::OWNER)
        .add_rule(&rule("mine", "o.example"))
        .unwrap();
    let anns_host = store
        .as_user(ann)
        .add_rule(&rule("anns", "a.example"))
        .unwrap();
    let rule_ids = |rules: Vec<puddle_store::Rule>| -> Vec<puddle_types::RuleId> {
        rules.iter().map(|r| r.id).collect()
    };
    assert_eq!(rule_ids(store.rules(ann)), [anns_host.id]);
    assert_eq!(rule_ids(store.rules(UserId::OWNER)), [owners_host.id]);
    assert_eq!(
        rule_ids(store.rules_every_user(&all_users())),
        [owners_host.id, anns_host.id]
    );
    assert_eq!(store.rule_owner(anns_host.id), Some(ann));
    assert_eq!(store.rule_owner(owners_host.id), Some(UserId::OWNER));
    assert_eq!(
        store.rule_owner(puddle_types::RuleId::from_stored(999_999)),
        None
    );

    // System managed hosts: the ones for every workspace, and the user's own workspaces'.
    let plan = SystemPlan {
        everywhere: [SystemReason::MicrosoftServer].into(),
        workspaces: [
            (ws("mine"), [SystemReason::CodeServer].into()),
            (ws("anns"), [SystemReason::CodeServer].into()),
            (ws("stray"), [SystemReason::CodeServer].into()),
        ]
        .into(),
        ..SystemPlan::default()
    };
    store.set_system_managed(&plan).unwrap();
    let scopes = |hosts: Vec<puddle_store::SystemHost>| -> BTreeSet<String> {
        hosts
            .into_iter()
            .map(|h| {
                h.workspace
                    .map_or_else(|| "*".to_owned(), |w| w.to_string())
            })
            .collect()
    };
    assert_eq!(
        scopes(store.system_managed(ann).unwrap()),
        set(&["*", "anns"])
    );
    assert_eq!(
        scopes(store.system_managed(UserId::OWNER).unwrap()),
        set(&["*", "mine"])
    );
    assert_eq!(
        scopes(store.system_managed_every_user(&all_users()).unwrap()),
        set(&["*", "mine", "anns", "stray"])
    );

    // Audit: the user the read is for, whatever the filter says.
    let asking_for_the_owners = AuditFilter {
        user: Some(UserId::OWNER),
        ..AuditFilter::default()
    };
    let lines = store
        .audit_query(ann, &asking_for_the_owners, AuditCursor::After(0), 1000)
        .unwrap();
    assert!(
        lines
            .iter()
            .all(|(_, line)| !line.contains("o.example") && !line.contains("\"mine\"")),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|(_, line)| line.contains("a.example")),
        "{lines:?}"
    );
}

/// A workspace with no recorded user is nobody's: nothing decides its requests, nothing reads or
/// writes its rules, variables or identities, for anyone. Deleting it still clears what it held.
#[test]
fn a_workspace_with_no_user_is_refused_everywhere_and_still_cleaned_up() {
    let (store, _, _) = fixture();
    let stray = ws("stray");
    let nobodys = |result: Result<(), StoreError>| {
        assert!(
            matches!(&result, Err(StoreError::UnknownWorkspace(w)) if *w == stray),
            "{result:?}"
        );
    };
    store
        .as_user(UserId::OWNER)
        .add_rule(&allow(Scope::Global, "owners.example"))
        .unwrap();
    nobodys(
        store
            .decide(
                &EgressRequest::new(stray.clone(), host("owners.example"), 443),
                SuffixAllows::Count,
            )
            .map(drop),
    );
    nobodys(
        store
            .as_user(UserId::OWNER)
            .add_rule(&allow(Scope::Workspace(stray.clone()), "x.example"))
            .map(drop),
    );
    nobodys(store.request_rules_for(&stray).map(drop));
    nobodys(
        store
            .as_user(UserId::OWNER)
            .add_request_rule(&NewRequestRule {
                workspace: Some(stray.clone()),
                host: puddle_types::HostPattern::parse_normalised("api.example").unwrap(),
                methods: Methods::parse(["DELETE"]).unwrap(),
                path: PathPattern::parse("/x").unwrap(),
                created_by: Actor::Api,
                precedence: Precedence::DEFAULT,
            })
            .map(drop),
    );
    nobodys(store.workspace_env(&stray).map(drop));
    nobodys(
        store
            .env_for_start(&stray, &mut |_| Ok("stand-in".to_owned()))
            .map(drop),
    );
    nobodys(store.workspace_git(&stray).map(drop));
    nobodys(store.set_workspace_identities(&stray, &[]).map(drop));
    nobodys(
        store
            .add_repo(
                &stray,
                &RepoRef::new("github.com", "acme", "web").unwrap(),
                RepoToggles::BOTH,
                None,
            )
            .map(drop),
    );
    nobodys(
        store
            .change_git_switches(&stray, SwitchChange::Set(true), SwitchChange::Set(true))
            .map(drop),
    );
    nobodys(
        store
            .set_ssh_agent_host(&stray, "git.example.com", None)
            .map(drop),
    );
    nobodys(
        store
            .start_ssh_agent_ask(&stray, "git.example.com", "SHA256:abc", "ssh-ed25519")
            .map(drop),
    );
    assert_eq!(
        store.open_pending_every_user(&all_users(), None).unwrap(),
        []
    );
    // The refused writes left nothing behind: once the workspace has a user it is empty.
    own(&store, &stray);
    let git = store.workspace_git(&stray).unwrap();
    assert_eq!(git.repos, []);
    assert!(!git.only_pull_listed && git.only_push_listed);
    assert_eq!(store.ssh_agent_hosts(&stray).unwrap(), []);
    assert_eq!(
        store
            .open_ssh_agent_asks_every_user(&all_users(), Some(&stray))
            .unwrap(),
        []
    );
}

/// A workspace whose user row went missing (a damaged or hand-edited database) is refused like
/// one that never had a user, and deleting it still clears what it held.
#[test]
fn a_workspace_that_lost_its_user_is_refused_and_its_delete_clears_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("puddle.db");
    let open = || Store::open(&path, Arc::new(ManualClock::new(T0)), Limits::default()).unwrap();
    let lost = ws("lost");
    let store = open();
    own(&store, &lost);
    store
        .as_user(UserId::OWNER)
        .add_rule(&allow(Scope::Workspace(lost.clone()), "x.example"))
        .unwrap();
    store
        .set_env(
            UserId::OWNER,
            &EnvScope::Workspace(lost.clone()),
            &EnvName::new("A").unwrap(),
            EnvDraft::plain("1").unwrap(),
        )
        .unwrap();
    drop(store);
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute(
            "DELETE FROM workspace_owners WHERE workspace_id = 'lost'",
            [],
        )
        .unwrap();
    let store = open();
    assert!(matches!(
        store.decide(
            &EgressRequest::new(lost.clone(), host("x.example"), 443),
            SuffixAllows::Count
        ),
        Err(StoreError::UnknownWorkspace(_))
    ));
    assert!(matches!(
        store.workspace_env(&lost),
        Err(StoreError::UnknownWorkspace(_))
    ));
    let deletion = store.delete_workspace(&lost).unwrap();
    assert_eq!(deletion.rules_deleted, 1);
    let scope = Some(lost.clone());
    assert!(
        store
            .rules_every_user(&all_users())
            .iter()
            .all(|r| r.scope.workspace() != scope.as_ref())
    );
    // Its variables went with it: recorded again for the owner, it starts empty.
    own(&store, &lost);
    assert_eq!(store.workspace_env(&lost).unwrap(), []);
}

/// The proxy asks through `Policy`: both ways in refuse a nobody's workspace, so its request
/// fails closed with a reason that names the workspace.
#[test]
fn the_proxy_gets_no_answer_for_a_workspace_with_no_user() {
    let (store, _, _) = fixture();
    store
        .as_user(UserId::OWNER)
        .add_rule(&allow(Scope::Global, "owners.example"))
        .unwrap();
    let request = EgressRequest::new(ws("stray"), host("owners.example"), 443);
    let looked_up =
        puddle_types::Policy::lookup(&store, &request, SuffixAllows::Count).unwrap_err();
    let decided = puddle_types::Policy::decide(&store, &request, SuffixAllows::Count).unwrap_err();
    assert!(looked_up.reason.contains("stray"), "{}", looked_up.reason);
    assert_eq!(looked_up.reason, decided.reason);
}

#[test]
fn the_reach_across_every_user_is_handed_out_once() {
    let (store, _, _) = fixture();
    assert!(store.take_all_users().is_some());
    assert!(store.take_all_users().is_none());
}

/// What the install sees through its reach across every user takes in every user's workspaces,
/// where each user's own reads keep to theirs.
#[test]
fn the_install_sees_every_users_workspaces() {
    let (store, ann, _) = fixture();
    let all = store.take_all_users().unwrap();
    store
        .as_user(UserId::OWNER)
        .add_rule(&allow(Scope::Workspace(ws("mine")), "o.example"))
        .unwrap();
    store
        .as_user(ann)
        .add_rule(&allow(Scope::Workspace(ws("anns")), "a.example"))
        .unwrap();
    decide(&store, "mine", "mine.example");
    decide(&store, "anns", "anns.example");
    let scopes = |rules: Vec<puddle_store::Rule>| -> BTreeSet<String> {
        rules
            .into_iter()
            .filter_map(|r| r.scope.workspace().map(ToString::to_string))
            .collect()
    };
    let set =
        |names: &[&str]| -> BTreeSet<String> { names.iter().map(|n| (*n).to_owned()).collect() };
    assert_eq!(scopes(store.rules_every_user(&all)), set(&["mine", "anns"]));
    assert_eq!(scopes(store.rules(ann)), set(&["anns"]));
    let pending = |rows: Vec<puddle_store::PendingRow>| -> BTreeSet<String> {
        rows.into_iter().map(|r| r.workspace.to_string()).collect()
    };
    assert_eq!(
        pending(store.open_pending_every_user(&all, None).unwrap()),
        set(&["mine", "anns"])
    );
    assert_eq!(
        pending(store.open_pending(ann, None).unwrap()),
        set(&["anns"])
    );
}

/// Every write a second user makes is stored as theirs: no row of the seven per-user tables is
/// the owner's afterwards, so a write that forgets its user cannot pass for the owner's.
#[test]
fn every_write_as_a_second_user_leaves_no_row_of_the_owner() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let store = Store::open(&path, Arc::new(ManualClock::new(T0)), Limits::default()).unwrap();
    let ann = store.add_user(&UserName::new("Ann").unwrap()).unwrap().id;
    store.set_workspace_owner(&ws("anns"), ann).unwrap();

    let anns = store.as_user(ann);
    anns.add_rule(&allow(Scope::Global, "global.example"))
        .unwrap();
    anns.add_rule(&allow(Scope::Workspace(ws("anns")), "own.example"))
        .unwrap();
    let set = store
        .create_rule_set(ann, "Work", "", None, Actor::Api)
        .unwrap();
    let RuleSetId::User(set_id) = set.id else {
        unreachable!()
    };
    anns.add_rule(&allow(Scope::Set(set_id), "set.example"))
        .unwrap();
    store
        .switch_rule_set(ann, set.id, Some(&ws("anns")), Some(true), Actor::Api)
        .unwrap();
    for workspace in [None, Some("anns")] {
        anns.add_request_rule(&NewRequestRule {
            workspace: workspace.map(ws),
            host: puddle_types::HostPattern::parse_normalised("api.example").unwrap(),
            methods: Methods::parse(["GET"]).unwrap(),
            path: PathPattern::parse("/*").unwrap(),
            created_by: Actor::Api,
            precedence: Precedence::DEFAULT,
        })
        .unwrap();
    }
    store
        .set_env(
            ann,
            &EnvScope::Global,
            &EnvName::new("COLOUR").unwrap(),
            EnvDraft::plain("red").unwrap(),
        )
        .unwrap();
    store.create_identity(ann, draft("Work")).unwrap();
    let Decision::Pending(PendingOutcome::New(id)) = decide(&store, "anns", "ask.example") else {
        unreachable!()
    };
    store
        .as_user(ann)
        .resolve_pending(
            id,
            &Resolution {
                effect: puddle_store::Effect::Allow,
                pattern: PatternChoice::Exact,
                scope: ScopeChoice::Global,
                expires_in: None,
            },
            Actor::Api,
        )
        .unwrap();

    let conn = rusqlite::Connection::open(&path).unwrap();
    for table in [
        "rules",
        "request_rules",
        "audit",
        "rule_sets",
        "rule_set_switches",
        "env_vars",
        "identities",
    ] {
        let rows: i64 = conn
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        let owners: i64 = conn
            .query_row(
                &format!("SELECT count(*) FROM {table} WHERE user_id = 1"),
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(rows > 0, "{table}: the test wrote nothing");
        assert_eq!(owners, 0, "{table} holds a row of the owner");
    }
}

#[test]
fn a_user_cannot_decide_or_read_the_pending_row_of_another_users_workspace() {
    let (store, ann, _) = fixture();
    let Decision::Pending(PendingOutcome::New(id)) = decide(&store, "anns", "api.example") else {
        unreachable!()
    };
    assert_eq!(store.pending_owner(id).unwrap(), Some(ann));
    assert_eq!(
        store.pending_owner(PendingId::from_stored(999)).unwrap(),
        None
    );

    let owner = store.as_user(UserId::OWNER);
    assert!(matches!(
        owner.pending(id),
        Err(StoreError::UnknownPending(got)) if got == id
    ));
    assert!(matches!(
        owner.resolve_pending(id, &Resolution::allow(), Actor::Api),
        Err(StoreError::UnknownPending(got)) if got == id
    ));
    assert!(matches!(
        owner.pending(PendingId::from_stored(999)),
        Err(StoreError::UnknownPending(_))
    ));
    // A row whose workspace lost its user is nobody's: no user reads or decides it.
    let Decision::Pending(PendingOutcome::New(loose)) = decide(&store, "mine", "loose.example")
    else {
        unreachable!()
    };
    break_database(
        &store,
        "DELETE FROM workspace_owners WHERE workspace_id = 'mine'",
    );
    assert_eq!(store.pending_owner(loose).unwrap(), None);
    assert!(matches!(
        owner.pending(loose),
        Err(StoreError::UnknownPending(_))
    ));
    // Nothing changed: Ann still sees it open, and decides it.
    assert_eq!(store.as_user(ann).pending(id).unwrap().id, id);
    assert!(!allows(&store, "anns", "api.example"));
    store
        .as_user(ann)
        .resolve_pending(id, &Resolution::allow(), Actor::Api)
        .unwrap();
    assert!(allows(&store, "anns", "api.example"));
}

#[test]
fn a_user_cannot_switch_or_delete_the_request_rule_of_another_user() {
    let (store, ann, _) = fixture();
    let anns = store
        .as_user(ann)
        .add_request_rule(&NewRequestRule {
            workspace: None,
            host: puddle_types::HostPattern::parse_normalised("api.example").unwrap(),
            methods: Methods::parse(["DELETE"]).unwrap(),
            path: PathPattern::parse("/x").unwrap(),
            created_by: Actor::Api,
            precedence: Precedence::DEFAULT,
        })
        .unwrap();
    let owner = store.as_user(UserId::OWNER);
    assert!(matches!(
        owner.set_request_rule_enabled(anns.id, false, Actor::Api),
        Err(StoreError::UnknownRequestRule(id)) if id == anns.id.get()
    ));
    assert!(matches!(
        owner.delete_request_rule(anns.id, Actor::Api),
        Err(StoreError::UnknownRequestRule(id)) if id == anns.id.get()
    ));
    assert_eq!(store.request_rules(ann, None).unwrap(), vec![anns.clone()]);

    let off = store
        .as_user(ann)
        .set_request_rule_enabled(anns.id, false, Actor::Api)
        .unwrap();
    assert!(!off.enabled);
    let gone = store
        .as_user(ann)
        .delete_request_rule(anns.id, Actor::Api)
        .unwrap();
    assert_eq!(gone.id, anns.id);
    assert_eq!(store.request_rules(ann, None).unwrap(), vec![]);
}

#[test]
fn a_user_sees_and_answers_only_the_ssh_agent_questions_of_their_own_workspaces() {
    let (store, ann, _) = fixture();
    let key = "SHA256:abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQ";
    let SshAgentAskStart::Open(id) = store
        .start_ssh_agent_ask(&ws("anns"), "git.example", key, "ssh-ed25519")
        .unwrap()
    else {
        unreachable!()
    };
    let owner = store.as_user(UserId::OWNER);
    assert_eq!(owner.open_ssh_agent_asks(None).unwrap(), vec![]);
    assert!(matches!(
        owner.answer_ssh_agent_ask(&ws("anns"), id, SshAgentAnswer::Once, Actor::Api),
        Err(StoreError::UnknownSshAgentAsk(got)) if got == id
    ));
    assert_eq!(
        store.as_user(ann).open_ssh_agent_asks(None).unwrap().len(),
        1
    );
    assert_eq!(
        store
            .open_ssh_agent_asks_every_user(&all_users(), None)
            .unwrap()
            .len(),
        1
    );
    // The question is read by its workspace alone.
    assert!(store.ssh_agent_ask(&ws("mine"), id).unwrap().is_none());
    assert!(store.ssh_agent_ask(&ws("anns"), id).unwrap().is_some());
    let answered = store
        .as_user(ann)
        .answer_ssh_agent_ask(&ws("anns"), id, SshAgentAnswer::Once, Actor::Api)
        .unwrap();
    assert!(answered.state.allows());
}

#[test]
fn the_workspace_names_of_audit_records_are_read_for_their_own_user_only() {
    let (store, ann, _) = fixture();
    store.set_workspace_name(&ws("anns"), "Ann shop").unwrap();
    store
        .record_workspace_op(&NewWorkspaceOp {
            op: WorkspaceOpKind::Rename,
            workspace: Some(ws("anns")),
            user: Some(ann),
            outcome: WorkspaceOpOutcome::Succeeded,
            actor: Actor::Api,
            detail: None,
        })
        .unwrap();
    let ids: Vec<i64> = store
        .audit_lines(0, 100)
        .unwrap()
        .iter()
        .map(|(id, _)| *id)
        .collect();
    assert_eq!(ids.len(), 1);
    let names = store.audit_workspace_names(ann, &ids).unwrap();
    assert_eq!(names.get(&ids[0]).map(String::as_str), Some("Ann shop"));
    assert!(
        store
            .audit_workspace_names(UserId::OWNER, &ids)
            .unwrap()
            .is_empty()
    );
}
