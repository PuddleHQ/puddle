// SPDX-License-Identifier: AGPL-3.0-or-later
use puddle_types::{CollectingSink, Event};

use super::*;

fn name(s: &str) -> WorkspaceId {
    WorkspaceId::new(s).unwrap()
}

/// What the user calls every workspace of these tests: never the id.
const SHOWN: &str = "The box";

fn shown() -> DisplayName {
    DisplayName::parse(SHOWN).unwrap()
}

fn desk() -> (Arc<CollectingSink>, Arc<Problems>, ReportDesk) {
    let sink = Arc::new(CollectingSink::default());
    let problems = Arc::new(Problems::new(sink.clone()));
    (sink, problems.clone(), ReportDesk::new(problems))
}

fn exited(status: u8, tail: &str) -> AgentReport {
    AgentReport::EntrypointExited {
        status,
        tail: tail.to_owned(),
    }
}

fn dns(kind: StubDnsTrouble) -> AgentReport {
    AgentReport::StubDns { kind, count: 1 }
}

fn changes(sink: &CollectingSink) -> usize {
    sink.take()
        .into_iter()
        .filter(|e| *e == Event::ProblemsChanged {})
        .count()
}

#[test]
fn a_failed_entrypoint_is_a_problem_on_its_workspace_in_the_boot_hooks_words() {
    let (_, problems, desk) = desk();
    let box_ = name("box");
    desk.begin(&box_, &shown());
    desk.report(&box_, exited(0, "done"));
    assert_eq!(problems.list(), Vec::<Problem>::new(), "exit 0 did its job");
    desk.report(&box_, exited(137, "Killed"));
    let raised = problems.list();
    assert_eq!(raised.len(), 1);
    assert_eq!(raised[0], entrypoint_problem(&box_, SHOWN, "137: Killed"));
    assert_eq!(raised[0].key, "entrypoint:box");
    assert_eq!(raised[0].workspace, Some(box_));
    assert!(
        raised[0]
            .detail
            .contains("It exited with status 137: Killed.")
    );
    assert!(raised[0].detail.contains("/run/puddle/entrypoint.log"));
}

#[test]
fn an_entrypoint_with_no_output_says_so_like_the_boot_hook() {
    let (_, problems, desk) = desk();
    let box_ = name("box");
    desk.begin(&box_, &shown());
    desk.report(&box_, exited(1, ""));
    assert_eq!(
        problems.list(),
        [entrypoint_problem(&box_, SHOWN, "1: no output")]
    );
}

#[test]
fn guest_text_in_the_problem_is_cut_and_has_no_control_characters() {
    let problem = entrypoint_problem(
        &name("box"),
        SHOWN,
        &format!("1: {}", "\u{1b}[2J".repeat(500)),
    );
    assert!(!problem.detail.chars().any(char::is_control));
    assert!(problem.detail.chars().count() < MAX_FAILURE_CHARS + 300);
}

#[test]
fn stub_dns_trouble_that_fails_a_tool_is_a_problem_naming_each_kind_once() {
    let (sink, problems, desk) = desk();
    let box_ = name("box");
    desk.begin(&box_, &shown());
    let _ = sink.take();
    desk.report(&box_, dns(StubDnsTrouble::UdpDropped));
    desk.report(&box_, dns(StubDnsTrouble::NoLookupSlot));
    desk.report(&box_, dns(StubDnsTrouble::TcpRefused));
    assert_eq!(
        problems.list(),
        Vec::<Problem>::new(),
        "the client asks again for these"
    );
    desk.report(&box_, dns(StubDnsTrouble::LookupTimedOut));
    desk.report(&box_, dns(StubDnsTrouble::LookupTimedOut));
    desk.report(&box_, dns(StubDnsTrouble::NoStandInAddress));
    let raised = problems.list();
    assert_eq!(raised.len(), 1);
    assert_eq!(raised[0].key, "stub-dns:box");
    assert_eq!(raised[0].title, "Name lookups in The box are failing");
    assert!(raised[0].detail.contains("did not answer them in time"));
    assert!(raised[0].detail.contains("ran out of addresses"));
    assert!(!raised[0].detail.contains("left out"));
    assert_eq!(
        changes(&sink),
        2,
        "one change per new kind, none per repeat"
    );
}

