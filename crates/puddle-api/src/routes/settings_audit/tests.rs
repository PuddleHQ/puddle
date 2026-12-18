// SPDX-License-Identifier: AGPL-3.0-or-later
use serde_json::json;

use super::*;

fn spelled(changes: &[Change]) -> String {
    detail(changes)
}

#[test]
fn a_value_names_the_new_one_first_and_a_missing_one_is_the_default() {
    assert_eq!(
        spelled(&[Change::value("Memory", Some("2048"), Some("4096"))]),
        "Memory 4096 (was 2048)"
    );
    assert_eq!(
        spelled(&[Change::value("Memory", None, Some("4096"))]),
        "Memory 4096 (was default)"
    );
    assert_eq!(
        spelled(&[Change::value("Memory", Some("4096"), None)]),
        "Memory default (was 4096)"
    );
    assert_eq!(on_off(true), "on");
    assert_eq!(on_off(false), "off");
}

#[test]
fn changes_are_joined_and_a_hidden_one_says_only_that_it_changed() {
    assert_eq!(
        spelled(&[
            Change::hidden("SSH agent"),
            Change::value("Direct SSH", Some("on"), Some("off"))
        ]),
        "SSH agent changed; Direct SSH off (was on)"
    );
}

#[test]
fn a_list_names_what_was_added_and_removed_and_nothing_for_the_same_set() {
    let names = |list: &[&str]| list.iter().map(ToString::to_string).collect::<Vec<_>>();
    let change = |before: &[&str], after: &[&str]| {
        Change::names("Never decrypt", &names(before), &names(after)).map(|c| spelled(&[c]))
    };
    assert_eq!(change(&["a", "b"], &["b", "a"]), None);
    assert_eq!(change(&[], &[]), None);
    assert_eq!(
        change(&["a"], &["a", "b"]),
        Some("Never decrypt added b".to_owned())
    );
    assert_eq!(
        change(&["a", "b"], &["b"]),
        Some("Never decrypt removed a".to_owned())
    );
    assert_eq!(
        change(&["a", "b"], &["b", "c"]),
        Some("Never decrypt added c; removed a".to_owned())
    );
    // Only five names are spelled out; the rest are counted.
    assert_eq!(
        change(&[], &["1", "2", "3", "4", "5", "6", "7"]),
        Some("Never decrypt added 1, 2, 3, 4, 5 and 2 more".to_owned())
    );
    assert_eq!(
        change(&[], &["1", "2", "3", "4", "5"]),
        Some("Never decrypt added 1, 2, 3, 4, 5".to_owned())
    );
}

#[test]
fn only_the_settings_that_differ_are_named_in_path_order_with_their_words() {
    let before = json!({
        "schema_version": 2,
        "workspace_defaults": {"memory": 2048, "local_toggles": {"private": false}, "cpus": 2},
        "ui": {"theme": "dark"}
    });
    let after = json!({
        "schema_version": 2,
        "workspace_defaults": {"memory": 4096, "local_toggles": {"private": true}, "cpus": 2},
        "ui": {}
    });
    assert_eq!(
        spelled(&document_changes(&before, &after)),
        "ui.theme default (was dark); All workspaces, Private networks on (was off); All workspaces, Memory 4096 (was 2048)"
    );
    assert_eq!(document_changes(&before, &before), vec![]);
    assert_eq!(document_changes(&json!({}), &json!({})), vec![]);
}

#[test]
fn a_workspace_document_drops_its_scope_from_the_words() {
    assert_eq!(
        spelled(&document_changes(
            &json!({}),
            &json!({"overrides": {"direct_ssh": true}, "ports": {"auto_forward": false}})
        )),
        "Direct SSH on (was default); Forward ports off (was default)"
    );
}

#[test]
fn a_path_nobody_labelled_is_named_by_the_path() {
    assert_eq!(label("ui.density"), "ui.density");
    assert_eq!(
        label("workspace_defaults.zoom_hotkeys"),
        "All workspaces, zoom_hotkeys"
    );
    assert_eq!(label("overrides.zoom_hotkeys"), "zoom_hotkeys");
}

#[test]
fn the_window_upkeep_the_first_run_and_a_consent_time_are_not_changes() {
    let before = json!({"first_run": {"step": "a"}, "consents": {"telemetry": {"state": "granted", "at": 1, "terms_version": "v1"}}});
    let after = json!({
        "first_run": {"step": "b", "completed_at": 5},
        "ui": {"last_seen_version": "1.0", "workspace_sort": "name"},
        "consents": {"telemetry": {"state": "granted", "at": 2, "terms_version": "v1"}}
    });
    assert_eq!(document_changes(&before, &after), vec![]);
    // A newer schema version of the same document is not a setting either.
    assert_eq!(
        document_changes(&json!({"schema_version": 1}), &json!({"schema_version": 2})),
        vec![]
    );
}

#[test]
fn a_value_that_could_hold_a_secret_or_a_path_is_never_copied() {
    let secret = "s3cret-token";
    let changes = document_changes(
        &json!({}),
        &json!({
            "ui": {"ssh_agent_pipe": secret},
            "workspace_defaults": {"editor": {
                "settings": {"token": secret},
                "keybindings": [{"key": secret}],
                "extensions": [secret]
            }},
            "overrides": {"editor": {"colour_theme": "x".repeat(65)}},
            "extra": {"list": [secret], "line": "two\nlines", "none": null}
        }),
    );
    let text = spelled(&changes);
    assert!(!text.contains(secret), "{text}");
    assert_eq!(
        text,
        "extra.line changed; extra.list changed; editor.colour_theme changed; SSH agent changed; All workspaces, editor.extensions changed; All workspaces, editor.keybindings changed; All workspaces, editor.settings changed"
    );
    assert_eq!(
        document_changes(&json!({"ui": {"theme": null}}), &json!({})),
        vec![]
    );
}

#[test]
fn a_short_plain_string_is_shown_up_to_sixty_four_characters() {
    let shown = |s: &str| spelled(&document_changes(&json!({}), &json!({"ui": {"theme": s}})));
    assert_eq!(shown("dark"), "ui.theme dark (was default)");
    let edge = "y".repeat(64);
    assert_eq!(shown(&edge), format!("ui.theme {edge} (was default)"));
    assert_eq!(shown(&format!("{edge}y")), "ui.theme changed");
}
