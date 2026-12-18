// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

#[test]
fn the_fixture_has_the_terminals_its_variable_names_and_none_otherwise() {
    assert_eq!(terminals_from(None), 0);
    assert_eq!(terminals_from(Some("")), 0);
    assert_eq!(terminals_from(Some("many")), 0);
    assert_eq!(terminals_from(Some(" 2 ")), 2);
}

#[tokio::test]
async fn the_demo_tray_lists_one_running_and_one_stopped_workspace() {
    let listed = TrayDemo.list().await;
    assert_eq!(
        listed
            .iter()
            .map(|w| (w.name.as_str(), w.id.to_string(), w.state))
            .collect::<Vec<_>>(),
        [
            ("demo", "demo".to_owned(), State::Running),
            ("scratch", "scratch".to_owned(), State::Stopped),
        ]
    );
}

#[tokio::test]
async fn choosing_in_the_demo_tray_does_nothing_and_succeeds() {
    let demo = WorkspaceId::new("demo").unwrap();
    for act in [Act::OpenEditor, Act::OpenPage, Act::Start, Act::Stop] {
        assert!(
            TrayDemo.act(act, demo.clone()).await.is_ok(),
            "{}",
            act.label()
        );
    }
}