#[test]
fn reports_count_only_between_a_start_and_a_stop() {
    let (_, problems, desk) = desk();
    let box_ = name("box");
    desk.report(&box_, exited(1, "before any start"));
    assert_eq!(problems.list(), Vec::<Problem>::new());
    desk.begin(&box_, &shown());
    desk.pause(&box_);
    desk.report(&box_, exited(143, "Terminated"));
    desk.report(&box_, dns(StubDnsTrouble::LookupFailed));
    assert_eq!(
        problems.list(),
        Vec::<Problem>::new(),
        "a stop ends the entrypoint"
    );
    desk.resume(&box_);
    desk.report(&box_, dns(StubDnsTrouble::LookupFailed));
    assert_eq!(problems.list().len(), 1, "a failed stop runs on");
    desk.end(&box_);
    assert_eq!(
        problems.list(),
        Vec::<Problem>::new(),
        "the DNS problem ends with the machine"
    );
    desk.report(&box_, exited(1, "after the stop"));
    assert_eq!(problems.list(), Vec::<Problem>::new());
}

#[test]
fn the_entrypoint_problem_outlives_a_stop_and_ends_at_the_next_start_or_a_delete() {
    let (_, problems, desk) = desk();
    let box_ = name("box");
    desk.begin(&box_, &shown());
    desk.report(&box_, exited(2, "bad"));
    desk.report(&box_, dns(StubDnsTrouble::RecordsLeftOut));
    desk.pause(&box_);
    desk.end(&box_);
    let keys: Vec<_> = problems.list().into_iter().map(|p| p.key).collect();
    assert_eq!(keys, ["entrypoint:box"]);
    desk.begin(&box_, &shown());
    assert_eq!(problems.list(), Vec::<Problem>::new());
    desk.report(&box_, exited(2, "bad"));
    desk.forget(&box_);
    assert_eq!(problems.list(), Vec::<Problem>::new());
}

#[test]
fn reports_from_one_workspace_never_touch_the_problems_of_another() {
    let (_, problems, desk) = desk();
    let (a, b) = (name("a"), name("b"));
    desk.begin(&a, &shown());
    desk.begin(&b, &shown());
    problems.raise(entrypoint_problem(&b, SHOWN, "1: b's own"));
    desk.report(&a, exited(9, "b"));
    desk.end(&a);
    desk.forget(&a);
    assert_eq!(
        problems.list(),
        [entrypoint_problem(&b, SHOWN, "1: b's own")]
    );
}

/// At the host's end: whatever a hostile guest sends during one run, each problem changes
/// within its bound, so the notices and `problems_changed` events stay bounded too. The control
/// stream's own limits (line length, rate, one stream per session) come on top and are tested in
/// `puddle-agent-proto`.
#[test]
fn hostile_hg37_a_flood_of_reports_changes_each_problem_a_bounded_number_of_times() {
    let (sink, problems, desk) = desk();
    let (box_, other) = (name("box"), name("other"));
    desk.begin(&box_, &shown());
    desk.begin(&other, &shown());
    let _ = sink.take();
    for i in 0..100_000_u32 {
        let status = u8::try_from(i % 255).unwrap() + 1;
        desk.report(&box_, exited(status, &format!("cause {i}")));
        let kind = StubDnsTrouble::ALL[(i as usize) % StubDnsTrouble::ALL.len()];
        desk.report(&box_, AgentReport::StubDns { kind, count: i });
        desk.report(&box_, dns(StubDnsTrouble::Unknown));
    }
    // One change for the entrypoint (the first failure), one per kind that fails a tool (four).
    assert_eq!(changes(&sink), 5);
    let raised = problems.list();
    assert_eq!(raised.len(), 2);
    assert_eq!(raised[0], entrypoint_problem(&box_, SHOWN, "1: cause 0"));
    assert!(raised.iter().all(|p| p.workspace == Some(box_.clone())));
    assert_eq!(desk.runs().get(&box_).unwrap().dns.len(), 4);
    assert!(desk.runs().get(&other).unwrap().dns.is_empty());
}

fn editor(problem: Option<&str>) -> AgentReport {
    editor_of(EditorProblemKind::Install, problem)
}

fn editor_of(kind: EditorProblemKind, problem: Option<&str>) -> AgentReport {
    AgentReport::EditorStatus {
        kind,
        problem: problem.map(str::to_owned),
    }
}

