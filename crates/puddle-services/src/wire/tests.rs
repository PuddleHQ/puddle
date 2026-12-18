// SPDX-License-Identifier: AGPL-3.0-or-later
#[test]
fn every_cover_of_a_rule_reaches_the_wire() {
    for (from, to) in [
        (store::Cover::Redundant, CoverOutcome::Redundant),
        (store::Cover::Needed, CoverOutcome::Needed),
        (store::Cover::Stays, CoverOutcome::Stays),
        (store::Cover::Overridden, CoverOutcome::Overridden),
    ] {
        assert_eq!(CoverOutcome::from(from), to);
    }
}

#[test]
fn every_reason_a_rule_was_deleted_reaches_the_wire() {
    for (from, to) in [
        (store::RuleDeleteReason::User, RuleDeleteReason::User),
        (
            store::RuleDeleteReason::WorkspaceDeleted,
            RuleDeleteReason::WorkspaceDeleted,
        ),
        (
            store::RuleDeleteReason::SetDeleted,
            RuleDeleteReason::SetDeleted,
        ),
    ] {
        assert_eq!(RuleDeleteReason::from(from), to);
    }
}

#[test]
fn every_connection_outcome_reaches_the_wire_under_its_own_name() {
    use puddle_types::ConnectionOutcome as T;
    for (from, to, name) in [
        (T::Connected, ConnectionOutcome::Connected, "connected"),
        (
            T::UpstreamRefused,
            ConnectionOutcome::UpstreamRefused,
            "upstream_refused",
        ),
        (
            T::ConnectFailed,
            ConnectionOutcome::ConnectFailed,
            "connect_failed",
        ),
        (T::Timeout, ConnectionOutcome::Timeout, "timeout"),
    ] {
        let wire = ConnectionOutcome::from(from);
        assert_eq!(wire, to);
        assert_eq!(serde_json::to_value(wire).unwrap(), name);
        assert_eq!(from.as_str(), name);
    }
}

use std::collections::BTreeSet;
use std::time::Duration;

use puddle_types::{Host, PendingId, RuleId, WorkspaceId};
use serde_json::json;

use puddle_settings as settings;
use puddle_store as store;

use super::rules::normalise_pattern;
use super::settings_view::{WorkspacePortSwitches, colour_text};
use super::*;
use serde_json::Value;

fn keys(v: &Value) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    collect(v, "", &mut out);
    out
}

fn collect(v: &Value, prefix: &str, out: &mut BTreeSet<String>) {
    if let Value::Object(map) = v {
        for (k, child) in map {
            let path = format!("{prefix}{k}");
            if child.is_object() {
                collect(child, &format!("{path}."), out);
            } else {
                out.insert(path);
            }
        }
    }
}

/// A storage layer with every known field set, built from JSON so a new storage field shows
/// up here as an unknown field and fails the key comparison below.
fn full_layer() -> settings::WorkspaceLayer {
    let doc = json!({
        "schema_version": 1,
        "overrides": {
            "memory": 1024,
            "cpus": 2,
            "local_toggles": {
                "loopback": true, "private": false, "link_local": true,
                "metadata": false, "special": true, "company_network": true
            },
            "wildcards_reach_local": true,
            "reconnection_grace": 60,
            "zoom_hotkeys": false,
            "clipboard_read": "deny",
            "direct_ssh": true,
            "capture_logins": false,
            "warn_foreign_credentials": false,
            "accent": "teal",
            "editor": {
                "colour_theme": "Default Dark Modern", "font_size": 14,
                "extensions": ["rust-lang.rust-analyzer"],
                "keybindings": "[{\"key\":\"ctrl+j\",\"command\":\"a.b\"}]",
                "settings": "{\"editor.tabSize\":2}"
            }
        }
    });
    let loaded = settings::WorkspaceSettings::from_document(doc).unwrap();
    assert_eq!(loaded.unknown_fields, Vec::<String>::new());
    loaded.settings.overrides
}

#[test]
fn settings_layer_has_exactly_the_storage_fields() {
    let layer = full_layer();
    let storage = serde_json::to_value(&layer).unwrap();
    let wire = serde_json::to_value(SettingsLayer::from(&layer)).unwrap();
    assert_eq!(keys(&storage), keys(&wire));
    assert_eq!(
        storage, wire,
        "same names and values when every field is set"
    );
}

#[test]
fn settings_layer_round_trips_and_keeps_unknown_stored_fields() {
    let mut stored = settings::WorkspaceSettings::from_document(
        json!({"overrides": {"swap": 4, "memory": 2048}}),
    )
    .unwrap()
    .settings;
    let wire = SettingsLayer::from(&full_layer());
    wire.clone().apply_to(&mut stored.overrides).unwrap();
    assert_eq!(SettingsLayer::from(&stored.overrides), wire);
    assert_eq!(stored.to_document().unwrap()["overrides"]["swap"], 4);
    // Clearing every value leaves only the unknown field.
    SettingsLayer::default()
        .apply_to(&mut stored.overrides)
        .unwrap();
    assert_eq!(
        stored.to_document().unwrap(),
        json!({"schema_version": 1, "overrides": {"swap": 4}})
    );
}

#[test]
fn out_of_range_settings_are_refused() {
    let mut layer = settings::WorkspaceLayer::default();
    for bad in [
        SettingsLayer {
            memory: Some(1),
            ..SettingsLayer::default()
        },
        SettingsLayer {
            cpus: Some(0),
            ..SettingsLayer::default()
        },
        SettingsLayer {
            reconnection_grace: Some(1),
            ..SettingsLayer::default()
        },
    ] {
        let err = bad.apply_to(&mut layer).unwrap_err();
        assert_eq!(err.status(), axum::http::StatusCode::UNPROCESSABLE_ENTITY);
    }
}

#[test]
fn palette_choices_convert_both_ways() {
    for (wire, stored) in [
        (PaletteChoice::Pond, settings::PaletteChoice::Pond),
        (PaletteChoice::Dusk, settings::PaletteChoice::Dusk),
        (PaletteChoice::Meadow, settings::PaletteChoice::Meadow),
        (PaletteChoice::Ember, settings::PaletteChoice::Ember),
        (PaletteChoice::Graphite, settings::PaletteChoice::Graphite),
        (PaletteChoice::Custom, settings::PaletteChoice::Custom),
    ] {
        assert_eq!(settings::PaletteChoice::from(wire), stored);
        assert_eq!(PaletteChoice::from(stored), wire);
    }
}

#[test]
fn a_custom_colour_that_is_not_hex_is_refused() {
    let mut prefs = settings::UiPrefs::default();
    let bad = UiPrefs {
        custom_text: Some("teal".to_owned()),
        ..UiPrefs::default()
    };
    let err = bad.apply_to(&mut prefs).unwrap_err();
    assert_eq!(err.status(), axum::http::StatusCode::UNPROCESSABLE_ENTITY);
}

