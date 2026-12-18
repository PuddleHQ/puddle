// SPDX-License-Identifier: AGPL-3.0-or-later
use puddle_settings::{Consent, ConsentKind, MICROSOFT_TERMS_VERSION, TermsVersion, UnixMillis};

use puddle_settings::ServerChoice;

use super::*;

fn microsoft(consent: bool) -> GlobalSettings {
    let mut global = GlobalSettings::default();
    global.vscode_server.server = Some(ServerChoice::Microsoft);
    if consent {
        global.consents.set(
            ConsentKind::VsCodeServer,
            Consent::Granted {
                at: UnixMillis(1),
                terms_version: TermsVersion::new(MICROSOFT_TERMS_VERSION).unwrap(),
            },
        );
    }
    global
}

#[test]
fn r41_no_editor_server_choice_or_direct_ssh_allows_a_host() {
    let ssh = WorkspaceId::new("ssh").unwrap();
    for global in [GlobalSettings::default(), microsoft(true), microsoft(false)] {
        let plan = plan(&global, &[]);
        assert!(plan.everywhere.is_empty(), "{plan:?}");
        assert!(plan.workspaces.is_empty(), "{plan:?}");
    }
    // Only mise gives a workspace a reason; a workspace with direct SSH on gets none for it.
    let plan = plan(&microsoft(true), std::slice::from_ref(&ssh));
    assert_eq!(
        plan.workspaces
            .get(&ssh)
            .map(|r| r.iter().copied().collect::<Vec<_>>()),
        Some(vec![SystemReason::Mise])
    );
}

#[test]
fn m8_the_mise_tools_set_is_hidden_exactly_while_the_global_switch_is_off() {
    // a build without the `mise` feature hides the set whatever is stored
    let hidden_unless_built_in = || {
        if puddle_settings::Tools::AVAILABLE {
            vec![]
        } else {
            vec![MISE_TOOLS_SLUG]
        }
    };
    assert_eq!(
        plan(&GlobalSettings::default(), &[])
            .hidden_sets
            .into_iter()
            .collect::<Vec<_>>(),
        hidden_unless_built_in()
    );
    let mut off = GlobalSettings::default();
    off.tools.mise = Some(false);
    assert_eq!(
        plan(&off, &[]).hidden_sets.into_iter().collect::<Vec<_>>(),
        [MISE_TOOLS_SLUG]
    );
    off.tools.mise = Some(true);
    assert_eq!(
        plan(&off, &[]).hidden_sets.into_iter().collect::<Vec<_>>(),
        hidden_unless_built_in()
    );
}

#[test]
fn mise_hosts_go_to_the_workspaces_with_mise_on_only() {
    let on = WorkspaceId::new("tools").unwrap();
    let plan = plan(&GlobalSettings::default(), std::slice::from_ref(&on));
    assert_eq!(
        plan.workspaces
            .get(&on)
            .map(|r| r.iter().copied().collect::<Vec<_>>()),
        Some(vec![SystemReason::Mise])
    );
    assert!(!plan.everywhere.contains(&SystemReason::Mise));
    assert_eq!(plan.workspaces.len(), 1);
}

#[test]
fn the_switches_decide_who_has_mise_on() {
    let mut global = GlobalSettings::default();
    let mut own = WorkspaceSettings::default();
    assert_eq!(
        mise_on(&global, &own),
        puddle_settings::Tools::AVAILABLE,
        "on by default where the layer is built in"
    );
    own.tools.mise = Some(false);
    assert!(!mise_on(&global, &own), "the workspace's own switch");
    own.tools.mise = Some(true);
    global.tools.mise = Some(false);
    assert!(!mise_on(&global, &own), "the global switch wins");
}