#[test]
fn an_editor_update_problem_is_its_own_problem_beside_the_install_one() {
    let (sink, problems, desk) = desk();
    let box_ = name("box");
    desk.begin(&box_, &shown());
    let _ = sink.take();
    desk.report(&box_, editor_of(EditorProblemKind::Update, None));
    assert_eq!(changes(&sink), 0, "nothing was wrong");
    desk.report(&box_, editor(Some("the download keeps failing")));
    desk.report(
        &box_,
        editor_of(
            EditorProblemKind::Update,
            Some("the newer build exited before it started, so the previous one runs again"),
        ),
    );
    let raised = problems.list();
    assert_eq!(raised.len(), 2);
    let update = raised
        .iter()
        .find(|p| p.key == "editor-update:box")
        .unwrap();
    assert_eq!(
        update.title,
        "The browser editor in The box could not update"
    );
    assert!(
        update.detail.starts_with("The workspace said: \"the newer build exited before it started, so the previous one runs again\". "),
        "{}",
        update.detail
    );
    assert!(
        update.detail.contains("keeps working on the build it has"),
        "{}",
        update.detail
    );
    assert_eq!(update.workspace, Some(box_.clone()));
    // Ending the update problem leaves the install one.
    desk.report(&box_, editor_of(EditorProblemKind::Update, None));
    let left = problems.list();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].key, "editor-install:box");
    // A stop ends what is left of both.
    desk.report(
        &box_,
        editor_of(EditorProblemKind::Update, Some("a newer build was refused")),
    );
    desk.end(&box_);
    assert_eq!(problems.list(), Vec::<Problem>::new());
}

#[test]
fn an_editor_run_as_root_is_its_own_problem_that_ends_with_the_report_and_with_the_run() {
    let (sink, problems, desk) = desk();
    let box_ = name("box");
    desk.begin(&box_, &shown());
    let _ = sink.take();
    desk.report(&box_, editor_of(EditorProblemKind::SessionUser, None));
    assert_eq!(changes(&sink), 0, "nothing was wrong");
    desk.report(&box_, editor(Some("the keeps-failing download")));
    desk.report(
        &box_,
        editor_of(
            EditorProblemKind::SessionUser,
            Some("the user agent is missing in the guest"),
        ),
    );
    let raised = problems.list();
    assert_eq!(raised.len(), 2, "beside the install problem");
    let root = raised
        .iter()
        .find(|p| p.key == "editor-session-user:box")
        .unwrap();
    assert_eq!(root.title, "The browser editor in The box runs as root");
    assert!(
        root.detail
            .starts_with("The workspace said: \"the user agent is missing in the guest\". "),
        "{}",
        root.detail
    );
    assert!(root.detail.contains("belong to root"), "{}", root.detail);
    assert!(
        root.detail
            .contains("switch the workspace's session user to root"),
        "{}",
        root.detail
    );
    assert_eq!(root.workspace, Some(box_.clone()));
    // The same text again changes nothing the user sees.
    let _ = sink.take();
    desk.report(
        &box_,
        editor_of(
            EditorProblemKind::SessionUser,
            Some("the user agent is missing in the guest"),
        ),
    );
    assert_eq!(changes(&sink), 0);
    // Ending it leaves the install problem.
    desk.report(&box_, editor_of(EditorProblemKind::SessionUser, None));
    let left = problems.list();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].key, "editor-install:box");
    // A stop ends it too.
    desk.report(
        &box_,
        editor_of(EditorProblemKind::SessionUser, Some("missing")),
    );
    desk.end(&box_);
    assert_eq!(problems.list(), Vec::<Problem>::new());
}

#[test]
fn an_editor_report_of_a_kind_this_host_does_not_know_raises_nothing() {
    let (sink, problems, desk) = desk();
    let box_ = name("box");
    desk.begin(&box_, &shown());
    let _ = sink.take();
    desk.report(&box_, editor_of(EditorProblemKind::Unknown, Some("x")));
    assert_eq!(changes(&sink), 0);
    assert_eq!(problems.list(), Vec::<Problem>::new());
}

#[test]
fn an_image_without_glibc_is_a_plain_editor_problem_that_points_at_desktop_vs_code() {
    let (_sink, problems, desk) = desk();
    let box_ = name("box");
    desk.begin(&box_, &shown());
    desk.report(&box_, editor(Some(NEEDS_GLIBC)));
    let raised = problems.list();
    assert_eq!(raised.len(), 1);
    assert_eq!(raised[0].key, "editor-install:box");
    assert_eq!(
        raised[0].title,
        "The browser editor is not available in The box: its image uses musl"
    );
    assert!(raised[0].detail.contains("glibc"), "{}", raised[0].detail);
    assert!(raised[0].detail.contains("desktop VS Code over direct SSH"));
    assert!(!raised[0].detail.contains("tries again"));
    assert_eq!(raised[0].workspace, Some(box_));
}

