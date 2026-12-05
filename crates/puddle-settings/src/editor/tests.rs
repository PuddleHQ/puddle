// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;
use crate::Source;

fn theme(n: &str) -> ColourTheme {
    ColourTheme::new(n).unwrap()
}

fn ext(n: &str) -> ExtensionId {
    ExtensionId::new(n).unwrap()
}

#[test]
fn nothing_set_resolves_to_the_defaults() {
    let e = EffectiveEditor::resolve(&EditorLayer::default(), &EditorLayer::default());
    assert_eq!(e, EffectiveEditor::DEFAULTS);
    assert_eq!(e.colour_theme.source, Source::Default);
    assert_eq!(e.extensions.value, Vec::<ExtensionId>::new());
}

#[test]
fn a_workspace_wins_field_by_field() {
    let global = EditorLayer {
        colour_theme: Some(theme("Solarized Dark")),
        font_size: Some(EditorFontSize::new(16).unwrap()),
        extensions: Some(vec![ext("a.one")]),
        ..EditorLayer::default()
    };
    let workspace = EditorLayer {
        font_size: Some(EditorFontSize::new(12).unwrap()),
        extensions: Some(vec![ext("b.two")]),
        ..EditorLayer::default()
    };
    let e = EffectiveEditor::resolve(&global, &workspace);
    assert_eq!(e.colour_theme.value, Some(theme("Solarized Dark")));
    assert_eq!(e.colour_theme.source, Source::Global);
    assert_eq!(e.font_size.value.map(EditorFontSize::get), Some(12));
    assert_eq!(e.font_size.source, Source::Workspace);
    assert_eq!(e.extensions.value, vec![ext("b.two")]);
    assert_eq!(e.extensions.source, Source::Workspace);
    assert_eq!(e.keybindings.source, Source::Default);
}

#[test]
fn an_empty_workspace_extension_list_clears_the_global_one() {
    let global = EditorLayer {
        extensions: Some(vec![ext("a.one")]),
        ..EditorLayer::default()
    };
    let workspace = EditorLayer {
        extensions: Some(Vec::new()),
        ..EditorLayer::default()
    };
    let e = EffectiveEditor::resolve(&global, &workspace);
    assert_eq!(e.extensions.value, Vec::<ExtensionId>::new());
    assert_eq!(e.extensions.source, Source::Workspace);
}

#[test]
fn values_are_checked_when_read() {
    for bad in [
        r#"{"colour_theme":""}"#,
        r#"{"colour_theme":"a\nb"}"#,
        r#"{"font_size":7}"#,
        r#"{"font_size":41}"#,
        r#"{"extensions":["nope"]}"#,
        r#"{"extensions":["a.b --force"]}"#,
        r#"{"keybindings":"{}"}"#,
        r#"{"keybindings":"[{\"key\":\"a\"}]"}"#,
    ] {
        assert!(serde_json::from_str::<EditorLayer>(bad).is_err(), "{bad}");
    }
}

#[test]
fn a_layer_round_trips_and_unknown_fields_are_kept() {
    let text = r#"{"colour_theme":"Default Dark Modern","font_size":14,"extensions":["rust-lang.rust-analyzer"],"keybindings":"[{\"key\":\"ctrl+j\",\"command\":\"-workbench.action.togglePanel\"}]","later":1}"#;
    let layer: EditorLayer = serde_json::from_str(text).unwrap();
    assert!(!layer.is_empty());
    let mut unknown = Vec::new();
    layer.collect_unknown("editor.", &mut unknown);
    assert_eq!(unknown, vec!["editor.later".to_owned()]);
    let back: EditorLayer = serde_json::from_str(&serde_json::to_string(&layer).unwrap()).unwrap();
    assert_eq!(back, layer);
}

#[test]
fn keybindings_over_the_cap_are_refused() {
    let one = r#"{"key":"a","command":"b"},"#;
    let text = format!("[{}{{\"key\":\"a\",\"command\":\"b\"}}]", one.repeat(3000));
    assert!(text.len() > Keybindings::MAX_BYTES);
    assert!(Keybindings::new(&text).is_err());
}

#[test]
fn accessors_give_back_what_was_checked() {
    assert_eq!(theme(" Abyss ").as_str(), "Abyss");
    assert_eq!(ext("A.B").as_str(), "a.b");
    let k = Keybindings::new(r#"[{"key":"a","command":"b"}]"#).unwrap();
    assert_eq!(k.as_str(), r#"[{"key":"a","command":"b"}]"#);
    assert_eq!(k.entries().len(), 1);
}

#[test]
fn a_theme_name_has_a_length_cap() {
    assert!(ColourTheme::new(&"x".repeat(ColourTheme::MAX_CHARS)).is_ok());
    assert!(ColourTheme::new(&"x".repeat(ColourTheme::MAX_CHARS + 1)).is_err());
}

#[test]
fn custom_settings_must_be_an_object_without_puddles_own_keys() {
    assert!(CustomEditorSettings::new(r#"{"editor.tabSize": 2, "files.autoSave": "off"}"#).is_ok());
    assert!(CustomEditorSettings::new("[1]").is_err());
    assert!(CustomEditorSettings::new("{\n// note\n\"a\": 1}").is_err());
    let err = CustomEditorSettings::new(r#"{"workbench.colorTheme": "x"}"#)
        .unwrap_err()
        .to_string();
    assert!(err.contains("colour theme field"), "{err}");
    assert!(CustomEditorSettings::new(r#"{"editor.fontSize": 9}"#).is_err());
    assert!(CustomEditorSettings::new(r#"{"window.autoDetectColorScheme": true}"#).is_err());
}

#[test]
fn custom_settings_are_capped_and_read_back_as_given() {
    let big = format!(
        r#"{{"a": "{}"}}"#,
        "x".repeat(CustomEditorSettings::MAX_BYTES)
    );
    let err = CustomEditorSettings::new(&big).unwrap_err().to_string();
    assert!(err.contains("at most 64 KiB"), "{err}");
    let text = r#"{"editor.tabSize": 2}"#;
    let own = CustomEditorSettings::new(text).unwrap();
    assert_eq!(own.as_str(), text);
    assert_eq!(
        own.entries().get("editor.tabSize"),
        Some(&serde_json::json!(2))
    );
}

#[test]
fn custom_settings_resolve_workspace_over_global() {
    let own = |t: &str| Some(CustomEditorSettings::new(t).unwrap());
    let global = EditorLayer {
        settings: own(r#"{"a.b": 1}"#),
        ..EditorLayer::default()
    };
    let e = EffectiveEditor::resolve(&global, &EditorLayer::default());
    assert_eq!(e.settings.source, Source::Global);
    let workspace = EditorLayer {
        settings: own(r#"{"a.b": 2}"#),
        ..EditorLayer::default()
    };
    let e = EffectiveEditor::resolve(&global, &workspace);
    assert_eq!(e.settings.value, own(r#"{"a.b": 2}"#));
    assert_eq!(e.settings.source, Source::Workspace);
}

#[test]
fn a_stored_layer_with_more_than_the_maximum_extensions_is_refused() {
    let ids = |n: usize| -> Vec<String> { (0..n).map(|i| format!("pub.ext{i}")).collect() };
    let at_max = serde_json::json!({"extensions": ids(MAX_EXTENSIONS)});
    assert!(serde_json::from_value::<EditorLayer>(at_max).is_ok());
    let over = serde_json::json!({"extensions": ids(MAX_EXTENSIONS + 1)});
    assert!(serde_json::from_value::<EditorLayer>(over).is_err());
}
