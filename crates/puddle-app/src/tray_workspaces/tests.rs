// SPDX-License-Identifier: AGPL-3.0-or-later
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use puddle_services::workspaces::{DisplayName, Operation, WorkspaceRecord};
use puddle_services::{FakeWorkspaces, Unsaved};
use puddle_store::{SystemClock, UserId};
use puddle_types::NullSink;

use super::*;

fn id(name: &str) -> WorkspaceId {
    WorkspaceId::new(name).unwrap()
}

fn listed(name: &str, state: State) -> Listed {
    Listed {
        id: id(&name.to_lowercase()),
        name: name.to_owned(),
        state,
    }
}

fn record(name: &str, status: WorkspaceStatus, busy: Option<Operation>) -> WorkspaceRecord {
    let mut record = WorkspaceRecord::new(
        id(name),
        UserId::OWNER,
        DisplayName::parse(name).unwrap(),
        Vec::new(),
    );
    record.status = status;
    record.busy = busy;
    record
}

fn titles(list: Vec<Listed>) -> Vec<String> {
    groups(list).into_iter().map(|g| g.title).collect()
}

#[test]
fn running_workspaces_come_first_then_each_group_by_name() {
    let called = |name: &str, state| Listed {
        id: id(&name.to_lowercase()),
        ..listed(name, state)
    };
    let order = titles(vec![
        called("zed", State::Stopped),
        called("Beta", State::Running),
        called("alpha", State::Stopped),
        called("omega", State::Running),
        called("busy", State::Busy),
    ]);
    assert_eq!(
        order,
        [
            "Beta - running",
            "omega - running",
            "alpha - stopped",
            "busy - busy",
            "zed - stopped",
        ]
    );
}

#[test]
fn the_menu_lists_eight_workspaces_and_no_more() {
    assert_eq!(MAX_LISTED, 8);
    let many = (0..12)
        .map(|n| listed(&format!("w{n:02}"), State::Stopped))
        .collect::<Vec<_>>();
    let shown = groups(many);
    assert_eq!(shown.len(), 8);
    assert_eq!(shown[7].title, "w07 - stopped", "the first eight by name");
    let exactly = (0..8)
        .map(|n| listed(&format!("w{n}"), State::Stopped))
        .collect::<Vec<_>>();
    assert_eq!(groups(exactly).len(), 8);
    assert_eq!(groups(Vec::new()).len(), 0);
}

#[test]
fn a_running_workspace_past_the_cap_still_beats_stopped_ones() {
    let mut many = (0..9)
        .map(|n| listed(&format!("a{n}"), State::Stopped))
        .collect::<Vec<_>>();
    many.push(listed("zzz", State::Running));
    let shown = groups(many);
    assert_eq!(shown[0].title, "zzz - running");
    assert_eq!(shown.len(), 8);
}

#[test]
fn each_state_offers_its_own_entries() {
    let by = |state| groups(vec![listed("w", state)]).remove(0).acts;
    assert_eq!(
        by(State::Running),
        [Act::OpenEditor, Act::OpenPage, Act::Stop]
    );
    assert_eq!(by(State::Stopped), [Act::OpenPage, Act::Start]);
    assert_eq!(by(State::Busy), [Act::OpenPage]);
}

#[test]
fn the_entries_say_what_they_do_in_plain_words() {
    let words = [Act::OpenEditor, Act::OpenPage, Act::Start, Act::Stop].map(Act::label);
    assert_eq!(words, ["Open editor", "Open page", "Start", "Stop"]);
}

#[test]
fn a_menu_id_names_the_act_and_the_workspace_and_nothing_else_parses() {
    for act in [Act::OpenEditor, Act::OpenPage, Act::Start, Act::Stop] {
        let menu_id = entry_id(act, &id("my-ws"));
        assert_eq!(
            parse_entry_id(&menu_id),
            Some((act, id("my-ws"))),
            "{menu_id}"
        );
    }
    assert_eq!(entry_id(Act::Stop, &id("w1")), "ws:stop:w1");
    assert_eq!(entry_id(Act::OpenEditor, &id("w1")), "ws:editor:w1");
    for other in [
        "open",
        "quit",
        "waiting",
        "ws:dance:w1",
        "ws:stop:",
        "xx:stop:w1",
        "ws:stop",
    ] {
        assert_eq!(parse_entry_id(other), None, "{other}");
    }
}