#[test]
fn a_refused_editor_install_is_a_problem_that_names_the_reason_and_ends_when_it_works() {
    let (sink, problems, desk) = desk();
    let box_ = name("box");
    desk.begin(&box_, &shown());
    let _ = sink.take();
    desk.report(&box_, editor(None));
    assert_eq!(changes(&sink), 0, "nothing was wrong");
    desk.report(&box_, editor(Some("the download does not match")));
    let raised = problems.list();
    assert_eq!(raised.len(), 1);
    assert_eq!(raised[0].key, "editor-install:box");
    assert_eq!(
        raised[0].title,
        "The browser editor could not be installed in The box"
    );
    assert!(
        raised[0]
            .detail
            .starts_with("The workspace said: \"the download does not match\". "),
        "{}",
        raised[0].detail
    );
    assert!(
        raised[0]
            .detail
            .contains("Terminals and desktop VS Code are not affected.")
    );
    assert_eq!(raised[0].workspace, Some(box_.clone()));
    // The agent tells it again at every refused try: one change, not one per try.
    desk.report(&box_, editor(Some("the download does not match")));
    assert_eq!(changes(&sink), 1);
    desk.report(&box_, editor(None));
    assert_eq!(problems.list(), Vec::<Problem>::new());
    assert_eq!(changes(&sink), 1);
}

#[test]
fn the_editor_problem_ends_with_the_run_and_at_the_next_start() {
    let (_, problems, desk) = desk();
    let box_ = name("box");
    desk.begin(&box_, &shown());
    desk.report(&box_, editor(Some("no")));
    desk.end(&box_);
    assert_eq!(
        problems.list(),
        Vec::<Problem>::new(),
        "the machine is gone"
    );
    desk.report(&box_, editor(Some("late")));
    assert_eq!(
        problems.list(),
        Vec::<Problem>::new(),
        "a report from a workspace that does not run is ignored"
    );
    desk.begin(&box_, &shown());
    desk.report(&box_, editor(Some("no")));
    desk.begin(&box_, &shown());
    assert_eq!(
        problems.list(),
        Vec::<Problem>::new(),
        "a start tells afresh"
    );
}

#[test]
fn hostile_hg37_a_flood_of_editor_reports_changes_the_problem_a_bounded_number_of_times() {
    let (sink, problems, desk) = desk();
    let box_ = name("box");
    desk.begin(&box_, &shown());
    let _ = sink.take();
    for i in 0..100_000_u32 {
        desk.report(&box_, editor(Some(&format!("cause {i}"))));
        if i % 3 == 0 {
            desk.report(&box_, editor(None));
        }
    }
    assert!(changes(&sink) <= 2 * usize::from(MAX_REASON_CHANGES));
    assert!(problems.list().len() <= 1);
}

#[test]
fn hostile_hg37_a_flood_of_editor_update_reports_is_bounded_apart_from_the_install_ones() {
    let (sink, problems, desk) = desk();
    let box_ = name("box");
    desk.begin(&box_, &shown());
    let _ = sink.take();
    for i in 0..100_000_u32 {
        desk.report(
            &box_,
            editor_of(EditorProblemKind::Update, Some(&format!("cause {i}"))),
        );
        if i % 3 == 0 {
            desk.report(&box_, editor_of(EditorProblemKind::Update, None));
        }
    }
    assert!(changes(&sink) <= 2 * usize::from(MAX_REASON_CHANGES));
    // The flood of one kind does not use up the other's changes.
    desk.report(&box_, editor(Some("the install is refused")));
    assert!(
        problems
            .list()
            .iter()
            .any(|p| p.key == "editor-install:box")
    );
}

fn tampered() -> AgentReport {
    AgentReport::CaptureTampered {
        table_missing: true,
    }
}

fn unavailable(reason: Option<&str>) -> AgentReport {
    AgentReport::CaptureUnavailable {
        reason: reason.map(str::to_owned),
    }
}