#[test]
fn the_ssh_agent_pipe_is_trimmed_blank_is_unset_and_junk_is_refused() {
    let apply = |pipe: Option<&str>| {
        let mut prefs = settings::UiPrefs::default();
        UiPrefs {
            ssh_agent_pipe: pipe.map(str::to_owned),
            ..UiPrefs::default()
        }
        .apply_to(&mut prefs)
        .map(|()| prefs.ssh_agent_pipe)
    };
    assert_eq!(
        apply(Some(" /run/agent.sock ")).unwrap().as_deref(),
        Some("/run/agent.sock")
    );
    assert_eq!(apply(Some("   ")).unwrap(), None, "blank is unset");
    assert_eq!(apply(None).unwrap(), None);
    for bad in ["/run/a\nb", "a\u{0}b", &"x".repeat(1025)] {
        let err = apply(Some(bad)).unwrap_err();
        assert_eq!(err.status(), axum::http::StatusCode::UNPROCESSABLE_ENTITY);
    }
    assert!(apply(Some(&"x".repeat(1024))).is_ok());
}

#[test]
fn the_last_seen_version_is_trimmed_blank_is_unset_and_junk_is_refused() {
    let apply = |version: Option<&str>| {
        let mut prefs = settings::UiPrefs::default();
        UiPrefs {
            last_seen_version: version.map(str::to_owned),
            ..UiPrefs::default()
        }
        .apply_to(&mut prefs)
        .map(|()| prefs.last_seen_version)
    };
    assert_eq!(apply(Some(" 0.2.1 ")).unwrap().as_deref(), Some("0.2.1"));
    assert_eq!(apply(Some("  ")).unwrap(), None, "blank is unset");
    assert_eq!(apply(None).unwrap(), None);
    for bad in ["0.2\n1", "0\u{0}2", &"1".repeat(65)] {
        let err = apply(Some(bad)).unwrap_err();
        assert_eq!(err.status(), axum::http::StatusCode::UNPROCESSABLE_ENTITY);
    }
    assert!(apply(Some(&"1".repeat(64))).is_ok());
}

#[test]
fn the_free_space_lines_are_validated_alone_and_together() {
    let apply = |warn, fail| {
        let mut prefs = settings::UiPrefs::default();
        UiPrefs {
            disk_warn_free_gb: warn,
            disk_fail_free_gb: fail,
            ..UiPrefs::default()
        }
        .apply_to(&mut prefs)
        .map(|()| prefs.disk_limits())
    };
    let lines = apply(Some(30), Some(30)).unwrap();
    assert_eq!((lines.warn().gb(), lines.fail().gb()), (30, 30));
    let defaults = apply(None, None).unwrap();
    assert_eq!((defaults.warn().gb(), defaults.fail().gb()), (20, 5));
    for bad in [
        apply(Some(0), None),
        apply(None, Some(10_001)),
        apply(Some(10), Some(11)),
        // The failure line is compared with the warning line that applies: the default 20.
        apply(None, Some(21)),
        // And a warning line under the default failure line of 5.
        apply(Some(4), None),
    ] {
        let err = bad.unwrap_err();
        assert_eq!(err.status(), axum::http::StatusCode::UNPROCESSABLE_ENTITY);
    }
}

#[test]
fn density_choices_convert_both_ways() {
    for (wire, stored) in [
        (
            DensityChoice::Comfortable,
            settings::DensityChoice::Comfortable,
        ),
        (DensityChoice::Compact, settings::DensityChoice::Compact),
    ] {
        assert_eq!(settings::DensityChoice::from(wire), stored);
        assert_eq!(DensityChoice::from(stored), wire);
    }
}

#[test]
fn workspace_sort_choices_convert_both_ways() {
    for (wire, stored) in [
        (
            WorkspaceSortChoice::Name,
            settings::WorkspaceSortChoice::Name,
        ),
        (
            WorkspaceSortChoice::Status,
            settings::WorkspaceSortChoice::Status,
        ),
        (
            WorkspaceSortChoice::Created,
            settings::WorkspaceSortChoice::Created,
        ),
    ] {
        assert_eq!(settings::WorkspaceSortChoice::from(wire), stored);
        assert_eq!(WorkspaceSortChoice::from(stored), wire);
    }
}

#[test]
fn global_request_sets_vscode_options() {
    let mut g = settings::GlobalSettings::default();
    GlobalSettingsRequest {
        workspace_defaults: SettingsLayer {
            zoom_hotkeys: Some(false),
            ..SettingsLayer::default()
        },
        vscode_server: VsCodeServer {
            server: Some(ServerChoice::Microsoft),
            telemetry: Some(true),
            auto_update: Some(false),
        },
        ui: UiPrefs {
            theme: Some(ThemeChoice::Dark),
            density: Some(DensityChoice::Compact),
            palette: Some(PaletteChoice::Custom),
            custom_accent: Some("#0A6A85".to_owned()),
            custom_background: None,
            custom_surface: None,
            custom_text: Some("#102030".to_owned()),
            notifications: Some(false),
            sound: Some(true),
            close_behaviour: Some(CloseBehaviour::Quit),
            minimize_to_tray: Some(true),
            app_icon: Some(AppIconChoice::DuckFront),
            notify_only_unfocused: Some(false),
            badge: Some(false),
            notify_oom: Some(false),
            notify_disk_full: Some(false),
            disk_warning_percent: Some(90),
            notify_unexpected_stop: Some(false),
            confirm_global_rules: Some(false),
            inbox_shortcuts: Some(false),
            start_at_login: Some(true),
            notify_low_disk_space: Some(false),
            notify_workspace_ready: Some(false),
            notify_port_listening: Some(false),
            disk_warn_free_gb: Some(50),
            disk_fail_free_gb: Some(10),
            ssh_agent_pipe: Some(r"  \\.\pipe\pageant.alice  ".to_owned()),
            log_level: Some(LogLevelChoice::Debug),
            last_seen_version: Some(" 0.2.1 ".to_owned()),
            workspace_sort: Some(WorkspaceSortChoice::Created),
            restore_running: Some(true),
        },
        tools: GlobalTools { mise: Some(false) },
        limits: Limits { max_cpus: Some(48) },
        revision: String::new(),
    }
    .apply_to(&mut g)
    .unwrap();
    assert_eq!(g.limits.max_cpus.map(puddle_types::CpuCount::get), Some(48));
    assert_eq!(g.vscode_server.server(), settings::ServerChoice::Microsoft);
    assert_eq!(g.ui.theme(), settings::ThemeChoice::Dark);
    assert_eq!(g.ui.density(), settings::DensityChoice::Compact);
    assert_eq!(g.ui.palette(), settings::PaletteChoice::Custom);
    assert_eq!(
        colour_text(g.ui.custom_accent.as_ref()).as_deref(),
        Some("#0a6a85")
    );
    assert_eq!(colour_text(g.ui.custom_background.as_ref()), None);
    assert!(!g.ui.notifications());
    assert!(g.ui.sound());
    assert_eq!(g.ui.close_behaviour(), settings::CloseBehaviour::Quit);
    assert!(g.ui.minimize_to_tray());
    assert!(g.ui.restore_running());
    assert_eq!(g.ui.app_icon(), settings::AppIconChoice::DuckFront);
    assert!(!g.ui.notify_only_unfocused());
    assert!(!g.ui.badge());
    assert!(!g.ui.notify_oom());
    assert!(!g.ui.notify_disk_full());
    assert_eq!(g.ui.disk_warning_percent().get(), 90);
    assert!(!g.ui.notify_unexpected_stop());
    assert!(!g.ui.confirm_global_rules());
    assert!(!g.ui.inbox_shortcuts());
    assert!(g.ui.start_at_login());
    assert!(!g.ui.notify_low_disk_space());
    assert!(!g.ui.notify_workspace_ready());
    assert!(!g.ui.notify_port_listening());
    let lines = g.ui.disk_limits();
    assert_eq!((lines.warn().gb(), lines.fail().gb()), (50, 10));
    assert_eq!(g.ui.ssh_agent_pipe(), Some(r"\\.\pipe\pageant.alice"));
    assert_eq!(g.ui.log_level(), settings::LogLevelChoice::Debug);
    assert_eq!(g.ui.last_seen_version.as_deref(), Some("0.2.1"));
    assert_eq!(
        g.ui.workspace_sort(),
        settings::WorkspaceSortChoice::Created
    );
    assert!(g.vscode_server.telemetry());
    assert!(!g.vscode_server.auto_update());
    assert!(!g.tools.mise());
    let view = GlobalSettingsView::new(&settings::Loaded {
        settings: g,
        migrated_from: None,
        unknown_fields: vec![],
    });
    assert_eq!(view.effective.zoom_hotkeys.source, SettingSource::Global);
    assert!(!view.effective.zoom_hotkeys.value);
    assert_eq!(view.effective.memory.source, SettingSource::Default);
}