#[test]
fn a_record_is_running_stopped_or_busy() {
    use WorkspaceStatus::{Crashed, Created, Draining, Running, Starting, Stopped};
    let state = |status, busy| Listed::of(&record("w", status, busy)).state;
    assert_eq!(state(Running, None), State::Running);
    assert_eq!(state(Stopped, None), State::Stopped);
    assert_eq!(state(Created, None), State::Stopped);
    assert_eq!(state(Crashed, None), State::Stopped);
    assert_eq!(state(Starting, None), State::Busy);
    assert_eq!(state(Draining, None), State::Busy);
    assert_eq!(state(Running, Some(Operation::Reclaiming)), State::Busy);
    assert_eq!(state(Stopped, Some(Operation::Starting)), State::Busy);
    let named = Listed::of(&record("w", Running, None));
    assert_eq!((named.id, named.name.as_str()), (id("w"), "w"));
}

#[test]
fn only_a_status_change_or_the_end_of_an_operation_changes_the_list() {
    let step = |step| Event::WorkspaceProgress {
        workspace: id("w"),
        step,
        detail: None,
        repository: None,
        bytes_done: None,
        bytes_total: None,
    };
    assert!(changes_list(&Event::StatusChanged {
        workspace: id("w"),
        status: WorkspaceStatus::Running,
    }));
    assert!(changes_list(&step(WorkspaceStep::Done)));
    assert!(changes_list(&step(WorkspaceStep::Failed)));
    // A step of a busy operation does not re-list the menu: it learns of a reclaim, clone or root-disk
    // operation at its 10 s re-read. The tray phase of `e2e/usable.mjs` relies on the lag to
    // get a refusal: change both together.
    for busy in [
        WorkspaceStep::Cloning,
        WorkspaceStep::Reclaiming,
        WorkspaceStep::ResettingRootDisk,
    ] {
        assert!(!changes_list(&step(busy)));
    }
    assert!(!changes_list(&Event::RulesChanged {}));
}

fn service() -> (FakeWorkspaces, Arc<puddle_services::FakeLauncher>) {
    let launcher = Arc::new(puddle_services::FakeLauncher::new());
    let fake = FakeWorkspaces::with_options(
        Arc::new(NullSink),
        Arc::new(SystemClock),
        launcher.clone(),
        Duration::ZERO,
    );
    (fake, launcher)
}

#[tokio::test]
async fn the_list_is_the_service_s_records_as_the_menu_sees_them() {
    let (fake, _) = service();
    fake.seed(
        record("up", WorkspaceStatus::Running, None),
        Unsaved::default(),
    );
    fake.seed(
        record("down", WorkspaceStatus::Stopped, None),
        Unsaved::default(),
    );
    let list = list_of(&fake, UserId::OWNER).await;
    assert_eq!(
        list,
        [listed("down", State::Stopped), listed("up", State::Running)]
    );
}

#[tokio::test]
async fn the_entries_make_the_calls_the_buttons_make() {
    let (fake, launcher) = service();
    fake.seed(
        record("up", WorkspaceStatus::Running, None),
        Unsaved::default(),
    );
    fake.seed(
        record("down", WorkspaceStatus::Stopped, None),
        Unsaved::default(),
    );
    let handle = |name| OwnedWorkspace::for_test(UserId::OWNER, &id(name));

    run(&fake, &handle("up"), Act::OpenEditor).await.unwrap();
    assert_eq!(launcher.browsers_opened(), [id("up")]);
    assert!(
        launcher.opened().is_empty(),
        "the browser editor, not VS Code"
    );

    run(&fake, &handle("down"), Act::Start).await.unwrap();
    fake.idle().await;
    assert_eq!(
        list_of(&fake, UserId::OWNER).await,
        [listed("down", State::Running), listed("up", State::Running)]
    );

    run(&fake, &handle("up"), Act::Stop).await.unwrap();
    fake.idle().await;
    assert_eq!(
        list_of(&fake, UserId::OWNER).await,
        [listed("down", State::Running), listed("up", State::Stopped)]
    );

    let page = run(&fake, &handle("up"), Act::OpenPage).await;
    assert!(matches!(page, Err(ActError::NotTheService)), "{page:?}");
    let again = run(&fake, &handle("up"), Act::Stop).await;
    assert!(matches!(again, Err(ActError::Service(_))), "{again:?}");
}

/// A list that changes and counts how often it was read.
struct Scripted {
    list: Mutex<Vec<Listed>>,
    reads: Mutex<usize>,
}

