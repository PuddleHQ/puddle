// SPDX-License-Identifier: AGPL-3.0-or-later
//! The setting that starts again the workspaces that were running when Puddle last quit.

use puddle_services::doctor::{DoctorError, DoctorService, FakeDoctor};
use puddle_services::wire::{DoctorReport, DoctorStatus};
use puddle_test_kit::eventually_async;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::Notify;

use super::*;

/// The global settings with the switch on or off, and the rig's usual mise-off line.
fn restoring(rig: &Rig, on: bool) {
    write_global_settings(
        rig,
        &json!({"schema_version": 2, "tools": {"mise": false}, "ui": {"restore_running": on}}),
    );
}

/// A host whose restore asks `doctor` before each start.
async fn start_asking(rig: &Rig, doctor: &Arc<FakeDoctor>) -> Host<FakeRuntime> {
    let doctor = doctor.clone();
    rig.start_on(rig.config(), move |options| {
        options.restore_doctor = Some(doctor);
    })
    .await
}

/// The sandboxes the runtime was asked to start, in order, from the call at `from` on.
fn starts_after(rig: &Rig, from: usize) -> Vec<String> {
    rig.runtime
        .calls()
        .into_iter()
        .skip(from)
        .filter(|c| c.op == Op::Start)
        .filter_map(|c| c.target)
        .collect()
}

/// `(workspace, status)` for each of `names`, from the API.
async fn statuses(api: &Api, names: &[&str]) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for name in names {
        let reply = api.get(&format!("/api/workspaces/{name}")).await;
        found.push(((*name).to_owned(), status_of(&reply)));
    }
    found
}

fn pair(name: &str, status: &str) -> (String, String) {
    (name.to_owned(), status.to_owned())
}

fn failing_check() -> DoctorReport {
    let mut report = FakeDoctor::healthy();
    report.ok = false;
    report.checks[1].status = DoctorStatus::Fail;
    "KVM is missing".clone_into(&mut report.checks[1].summary);
    report
}

/// Creates `acme`, `blue` and `green`, then stops `green`: two of three run.
async fn two_of_three_running(rig: &Rig) -> Host<FakeRuntime> {
    let host = rig.start().await;
    let api = api(&host);
    let mut events = api.events().await;
    for name in ["acme", "blue", "green"] {
        create(&api, &mut events, name).await;
    }
    stop_and_wait(&api, &mut events, "green").await;
    host
}