#[test]
fn a_guest_that_deletes_the_capture_rules_is_one_problem_per_run_with_no_count_in_it() {
    let (sink, problems, desk) = desk();
    let box_ = name("box");
    desk.begin(&box_, &shown());
    let _ = sink.take();
    desk.report(&box_, tampered());
    assert_eq!(problems.list(), [capture_tamper_problem(&box_, SHOWN)]);
    let raised = &problems.list()[0];
    assert_eq!(raised.key, "capture-tamper:box");
    assert_eq!(raised.workspace, Some(box_.clone()));
    assert_eq!(
        raised.title,
        "Something in The box deleted Puddle's capture rules; Puddle put them back"
    );
    assert!(raised.detail.contains("nft flush ruleset"));
    assert_eq!(changes(&sink), 1);
    for _ in 0..1000 {
        desk.report(&box_, tampered());
    }
    assert_eq!(changes(&sink), 0, "a notice the user dismissed stays gone");
    desk.end(&box_);
    assert_eq!(problems.list(), Vec::<Problem>::new());
    desk.begin(&box_, &shown());
    desk.report(&box_, tampered());
    desk.begin(&box_, &shown());
    assert_eq!(
        problems.list(),
        Vec::<Problem>::new(),
        "a start counts afresh"
    );
    desk.report(&box_, tampered());
    assert_eq!(problems.list().len(), 1);
}

#[test]
fn hostile_hg37_a_flood_of_capture_tamper_reports_changes_the_problem_once() {
    let (sink, problems, desk) = desk();
    let box_ = name("box");
    desk.begin(&box_, &shown());
    let _ = sink.take();
    for _ in 0..100_000_u32 {
        desk.report(&box_, tampered());
    }
    assert_eq!(changes(&sink), 1);
    assert_eq!(problems.list().len(), 1);
}

#[test]
fn capture_rules_that_cannot_be_installed_are_a_problem_naming_the_reason_until_they_are() {
    let (_, problems, desk) = desk();
    let box_ = name("box");
    desk.begin(&box_, &shown());
    desk.report(&box_, unavailable(Some("no nf_tables")));
    assert_eq!(
        problems.list(),
        [capture_unavailable_problem(&box_, SHOWN, "no nf_tables")]
    );
    let raised = &problems.list()[0];
    assert_eq!(raised.key, "capture-unavailable:box");
    assert_eq!(
        raised.title,
        "Tools in The box that ignore proxy settings are offline"
    );
    assert!(
        raised
            .detail
            .starts_with("The workspace said: \"no nf_tables\". "),
        "{}",
        raised.detail
    );
    desk.report(&box_, tampered());
    assert_eq!(problems.list().len(), 2, "the two are separate problems");
    desk.report(&box_, unavailable(None));
    assert_eq!(problems.list(), [capture_tamper_problem(&box_, SHOWN)]);
    desk.report(&box_, unavailable(None));
    assert_eq!(
        problems.list().len(),
        1,
        "a second recovery changes nothing"
    );
    desk.report(&box_, unavailable(Some("module missing")));
    assert_eq!(problems.list().len(), 2, "a later outage raises it again");
}

#[test]
fn the_capture_problems_end_with_a_stop_a_start_and_a_delete_and_late_reports_are_ignored() {
    let (_, problems, desk) = desk();
    let box_ = name("box");
    let ends: [fn(&ReportDesk, &WorkspaceId); 3] = [
        ReportDesk::end,
        |desk, id| desk.begin(id, &shown()),
        ReportDesk::forget,
    ];
    for end in ends {
        desk.begin(&box_, &shown());
        desk.report(&box_, tampered());
        desk.report(&box_, unavailable(Some("no")));
        assert_eq!(problems.list().len(), 2);
        end(&desk, &box_);
        assert_eq!(problems.list(), Vec::<Problem>::new());
    }
    desk.forget(&box_);
    desk.report(&box_, tampered());
    desk.report(&box_, unavailable(Some("late")));
    assert_eq!(problems.list(), Vec::<Problem>::new());
    desk.begin(&box_, &shown());
    desk.pause(&box_);
    desk.report(&box_, tampered());
    assert_eq!(problems.list(), Vec::<Problem>::new(), "a stop is coming");
}

#[test]
fn hostile_hg37_a_flood_of_capture_unavailable_reports_changes_the_problem_a_bounded_number_of_times()
 {
    let (sink, problems, desk) = desk();
    let box_ = name("box");
    desk.begin(&box_, &shown());
    let _ = sink.take();
    for i in 0..100_000_u32 {
        desk.report(&box_, unavailable(Some(&format!("cause {i}"))));
        if i % 3 == 0 {
            desk.report(&box_, unavailable(None));
        }
    }
    assert!(changes(&sink) <= 2 * usize::from(MAX_REASON_CHANGES));
    assert!(problems.list().len() <= 1);
}

fn mismatch(version: &str) -> AgentReport {
    AgentReport::ProtocolMismatch {
        agent_version: version.to_owned(),
        protocol: PROTOCOL_VERSION + 1,
    }
}