impl Control for Scripted {
    fn list(&self) -> BoxFuture<'_, Vec<Listed>> {
        *self.reads.lock().unwrap() += 1;
        Box::pin(async { self.list.lock().unwrap().clone() })
    }

    fn act(&self, _: Act, _: WorkspaceId) -> BoxFuture<'_, Result<(), ActError>> {
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
async fn the_menu_is_shown_again_only_when_the_list_changed() {
    let control = Scripted {
        list: Mutex::new(vec![listed("a", State::Stopped)]),
        reads: Mutex::new(0),
    };
    let mut shown = Vec::new();
    let mut seen: Vec<Vec<Group>> = Vec::new();
    refresh(&control, &mut shown, |now| seen.push(now.to_vec())).await;
    refresh(&control, &mut shown, |now| seen.push(now.to_vec())).await;
    assert_eq!(seen.len(), 1, "the same list is not shown twice");
    assert_eq!(seen[0][0].title, "a - stopped");
    control
        .list
        .lock()
        .unwrap()
        .push(listed("b", State::Running));
    refresh(&control, &mut shown, |now| seen.push(now.to_vec())).await;
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[1][0].title, "b - running");
    control.list.lock().unwrap().clear();
    refresh(&control, &mut shown, |now| seen.push(now.to_vec())).await;
    assert_eq!(seen.len(), 3);
    assert!(
        seen[2].is_empty(),
        "the last workspace going empties the menu"
    );
    assert_eq!(*control.reads.lock().unwrap(), 4);
}

#[tokio::test]
async fn a_service_that_refuses_the_list_gives_an_empty_menu() {
    assert_eq!(
        list_of(&puddle_services::workspaces::NoWorkspaces, UserId::OWNER).await,
        []
    );
}

#[test]
fn the_menu_follows_the_list_at_each_event_that_can_change_it_until_the_hub_is_gone() {
    let control = Arc::new(Scripted {
        list: Mutex::new(vec![listed("a", State::Running)]),
        reads: Mutex::new(0),
    });
    let shown = Arc::new(Mutex::new(Vec::<Vec<Group>>::new()));
    let (events, stream) = tokio::sync::broadcast::channel(8);
    let seen = shown.clone();
    follow_with(
        move |now| seen.lock().unwrap().push(now.to_vec()),
        control.clone(),
        stream,
    );
    let shown_so_far = || shown.lock().unwrap().len();
    puddle_test_kit::eventually_blocking(
        "the first list is shown",
        Duration::from_secs(20),
        || shown_so_far() == 1,
    );

    // An event that cannot change the list is no reason to read it.
    *control.list.lock().unwrap() = vec![listed("b", State::Stopped)];
    events
        .send(Event::OomKill {
            workspace: id("a"),
            pid: 7,
            process: "node".to_owned(),
        })
        .unwrap();
    events
        .send(Event::StatusChanged {
            workspace: id("b"),
            status: WorkspaceStatus::Stopped,
        })
        .unwrap();
    puddle_test_kit::eventually_blocking(
        "the changed list is shown after a status change",
        Duration::from_secs(20),
        || shown_so_far() == 2,
    );
    assert_eq!(
        shown.lock().unwrap()[1],
        groups(vec![listed("b", State::Stopped)])
    );
    drop(events);
}

fn notice_for(act: Act, name: &str, reason: &ActError) -> Notice {
    failure_notice(act, name, reason, &id("demo"))
}

#[test]
fn a_failed_start_names_the_workspace_and_says_why() {
    let reason = ActError::Service(WorkspaceError::Conflict(
        "demo is busy (stopping); wait for it to finish".to_owned(),
    ));
    assert_eq!(
        notice_for(Act::Start, "demo", &reason),
        Notice {
            title: "Could not start demo".to_owned(),
            body: "Demo is busy (stopping); wait for it to finish.".to_owned(),
            request: None,
            workspace: Some("demo".to_owned()),
        }
    );
}

#[test]
fn every_entry_has_its_own_failure_title() {
    let reason = ActError::Closing;
    let title = |act| notice_for(act, "demo", &reason).title;
    assert_eq!(title(Act::OpenEditor), "Could not open the editor for demo");
    assert_eq!(title(Act::OpenPage), "Could not open demo");
    assert_eq!(title(Act::Start), "Could not start demo");
    assert_eq!(title(Act::Stop), "Could not stop demo");
}

#[test]
fn each_reason_reads_in_plain_words() {
    let body = |reason: ActError| notice_for(Act::Stop, "demo", &reason).body;
    assert_eq!(body(ActError::Closing), "Puddle is closing.");
    assert_eq!(body(ActError::NoSuchWorkspace), "It no longer exists.");
    assert_eq!(
        body(ActError::NotTheService),
        "Open its page from the Puddle window."
    );
    assert_eq!(
        body(ActError::Service(WorkspaceError::Internal(
            "sqlite: disk I/O error at /var/x".to_owned()
        ))),
        "Internal error. See the log."
    );
    assert_eq!(
        body(ActError::Service(WorkspaceError::unavailable(
            "the runtime is not ready"
        ))),
        "The runtime is not ready."
    );
}

