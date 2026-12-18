// SPDX-License-Identifier: AGPL-3.0-or-later
use std::collections::HashMap;

use puddle_types::{Host, RuleId, SuffixAllows, UserSetId, WorkspaceId};

use super::*;
use crate::engine::{RuleIndex, Switches};
use crate::rule::{Actor, Precedence};
use crate::users::UserId;

fn rule(id: i64, scope: Scope, pattern: &str, effect: Effect) -> Rule {
    Rule {
        id: RuleId::from_stored(id),
        user: UserId::OWNER,
        scope,
        pattern: Pattern::parse(pattern).unwrap(),
        effect,
        expires_at: None,
        created_at: 0,
        created_by: Actor::Ui,
        source_pending_id: None,
        enabled: true,
        precedence: Precedence::DEFAULT,
    }
}

fn global(id: i64, pattern: &str, effect: Effect) -> Rule {
    rule(id, Scope::Global, pattern, effect)
}

fn at(mut rule: Rule, precedence: u8) -> Rule {
    rule.precedence = Precedence::new(precedence).unwrap();
    rule
}

fn ws(name: &str) -> Scope {
    Scope::Workspace(WorkspaceId::new(name).unwrap())
}

/// The covered rules of `by` among `rules` (which include it), as (id, cover), by id.
fn covers(by: &Rule, rules: &[Rule]) -> Vec<(i64, Cover)> {
    let mut found: Vec<_> = covered(by, rules, 1_000)
        .into_iter()
        .map(|c| (c.rule.id.get(), c.cover))
        .collect();
    found.sort_unstable_by_key(|(id, _)| *id);
    found
}

#[test]
fn r72_an_exact_rule_covers_only_the_same_host() {
    let by = global(1, "a.example.com", Effect::Allow);
    let rules = vec![
        by.clone(),
        global(2, "a.example.com", Effect::Allow),
        global(3, "b.example.com", Effect::Allow),
        global(4, "*.a.example.com", Effect::Allow),
        global(5, "example.com", Effect::Allow),
    ];
    assert_eq!(covers(&by, &rules), vec![(2, Cover::Redundant)]);
}

#[test]
fn r72_a_wildcard_covers_every_name_below_it_and_never_the_apex() {
    let by = global(1, "*.example.com", Effect::Allow);
    let rules = vec![
        by.clone(),
        global(2, "a.example.com", Effect::Allow),
        global(3, "b.c.example.com", Effect::Allow),
        global(4, "*.a.example.com", Effect::Allow),
        global(5, "example.com", Effect::Allow),
        global(6, "a.example.org", Effect::Allow),
        global(7, "notexample.com", Effect::Allow),
    ];
    assert_eq!(
        covers(&by, &rules),
        vec![
            (2, Cover::Redundant),
            (3, Cover::Redundant),
            (4, Cover::Redundant)
        ]
    );
}

#[test]
fn r72_a_nested_wildcard_covers_only_its_own_subtree() {
    let by = global(1, "*.a.example.com", Effect::Deny);
    let rules = vec![
        by.clone(),
        global(2, "x.a.example.com", Effect::Deny),
        global(3, "*.b.a.example.com", Effect::Deny),
        global(4, "*.example.com", Effect::Deny),
        global(5, "a.example.com", Effect::Deny),
        global(6, "x.b.example.com", Effect::Deny),
    ];
    assert_eq!(
        covers(&by, &rules),
        vec![(2, Cover::Redundant), (3, Cover::Redundant)]
    );
}

#[test]
fn r72_a_rule_of_the_other_effect_stays_or_is_named_as_overridden_never_redundant() {
    let by = global(1, "*.example.com", Effect::Allow);
    let rules = vec![
        by.clone(),
        // More specific at the same precedence: it keeps deciding.
        global(2, "a.example.com", Effect::Deny),
        // Same pattern: deny wins a full tie.
        global(3, "*.example.com", Effect::Deny),
        // A higher precedence keeps it deciding, however broad.
        at(global(4, "*.b.example.com", Effect::Deny), 7),
    ];
    assert_eq!(
        covers(&by, &rules),
        vec![(2, Cover::Stays), (3, Cover::Stays), (4, Cover::Stays)]
    );
    let higher = at(global(1, "*.example.com", Effect::Allow), 7);
    let mut rules = rules;
    rules[0] = higher.clone();
    assert_eq!(
        covers(&higher, &rules),
        vec![
            (2, Cover::Overridden),
            (3, Cover::Overridden),
            (4, Cover::Stays)
        ]
    );
}

#[test]
fn r72_only_rules_of_the_same_scope_are_covered() {
    let set = Scope::Set(UserSetId::from_stored(1));
    let by = rule(1, ws("mine"), "*.example.com", Effect::Allow);
    let rules = vec![
        by.clone(),
        rule(2, ws("mine"), "a.example.com", Effect::Allow),
        rule(3, ws("other"), "a.example.com", Effect::Allow),
        global(4, "b.example.com", Effect::Allow),
        rule(5, set.clone(), "c.example.com", Effect::Allow),
    ];
    assert_eq!(covers(&by, &rules), vec![(2, Cover::Redundant)]);
    let everywhere = global(6, "*.example.com", Effect::Allow);
    let mut with = rules;
    with.push(everywhere.clone());
    assert_eq!(covers(&everywhere, &with), vec![(4, Cover::Redundant)]);
    let in_set = rule(7, set, "*.example.com", Effect::Allow);
    with.push(in_set.clone());
    assert_eq!(covers(&in_set, &with), vec![(5, Cover::Redundant)]);
}