#[test]
fn decision_request_defaults_are_narrowest() {
    let r = DecisionRequest::default()
        .into_resolution(Effect::Allow)
        .unwrap();
    assert_eq!(r, store::Resolution::allow());
    let r = DecisionRequest {
        scope: ScopeChoice::Global,
        rule_set: None,
        suffix: Some("example.com".into()),
        expires_in_secs: Some(60),
    }
    .into_resolution(Effect::Deny)
    .unwrap();
    assert_eq!(r.effect, store::Effect::Deny);
    assert_eq!(r.scope, store::ScopeChoice::Global);
    assert_eq!(
        r.pattern,
        store::PatternChoice::Suffix("example.com".into())
    );
    assert_eq!(r.expires_in, Some(Duration::from_secs(60)));
    let parsed: DecisionRequest = serde_json::from_str("{}").unwrap();
    assert_eq!(parsed, DecisionRequest::default());
    assert!(serde_json::from_str::<DecisionRequest>(r#"{"scope":"everything"}"#).is_err());
    assert!(serde_json::from_str::<DecisionRequest>(r#"{"extra":1}"#).is_err());
}

#[test]
fn a_decision_into_a_rule_set_needs_the_default_scope() {
    let parsed: DecisionRequest = serde_json::from_str(r#"{"rule_set":4}"#).unwrap();
    assert_eq!(
        parsed.into_resolution(Effect::Allow).unwrap().scope,
        store::ScopeChoice::Set(puddle_types::UserSetId::from_stored(4))
    );
    let both: DecisionRequest = serde_json::from_str(r#"{"rule_set":4,"scope":"global"}"#).unwrap();
    assert!(both.into_resolution(Effect::Allow).is_err());
}

#[test]
fn set_scopes_map_both_ways() {
    let wire =
        RuleScope::from_store(store::Scope::Set(puddle_types::UserSetId::from_stored(3))).unwrap();
    assert_eq!(wire, RuleScope::Set { set: 3 });
    assert_eq!(
        serde_json::to_value(&wire).unwrap(),
        serde_json::json!({"type": "set", "set": 3})
    );
    assert_eq!(
        store::Scope::from(wire),
        store::Scope::Set(puddle_types::UserSetId::from_stored(3))
    );
}

#[test]
fn rules_map_with_their_scope_and_pattern_kind() {
    let workspace = WorkspaceId::new("box").unwrap();
    let rule = store::Rule {
        id: RuleId::from_stored(3),
        user: store::UserId::OWNER,
        scope: store::Scope::Workspace(workspace),
        pattern: store::Pattern::parse("*.example.com").unwrap(),
        effect: store::Effect::Deny,
        expires_at: None,
        created_at: 5,
        created_by: store::Actor::Ui,
        source_pending_id: Some(PendingId::from_stored(9)),
        enabled: false,
        precedence: store::Precedence::new(7).unwrap(),
    };
    let wire = Rule::from_store(rule).unwrap();
    assert_eq!(
        serde_json::to_value(&wire).unwrap(),
        json!({
            "id": 3, "scope": {"type": "workspace", "workspace": "box"},
            "pattern": "*.example.com", "pattern_kind": "suffix", "effect": "deny",
            "expires_at": null, "created_at": 5, "created_by": "ui",
            "source_pending_id": 9, "enabled": false, "precedence": 7
        })
    );
    assert_eq!(
        serde_json::to_value(RuleScope::Global).unwrap(),
        json!({"type": "global"})
    );
    // Input is normalised, not refused: case, punycode, a trailing dot, a wildcard.
    let typed = NewRuleRequest {
        scope: RuleScope::Global,
        pattern: "  *.Bücher.Example.COM. ".into(),
        effect: Effect::Allow,
        expires_at: None,
        precedence: None,
        confirm_provider_suffix: false,
    };
    assert_eq!(
        typed.into_new_rule().unwrap().0.pattern.to_string(),
        ".xn--bcher-kva.example.com"
    );
    let new = NewRuleRequest {
        scope: RuleScope::Global,
        pattern: "example.com".into(),
        effect: Effect::Allow,
        expires_at: None,
        precedence: Some(9),
        confirm_provider_suffix: false,
    }
    .into_new_rule()
    .unwrap();
    assert_eq!(new.1, Some(store::Precedence::new(9).unwrap()));
    let new = new.0;
    assert_eq!(new.pattern.to_string(), "example.com");
    assert_eq!(new.created_by, store::Actor::Api);
    assert!(
        NewRuleRequest {
            scope: RuleScope::Global,
            pattern: "*.com".into(),
            effect: Effect::Allow,
            expires_at: None,
            precedence: None,
            confirm_provider_suffix: false,
        }
        .into_new_rule()
        .is_err()
    );
    for bad in [0, 10, 255] {
        let refused = NewRuleRequest {
            scope: RuleScope::Global,
            pattern: "example.com".into(),
            effect: Effect::Allow,
            expires_at: None,
            precedence: Some(bad),
            confirm_provider_suffix: false,
        }
        .into_new_rule()
        .unwrap_err();
        assert!(
            refused.message().contains("precedence"),
            "{}",
            refused.message()
        );
    }
}

#[test]
fn pending_rows_always_carry_every_field() {
    let row = store::PendingRow {
        id: PendingId::from_stored(1),
        workspace: WorkspaceId::new("box").unwrap(),
        host: Host::parse_normalised("example.com").unwrap(),
        port: 443,
        first_seen: 1,
        last_seen: 2,
        attempts: 3,
        state: store::PendingState::Requested,
        decided_at: None,
        decided_by: None,
        rule_id: None,
        rule_set: Some("system".into()),
        program: puddle_types::Program::sanitise("pip"),
        exact_only: false,
    };
    let v = serde_json::to_value(PendingRequest::from_store(row).unwrap()).unwrap();
    assert_eq!(v["rule_set"], "system");
    assert_eq!(v["program"], "pip");
    assert_eq!(v["decided_at"], Value::Null);
    assert_eq!(v["decided_by"], Value::Null);
    assert_eq!(v["rule_id"], Value::Null);
    assert_eq!(v["state"], "requested");
    for (state, text) in [
        (store::PendingState::Allowed, "allowed"),
        (store::PendingState::Denied, "denied"),
        (store::PendingState::Expired, "expired"),
    ] {
        assert_eq!(
            serde_json::to_value(PendingState::from(state)).unwrap(),
            text
        );
    }
    for (actor, text) in [
        (store::ActorWire::Cli, "cli"),
        (store::ActorWire::Ui, "ui"),
        (store::ActorWire::Api, "api"),
        (store::ActorWire::System, "system"),
        (store::ActorWire::WorkspaceCreate, "workspace_create"),
    ] {
        assert_eq!(serde_json::to_value(Actor::from(actor)).unwrap(), text);
    }
    for (actor, text) in [
        (store::Actor::Cli, "cli"),
        (store::Actor::Api, "api"),
        (store::Actor::System, "system"),
    ] {
        assert_eq!(
            serde_json::to_value(Actor::from_store(actor).unwrap()).unwrap(),
            text
        );
    }
}

#[test]
fn consents_map_and_validate_terms() {
    let granted = ConsentRequest {
        decision: ConsentDecision::Granted,
        terms_version: "v1".into(),
    }
    .into_consent(42)
    .unwrap();
    assert_eq!(
        serde_json::to_value(Consent::from(&granted)).unwrap(),
        json!({"state": "granted", "at": 42, "terms_version": "v1"})
    );
    let declined = ConsentRequest {
        decision: ConsentDecision::Declined,
        terms_version: "v1".into(),
    }
    .into_consent(1)
    .unwrap();
    assert!(matches!(Consent::from(&declined), Consent::Declined { .. }));
    assert!(
        ConsentRequest {
            decision: ConsentDecision::Granted,
            terms_version: "has space".into(),
        }
        .into_consent(1)
        .is_err()
    );
    let mut all = settings::Consents::default();
    all.set(
        settings::ConsentKind::from(ConsentKind::CrashReports),
        granted,
    );
    let wire = Consents::from(&all);
    assert_eq!(wire.telemetry, Consent::NotAsked);
    assert!(matches!(wire.crash_reports, Consent::Granted { .. }));
    assert_eq!(
        settings::ConsentKind::from(ConsentKind::VscodeServer),
        settings::ConsentKind::VsCodeServer
    );
    assert_eq!(
        serde_json::to_value(ConsentKind::VscodeServer).unwrap(),
        "vscode_server"
    );
}

#[test]
fn clipboard_and_effect_map_both_ways() {
    for c in [
        ClipboardRead::Ask,
        ClipboardRead::Allow,
        ClipboardRead::Deny,
    ] {
        assert_eq!(ClipboardRead::from(settings::ClipboardRead::from(c)), c);
    }
    for e in [Effect::Allow, Effect::Deny] {
        assert_eq!(Effect::from(store::Effect::from(e)), e);
    }
}

#[test]
fn patterns_are_normalised_with_the_proxy_normaliser() {
    for (input, want) in [
        ("example.com", (false, "example.com")),
        ("EXAMPLE.com.", (false, "example.com")),
        ("*.Example.Com", (true, "example.com")),
        ("Bücher.example", (false, "xn--bcher-kva.example")),
        ("\t10.0.0.1\n", (false, "10.0.0.1")),
        ("[2001:DB8::1]", (false, "2001:db8::1")),
        ("2001:DB8:0::1", (false, "2001:db8::1")),
    ] {
        assert_eq!(
            normalise_pattern("pattern", input).unwrap(),
            (want.0, want.1.to_owned()),
            "{input:?}"
        );
    }
}

#[test]
fn patterns_that_are_not_hosts_are_refused_naming_the_field() {
    for (input, why) in [
        ("", "invalid host"),
        ("https://example.com/a", "not a URL"),
        ("user@example.com", "not a URL"),
        ("example.com/path", "not a URL"),
        ("example.com:443", "leave the port out"),
        ("*.example.com:8080", "leave the port out"),
        (".example.com", "write a suffix as"),
        ("a b.example", "invalid host"),
        ("127.1", "canonical"),
        ("exa*mple.com", "invalid host"),
        ("-.", "invalid host"),
    ] {
        let err = normalise_pattern("suffix", input).unwrap_err();
        assert_eq!(err.status(), axum::http::StatusCode::UNPROCESSABLE_ENTITY);
        let body = format!("{err:?}");
        assert!(body.contains("suffix: "), "{input:?}: {body}");
        assert!(body.contains(why), "{input:?}: {body}");
    }
}

#[test]
fn a_decision_suffix_is_normalised_too() {
    let r = DecisionRequest {
        scope: ScopeChoice::Workspace,
        rule_set: None,
        suffix: Some("*.GitHub.COM".into()),
        expires_in_secs: None,
    }
    .into_resolution(Effect::Allow)
    .unwrap();
    assert_eq!(r.pattern, store::PatternChoice::Suffix("github.com".into()));
    assert!(
        DecisionRequest {
            scope: ScopeChoice::Workspace,
            rule_set: None,
            suffix: Some("https://github.com".into()),
            expires_in_secs: None,
        }
        .into_resolution(Effect::Allow)
        .is_err()
    );
}

#[test]
fn audit_types_and_outcomes_cover_the_stores() {
    let tags: Vec<&str> = [
        AuditType::Connection,
        AuditType::PendingCreated,
        AuditType::PendingDecided,
        AuditType::PendingExpired,
        AuditType::PendingSuppressed,
        AuditType::RuleCreated,
        AuditType::RuleUpdated,
        AuditType::RuleSwitched,
        AuditType::RuleDeleted,
        AuditType::RulesAbsorbed,
        AuditType::RuleExpired,
        AuditType::RequestRuleCreated,
        AuditType::RequestRuleDeleted,
        AuditType::RuleSetCreated,
        AuditType::RuleSetUpdated,
        AuditType::RuleSetDeleted,
        AuditType::RuleSetSwitched,
        AuditType::RuleSetChanged,
        AuditType::SystemManagedChanged,
        AuditType::WorkspaceOp,
        AuditType::AuditTrimmed,
    ]
    .into_iter()
    .map(AuditType::tag)
    .collect();
    assert_eq!(tags, store::AuditRecord::KINDS);
    for kind in [AuditType::PendingCreated, AuditType::RuleExpired] {
        assert_eq!(serde_json::to_value(kind).unwrap(), kind.tag());
    }
    for (wire, domain) in [
        (AuditOutcome::Allow, store::AuditOutcome::Allow),
        (AuditOutcome::Deny, store::AuditOutcome::Deny),
        (AuditOutcome::Pending, store::AuditOutcome::Pending),
        (AuditOutcome::Blocked, store::AuditOutcome::Blocked),
        (AuditOutcome::Expired, store::AuditOutcome::Expired),
        (AuditOutcome::Succeeded, store::AuditOutcome::Succeeded),
        (AuditOutcome::Failed, store::AuditOutcome::Failed),
    ] {
        assert_eq!(
            serde_json::to_value(wire).unwrap(),
            domain.as_str(),
            "{wire:?}"
        );
        assert_eq!(store::AuditOutcome::from(wire), domain);
    }
}

#[test]
fn rule_set_records_serialise_as_stored() {
    let set = serde_json::json!({
        "id": 3, "name": "Work", "description": "", "created_at": 1, "created_by": "ui",
        "fill": {"kind": "solid", "color": "#0a6a85"}, "default_precedence": null
    });
    let rule = serde_json::json!({
        "id": 9, "scope": "set", "workspace_id": null, "set_id": 3, "pattern_kind": "exact",
        "pattern": "a.example", "effect": "deny", "expires_at": null, "created_at": 1,
        "created_by": "ui", "source_pending_id": null, "precedence": 5
    });
    let pending = serde_json::json!({
        "id": 2, "workspace_id": "box", "host": "open-vsx.org", "port": 443, "first_seen": 1,
        "last_seen": 1, "attempts": 1, "state": "allowed", "decided_at": 2,
        "decided_by": "system", "rule_id": null, "rule_set": "system", "program": null
    });
    for stored in [
        serde_json::json!({"type": "rule_set_created", "ts": 1, "rule_set": set, "actor": "ui"}),
        serde_json::json!({"type": "rule_set_updated", "ts": 1, "before": set, "rule_set": set, "actor": "api"}),
        serde_json::json!({"type": "rule_set_deleted", "ts": 1, "rule_set": set, "actor": "ui"}),
        serde_json::json!({"type": "rule_set_switched", "ts": 1, "set_id": "builtin:github",
                "workspace_id": null, "enabled": null, "actor": "ui"}),
        serde_json::json!({"type": "rule_set_changed", "ts": 1, "set_id": "builtin:github",
                "added": ["api.github.com"], "removed": []}),
        serde_json::json!({"type": "system_managed_changed", "ts": 1, "workspace_id": "box",
                "added": ["mise"], "removed": []}),
        serde_json::json!({"type": "rule_deleted", "ts": 1, "rule": rule, "reason": "set_deleted",
                "actor": "ui"}),
        serde_json::json!({"type": "pending_decided", "ts": 1, "pending": pending}),
    ] {
        let record: store::AuditRecord = serde_json::from_value(stored.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(AuditRecord::from(record)).unwrap(),
            stored
        );
    }
    // A request record names its program when the agent named one.
    let named = serde_json::json!({"type": "pending_created", "ts": 1,
        "pending": {"id": 2, "workspace_id": "box", "host": "pypi.org", "port": 443,
            "first_seen": 1, "last_seen": 1, "attempts": 1, "state": "requested",
            "decided_at": null, "decided_by": null, "rule_id": null, "rule_set": null,
            "program": "pip"}});
    let record: store::AuditRecord = serde_json::from_value(named.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(AuditRecord::from(record)).unwrap(),
        named
    );
    // A set recorded before sets had a colour reads, and the wire says `null` for it.
    let old = serde_json::json!({"type": "rule_set_created", "ts": 1, "actor": "ui",
            "rule_set": {"id": 3, "name": "Work", "description": "", "created_at": 1,
                         "created_by": "ui"}});
    let record: store::AuditRecord = serde_json::from_value(old).unwrap();
    assert_eq!(
        serde_json::to_value(AuditRecord::from(record)).unwrap()["rule_set"]["fill"],
        Value::Null
    );
    // A rule, a rule on method and path and a built-in entry switched read back as they were written.
    for (kind, tag) in [
        (store::RuleSwitchKind::Rule, "rule"),
        (store::RuleSwitchKind::RequestRule, "request_rule"),
        (store::RuleSwitchKind::BuiltinEntry, "builtin_entry"),
    ] {
        let record = store::AuditRecord::RuleSwitched {
            ts: 5,
            kind,
            id: Some(3),
            set_id: Some("builtin:github".into()),
            pattern: "api.github.com".into(),
            workspace_id: None,
            enabled: false,
            actor: store::ActorWire::Ui,
        };
        assert_eq!(
            serde_json::to_value(AuditRecord::from(record)).unwrap(),
            serde_json::json!({"type": "rule_switched", "ts": 5, "kind": tag, "id": 3,
                "set_id": "builtin:github", "pattern": "api.github.com",
                "workspace_id": null, "enabled": false, "actor": "ui"})
        );
    }
    // A reason this Puddle doesn't know (a later one's, or an editor reason of an earlier one,
    // which this one removes) is served by name, so the record still says what changed.
    let other = serde_json::json!({"type": "system_managed_changed", "ts": 1,
            "workspace_id": null, "added": ["zed"], "removed": ["code_server"]});
    let record: store::AuditRecord = serde_json::from_value(other.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(AuditRecord::from(record)).unwrap(),
        other
    );
}

/// The wire carries the refused address and the code of an IP-rule deny as stored.
#[test]
fn an_ip_rule_refusal_reaches_the_wire() {
    let stored = serde_json::json!({
        "type": "connection", "ts": 5, "workspace_id": "box", "origin": "workspace", "host": "example.com",
        "port": 443, "resolved_ip": "10.0.0.9", "decision": "deny", "reason": "rule", "rule_id": 4,
        "refused_address": "10.0.0.9", "refused_reason": "ip_rule", "pending_id": null, "binding_id": null,
        "injected": false, "unswapped_stand_ins": [], "scrubbed_stand_ins": [], "foreign_credentials": [], "answer_credentials": [], "method": null, "path": null,
        "path_truncated": false, "bytes_up": 0, "bytes_down": 0, "count": null
    });
    let record: store::AuditRecord = serde_json::from_value(stored).unwrap();
    let wire = serde_json::to_value(AuditRecord::from(record)).unwrap();
    assert_eq!(wire["refused_address"], "10.0.0.9");
    assert_eq!(wire["refused_reason"], "ip_rule");
}

/// The kinds of foreign credential reach the wire as stored, and a record written before the
/// field existed reads as none.
#[test]
fn foreign_credential_kinds_reach_the_wire_and_an_old_record_has_none() {
    let mut stored = serde_json::json!({
        "type": "connection", "ts": 5, "workspace_id": "box", "origin": "workspace", "host": "example.com",
        "port": 443, "resolved_ip": null, "decision": "allow", "reason": "rule", "rule_id": 4,
        "pending_id": null, "binding_id": null, "injected": false, "method": null, "path": null,
        "path_truncated": false, "bytes_up": 0, "bytes_down": 0, "count": null
    });
    let old: store::AuditRecord = serde_json::from_value(stored.clone()).unwrap();
    let wire = serde_json::to_value(AuditRecord::from(old)).unwrap();
    assert_eq!(wire["foreign_credentials"], serde_json::json!([]));
    stored["foreign_credentials"] = serde_json::json!(["github_token", "git_authorization"]);
    let record: store::AuditRecord = serde_json::from_value(stored).unwrap();
    let wire = serde_json::to_value(AuditRecord::from(record)).unwrap();
    assert_eq!(
        wire["foreign_credentials"],
        serde_json::json!(["github_token", "git_authorization"])
    );
}

/// The kinds of unknown token reach the wire as stored, and an old record has none.
#[test]
fn unknown_token_kinds_reach_the_wire_and_an_old_record_has_none() {
    let mut stored = serde_json::json!({
        "type": "connection", "ts": 5, "workspace_id": "box", "origin": "workspace", "host": "example.com",
        "port": 443, "resolved_ip": null, "decision": "allow", "reason": "rule", "rule_id": 4,
        "pending_id": null, "binding_id": null, "injected": false, "method": null, "path": null,
        "path_truncated": false, "bytes_up": 0, "bytes_down": 0, "count": null
    });
    let old: store::AuditRecord = serde_json::from_value(stored.clone()).unwrap();
    let wire = serde_json::to_value(AuditRecord::from(old)).unwrap();
    assert_eq!(wire["answer_credentials"], serde_json::json!([]));
    stored["answer_credentials"] = serde_json::json!(["npm_token"]);
    let record: store::AuditRecord = serde_json::from_value(stored).unwrap();
    let wire = serde_json::to_value(AuditRecord::from(record)).unwrap();
    assert_eq!(wire["answer_credentials"], serde_json::json!(["npm_token"]));
}

/// A record written before the company-network fields existed reads them as `null`.
#[test]
fn a_record_without_a_category_reads_as_none() {
    let stored = serde_json::json!({
        "type": "connection", "ts": 5, "workspace_id": "box", "origin": "workspace", "host": "example.com",
        "port": 443, "decision": "deny", "reason": "toggle:company_network", "rule_id": null,
        "pending_id": null, "binding_id": null, "injected": false, "unswapped_stand_ins": [],
        "method": null, "path": null, "path_truncated": false, "bytes_up": 0, "bytes_down": 0, "count": null
    });
    let record: store::AuditRecord = serde_json::from_value(stored).unwrap();
    let wire = serde_json::to_value(AuditRecord::from(record)).unwrap();
    assert_eq!(wire["category"], Value::Null);
    assert_eq!(wire["signal"], Value::Null);
    assert_eq!(wire["reason"], "toggle:company_network");
}

/// The typed record serialises to the very JSON the store wrote, so the API adds no layer
/// that could drop or rename a field, including `upstream` and records older than it.
#[test]
fn typed_audit_records_serialise_as_stored() {
    let stored = serde_json::json!({
        "type": "connection", "ts": 5, "workspace_id": "box", "origin": "workspace", "host": "example.com",
        "port": 443, "resolved_ip": "93.184.216.34", "upstream": "PROXY corp:3128",
        "decision": "allow", "outcome": "connected", "reason": "rule", "rule_id": 4, "rule_set": "user:2",
        "request_rule": 3, "refused_address": "10.0.0.8", "refused_reason": "toggle:private", "category": "company_network", "signal": "dns_suffix", "pending_id": null, "binding_id": null, "injected": false, "unswapped_stand_ins": [], "scrubbed_stand_ins": [], "foreign_credentials": [], "answer_credentials": [],
        "protocol": "http", "method": "GET", "path": "/", "git_operation": "push",
        "path_truncated": false, "bytes_up": 1, "bytes_down": 2, "count": null
    });
    let record: store::AuditRecord = serde_json::from_value(stored.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(AuditRecord::from(record)).unwrap(),
        stored
    );
    // Written before `request_rule` existed.
    let mut before_rules = stored.clone();
    before_rules.as_object_mut().unwrap().remove("request_rule");
    let record: store::AuditRecord = serde_json::from_value(before_rules).unwrap();
    let back = serde_json::to_value(AuditRecord::from(record)).unwrap();
    assert_eq!(back["request_rule"], Value::Null);
    // Written before `upstream` existed.
    let mut old = stored;
    old.as_object_mut().unwrap().remove("upstream");
    let record: store::AuditRecord = serde_json::from_value(old.clone()).unwrap();
    let mut back = serde_json::to_value(AuditRecord::from(record)).unwrap();
    assert_eq!(back["upstream"], Value::Null);
    back.as_object_mut().unwrap().remove("upstream");
    assert_eq!(back, old);
    // Written before `origin` existed: a workspace's connection.
    let mut older = serde_json::to_value(AuditRecord::from(
        serde_json::from_value::<store::AuditRecord>(old).unwrap(),
    ))
    .unwrap();
    older.as_object_mut().unwrap().remove("origin");
    let record: store::AuditRecord = serde_json::from_value(older).unwrap();
    let back = serde_json::to_value(AuditRecord::from(record)).unwrap();
    assert_eq!(back["origin"], "workspace");
    assert_eq!(back["workspace_id"], "box");
    // Puddle's own connection: no workspace.
    let mut own = back;
    own["origin"] = "puddle".into();
    own["workspace_id"] = Value::Null;
    let record: store::AuditRecord = serde_json::from_value(own.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(AuditRecord::from(record)).unwrap(),
        own
    );
}

#[test]
fn the_ssh_agent_audit_kinds_reach_the_wire_under_their_own_names() {
    for (from, name) in [
        (store::WorkspaceOpKind::SshAgentSigned, "ssh_agent_signed"),
        (store::WorkspaceOpKind::SshAgentRefused, "ssh_agent_refused"),
        (
            store::WorkspaceOpKind::SshAgentAnswered,
            "ssh_agent_answered",
        ),
        (
            store::WorkspaceOpKind::AuditRetentionChanged,
            "audit_retention_changed",
        ),
        (store::WorkspaceOpKind::AuditPruned, "audit_pruned"),
        (store::WorkspaceOpKind::SettingsChanged, "settings_changed"),
    ] {
        assert_eq!(
            serde_json::to_value(WorkspaceOpKind::from(from)).unwrap(),
            name
        );
    }
}

#[test]
fn every_theme_and_close_behaviour_converts_both_ways() {
    for (wire, stored) in [
        (ThemeChoice::System, settings::ThemeChoice::System),
        (ThemeChoice::Light, settings::ThemeChoice::Light),
        (ThemeChoice::Dark, settings::ThemeChoice::Dark),
    ] {
        assert_eq!(settings::ThemeChoice::from(wire), stored);
        assert_eq!(ThemeChoice::from(stored), wire);
    }
    for (wire, stored) in [
        (CloseBehaviour::Tray, settings::CloseBehaviour::Tray),
        (CloseBehaviour::Quit, settings::CloseBehaviour::Quit),
    ] {
        assert_eq!(settings::CloseBehaviour::from(wire), stored);
        assert_eq!(CloseBehaviour::from(stored), wire);
    }
}

/// A name this version has no word for reads as the field's default, so the record never
/// carries a value the contract's enums do not list; `reason` is free text and stays.
#[test]
fn a_name_from_another_version_reads_as_the_default() {
    let stored = serde_json::json!({
        "type": "connection", "ts": 5, "workspace_id": "box", "origin": "workspace", "host": "example.com",
        "port": 443, "resolved_ip": null, "decision": "allow", "reason": "limit:from_the_future", "rule_id": 4,
        "pending_id": null, "binding_id": null, "injected": false, "method": null, "path": null,
        "foreign_credentials": ["a_new_kind", "github_token"],
        "answer_credentials": ["another_new_kind", "jwt_with_refresh_token"],
        "category": "a_new_category", "signal": "a_new_signal",
        "path_truncated": false, "bytes_up": 0, "bytes_down": 0, "count": null
    });
    let record: store::AuditRecord = serde_json::from_value(stored).unwrap();
    let wire = serde_json::to_value(AuditRecord::from(record)).unwrap();
    assert_eq!(wire["reason"], "limit:from_the_future");
    assert_eq!(
        wire["foreign_credentials"],
        serde_json::json!(["github_token"])
    );
    assert_eq!(
        wire["answer_credentials"],
        serde_json::json!(["jwt_with_refresh_token"])
    );
    assert_eq!(wire["category"], Value::Null);
    assert_eq!(wire["signal"], Value::Null);
}

#[test]
fn a_global_save_is_current_only_while_the_covered_settings_are_unchanged() {
    let mut g = settings::GlobalSettings::default();
    let load = |g: &settings::GlobalSettings| {
        GlobalSettingsView::new(&settings::Loaded {
            settings: g.clone(),
            migrated_from: None,
            unknown_fields: vec![],
        })
    };
    let revision = load(&g).revision;
    assert_eq!(revision, load(&g).revision);
    let save = |revision: String| GlobalSettingsRequest {
        revision,
        ..GlobalSettingsRequest::default()
    };
    assert!(save(revision.clone()).matches(&g));
    assert!(!save(String::new()).matches(&g));
    g.tools.mise = Some(false);
    assert!(!save(revision).matches(&g));
    assert!(save(load(&g).revision).matches(&g));
}

#[test]
fn every_connection_decision_origin_and_protocol_reaches_the_wire_as_itself() {
    use puddle_types::{ConnectionDecision as D, ConnectionOrigin as O, ConnectionProtocol as P};
    assert_eq!(
        ConnectionDecision::from(D::Allow),
        ConnectionDecision::Allow
    );
    assert_eq!(ConnectionDecision::from(D::Deny), ConnectionDecision::Deny);
    assert_eq!(
        ConnectionDecision::from(D::Pending),
        ConnectionDecision::Pending
    );
    assert_eq!(ConnectionOrigin::from(O::Puddle), ConnectionOrigin::Puddle);
    assert_eq!(
        ConnectionOrigin::from(O::Workspace),
        ConnectionOrigin::Workspace
    );
    assert_eq!(O::from(ConnectionOrigin::Puddle), O::Puddle);
    assert_eq!(O::from(ConnectionOrigin::Workspace), O::Workspace);
    assert_eq!(ConnectionProtocol::from(P::Ssh), ConnectionProtocol::Ssh);
    assert_eq!(ConnectionProtocol::from(P::Http), ConnectionProtocol::Http);
}

#[test]
fn a_session_grant_shows_its_user_and_device_and_never_the_token() {
    let grant = SessionGrant {
        access_token: "tok-secret-value".into(),
        expires_at: 5,
        user: UserView {
            id: 1,
            name: "ann".into(),
            role: UserRole::Owner,
        },
        device: DeviceView {
            id: 2,
            name: "browser".into(),
            created_at: 1,
            last_seen_at: 2,
            expires_at: 3,
            current: true,
        },
    };
    let shown = format!("{grant:?}");
    assert!(shown.starts_with("SessionGrant {"), "{shown}");
    assert!(
        shown.contains("ann") && shown.contains("browser"),
        "{shown}"
    );
    assert!(!shown.contains("tok-secret-value"), "{shown}");
}

#[test]
fn every_listing_a_found_account_came_from_has_its_wire_name() {
    use puddle_secrets::Listing;
    assert_eq!(FoundVia::from_listing(Listing::GhAuthStatus), FoundVia::Gh);
    assert_eq!(
        FoundVia::from_listing(Listing::GcmGithub),
        FoundVia::GcmGithub
    );
    assert_eq!(
        FoundVia::from_listing(Listing::GcmAzureRepos),
        FoundVia::GcmAzureRepos
    );
}

#[test]
fn a_secret_place_keeps_the_stored_one_only_when_none_is_given() {
    use store::SecretPlace as Stored;
    let into = |place, stored| SecretPlace::into_store(place, stored).unwrap();
    assert_eq!(into(None, Some(Stored::Path)), Stored::Path);
    assert_eq!(
        into(Some(SecretPlace::Header {}), Some(Stored::Path)),
        Stored::Header
    );
    assert_eq!(into(Some(SecretPlace::Path {}), None), Stored::Path);
    assert!(matches!(
        into(Some(SecretPlace::Query { name: "key".into() }), None),
        Stored::Query(name) if name.as_str() == "key"
    ));
    assert!(
        SecretPlace::into_store(Some(SecretPlace::Query { name: "a&b".into() }), None).is_err()
    );
}

#[test]
fn every_first_run_step_keeps_the_id_the_ui_uses() {
    for (step, id) in [
        (FirstRunStep::Welcome, "welcome"),
        (FirstRunStep::Check, "check"),
        (FirstRunStep::Certificates, "certificates"),
        (FirstRunStep::Connect, "connect"),
        (FirstRunStep::Interception, "interception"),
        (FirstRunStep::Look, "look"),
        (FirstRunStep::Done, "done"),
    ] {
        assert_eq!(step.id(), id);
        assert_eq!(serde_json::to_value(step).unwrap(), id);
    }
}

#[test]
fn a_workspace_interception_choice_stands_for_its_override() {
    use puddle_types::InterceptionMode as M;
    assert_eq!(WorkspaceMode::Inherit.own(), None);
    assert_eq!(WorkspaceMode::All.own(), Some(M::All));
    assert_eq!(
        WorkspaceMode::AllExceptCurated.own(),
        Some(M::AllExceptCurated)
    );
    assert_eq!(WorkspaceMode::KnownOnly.own(), Some(M::KnownOnly));
}

#[test]
fn a_host_that_is_not_a_url_is_refused_whichever_url_character_it_holds() {
    for input in ["a.com/x", "u@a.com", "a.com?x", "a.com#x"] {
        let err = normalise_pattern("host", input).unwrap_err();
        assert_eq!(
            err.message(),
            "host: give a host name, not a URL",
            "{input}"
        );
    }
    assert_eq!(
        normalise_pattern("host", "a.com").unwrap(),
        (false, "a.com".into())
    );
}

#[test]
fn the_editor_extension_list_may_hold_the_most_and_no_more() {
    let apply = |count: usize| {
        let ids = (0..count).map(|i| format!("pub.ext{i}")).collect();
        let layer = SettingsLayer {
            editor: EditorSettings {
                extensions: Some(ids),
                ..EditorSettings::default()
            },
            ..SettingsLayer::default()
        };
        layer.apply_to(&mut settings::WorkspaceLayer::default())
    };
    assert!(apply(settings::MAX_EXTENSIONS).is_ok());
    assert!(apply(settings::MAX_EXTENSIONS + 1).is_err());
}

#[test]
fn the_tool_switches_and_the_ui_preferences_keep_their_values_on_the_wire() {
    let mut tools = settings::WorkspaceTools::default();
    tools.mise = Some(false);
    tools.repo_code = Some(true);
    let wire = WorkspaceTools::from(&tools);
    assert_eq!((wire.mise, wire.repo_code), (Some(false), Some(true)));

    let mut prefs = settings::UiPrefs::default();
    prefs.notifications = Some(true);
    prefs.sound = Some(false);
    let wire = UiPrefs::from(&prefs);
    assert_eq!((wire.notifications, wire.sound), (Some(true), Some(false)));
}

#[test]
fn a_start_folder_request_with_a_path_gives_that_folder() {
    let set = StartFolderRequest {
        path: Some("src/app".into()),
    }
    .into_start_folder()
    .unwrap();
    assert_eq!(set.unwrap().to_string(), "src/app");
    assert_eq!(
        StartFolderRequest { path: None }
            .into_start_folder()
            .unwrap(),
        None
    );
}

#[test]
fn a_new_workspace_request_lists_the_local_paths_of_its_repositories() {
    let request: NewWorkspaceRequest = serde_json::from_value(json!({
        "name": "shop",
        "repositories": [
            {"url": "https://github.com/acme/api", "local_path": "C:/src/api"},
            {"url": "https://github.com/acme/web"},
            {"url": "https://github.com/acme/ops", "local_path": "C:/src/ops"},
        ],
    }))
    .unwrap();
    assert_eq!(request.local_paths(), ["C:/src/api", "C:/src/ops"]);
}

#[test]
fn a_retired_field_is_still_read_whatever_it_holds() {
    for value in [json!(null), json!("https://github.com/acme/api"), json!(7)] {
        let request: NewWorkspaceRequest =
            serde_json::from_value(json!({"name": "shop", "repo_url": value})).unwrap();
        assert_eq!(request.repo_url, Some(workspaces::Retired));
    }
    let request: NewWorkspaceRequest = serde_json::from_value(json!({"name": "shop"})).unwrap();
    assert_eq!(request.repo_url, None);
}

#[test]
fn an_invite_never_prints_its_secret() {
    let invite: InviteIssued = serde_json::from_value(serde_json::json!({
        "user": {
            "id": 2, "name": "Ann", "role": "user", "state": "invited", "created_at": 1,
            "last_sign_in": null, "devices": 0, "workspaces_running": 0,
            "workspaces_stopped": 0, "disk_used_mib": 0
        },
        "invite_secret": "s3cret-invite-value",
        "expires_at": 2
    }))
    .unwrap();
    let shown = format!("{invite:?}");
    assert!(!shown.contains("s3cret-invite-value"), "{shown}");
    assert!(shown.contains("Ann"), "{shown}");
}

fn loaded_workspace(doc: Value) -> settings::Loaded<settings::WorkspaceSettings> {
    settings::WorkspaceSettings::from_document(doc).unwrap()
}

fn view_of(loaded: &settings::Loaded<settings::WorkspaceSettings>) -> WorkspaceSettingsView {
    WorkspaceSettingsView::new(
        WorkspaceId::new("box").unwrap(),
        &settings::GlobalSettings::default(),
        loaded,
    )
}

#[test]
fn the_port_switches_carry_the_stored_choice_to_the_wire() {
    for stored in [None, Some(true), Some(false)] {
        let mut ports = settings::WorkspacePorts::default();
        ports.auto_forward = stored;
        assert_eq!(
            WorkspacePortSwitches::from(&ports).auto_forward,
            stored,
            "{stored:?}"
        );
    }
}

#[test]
fn a_revision_names_the_covered_settings_and_a_save_matches_only_the_revision_it_read() {
    let off = loaded_workspace(json!({"ports": {"auto_forward": false}}));
    let on = loaded_workspace(json!({"ports": {"auto_forward": true}}));
    let off_revision = view_of(&off).revision;
    let on_revision = view_of(&on).revision;

    // 43 characters of URL-safe base64: an unpadded SHA-256.
    for revision in [&off_revision, &on_revision] {
        assert_eq!(revision.len(), 43, "{revision}");
        assert!(
            revision
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
            "{revision}"
        );
    }
    assert_ne!(off_revision, on_revision, "a changed value, a new revision");
    assert_eq!(
        off_revision,
        view_of(&off).revision,
        "the same values, the same one"
    );

    let save = |revision: Option<&str>| WorkspaceSettingsRequest {
        revision: revision.map(str::to_owned),
        ..WorkspaceSettingsRequest::default()
    };
    assert!(
        save(None).matches(&off.settings),
        "no revision replaces whatever is stored"
    );
    assert!(save(Some(&off_revision)).matches(&off.settings));
    assert!(!save(Some(&on_revision)).matches(&off.settings));
    assert!(!save(Some("stale")).matches(&off.settings));
}

#[test]
fn a_provider_suffix_rule_needs_one_workspace_and_a_confirmation() {
    let request = |scope, confirm| NewRuleRequest {
        scope,
        pattern: "*.blob.core.windows.net".into(),
        effect: Effect::Allow,
        expires_at: None,
        precedence: None,
        confirm_provider_suffix: confirm,
    };
    let workspace = || RuleScope::Workspace {
        workspace: WorkspaceId::new("box").unwrap(),
    };
    let unconfirmed = request(workspace(), false).into_new_rule().unwrap_err();
    assert!(
        unconfirmed.message().contains("confirm"),
        "{}",
        unconfirmed.message()
    );
    assert!(
        unconfirmed
            .message()
            .contains("*.myaccount.blob.core.windows.net")
    );
    let global = request(RuleScope::Global, true)
        .into_new_rule()
        .unwrap_err();
    assert!(
        global.message().contains("one workspace"),
        "{}",
        global.message()
    );
    let (new, _) = request(workspace(), true).into_new_rule().unwrap();
    assert_eq!(new.pattern.to_string(), ".blob.core.windows.net");
    for refused in ["*.com", "*.windows.net"] {
        let mut req = request(workspace(), true);
        req.pattern = refused.into();
        assert!(req.into_new_rule().is_err(), "{refused}");
    }
}
