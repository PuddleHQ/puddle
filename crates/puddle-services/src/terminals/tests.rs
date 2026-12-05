// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

fn id(name: &str) -> WorkspaceId {
    WorkspaceId::new(name).unwrap()
}

fn own(name: &str) -> OwnedWorkspace {
    OwnedWorkspace::for_test(puddle_store::UserId::OWNER, &id(name))
}

fn size() -> TerminalSize {
    TerminalSize::new(80, 24).unwrap()
}

#[test]
fn the_limits_are_the_ones_the_screen_design_sets() {
    assert_eq!(WINDOW_BYTES, 1_048_576);
    assert_eq!(MAX_MESSAGE_BYTES, 65_536);
}

#[test]
fn sizes_are_held_to_their_bounds() {
    assert!(TerminalSize::new(2, 1).is_some());
    assert!(TerminalSize::new(500, 300).is_some());
    for (cols, rows) in [(1, 24), (501, 24), (80, 0), (80, 301), (70_000, 24)] {
        assert_eq!(TerminalSize::new(cols, rows), None, "{cols}x{rows}");
    }
}

#[tokio::test]
async fn a_build_without_terminals_says_so_for_a_check_and_an_open() {
    let none = NoTerminals;
    assert!(matches!(
        none.check(&own("a")).await,
        Err(TerminalError::Unavailable(_))
    ));
    assert!(matches!(
        none.open(&own("a"), size()).await,
        Err(TerminalError::Unavailable(_))
    ));
}

#[test]
fn a_ticket_already_used_keeps_its_place_while_new_ones_are_made() {
    let registry = Registry::default();
    let a = own("a");
    let first = registry.create(&a, size(), "t1".into()).unwrap();
    registry.claim(a.id(), first, b"t1").unwrap();
    registry.create(&a, size(), "t2".into()).unwrap();
    assert_eq!(registry.claim(a.id(), first, b"t1"), None);
}