#[test]
fn a_name_that_could_mislead_is_cleaned_and_a_full_stop_is_not_doubled() {
    let reason = ActError::Service(WorkspaceError::Conflict("it is busy.".to_owned()));
    let notice = notice_for(Act::Start, "a<b>\u{202e}c", &reason);
    assert_eq!(notice.title, "Could not start a?b??c");
    assert_eq!(notice.body, "It is busy.");
    assert_eq!(sentence(""), "");
}

/// A control whose entries fail with a conflict, over a fixed list.
struct Refusing(Vec<Listed>);

impl Control for Refusing {
    fn list(&self) -> BoxFuture<'_, Vec<Listed>> {
        Box::pin(async { self.0.clone() })
    }

    fn act(&self, _: Act, _: WorkspaceId) -> BoxFuture<'_, Result<(), ActError>> {
        Box::pin(async {
            Err(ActError::Service(WorkspaceError::Conflict(
                "demo is busy (starting); wait for it to finish".to_owned(),
            )))
        })
    }
}

#[tokio::test]
async fn a_failed_entry_gives_a_notice_with_the_name_the_list_shows() {
    let mut shown = listed("Demo", State::Busy);
    shown.id = id("demo");
    let notice = perform(&Refusing(vec![shown]), Act::Start, id("demo"))
        .await
        .unwrap();
    assert_eq!(notice.title, "Could not start Demo");
    assert_eq!(
        notice.body,
        "Demo is busy (starting); wait for it to finish."
    );
    assert_eq!(notice.workspace.as_deref(), Some("demo"));
}

#[tokio::test]
async fn a_workspace_gone_from_the_list_is_named_by_its_id() {
    let notice = perform(&Refusing(Vec::new()), Act::Stop, id("gone"))
        .await
        .unwrap();
    assert_eq!(notice.title, "Could not stop gone");
}

#[tokio::test]
async fn an_entry_that_worked_gives_no_notice() {
    let control = Scripted {
        list: Mutex::new(Vec::new()),
        reads: Mutex::new(0),
    };
    assert_eq!(perform(&control, Act::Start, id("demo")).await, None);
}

/// A control that records each entry asked of it, over an empty list.
#[derive(Default)]
struct Recording(Mutex<Vec<(Act, WorkspaceId)>>);

impl Control for Recording {
    fn list(&self) -> BoxFuture<'_, Vec<Listed>> {
        Box::pin(async { Vec::new() })
    }

    fn act(&self, act: Act, workspace: WorkspaceId) -> BoxFuture<'_, Result<(), ActError>> {
        self.0.lock().unwrap().push((act, workspace));
        Box::pin(async { Ok(()) })
    }
}

#[test]
fn a_chosen_page_entry_is_the_window_s_and_any_other_goes_to_the_service() {
    let app = crate::shell::with_plugins(tauri::test::mock_builder())
        .build(crate::shell::context())
        .unwrap();
    let control = Arc::new(Recording::default());
    let choices = Choices::new(
        control.clone(),
        Url::parse("http://127.0.0.1:4000/").unwrap(),
    );
    chosen(app.handle(), &choices, Act::OpenPage, id("a"));
    chosen(app.handle(), &choices, Act::Start, id("b"));
    puddle_test_kit::eventually_blocking(
        "the start reaches the service",
        Duration::from_secs(20),
        || !control.0.lock().unwrap().is_empty(),
    );
    assert_eq!(*control.0.lock().unwrap(), [(Act::Start, id("b"))]);
}

#[test]
fn a_follower_that_fell_behind_the_events_reads_the_list_again() {
    let control = Arc::new(Scripted {
        list: Mutex::new(vec![listed("a", State::Running)]),
        reads: Mutex::new(0),
    });
    // Room for one event, and three sent before the follower reads any: its first receive is the
    // lag, so it cannot know which of them changed the list.
    let (events, stream) = tokio::sync::broadcast::channel(1);
    for pid in 0..3 {
        events
            .send(Event::OomKill {
                workspace: id("a"),
                pid,
                process: "node".to_owned(),
            })
            .unwrap();
    }
    follow_with(|_| {}, control.clone(), stream);
    // The first read, the one the first tick of the re-read timer asks for, and the one the lag
    // asks for; the timer's next tick is 10 s away.
    puddle_test_kit::eventually_blocking(
        "the list is read again after the lag",
        Duration::from_secs(8),
        || *control.reads.lock().unwrap() >= 3,
    );
    drop(events);
}