#[test]
fn r72_a_rule_that_outlives_the_covering_one_is_needed() {
    let mut by = global(1, "*.example.com", Effect::Allow);
    by.expires_at = Some(5_000);
    let mut sooner = global(3, "b.example.com", Effect::Allow);
    sooner.expires_at = Some(4_000);
    let mut later = global(4, "c.example.com", Effect::Allow);
    later.expires_at = Some(6_000);
    let mut same = global(5, "d.example.com", Effect::Allow);
    same.expires_at = Some(5_000);
    let rules = vec![
        by.clone(),
        global(2, "a.example.com", Effect::Allow),
        sooner,
        later,
        same,
    ];
    assert_eq!(
        covers(&by, &rules),
        vec![
            (2, Cover::Needed),
            (3, Cover::Redundant),
            (4, Cover::Needed),
            (5, Cover::Redundant)
        ]
    );
}

#[test]
fn r72_a_rule_of_the_other_effect_ranking_between_makes_a_covered_rule_needed() {
    let by = global(1, "*.example.com", Effect::Allow);
    let rules = vec![
        by.clone(),
        global(2, "*.b.example.com", Effect::Deny),
        // Without it, the deny above decides x.b.example.com.
        global(3, "x.b.example.com", Effect::Allow),
        global(4, "y.example.com", Effect::Allow),
        // A workspace deny that already outranks the covered rule there changes nothing.
        rule(5, ws("mine"), "z.example.com", Effect::Deny),
        global(6, "z.example.com", Effect::Allow),
    ];
    assert_eq!(
        covers(&by, &rules),
        vec![
            (2, Cover::Stays),
            (3, Cover::Needed),
            (4, Cover::Redundant),
            (6, Cover::Redundant)
        ]
    );
}

#[test]
fn r72_a_between_rank_rule_of_another_workspace_never_makes_a_covered_rule_needed() {
    let by = rule(1, ws("a"), "*.example.com", Effect::Allow);
    let rules = vec![
        by.clone(),
        rule(2, ws("a"), "x.b.example.com", Effect::Allow),
        rule(3, ws("a"), "*.b.example.com", Effect::Deny),
        rule(4, ws("a"), "y.c.example.com", Effect::Allow),
        rule(5, ws("b"), "*.c.example.com", Effect::Deny),
    ];
    assert_eq!(
        covers(&by, &rules),
        vec![(2, Cover::Needed), (3, Cover::Stays), (4, Cover::Redundant)]
    );
}

#[test]
fn r72_a_rule_that_is_off_or_expired_covers_nothing_and_is_not_covered() {
    let mut off = global(1, "*.example.com", Effect::Allow);
    off.enabled = false;
    let mut expired = global(2, "*.example.com", Effect::Allow);
    expired.expires_at = Some(10);
    let mut covered_off = global(3, "a.example.com", Effect::Allow);
    covered_off.enabled = false;
    let rules = vec![off.clone(), expired.clone(), covered_off];
    assert_eq!(covers(&off, &rules), vec![]);
    assert_eq!(covers(&expired, &rules), vec![]);
    let on = global(4, "*.example.com", Effect::Allow);
    let mut with = rules;
    with.push(on.clone());
    assert_eq!(covers(&on, &with), vec![]);
}

/// Removing every redundant rule leaves the engine's answer the same for every host the rules
/// name, in every workspace.
#[test]
fn r72_removing_the_redundant_rules_changes_no_answer() {
    let by = global(1, "*.example.com", Effect::Allow);
    let rules = vec![
        by.clone(),
        global(2, "*.b.example.com", Effect::Deny),
        global(3, "x.b.example.com", Effect::Allow),
        global(4, "y.example.com", Effect::Allow),
        at(global(5, "*.c.example.com", Effect::Allow), 3),
        at(global(6, "*.c.example.com", Effect::Deny), 4),
        global(7, "w.c.example.com", Effect::Allow),
        rule(8, ws("mine"), "z.example.com", Effect::Deny),
        global(9, "z.example.com", Effect::Allow),
        global(10, "*.d.example.com", Effect::Allow),
    ];
    let redundant: Vec<RuleId> = covered(&by, &rules, 1_000)
        .into_iter()
        .filter(|c| c.cover == Cover::Redundant)
        .map(|c| c.rule.id)
        .collect();
    assert_eq!(
        redundant.iter().map(|id| id.get()).collect::<Vec<_>>(),
        vec![4, 5, 7, 9, 10]
    );
    let kept: Vec<Rule> = rules
        .iter()
        .filter(|r| !redundant.contains(&r.id))
        .cloned()
        .collect();
    let owners: HashMap<WorkspaceId, UserId> = ["mine", "other"]
        .iter()
        .map(|w| (WorkspaceId::new(w).unwrap(), UserId::OWNER))
        .collect();
    let before = RuleIndex::new(rules, Vec::new(), Switches::default(), owners.clone());
    let after = RuleIndex::new(kept, Vec::new(), Switches::default(), owners);
    let hosts = [
        "a.example.com",
        "x.b.example.com",
        "q.b.example.com",
        "y.example.com",
        "w.c.example.com",
        "v.c.example.com",
        "z.example.com",
        "e.d.example.com",
    ];
    for workspace in ["mine", "other"] {
        let workspace = WorkspaceId::new(workspace).unwrap();
        for name in hosts {
            let host = Host::parse_normalised(name).unwrap();
            let effect = |index: &RuleIndex| {
                index
                    .decide(&workspace, &host, 1_000, SuffixAllows::Count)
                    .map(crate::engine::Hit::effect)
            };
            assert_eq!(effect(&before), effect(&after), "{workspace} {name}");
        }
    }
}