#[tokio::test]
async fn the_fake_shell_of_each_workspace_names_that_workspace() {
    let fake = FakeTerminals::new();
    for name in ["alpha", "bravo"] {
        let mut link = fake.open(&own(name), size()).await.unwrap();
        link.input
            .send(TerminalInput::Bytes(b"hostname\r".to_vec()))
            .await
            .unwrap();
        let mut seen = String::new();
        while !seen.contains(&format!("\r\n{name}\r\n")) {
            let Some(TerminalOutput::Bytes(bytes)) = link.output.recv().await else {
                break;
            };
            seen.push_str(&String::from_utf8_lossy(&bytes));
        }
        assert!(seen.contains(&format!("\r\n{name}\r\n")), "{seen:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_ticket_works_once_for_its_own_terminal_within_thirty_seconds() {
    let registry = Registry::default();
    let (a, b) = (own("a"), own("b"));
    let first = registry.create(&a, size(), "t1".into()).unwrap();
    let second = registry.create(&a, size(), "t2".into()).unwrap();
    assert_eq!(
        registry.claim(b.id(), first, b"t1"),
        None,
        "another workspace"
    );
    assert_eq!(
        registry.claim(a.id(), first, b"t2"),
        None,
        "another terminal's ticket"
    );
    assert_eq!(
        registry.claim(a.id(), first, b"t1"),
        Some((a.clone(), size())),
        "a wrong guess spares it"
    );
    assert_eq!(registry.claim(a.id(), first, b"t1"), None, "once");
    tokio::time::advance(TICKET_LIFETIME).await;
    assert_eq!(registry.claim(a.id(), second, b"t2"), None, "late");
}

#[tokio::test(start_paused = true)]
async fn the_limits_count_open_terminals_and_unused_tickets_and_free_with_the_socket() {
    let registry = Registry::default();
    let a = own("a");
    let ids: Vec<u64> = (0..MAX_PER_WORKSPACE)
        .map(|_| registry.create(&a, size(), "t".into()).unwrap())
        .collect();
    assert_eq!(
        registry.create(&a, size(), "t".into()),
        Err(Limit::Workspace)
    );
    registry.release(ids[0]);
    assert!(registry.create(&a, size(), "t".into()).is_ok());
    let others: Vec<OwnedWorkspace> = (0..4)
        .map(|n| {
            OwnedWorkspace::for_test(
                puddle_store::UserId::from_stored(10 + n),
                &id(&format!("w{n}")),
            )
        })
        .collect();
    for other in &others {
        for _ in 0..MAX_PER_WORKSPACE {
            if registry.create(other, size(), "t".into()).is_err() {
                break;
            }
        }
    }
    assert_eq!(
        registry.create(&own("z"), size(), "t".into()),
        Err(Limit::All)
    );
    tokio::time::advance(TICKET_LIFETIME).await;
    assert!(
        registry.create(&own("z"), size(), "t".into()).is_ok(),
        "unused tickets run out"
    );
}

#[test]
fn a_terminal_made_for_a_signed_in_browser_remembers_which() {
    let registry = Registry::default();
    let a = own("a");
    let made = registry.create(&a, size(), "t".into()).unwrap();
    assert_eq!(
        registry.device_of(made),
        None,
        "made with the install token"
    );
    registry.bind(made, puddle_store::DeviceId::from_stored(7));
    assert_eq!(
        registry.device_of(made),
        Some(puddle_store::DeviceId::from_stored(7))
    );
    // Binding a terminal that is gone, or asking about one, changes nothing.
    registry.release(made);
    registry.bind(made, puddle_store::DeviceId::from_stored(8));
    assert_eq!(registry.device_of(made), None);
}

#[test]
fn a_size_reports_the_columns_and_rows_it_was_made_with() {
    let size = TerminalSize::new(132, 43).unwrap();
    assert_eq!((size.cols(), size.rows()), (132, 43));
}

#[test]
fn a_limit_says_which_cap_was_hit() {
    assert_eq!(
        Limit::Workspace.to_string(),
        "this workspace has 8 terminals open, the most one can have; close one first"
    );
    assert_eq!(
        Limit::User.to_string(),
        "you have 16 terminals open, the most one user can have; close one first"
    );
    assert_eq!(
        Limit::All.to_string(),
        "32 terminals are open in all, the most Puddle can have; close one first"
    );
}

#[test]
fn one_user_cannot_take_more_than_their_share_of_the_terminals() {
    let registry = Registry::default();
    let greedy = puddle_store::UserId::from_stored(2);
    for n in 0..MAX_PER_USER {
        let workspace =
            OwnedWorkspace::for_test(greedy, &id(&format!("g{}", n / MAX_PER_WORKSPACE)));
        registry.create(&workspace, size(), "t".into()).unwrap();
    }
    let more = OwnedWorkspace::for_test(greedy, &id("g9"));
    assert_eq!(registry.create(&more, size(), "t".into()), Err(Limit::User));
    // Another user still has a place.
    let other = OwnedWorkspace::for_test(puddle_store::UserId::from_stored(3), &id("h"));
    assert!(registry.create(&other, size(), "t".into()).is_ok());
}

#[tokio::test(start_paused = true)]
async fn a_stalled_shell_answers_once_then_neither_reads_its_input_nor_ends() {
    use tokio::sync::mpsc::error::TrySendError;

    let (to_page, mut output) = mpsc::channel(4);
    let (input, from_page) = mpsc::channel(2);
    tokio::spawn(stall(to_page, from_page, b"last words".to_vec()));

    assert_eq!(
        output.recv().await,
        Some(TerminalOutput::Bytes(b"last words".to_vec()))
    );
    assert!(
        tokio::time::timeout(Duration::from_secs(30), output.recv())
            .await
            .is_err(),
        "no further item and no end: the channel stays open"
    );
    // Nothing drains the input: two fit, the third finds it full (not closed).
    for _ in 0..2 {
        input.try_send(TerminalInput::Ack(1)).unwrap();
    }
    assert!(matches!(
        input.try_send(TerminalInput::Ack(1)),
        Err(TrySendError::Full(_))
    ));
}