#[tokio::test(flavor = "multi_thread")]
async fn a_quit_with_two_of_three_running_starts_exactly_those_two_one_after_the_other() {
    let rig = Rig::named_ids();
    restoring(&rig, true);
    let host = two_of_three_running(&rig).await;
    let down = host.shutdown().await;
    assert_eq!(down.sandboxes.sandboxes.len(), 2, "{down:?}");
    let saved = std::fs::read_to_string(rig.config().paths.running_at_quit()).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&saved).unwrap(),
        json!({"version": 1, "running": ["acme", "blue"]})
    );
    drop(host);

    let calls = rig.runtime.calls().len();
    let mut held = rig.runtime.hold_next_call(Op::Start);
    let again = start_asking(&rig, &Arc::new(FakeDoctor::new())).await;
    let api = api(&again);
    held.wait_reached().await;
    // The first start is held before the runtime logs it, so a start of the second workspace
    // alongside it would show in the log. flake-ok: proves a start that does not happen.
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(starts_after(&rig, calls), Vec::<String>::new());
    drop(held);

    eventually("both workspaces run again", Duration::from_secs(20), || {
        starts_after(&rig, calls) == ["acme", "blue"]
    })
    .await;
    let running = eventually_async(
        "acme and blue are running",
        Duration::from_secs(20),
        || async {
            let now = statuses(&api, &["acme", "blue", "green"]).await;
            (now[0].1 == "running" && now[1].1 == "running").then_some(now)
        },
    )
    .await;
    assert_eq!(
        running,
        [
            pair("acme", "running"),
            pair("blue", "running"),
            pair("green", "stopped")
        ]
    );
    assert_eq!(problems_of(&api).await, []);
    assert!(
        !rig.config().paths.running_at_quit().exists(),
        "the start took the list"
    );
    again.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_switch_off_the_next_start_starts_none_and_drops_the_list() {
    let rig = Rig::named_ids();
    let host = two_of_three_running(&rig).await;
    host.shutdown().await;
    drop(host);
    let list = rig.config().paths.running_at_quit();
    assert!(list.exists(), "a quit records what ran whatever the switch");

    let calls = rig.runtime.calls().len();
    let again = rig.start().await;
    assert!(
        !list.exists(),
        "a start that restored nothing took the list"
    );
    assert_eq!(
        statuses(&api(&again), &["acme", "blue", "green"]).await,
        [
            pair("acme", "stopped"),
            pair("blue", "stopped"),
            pair("green", "stopped")
        ]
    );
    again.shutdown().await;
    assert_eq!(starts_after(&rig, calls), Vec::<String>::new());
    drop(again);

    // Turning the switch on afterwards restores nothing: the list is gone.
    restoring(&rig, true);
    let third = start_asking(&rig, &Arc::new(FakeDoctor::new())).await;
    third.shutdown().await;
    assert_eq!(starts_after(&rig, calls), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_leaves_no_list_so_the_next_start_starts_none() {
    let rig = Rig::named_ids();
    restoring(&rig, true);
    let host = two_of_three_running(&rig).await;
    // No shutdown: the process is gone, its VMs still up.
    drop(host);
    rig.await_dead_host().await;
    assert!(!rig.config().paths.running_at_quit().exists());

    let calls = rig.runtime.calls().len();
    let again = start_asking(&rig, &Arc::new(FakeDoctor::new())).await;
    assert!(
        statuses(&api(&again), &["acme", "blue", "green"])
            .await
            .iter()
            .all(|(_, status)| status != "running")
    );
    again.shutdown().await;
    assert_eq!(starts_after(&rig, calls), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_after_a_start_that_took_the_list_restores_nothing_at_the_start_after() {
    let rig = Rig::named_ids();
    restoring(&rig, true);
    let host = two_of_three_running(&rig).await;
    host.shutdown().await;
    drop(host);

    // This start restores acme and blue, then the process dies without a quit.
    let doctor = Arc::new(FakeDoctor::new());
    let second = start_asking(&rig, &doctor).await;
    let api2 = api(&second);
    eventually_async("both run", Duration::from_secs(20), || async {
        let now = statuses(&api2, &["acme", "blue"]).await;
        now.iter().all(|(_, s)| s == "running").then_some(())
    })
    .await;
    drop(second);
    rig.await_dead_host().await;

    let calls = rig.runtime.calls().len();
    let third = start_asking(&rig, &doctor).await;
    third.shutdown().await;
    assert_eq!(starts_after(&rig, calls), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_workspace_deleted_since_is_skipped_without_a_line_and_the_others_still_start() {
    let rig = Rig::named_ids();
    restoring(&rig, true);
    let host = two_of_three_running(&rig).await;
    host.shutdown().await;
    drop(host);
    std::fs::write(
        rig.config().paths.running_at_quit(),
        r#"{"version":1,"running":["absent","acme"]}"#,
    )
    .unwrap();

    let again = start_asking(&rig, &Arc::new(FakeDoctor::new())).await;
    let api = api(&again);
    // "absent" sorts before "acme", so acme running means the missing one was already passed.
    eventually_async("acme runs", Duration::from_secs(20), || async {
        (status_of(&api.get("/api/workspaces/acme").await) == "running").then_some(())
    })
    .await;
    assert_eq!(problems_of(&api).await, []);
    assert_eq!(
        statuses(&api, &["blue"]).await,
        [pair("blue", "stopped")],
        "blue was not in the list"
    );
    again.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_system_check_refuses_each_start_with_one_line_each_and_a_manual_start_takes_it_back()
 {
    let rig = Rig::named_ids();
    restoring(&rig, true);
    let host = two_of_three_running(&rig).await;
    host.shutdown().await;
    drop(host);

    let doctor = Arc::new(FakeDoctor::new());
    doctor.set(failing_check());
    let calls = rig.runtime.calls().len();
    let again = start_asking(&rig, &doctor).await;
    let api = api(&again);
    let lines = eventually_async(
        "a line for each refused workspace",
        Duration::from_secs(20),
        || async {
            let lines = problems_of(&api).await;
            (lines.len() == 2).then_some(lines)
        },
    )
    .await;
    let why = "the system check fails (Hypervisor: KVM is missing)";
    let expected: Vec<(String, Option<String>, String, String)> = ["acme", "blue"]
        .iter()
        .map(|id| {
            (
                format!("restore-refused:{id}"),
                Some((*id).to_owned()),
                format!("{id} was not started again"),
                format!(
                    "It was running when Puddle quit and the setting to start those again is on, \
                     but {why}. Start it by hand when that is fixed."
                ),
            )
        })
        .collect();
    assert_eq!(lines, expected);
    assert_eq!(starts_after(&rig, calls), Vec::<String>::new());

    let mut events = api.events().await;
    let reply = api.post("/api/workspaces/acme/start", "").await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    events.until(ended("acme"), Duration::from_secs(20)).await;
    let keys: Vec<String> = problems_of(&api)
        .await
        .into_iter()
        .map(|(key, ..)| key)
        .collect();
    assert_eq!(keys, ["restore-refused:blue"]);
    again.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_that_fails_gets_a_line_and_the_next_workspace_still_starts() {
    let rig = Rig::named_ids();
    restoring(&rig, true);
    let host = two_of_three_running(&rig).await;
    host.shutdown().await;
    drop(host);

    rig.runtime.inject(
        Op::Start,
        Fault::once(puddle_compute::ComputeError::StartRefused {
            sandbox: "acme".to_owned(),
            cause: puddle_compute::StartRefusal::RootDiskNeedsRecovery,
        }),
    );
    let again = start_asking(&rig, &Arc::new(FakeDoctor::new())).await;
    let api = api(&again);
    eventually_async("blue runs", Duration::from_secs(20), || async {
        (status_of(&api.get("/api/workspaces/blue").await) == "running").then_some(())
    })
    .await;
    let keys: Vec<String> = problems_of(&api)
        .await
        .into_iter()
        .map(|(key, ..)| key)
        .collect();
    let mut keys = keys;
    keys.sort();
    assert_eq!(keys, ["restore-refused:acme", "start-refused:acme"]);
    assert_ne!(status_of(&api.get("/api/workspaces/acme").await), "running");
    again.shutdown().await;
}

/// A healthy system check whose second answer waits until `release` is notified.
struct HeldOnSecondCall {
    calls: AtomicUsize,
    release: Arc<Notify>,
}

impl DoctorService for HeldOnSecondCall {
    fn run(
        &self,
        boot: bool,
    ) -> futures_util::future::BoxFuture<'_, Result<DoctorReport, DoctorError>> {
        let held = self.calls.fetch_add(1, Ordering::SeqCst) == 1;
        Box::pin(async move {
            if held {
                self.release.notified().await;
            }
            FakeDoctor::new().run(boot).await
        })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_the_service_refuses_gets_a_line_and_the_next_workspace_still_starts() {
    let rig = Rig::named_ids();
    restoring(&rig, true);
    let host = two_of_three_running(&rig).await;
    host.shutdown().await;
    drop(host);

    // The restore waits on the check before blue; blue is started by hand meanwhile.
    let release = Arc::new(Notify::new());
    let doctor = Arc::new(HeldOnSecondCall {
        calls: AtomicUsize::new(0),
        release: release.clone(),
    });
    let again = rig
        .start_on(rig.config(), move |options| {
            options.restore_doctor = Some(doctor);
        })
        .await;
    let api = api(&again);
    let mut events = api.events().await;
    let reply = api.post("/api/workspaces/blue/start", "").await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    events.until(ended("blue"), Duration::from_secs(20)).await;
    release.notify_one();
    eventually_async("a line for blue", Duration::from_secs(20), || async {
        (!problems_of(&api).await.is_empty()).then_some(())
    })
    .await;
    assert_eq!(
        problems_of(&api).await,
        [(
            "restore-refused:blue".to_owned(),
            Some("blue".to_owned()),
            "blue was not started again".to_owned(),
            "It was running when Puddle quit and the setting to start those again is on, \
             but blue is already running. Start it by hand when that is fixed."
                .to_owned(),
        )]
    );
    assert_eq!(status_of(&api.get("/api/workspaces/acme").await), "running");
    again.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_quit_in_the_middle_of_the_restore_keeps_the_workspaces_not_started_yet() {
    let rig = Rig::named_ids();
    restoring(&rig, true);
    let host = two_of_three_running(&rig).await;
    host.shutdown().await;
    drop(host);

    // acme starts; the restore then waits on the check before blue, and the user quits.
    let doctor = Arc::new(HeldOnSecondCall {
        calls: AtomicUsize::new(0),
        release: Arc::new(Notify::new()),
    });
    let again = rig
        .start_on(rig.config(), move |options| {
            options.restore_doctor = Some(doctor);
        })
        .await;
    let api = api(&again);
    eventually_async("acme runs again", Duration::from_secs(20), || async {
        (status_of(&api.get("/api/workspaces/acme").await) == "running").then_some(())
    })
    .await;
    again.shutdown().await;
    drop(again);

    let saved = std::fs::read_to_string(rig.config().paths.running_at_quit()).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&saved).unwrap(),
        json!({"version": 1, "running": ["acme", "blue"]})
    );

    // The start after that one starts both.
    let calls = rig.runtime.calls().len();
    let last = start_asking(&rig, &Arc::new(FakeDoctor::new())).await;
    eventually("both workspaces run again", Duration::from_secs(20), || {
        starts_after(&rig, calls) == ["acme", "blue"]
    })
    .await;
    last.shutdown().await;
}