#[test]
fn an_agent_on_another_protocol_is_one_problem_per_run_that_says_to_restart_and_ends_with_the_run()
{
    let (sink, problems, desk) = desk();
    let box_ = name("box");
    desk.begin(&box_, &shown());
    let _ = sink.take();
    desk.report(&box_, mismatch("0.9.0"));
    desk.report(&box_, mismatch("0.9.1"));
    let raised = problems.list();
    assert_eq!(raised.len(), 1);
    assert_eq!(raised[0].key, "agent-protocol:box");
    assert_eq!(raised[0].workspace, Some(box_.clone()));
    assert_eq!(
        raised[0].title,
        "The box runs a guest agent this Puddle cannot talk to"
    );
    assert!(
        raised[0].detail.contains(&format!(
            "(version 0.9.0) speaks control protocol {}, and this Puddle speaks {PROTOCOL_VERSION}",
            PROTOCOL_VERSION + 1
        )),
        "{}",
        raised[0].detail
    );
    assert!(raised[0].detail.contains("Stop and start the workspace"));
    assert_eq!(changes(&sink), 1, "a repeat in one run changes nothing");

    let ends: [fn(&ReportDesk, &WorkspaceId); 3] = [
        ReportDesk::end,
        |desk, id| desk.begin(id, &shown()),
        ReportDesk::forget,
    ];
    for end in ends {
        desk.begin(&box_, &shown());
        desk.report(&box_, mismatch(""));
        assert!(
            problems.list()[0].detail.contains("(an unnamed version)"),
            "{:?}",
            problems.list()
        );
        end(&desk, &box_);
        assert_eq!(problems.list(), Vec::<Problem>::new());
    }
    desk.report(&box_, mismatch("late"));
    assert_eq!(problems.list(), Vec::<Problem>::new(), "no run, no problem");
}

/// Raising a problem calls this sink; it stands for a stop that arrives while the report is
/// still being applied.
struct StopDuringRaise {
    desk: std::sync::OnceLock<Arc<ReportDesk>>,
    workspace: WorkspaceId,
    stopped_meanwhile: Mutex<Option<bool>>,
}

impl puddle_types::EventSink for StopDuringRaise {
    fn emit(&self, _: Event) {
        if self.stopped_meanwhile.lock().unwrap().is_some() {
            return;
        }
        let Some(desk) = self.desk.get().cloned() else {
            return;
        };
        // Only the raise is under test: the stop's own clearing emits an event too, and it can
        // land before the test reads the result.
        if self.stopped_meanwhile.lock().unwrap().is_some() {
            return;
        }
        let workspace = self.workspace.clone();
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            desk.end(&workspace);
            let _ = done.send(());
        });
        // The stop must wait for the report that is being applied, not run between its decision
        // and its raise.
        let ran_at_once = finished
            .recv_timeout(std::time::Duration::from_millis(300))
            .is_ok();
        // Only the first emit is the raise; the stop's own clearing emits again once it runs, and
        // that later answer must not overwrite this one before the test reads it.
        self.stopped_meanwhile
            .lock()
            .unwrap()
            .get_or_insert(ran_at_once);
    }
}

#[tokio::test]
async fn a_stop_arriving_while_a_report_raises_its_problem_ends_it_afterwards() {
    let box_ = name("box");
    let sink = Arc::new(StopDuringRaise {
        desk: std::sync::OnceLock::new(),
        workspace: box_.clone(),
        stopped_meanwhile: Mutex::new(None),
    });
    let problems = Arc::new(Problems::new(sink.clone()));
    let desk = Arc::new(ReportDesk::new(problems.clone()));
    sink.desk.set(desk.clone()).ok();
    desk.begin(&box_, &shown());
    desk.report(&box_, dns(StubDnsTrouble::LookupFailed));
    assert_eq!(
        *sink.stopped_meanwhile.lock().unwrap(),
        Some(false),
        "the stop waited for the report"
    );
    // The stop finishes once the report is done.
    puddle_test_kit::eventually(
        "the stop ended the problem",
        std::time::Duration::from_secs(5),
        || problems.list().is_empty(),
    )
    .await;
}

#[test]
fn an_entrypoint_tail_cannot_reorder_or_hide_the_problem_text() {
    let problem = entrypoint_problem(&name("box"), SHOWN, "1: ok\u{202e}exe.txt\u{200b}");
    assert!(
        problem.detail.contains("1: ok?exe.txt?."),
        "{}",
        problem.detail
    );
}
