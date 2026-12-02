// SPDX-License-Identifier: AGPL-3.0-or-later
use puddle_types::CollectingSink;

use puddle_compute::fake::FakeSandbox;

use super::*;

#[test]
fn a_failure_reaches_the_event_stream_with_its_workspace_and_reason() {
    let sink = CollectingSink::default();
    let workspace = WorkspaceId::new("box").unwrap();
    report_failure(&sink, &workspace, "the endpoint died".into());
    report_no_endpoint(&sink, &workspace, &"address in use");
    report_recovered(&sink, &workspace);
    assert_eq!(
            sink.take(),
            [
                Event::WorkspaceSshFailed {
                    workspace: workspace.clone(),
                    reason: "the endpoint died".into(),
                },
                Event::WorkspaceSshFailed {
                    workspace: workspace.clone(),
                    reason: "direct SSH has no endpoint (address in use); restart the workspace to try again"
                        .into(),
                },
                Event::WorkspaceSshRecovered { workspace },
            ]
        );
}

/// A booted fake sandbox behind a `ReportingTarget` that reports into `sink`.
async fn target_on(
    sink: &Arc<CollectingSink>,
) -> (ReportingTarget<FakeSandbox>, Arc<GatedSandbox<FakeSandbox>>) {
    use puddle_boot::{BOOT_SH_GUEST, BootHook, BootPlan, Gate, with_boot_mounts};
    use puddle_compute::fake::{ExecContext, FakeRuntime};
    use puddle_compute::{ExecOutput, ExecRequest, FileMount, Runtime, SandboxSpec};
    use puddle_types::{GuestPath, ImageRef, SandboxName};

    let rt = FakeRuntime::new();
    rt.on_exec(
        |_: &mut ExecContext<'_>, r: &ExecRequest| -> Option<ExecOutput> {
            (r.args.first().map(String::as_str) == Some(BOOT_SH_GUEST))
                .then(|| ExecOutput::new(0, "", ""))
        },
    );
    let mounts = ["/puddle/boot.sh", "/puddle/agent-supervise.sh"]
        .map(|g| FileMount::read_only("host-file", GuestPath::new(g).unwrap()))
        .to_vec();
    let spec = with_boot_mounts(
        SandboxSpec::new(
            SandboxName::new("box").unwrap(),
            ImageRef::new(FakeRuntime::DEBIAN).unwrap(),
        ),
        mounts,
        Some(std::path::Path::new("agent")),
    );
    let config = rt
        .pull_image(&ImageRef::new(FakeRuntime::DEBIAN).unwrap())
        .await
        .unwrap();
    let plan = BootPlan::builder(&config).no_agent().build().unwrap();
    let gated = Arc::new(
        BootHook::new()
            .create(&rt, spec, &plan, &Gate::new())
            .await
            .unwrap(),
    );
    let events: Arc<dyn EventSink> = sink.clone();
    let target = ReportingTarget::new(Arc::clone(&gated), WorkspaceId::new("box").unwrap(), events);
    (target, gated)
}

#[tokio::test]
async fn a_session_error_is_reported_while_the_sandbox_runs_and_not_once_it_stopped() {
    let sink = Arc::new(CollectingSink::default());
    let (target, gated) = target_on(&sink).await;
    target.failed("the session broke");
    assert_eq!(sink.take().len(), 1, "a running sandbox's failure is told");

    // A stop closes the gate before the VM goes; the client's session then ends with an error
    // that is the stop's doing, not a fault to restart for.
    gated.stop().await.unwrap();
    target.failed("the VM went away under the session");
    assert_eq!(
        sink.take(),
        [],
        "a stopped sandbox's session error is not a notice"
    );
}
