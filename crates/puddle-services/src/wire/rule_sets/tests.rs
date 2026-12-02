// SPDX-License-Identifier: AGPL-3.0-or-later
use puddle_types::Rgb;

use super::*;

#[test]
fn every_system_reason_reaches_the_wire_under_its_own_name() {
    for (from, to) in [
        (
            store::SystemReason::MicrosoftServer,
            SystemReason::MicrosoftServer,
        ),
        (store::SystemReason::CodeServer, SystemReason::CodeServer),
        (store::SystemReason::DirectSsh, SystemReason::DirectSsh),
        (
            store::SystemReason::DirectSshCursor,
            SystemReason::DirectSshCursor,
        ),
        (
            store::SystemReason::DirectSshJetBrains,
            SystemReason::DirectSshJetBrains,
        ),
        (
            store::SystemReason::DirectSshZed,
            SystemReason::DirectSshZed,
        ),
        (store::SystemReason::Mise, SystemReason::Mise),
    ] {
        assert_eq!(SystemReason::from_store(from), Some(to));
    }
}

#[test]
fn a_system_managed_host_carries_its_pattern_note_reason_and_workspace() {
    let host = SystemManagedHost::from_store(store::SystemHost {
        pattern: "*.example.com",
        note: "for the editor",
        reason: store::SystemReason::CodeServer,
        workspace: Some(WorkspaceId::new("shop").unwrap()),
    })
    .unwrap();
    assert_eq!(host.pattern, "*.example.com");
    assert_eq!(host.note, "for the editor");
    assert_eq!(host.reason, SystemReason::CodeServer);
    assert_eq!(host.reason_text, store::SystemReason::CodeServer.describe());
    assert_eq!(host.workspace, Some(WorkspaceId::new("shop").unwrap()));
}

fn entry(pattern: &str) -> store::RuleSetEntryInfo {
    store::RuleSetEntryInfo {
        pattern: pattern.into(),
        effect: store::Effect::Allow,
        note: "why".into(),
        enabled: true,
        rule_id: None,
        expires_at: None,
        precedence: 0,
    }
}

fn info(id: RuleSetId) -> store::RuleSetInfo {
    store::RuleSetInfo {
        id,
        name: "Set".into(),
        description: "What".into(),
        fill: Fill::solid(Rgb::new(1, 2, 3)),
        default_on: true,
        global: None,
        overrides: Vec::new(),
        entries: Vec::new(),
        entry_count: 0,
        changed_at: None,
        created_at: None,
        default_precedence: None,
    }
}

#[test]
fn a_set_made_by_the_user_is_told_from_one_that_ships_with_puddle() {
    let user = RuleSetView::from_store(info(RuleSetId::User(
        puddle_types::UserSetId::from_stored(3),
    )));
    assert_eq!((user.kind, user.id.as_str()), (RuleSetKind::User, "user:3"));
    let built_in = RuleSetView::from_store(info(RuleSetId::BuiltIn("npm")));
    assert_eq!(
        (built_in.kind, built_in.id.as_str()),
        (RuleSetKind::BuiltIn, "builtin:npm")
    );
}

#[test]
fn a_pattern_that_starts_with_a_dot_or_a_star_dot_is_a_suffix() {
    let kind = |pattern| RuleSetEntry::from_store(entry(pattern)).pattern_kind;
    assert_eq!(kind(".example.com"), PatternKind::Suffix);
    assert_eq!(kind("*.example.com"), PatternKind::Suffix);
    assert_eq!(kind("example.com"), PatternKind::Exact);
}
