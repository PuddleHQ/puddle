// SPDX-License-Identifier: AGPL-3.0-or-later
//! Shutting the host down.

use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn a_shutdown_given_up_on_and_called_again_records_each_step_once() {
    let rig = Rig::named_ids();
    let host = rig.start().await;
    let api = api(&host);
    let mut events = api.events().await;
    create(&api, &mut events, "acme").await;
    // The caller's own limit ends the first shutdown while a sandbox stop is held.
    let mut held = rig.runtime.hold_next_call(Op::Stop);
    let first = tokio::time::timeout(Duration::from_millis(500), host.shutdown()).await;
    assert!(first.is_err(), "the held stop ended the first call");
    held.wait_reached().await;

    let down = host.shutdown().await;
    assert_eq!(down.steps, SHUTDOWN_STEPS);
    assert_eq!(
        host.steps()
            .iter()
            .filter(|s| **s == Step::WorkspacesClosed)
            .count(),
        1
    );
    assert_eq!(down.operations_ended, 0);
    assert_eq!(
        host.shutdown().await,
        down,
        "a call after the end returns the same result"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_runs_the_steps_in_order_and_trims_then_stops_every_sandbox() {
    let rig = Rig::named_ids();
    let host = rig.start().await;
    let api = api(&host);
    let mut events = api.events().await;
    create(&api, &mut events, "acme").await;
    create(&api, &mut events, "beta").await;
    // The probe after the shutdown only proves a stop when it can see the running API.
    assert_eq!(
        puddle_test_kit::http_status(
            ([127, 0, 0, 1], host.url().port().unwrap()).into(),
            "/api/workspaces",
            host.token()
        ),
        Some(200),
        "the running API answers its own token"
    );

    let down = host.shutdown().await;
    assert_eq!(down.steps, SHUTDOWN_STEPS);
    assert_eq!(down.operations_ended, 0);
    assert!(down.sandboxes.all_stopped(), "{down:?}");
    assert_eq!(down.sandboxes.sandboxes.len(), 2);
    assert!(
        down.sandboxes
            .sandboxes
            .iter()
            .all(|s| s.trim == puddle_lifecycle::TrimOutcome::Trimmed),
        "{down:?}"
    );
    // Each sandbox: the trim command ran before its stop.
    let calls = rig.runtime.calls();
    for name in ["acme", "beta"] {
        let target = Some(name.to_owned());
        let trim = calls
            .iter()
            .position(|c| {
                c.op == Op::Exec
                    && c.target == target
                    && c.detail.as_deref().is_some_and(|d| d.contains("fstrim"))
            })
            .unwrap_or_else(|| panic!("no trim command ran in {name}"));
        let stop = calls
            .iter()
            .position(|c| c.op == Op::Stop && c.target == target)
            .unwrap_or_else(|| panic!("{name} was never stopped"));
        assert!(trim < stop, "{name}: trim at {trim}, stop at {stop}");
    }
    for info in rig.runtime.list().await.unwrap() {
        assert!(info.status.is_down(), "{info:?}");
    }
    // The API is gone, and a second shutdown returns the first result.
    // Not "the port refuses connections": the API's number can be another test's by now. A stopped
    // host no longer answers its own token.
    assert_ne!(
        puddle_test_kit::http_status(
            ([127, 0, 0, 1], host.url().port().unwrap()).into(),
            "/api/workspaces",
            host.token()
        ),
        Some(200)
    );
    assert_eq!(host.shutdown().await, down);
    assert_eq!(
        host.steps()
            .iter()
            .filter(|s| **s == Step::ApiStopped)
            .count(),
        1
    );
}

/// A runtime whose image pull takes a while, so an operation is in flight at an await point.
#[derive(Clone)]
struct SlowPull(FakeRuntime, Duration, PullWatch);

/// What a [`SlowPull`] watches: whether pulls are slow now, and how many slow pulls are in
/// flight (a pull that is ended or finished no longer counts).
#[derive(Clone)]
struct PullWatch {
    slow: Arc<AtomicBool>,
    in_flight: Arc<AtomicUsize>,
}

impl PullWatch {
    fn new(slow: bool) -> Self {
        Self {
            slow: Arc::new(AtomicBool::new(slow)),
            in_flight: Arc::new(AtomicUsize::new(0)),
        }
    }
}

struct InFlight(Arc<AtomicUsize>);

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Runtime for SlowPull {
    type Sandbox = <FakeRuntime as Runtime>::Sandbox;

    fn probe(
        &self,
    ) -> impl Future<Output = Result<puddle_compute::Capabilities, puddle_compute::ComputeError>> + Send
    {
        self.0.probe()
    }

    async fn pull_image(
        &self,
        image: &ImageRef,
    ) -> Result<ImageConfig, puddle_compute::ComputeError> {
        if self.2.slow.load(Ordering::SeqCst) {
            self.2.in_flight.fetch_add(1, Ordering::SeqCst);
            let _counted = InFlight(self.2.in_flight.clone());
            // flake-ok: simulated latency of an image pull; the tests end it or never wait it out
            tokio::time::sleep(self.1).await;
        }
        self.0.pull_image(image).await
    }

    fn create(
        &self,
        spec: puddle_compute::SandboxSpec,
    ) -> impl Future<Output = Result<Self::Sandbox, puddle_compute::ComputeError>> + Send {
        self.0.create(spec)
    }

    fn start(
        &self,
        name: &SandboxName,
    ) -> impl Future<Output = Result<Self::Sandbox, puddle_compute::ComputeError>> + Send {
        self.0.start(name)
    }

    fn get(
        &self,
        name: &SandboxName,
    ) -> impl Future<Output = Result<Self::Sandbox, puddle_compute::ComputeError>> + Send {
        self.0.get(name)
    }

    fn set_cpus(
        &self,
        name: &SandboxName,
        cpus: puddle_types::CpuCount,
    ) -> impl Future<Output = Result<(), puddle_compute::ComputeError>> + Send {
        self.0.set_cpus(name, cpus)
    }

    fn set_env(
        &self,
        name: &SandboxName,
        env: &GuestEnv,
    ) -> impl Future<Output = Result<(), puddle_compute::ComputeError>> + Send {
        self.0.set_env(name, env)
    }

    fn grow_root_disk(
        &self,
        name: &SandboxName,
        size: puddle_compute::DiskSize,
    ) -> impl Future<Output = Result<puddle_compute::RootDiskGrowth, puddle_compute::ComputeError>> + Send
    {
        self.0.grow_root_disk(name, size)
    }

    fn usage(
        &self,
        name: &SandboxName,
    ) -> impl Future<Output = Result<puddle_compute::SandboxUsage, puddle_compute::ComputeError>> + Send
    {
        self.0.usage(name)
    }

    fn set_memory(
        &self,
        name: &SandboxName,
        memory: puddle_types::MemoryMib,
    ) -> impl Future<Output = Result<(), puddle_compute::ComputeError>> + Send {
        self.0.set_memory(name, memory)
    }

    fn list(
        &self,
    ) -> impl Future<Output = Result<Vec<puddle_compute::SandboxInfo>, puddle_compute::ComputeError>>
    + Send {
        self.0.list()
    }

    fn remove(
        &self,
        name: &SandboxName,
    ) -> impl Future<Output = Result<(), puddle_compute::ComputeError>> + Send {
        self.0.remove(name)
    }

    fn kill(
        &self,
        name: &SandboxName,
    ) -> impl Future<Output = Result<(), puddle_compute::ComputeError>> + Send {
        self.0.kill(name)
    }

    fn stale_dirs(
        &self,
    ) -> impl Future<Output = Result<Vec<String>, puddle_compute::ComputeError>> + Send {
        self.0.stale_dirs()
    }

    fn remove_stale_dir(
        &self,
        name: &SandboxName,
    ) -> impl Future<Output = Result<(), puddle_compute::ComputeError>> + Send {
        self.0.remove_stale_dir(name)
    }

    fn create_volume(
        &self,
        spec: puddle_compute::VolumeSpec,
    ) -> impl Future<Output = Result<puddle_compute::VolumeInfo, puddle_compute::ComputeError>> + Send
    {
        self.0.create_volume(spec)
    }

    fn volume(
        &self,
        name: &puddle_types::VolumeName,
    ) -> impl Future<
        Output = Result<Option<puddle_compute::VolumeInfo>, puddle_compute::ComputeError>,
    > + Send {
        self.0.volume(name)
    }

    fn list_volumes(
        &self,
    ) -> impl Future<Output = Result<Vec<puddle_compute::VolumeInfo>, puddle_compute::ComputeError>> + Send
    {
        self.0.list_volumes()
    }

    fn remove_volume(
        &self,
        name: &puddle_types::VolumeName,
    ) -> impl Future<Output = Result<(), puddle_compute::ComputeError>> + Send {
        self.0.remove_volume(name)
    }
}

struct SlowFactory(SlowPull);

impl RuntimeFactory for SlowFactory {
    type Runtime = SlowPull;

    fn open(
        &self,
        _: RuntimeInputs<'_>,
    ) -> impl Future<Output = Result<SlowPull, HostError>> + Send {
        std::future::ready(Ok(self.0.clone()))
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_ends_an_operation_that_outlasts_the_grace_period() {
    let rig = Rig::new();
    let mut config = rig.config();
    config.operations_grace = Duration::from_millis(50);
    let prepared = prepare(config, &FakePlatform::new(&rig.log)).unwrap();
    let slow = SlowPull(
        rig.runtime.clone(),
        Duration::from_secs(30),
        PullWatch::new(true),
    );
    let host = rig
        .start_prepared(prepared, &SlowFactory(slow), |_| {})
        .await;
    let api = api_slow(&host);
    let mut events = api.events().await;
    api.post("/api/workspaces", &new_workspace("acme")).await;
    events
        .until(
            |e| e["type"] == "workspace_progress" && e["step"] == "pulling_image",
            Duration::from_secs(20),
        )
        .await;
    let started = std::time::Instant::now();
    let down = host.shutdown().await;
    // flake-ok: the pull sleeps 30 s and the grace is 50 ms, so a shutdown that waited for the
    // operation takes 30 s and one that ended it takes about 0.06 s (64 ms measured under load).
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(down.operations_ended, 1, "{down:?}");
    assert_eq!(down.steps, SHUTDOWN_STEPS);
    // The ended create left its half-made volume for the next start's reconcile.
    assert!(!rig.runtime.list_volumes().await.unwrap().is_empty());
}

fn api_slow(host: &Host<SlowPull>) -> Api {
    Api::new(host.url(), host.token())
}

#[tokio::test(flavor = "multi_thread")]
async fn operations_are_refused_once_shutdown_has_begun() {
    let rig = Rig::new();
    let host = rig.start().await;
    let api = api(&host);
    host.workspaces().close();
    let refused = api.post("/api/workspaces", &new_workspace("late")).await;
    assert_eq!(refused.status, 503, "{}", refused.body);
    assert!(refused.body.contains("shutting down"), "{}", refused.body);
    host.shutdown().await;
}

/// The download of the delete check's image runs on a task the service owns and is no operation,
/// so no count holds shutdown for it. Shutdown still ends it: it must not go on pulling through
/// the runtime, or keep the service and its store alive, after the host is down.
#[tokio::test(flavor = "multi_thread")]
async fn shutdown_ends_a_background_download_that_no_operation_counts() {
    let rig = Rig::new();
    let watch = PullWatch::new(false);
    let slow = SlowPull(rig.runtime.clone(), Duration::from_secs(60), watch.clone());
    let prepared = prepare(rig.config(), &FakePlatform::new(&rig.log)).unwrap();
    let host = rig
        .start_prepared(prepared, &SlowFactory(slow), |_| {})
        .await;
    let api = api_slow(&host);
    let mut events = api.events().await;
    let made = api.post("/api/workspaces", &new_workspace("acme")).await;
    let id = made.json()["id"].as_str().unwrap().to_owned();
    events.until(ended(&id), Duration::from_secs(20)).await;
    // A stop has the check's image downloaded for the delete that follows it; that one is slow.
    watch.slow.store(true, Ordering::SeqCst);
    api.post(&format!("/api/workspaces/{id}/stop"), "").await;
    eventually(
        "the download of the check's image is under way",
        APPLY,
        || watch.in_flight.load(Ordering::SeqCst) == 1,
    )
    .await;
    events.until(ended(&id), Duration::from_secs(20)).await;

    let down = host.shutdown().await;
    assert_eq!(down.operations_ended, 0, "{down:?}");
    assert_eq!(watch.in_flight.load(Ordering::SeqCst), 0);
}

/// The lifecycle owns a sandbox from the moment it exists, not from the end of its boot: a boot
/// that is ended half-way (here its task dies at the hook) leaves the VM running for the shutdown,
/// which trims and stops it like any running one.
#[tokio::test(flavor = "multi_thread")]
async fn shutdown_during_a_boot_trims_and_stops_the_sandbox_that_is_booting() {
    let rig = Rig::named_ids();
    let mut config = rig.config();
    config.operations_grace = Duration::from_millis(50);
    let host = rig.start_with(config).await;
    let api = api(&host);
    let held = rig.guest.hold_next(&["boot"]);
    api.post("/api/workspaces", &new_workspace("acme")).await;
    held.wait_reached();
    held.kill();

    let down = host.shutdown().await;
    let acme = down
        .sandboxes
        .sandboxes
        .iter()
        .find(|s| s.sandbox.as_str() == "acme")
        .unwrap_or_else(|| panic!("the booting sandbox was not stopped: {down:?}"));
    assert_eq!(
        acme.trim,
        puddle_lifecycle::TrimOutcome::Trimmed,
        "{down:?}"
    );
    assert_eq!(
        acme.stop,
        puddle_lifecycle::StopOutcome::Stopped,
        "{down:?}"
    );
    assert!(
        rig.guest
            .commands()
            .contains(&"acme shutdown-trim".to_owned()),
        "{:?}",
        rig.guest.commands()
    );
}
