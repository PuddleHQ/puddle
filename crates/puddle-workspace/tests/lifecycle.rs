// SPDX-License-Identifier: AGPL-3.0-or-later
//! U tests of the workspace lifecycle on the msb fake ("on the fake").
#![expect(
    clippy::unwrap_used,
    reason = "helpers outside #[test] functions fail the test by panicking"
)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use puddle_compute::fake::{ExecContext, FakeConfig, FakeRuntime, Fault, Op};
use puddle_compute::{
    ComputeError, DiskSize, ExecOutput, ExecRequest, Runtime, Sandbox, SandboxSpec, VolumeMount,
    VolumeSpec,
};
use puddle_types::{GuestPath, ImageRef, SandboxName, SessionUser, WorkspaceId, WorkspaceStatus};
use puddle_workspace::{
    DELETE_CHECK_SH, HoldKind, PREPARE_SH, WorkspaceConfig, WorkspaceError, Workspaces,
};

mod spy;
use spy::{Spy, Step};

fn ws(s: &str) -> WorkspaceId {
    WorkspaceId::new(s).unwrap()
}

fn name(s: &str) -> SandboxName {
    SandboxName::new(s).unwrap()
}

fn spec(n: &str) -> SandboxSpec {
    SandboxSpec::new(name(n), ImageRef::new(FakeRuntime::DEBIAN).unwrap())
}

fn path(p: &str) -> GuestPath {
    GuestPath::new(p).unwrap()
}

async fn sh<S: Sandbox>(sb: &S, script: &str) -> ExecOutput {
    sb.exec(ExecRequest::sh(script)).await.unwrap()
}

async fn names(rt: &FakeRuntime) -> Vec<String> {
    rt.list()
        .await
        .unwrap()
        .into_iter()
        .map(|s| s.name)
        .collect()
}

/// No names: what an emptiness check compares with.
const NONE: [String; 0] = [];

async fn volumes(rt: &FakeRuntime) -> Vec<String> {
    rt.list_volumes()
        .await
        .unwrap()
        .into_iter()
        .map(|v| v.name)
        .collect()
}

async fn status(rt: &FakeRuntime, n: &str) -> Option<WorkspaceStatus> {
    rt.list()
        .await
        .unwrap()
        .into_iter()
        .find(|s| s.name == n)
        .map(|s| s.status)
}

/// The sandboxes the calls of `op` were about, in order.
fn targets(rt: &FakeRuntime, op: Op) -> Vec<String> {
    rt.calls()
        .into_iter()
        .filter(|c| c.op == op)
        .filter_map(|c| c.target)
        .collect()
}

/// Answers the delete check with whatever `output` holds, and records where it ran.
#[derive(Clone, Default)]
struct CheckStub {
    output: Arc<Mutex<String>>,
    ran_in: Arc<Mutex<Vec<String>>>,
}

impl CheckStub {
    fn install(rt: &FakeRuntime, output: &str) -> Self {
        let stub = Self::default();
        stub.set(output);
        let s = stub.clone();
        rt.on_exec(move |ctx: &mut ExecContext<'_>, r: &ExecRequest| {
            (r.program == "sh" && r.args.get(1).map(String::as_str) == Some(DELETE_CHECK_SH)).then(
                || {
                    s.ran_in.lock().unwrap().push(ctx.sandbox().to_string());
                    assert_eq!(r.user.as_deref(), Some("root"));
                    ExecOutput::new(0, s.output.lock().unwrap().clone(), "")
                },
            )
        });
        stub
    }

    fn set(&self, output: &str) {
        output.clone_into(&mut self.output.lock().unwrap());
    }

    fn ran_in(&self) -> Vec<String> {
        self.ran_in.lock().unwrap().clone()
    }
}

/// Answers `fstrim -v <mount>` like util-linux, or with exit `code`.
fn stub_fstrim(rt: &FakeRuntime, code: i32) {
    rt.on_exec(move |_: &mut ExecContext<'_>, r: &ExecRequest| {
        (r.program == "fstrim").then(|| {
            let mount = r.args.get(1).cloned().unwrap_or_default();
            if code == 0 {
                ExecOutput::new(0, format!("{mount}: 1 MiB (1048576 bytes) trimmed\n"), "")
            } else {
                ExecOutput::new(code, "", "fstrim: the discard operation is not supported\n")
            }
        })
    });
}

const DIRTY: &str = "R\tapi\nU\t?? notes.txt\nC\tabc1234 wip\nS\tstash@{0}: WIP on main\nD\n";
const CLEAN: &str = "R\tapi\nD\n";

#[tokio::test]
async fn a_new_workspace_gets_its_volume_mounted_with_kind_and_size() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    let att = w.prepare(&rt, &id, &name("box"), None).await.unwrap();
    assert!(att.created_volume());
    assert_eq!(
        att.mount(),
        &VolumeMount::named(id.volume_name(), path("/workspace"))
            .ensure_size(WorkspaceConfig::DEFAULT_SIZE)
    );
    let sb = rt.create(att.add_to(spec("box"))).await.unwrap();
    att.commit();
    let vol = rt.volume(&id.volume_name()).await.unwrap().unwrap();
    assert_eq!(vol.size, WorkspaceConfig::DEFAULT_SIZE);
    assert_eq!(vol.holder.as_deref(), Some("box"));
    let holder = w.holder(&id).unwrap();
    assert_eq!(
        (holder.sandbox, holder.kind),
        (name("box"), HoldKind::Attached)
    );
    assert_eq!(sb.status().await.unwrap(), WorkspaceStatus::Running);
}

#[tokio::test]
async fn a_recreated_sandbox_reuses_the_volume_and_its_files() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    let sb = w
        .create(&rt, &id, spec("box"), Some(DiskSize::gib(2)))
        .await
        .unwrap();
    let out = sb
        .exec(ExecRequest::new("tee", ["/workspace/api/marker"]).with_stdin("kept\n"))
        .await
        .unwrap();
    assert!(out.status.success());
    sb.stop().await.unwrap();
    rt.remove(&name("box")).await.unwrap();
    w.sandbox_removed(&name("box"));
    assert_eq!(w.holder(&id), None);

    // A rebuild under another name, asking for another size: same volume, same size, same data.
    let again = w
        .create(&rt, &id, spec("box2"), Some(DiskSize::gib(8)))
        .await
        .unwrap();
    assert_eq!(
        sh(&again, "cat /workspace/api/marker").await.stdout_text(),
        "kept\n"
    );
    let vols = rt.list_volumes().await.unwrap();
    assert_eq!(vols.len(), 1);
    assert_eq!(vols[0].size, DiskSize::gib(2));
    assert_eq!(targets(&rt, Op::CreateVolume), ["ws-acme"]);
}

#[tokio::test]
async fn a_second_attach_is_refused_naming_the_holder_running_or_stopped() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    let first = w.create(&rt, &id, spec("one"), None).await.unwrap();
    let creates_before = targets(&rt, Op::Create).len();

    let err = w.create(&rt, &id, spec("two"), None).await.unwrap_err();
    assert_eq!(
        err,
        WorkspaceError::InUse {
            workspace: "acme".into(),
            holder: "one".into()
        }
    );
    assert_eq!(
        err.to_string(),
        r#"workspace "acme" is in use by sandbox "one""#
    );

    // Stopped, the first sandbox still holds it: a start would attach it again.
    first.stop().await.unwrap();
    let err = w.create(&rt, &id, spec("two"), None).await.unwrap_err();
    assert!(matches!(err, WorkspaceError::InUse { ref holder, .. } if holder == "one"));

    // Puddle refused before msb was asked, so nothing was left under the refused name.
    assert_eq!(targets(&rt, Op::Create).len(), creates_before);
    assert_eq!(names(&rt).await, ["one"]);
}

#[tokio::test]
async fn a_running_holder_puddle_does_not_track_is_found_through_the_runtime() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    // Another Puddle (or one before a restart) created this one.
    rt.create_volume(VolumeSpec {
        name: id.volume_name(),
        size: DiskSize::gib(1),
    })
    .await
    .unwrap();
    let _other = rt
        .create(
            spec("foreign").with_volume(VolumeMount::named(id.volume_name(), path("/workspace"))),
        )
        .await
        .unwrap();
    let err = w.create(&rt, &id, spec("mine"), None).await.unwrap_err();
    assert!(matches!(err, WorkspaceError::InUse { ref holder, .. } if holder == "foreign"));
    assert_eq!(w.holder(&id), None, "the refusal leaves no reservation");
}

#[tokio::test]
async fn a_holder_removed_behind_puddles_back_no_longer_blocks() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    let sb = w.create(&rt, &id, spec("one"), None).await.unwrap();
    sb.stop().await.unwrap();
    rt.remove(&name("one")).await.unwrap(); // without sandbox_removed
    let _two = w.create(&rt, &id, spec("two"), None).await.unwrap();
    assert_eq!(w.holder(&id).unwrap().sandbox, name("two"));
}

#[tokio::test]
async fn adopted_attachments_block_like_created_ones() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    let sb = w.create(&rt, &id, spec("one"), None).await.unwrap();
    sb.stop().await.unwrap();
    // A restarted Puddle: empty registry, rebuilt by reconcile.
    let fresh = Workspaces::default();
    fresh.adopt(&id, &name("one"));
    let err = fresh.create(&rt, &id, spec("two"), None).await.unwrap_err();
    assert!(matches!(err, WorkspaceError::InUse { ref holder, .. } if holder == "one"));
}

#[tokio::test]
async fn a_failed_create_leaves_no_record_dir_or_volume() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    rt.inject(
        Op::Create,
        Fault::once(ComputeError::Runtime {
            op: "create",
            message: "injected".into(),
        }),
    );
    let err = w.create(&rt, &id, spec("box"), None).await.unwrap_err();
    assert!(err.to_string().contains("injected"), "{err}");
    assert_eq!(names(&rt).await, NONE);
    assert_eq!(rt.stale_dirs().await.unwrap(), NONE);
    assert_eq!(volumes(&rt).await, NONE);
    assert_eq!(w.holder(&id), None);
    // The name and the workspace are free again.
    w.create(&rt, &id, spec("box"), None).await.unwrap();
}

#[tokio::test]
async fn an_abort_removes_the_stale_dir_a_refused_create_leaves() {
    // A crash between a create's volume check and its cleanup can leave a directory.
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    let att = w.prepare(&rt, &id, &name("box"), None).await.unwrap();
    let mut s = att.add_to(spec("box"));
    s.volumes[0].ensure_size = Some(DiskSize::mib(1)); // disagrees with the catalog
    let err = rt.create(s).await.unwrap_err();
    assert!(matches!(err, ComputeError::VolumeSizeMismatch { .. }));
    rt.add_stale_dir("box");
    assert_eq!(rt.stale_dirs().await.unwrap(), ["box"]);
    att.abort(&rt).await.unwrap();
    assert_eq!(rt.stale_dirs().await.unwrap(), NONE);
    assert_eq!(volumes(&rt).await, NONE);
    assert_eq!(names(&rt).await, NONE);
}

#[tokio::test]
async fn an_abort_after_a_refused_attach_leaves_no_record_and_keeps_an_old_volume() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    // The workspace exists from an earlier session.
    let old = w.create(&rt, &id, spec("old"), None).await.unwrap();
    old.stop().await.unwrap();
    rt.remove(&name("old")).await.unwrap();
    w.sandbox_removed(&name("old"));

    let att = w.prepare(&rt, &id, &name("box"), None).await.unwrap();
    assert!(!att.created_volume());
    // A racing sandbox outside Puddle grabs the volume between prepare and create.
    let _racer = rt
        .create(spec("racer").with_volume(att.mount().clone()))
        .await
        .unwrap();
    let err = rt.create(att.add_to(spec("box"))).await.unwrap_err();
    assert!(matches!(err, ComputeError::VolumeInUse { .. }));
    assert_eq!(
        status(&rt, "box").await,
        None,
        "a refused attach leaves no record"
    );
    att.abort(&rt).await.unwrap();
    assert_eq!(status(&rt, "box").await, None);
    assert_eq!(
        rt.list_volumes().await.unwrap().len(),
        1,
        "an old volume stays"
    );
}

#[tokio::test]
async fn an_abort_names_the_cleanup_step_that_failed_and_still_releases_the_workspace() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    let att = w.prepare(&rt, &id, &name("box"), None).await.unwrap();
    assert_eq!(att.workspace(), &id);
    rt.inject(
        Op::List,
        Fault::once(ComputeError::Runtime {
            op: "x",
            message: "down".into(),
        }),
    );
    let err = att.abort(&rt).await.unwrap_err();
    assert!(
        matches!(&err, WorkspaceError::Runtime { op, .. } if *op == "clean up after a failed create"),
        "{err}"
    );
    assert_eq!(w.holder(&id), None);
}

#[tokio::test]
async fn an_abort_removes_a_sandbox_whose_boot_hook_failed() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    let att = w.prepare(&rt, &id, &name("box"), None).await.unwrap();
    // The boot hook created the sandbox, its hook failed, and it stopped it (fail closed).
    let sb = rt.create(att.add_to(spec("box"))).await.unwrap();
    sb.stop().await.unwrap();
    drop(sb);
    att.abort(&rt).await.unwrap();
    assert_eq!(names(&rt).await, NONE);
    assert_eq!(volumes(&rt).await, NONE);
}

#[tokio::test]
async fn an_abort_never_touches_what_existed_before() {
    let rt = FakeRuntime::with_config(FakeConfig::default());
    let w = Workspaces::default();
    // "busy" exists and has nothing to do with workspace b.
    let busy = rt.create(spec("busy")).await.unwrap();
    busy.stop().await.unwrap();
    let id = ws("b");
    let err = w.create(&rt, &id, spec("busy"), None).await.unwrap_err();
    assert!(err.to_string().contains("already exists"), "{err}");
    assert_eq!(status(&rt, "busy").await, Some(WorkspaceStatus::Stopped));
    assert_eq!(volumes(&rt).await, NONE);
}

#[tokio::test]
async fn a_dropped_attachment_releases_its_reservation() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    let att = w.prepare(&rt, &id, &name("one"), None).await.unwrap();
    assert_eq!(w.holder(&id).unwrap().kind, HoldKind::Attaching);
    let err = w.prepare(&rt, &id, &name("two"), None).await.unwrap_err();
    assert!(matches!(err, WorkspaceError::InUse { ref holder, .. } if holder == "one"));
    drop(att);
    assert_eq!(w.holder(&id), None);
}

#[tokio::test]
async fn a_dropped_re_prepare_by_the_owner_keeps_the_attachment() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    w.prepare(&rt, &id, &name("one"), None)
        .await
        .unwrap()
        .commit();
    assert_eq!(w.holder(&id).unwrap().kind, HoldKind::Attached);
    let again = w.prepare_existing(&rt, &id, &name("one")).await.unwrap();
    assert_eq!(w.holder(&id).unwrap().kind, HoldKind::Attaching);
    drop(again);
    assert_eq!(
        w.holder(&id).map(|h| (h.sandbox.to_string(), h.kind)),
        Some(("one".to_owned(), HoldKind::Attached))
    );
    // A re-prepare that fails part way keeps it too.
    rt.inject(
        Op::Volume,
        Fault::once(ComputeError::Runtime {
            op: "x",
            message: "down".into(),
        }),
    );
    w.prepare_existing(&rt, &id, &name("one"))
        .await
        .unwrap_err();
    assert_eq!(w.holder(&id).unwrap().kind, HoldKind::Attached);
}

#[tokio::test]
async fn an_abort_of_a_re_prepare_by_the_owner_keeps_the_attachment() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    w.prepare(&rt, &id, &name("one"), None)
        .await
        .unwrap()
        .commit();
    let again = w.prepare_existing(&rt, &id, &name("one")).await.unwrap();
    again.abort(&rt).await.unwrap();
    assert_eq!(
        w.holder(&id).map(|h| (h.sandbox.to_string(), h.kind)),
        Some(("one".to_owned(), HoldKind::Attached))
    );
    // A first attach that is aborted still leaves the workspace unheld.
    let other = ws("beta");
    w.prepare(&rt, &other, &name("two"), None)
        .await
        .unwrap()
        .abort(&rt)
        .await
        .unwrap();
    assert_eq!(w.holder(&other), None);
}

#[tokio::test]
async fn a_failed_runtime_lookup_releases_the_reservation() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    for op in [Op::Volume, Op::List, Op::StaleDirs, Op::CreateVolume] {
        rt.inject(
            op,
            Fault::once(ComputeError::Runtime {
                op: "x",
                message: "down".into(),
            }),
        );
        let err = w.create(&rt, &id, spec("box"), None).await.unwrap_err();
        assert!(
            matches!(err, WorkspaceError::Runtime { .. }),
            "{op:?}: {err}"
        );
        assert_eq!(w.holder(&id), None, "{op:?}");
    }
    assert_eq!(volumes(&rt).await, NONE);
}

#[tokio::test]
async fn stop_trims_every_owned_workspace_first() {
    let rt = FakeRuntime::new();
    stub_fstrim(&rt, 0);
    let w = Workspaces::default();
    let id = ws("acme");
    let sb = w.create(&rt, &id, spec("box"), None).await.unwrap();
    let report = w.stop(&sb).await.unwrap();
    assert_eq!(report.trims.len(), 1);
    let trim = report.trims[0].as_ref().unwrap();
    assert_eq!(trim.workspace, id);
    assert_eq!(trim.trimmed_bytes, Some(1_048_576));
    let calls = rt.calls();
    let fstrim = calls
        .iter()
        .position(|c| c.detail.as_deref() == Some("fstrim -v /workspace"))
        .unwrap();
    let stop = calls.iter().position(|c| c.op == Op::Stop).unwrap();
    assert!(fstrim < stop, "trim before stop");
    assert_eq!(sb.status().await.unwrap(), WorkspaceStatus::Stopped);

    // Already down: nothing to trim, the stop is a no-op.
    let report = w.stop(&sb).await.unwrap();
    assert_eq!(report.trims.len(), 0);
}

#[tokio::test]
async fn a_failed_trim_does_not_stop_the_stop() {
    let rt = FakeRuntime::new();
    stub_fstrim(&rt, 1);
    let w = Workspaces::default();
    let sb = w.create(&rt, &ws("acme"), spec("box"), None).await.unwrap();
    let report = w.stop(&sb).await.unwrap();
    let err = report.trims[0].as_ref().unwrap_err();
    assert!(err.to_string().contains("not supported"), "{err}");
    assert_eq!(sb.status().await.unwrap(), WorkspaceStatus::Stopped);

    // No fstrim in the image at all.
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let sb = w
        .create(&rt, &ws("other"), spec("box"), None)
        .await
        .unwrap();
    let report = w.stop(&sb).await.unwrap();
    let err = report.trims[0].as_ref().unwrap_err();
    assert!(err.to_string().contains("not installed"), "{err}");

    // A failing stop is an error.
    let sb = rt.start(&name("box")).await.unwrap();
    rt.inject(
        Op::Stop,
        Fault::once(ComputeError::Runtime {
            op: "stop",
            message: "stuck".into(),
        }),
    );
    let err = w.stop(&sb).await.unwrap_err();
    assert!(err.to_string().contains("stuck"), "{err}");
}

#[tokio::test]
async fn reclaim_space_trims_in_the_running_holder() {
    let rt = FakeRuntime::new();
    stub_fstrim(&rt, 0);
    let w = Workspaces::default();
    let id = ws("acme");
    let _sb = w.create(&rt, &id, spec("box"), None).await.unwrap();
    let report = w.reclaim_space(&rt, &id).await.unwrap();
    assert_eq!(report.trimmed_bytes, Some(1_048_576));
    assert_eq!(targets(&rt, Op::Create), ["box"], "no maintenance sandbox");
    assert_eq!(targets(&rt, Op::Exec), ["box"]);
}

#[tokio::test]
async fn a_holder_that_cannot_be_reached_is_a_runtime_error() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    let _sb = w.create(&rt, &id, spec("box"), None).await.unwrap();
    rt.inject(
        Op::Get,
        Fault::once(ComputeError::Runtime {
            op: "get",
            message: "injected".into(),
        }),
    );
    let err = w.reclaim_space(&rt, &id).await.unwrap_err();
    assert!(
        matches!(
            err,
            WorkspaceError::Runtime {
                op: "connect to the holder",
                ..
            }
        ),
        "{err:?}"
    );
}

#[tokio::test]
async fn reclaim_space_of_a_stopped_workspace_uses_a_short_lived_sandbox() {
    let rt = FakeRuntime::new();
    stub_fstrim(&rt, 0);
    let w = Workspaces::default();
    let id = ws("acme");
    let sb = w
        .create(&rt, &id, spec("box"), Some(DiskSize::gib(3)))
        .await
        .unwrap();
    sb.stop().await.unwrap();
    let report = w.reclaim_space(&rt, &id).await.unwrap();
    assert_eq!(report.trimmed_bytes, Some(1_048_576));
    assert_eq!(targets(&rt, Op::Create), ["box", "m--acme"]);
    assert_eq!(targets(&rt, Op::Exec), ["m--acme"]);
    assert_eq!(targets(&rt, Op::Remove), ["m--acme"]);
    assert_eq!(names(&rt).await, ["box"], "the maintenance sandbox is gone");
    assert_eq!(w.holder(&id).unwrap().sandbox, name("box"));
    // The owner can start again.
    rt.start(&name("box")).await.unwrap();
}

#[tokio::test]
async fn the_maintenance_sandbox_uses_the_configured_image_and_memory() {
    let rt = FakeRuntime::new();
    let seen = Arc::new(Mutex::new(None));
    let s = seen.clone();
    rt.on_exec(move |ctx: &mut ExecContext<'_>, r: &ExecRequest| {
        (r.program == "fstrim").then(|| {
            let meminfo = ctx.read(&path("/proc/meminfo")).unwrap();
            *s.lock().unwrap() = Some((ctx.env().len(), String::from_utf8(meminfo).unwrap()));
            ExecOutput::new(0, "", "")
        })
    });
    let config = WorkspaceConfig {
        maintenance_image: ImageRef::new(FakeRuntime::ALPINE).unwrap(),
        ..WorkspaceConfig::default()
    };
    let w = Workspaces::new(config);
    let id = ws("acme");
    rt.create_volume(VolumeSpec {
        name: id.volume_name(),
        size: DiskSize::gib(5),
    })
    .await
    .unwrap();
    let report = w.reclaim_space(&rt, &id).await.unwrap();
    assert_eq!(report.trimmed_bytes, None);
    let (env, meminfo) = seen.lock().unwrap().clone().unwrap();
    assert_eq!(env, 0, "no env given to the guest");
    assert!(meminfo.contains("MemTotal:       1048576 kB"), "{meminfo}");
    assert_eq!(w.config().maintenance_image.as_str(), FakeRuntime::ALPINE);
}

#[tokio::test]
async fn a_failed_maintenance_create_leaves_nothing() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    rt.create_volume(VolumeSpec {
        name: id.volume_name(),
        size: DiskSize::gib(1),
    })
    .await
    .unwrap();
    rt.inject(
        Op::Create,
        Fault::once(ComputeError::ImagePull {
            image: "x".into(),
            reason: "offline".into(),
        }),
    );
    let err = w.reclaim_space(&rt, &id).await.unwrap_err();
    assert!(err.to_string().contains("offline"), "{err}");
    assert_eq!(names(&rt).await, NONE);
    assert_eq!(w.holder(&id), None);
}

#[tokio::test]
async fn a_leftover_maintenance_sandbox_is_cleared_unless_it_runs() {
    let rt = FakeRuntime::new();
    stub_fstrim(&rt, 0);
    let w = Workspaces::default();
    let id = ws("acme");
    rt.create_volume(VolumeSpec {
        name: id.volume_name(),
        size: DiskSize::gib(1),
    })
    .await
    .unwrap();
    // A crashed earlier run left its sandbox (down) and, elsewhere, a stale directory.
    let left = rt.create(spec("m--acme")).await.unwrap();
    left.stop().await.unwrap();
    drop(left);
    w.reclaim_space(&rt, &id).await.unwrap();
    assert_eq!(names(&rt).await, NONE);

    // A running one is another run in progress.
    let _running = rt.create(spec("m--acme")).await.unwrap();
    let err = w.reclaim_space(&rt, &id).await.unwrap_err();
    assert!(matches!(err, WorkspaceError::InUse { ref holder, .. } if holder == "m--acme"));
}

#[tokio::test]
async fn a_leftover_stale_dir_of_the_maintenance_name_is_cleared() {
    let rt = FakeRuntime::new();
    stub_fstrim(&rt, 0);
    let w = Workspaces::default();
    let id = ws("acme");
    rt.create_volume(VolumeSpec {
        name: id.volume_name(),
        size: DiskSize::gib(1),
    })
    .await
    .unwrap();
    // A crashed create under the maintenance name left a directory.
    rt.add_stale_dir("m--acme");
    assert_eq!(rt.stale_dirs().await.unwrap(), ["m--acme"]);
    w.reclaim_space(&rt, &id).await.unwrap();
    assert_eq!(rt.stale_dirs().await.unwrap(), NONE);
}

#[tokio::test]
async fn delete_lists_unsaved_work_then_needs_the_confirmation() {
    let rt = FakeRuntime::new();
    let stub = CheckStub::install(&rt, DIRTY);
    let w = Workspaces::default();
    let id = ws("acme");
    let sb = w.create(&rt, &id, spec("box"), None).await.unwrap();
    sb.stop().await.unwrap();
    drop(sb);

    let report = w.check_delete(&rt, &id).await.unwrap();
    assert!(!report.is_clean());
    let api = &report.findings.repos[0];
    assert_eq!(api.uncommitted.items, ["?? notes.txt"]);
    assert_eq!(api.unpushed.items, ["abc1234 wip"]);
    assert_eq!(api.stashes.items, ["stash@{0}: WIP on main"]);
    assert_eq!(report.checked_in, name("m--acme"));
    assert_eq!(report.removes_sandbox, Some(name("box")));
    // Checking deletes nothing.
    assert_eq!(names(&rt).await, ["box"]);
    assert_eq!(rt.list_volumes().await.unwrap().len(), 1);

    let deleted = w.delete(&rt, &id, &report.confirm()).await.unwrap();
    assert_eq!(deleted.workspace, id);
    assert_eq!(deleted.removed_sandbox, Some(name("box")));
    assert_eq!(names(&rt).await, NONE);
    assert_eq!(volumes(&rt).await, NONE);
    assert_eq!(w.holder(&id), None);
    // Both checks ran in a short-lived sandbox.
    assert_eq!(stub.ran_in(), ["m--acme", "m--acme"]);
    assert_eq!(targets(&rt, Op::Remove), ["m--acme", "m--acme", "box"]);
}

#[tokio::test]
async fn delete_refuses_when_the_findings_changed_since_the_confirmation() {
    let rt = FakeRuntime::new();
    let stub = CheckStub::install(&rt, CLEAN);
    let w = Workspaces::default();
    let id = ws("acme");
    rt.create_volume(VolumeSpec {
        name: id.volume_name(),
        size: DiskSize::gib(1),
    })
    .await
    .unwrap();
    let report = w.check_delete(&rt, &id).await.unwrap();
    assert!(report.is_clean());
    assert_eq!(report.removes_sandbox, None);
    stub.set(DIRTY);
    let err = w.delete(&rt, &id, &report.confirm()).await.unwrap_err();
    let WorkspaceError::Changed { report: now, .. } = err else {
        panic!("expected Changed, got {err:?}");
    };
    assert!(!now.is_clean());
    assert_eq!(rt.list_volumes().await.unwrap().len(), 1, "nothing deleted");
    assert_eq!(names(&rt).await, NONE);
    assert_eq!(w.holder(&id), None);
    // Confirming the new report works.
    w.delete(&rt, &id, &now.confirm()).await.unwrap();
    assert_eq!(volumes(&rt).await, NONE);
}

#[tokio::test]
async fn delete_refuses_when_an_owner_appeared_since_the_confirmation() {
    let rt = FakeRuntime::new();
    CheckStub::install(&rt, CLEAN);
    let w = Workspaces::default();
    let id = ws("acme");
    rt.create_volume(VolumeSpec {
        name: id.volume_name(),
        size: DiskSize::gib(1),
    })
    .await
    .unwrap();
    let report = w.check_delete(&rt, &id).await.unwrap();
    let sb = w.create(&rt, &id, spec("new"), None).await.unwrap();
    sb.stop().await.unwrap();
    let err = w.delete(&rt, &id, &report.confirm()).await.unwrap_err();
    assert!(matches!(err, WorkspaceError::Changed { .. }), "{err:?}");
    assert_eq!(status(&rt, "new").await, Some(WorkspaceStatus::Stopped));
}

#[tokio::test]
async fn a_running_workspace_is_checked_in_place_and_must_stop_before_delete() {
    let rt = FakeRuntime::new();
    let stub = CheckStub::install(&rt, DIRTY);
    let w = Workspaces::default();
    let id = ws("acme");
    let sb = w.create(&rt, &id, spec("box"), None).await.unwrap();
    let report = w.check_delete(&rt, &id).await.unwrap();
    assert_eq!(report.checked_in, name("box"));
    assert_eq!(stub.ran_in(), ["box"]);
    let err = w.delete(&rt, &id, &report.confirm()).await.unwrap_err();
    assert_eq!(
        err,
        WorkspaceError::InUse {
            workspace: "acme".into(),
            holder: "box".into()
        }
    );
    sb.stop().await.unwrap();
    w.delete(&rt, &id, &report.confirm()).await.unwrap();
    assert_eq!(names(&rt).await, NONE);
}

/// Every way into the volume while its VM is booting, stopping or paused: each is refused as
/// in use, and no second sandbox is put on the volume.
#[tokio::test]
async fn a_workspace_whose_vm_is_booting_stopping_or_paused_is_in_use() {
    for state in [
        WorkspaceStatus::Starting,
        WorkspaceStatus::Draining,
        WorkspaceStatus::Paused,
    ] {
        let rt = FakeRuntime::new();
        let stub = CheckStub::install(&rt, CLEAN);
        stub_fstrim(&rt, 0);
        let w = Workspaces::default();
        let id = ws("acme");
        let _sb = w.create(&rt, &id, spec("box"), None).await.unwrap();
        let report = w.check_delete(&rt, &id).await.unwrap();
        assert!(rt.set_status(&name("box"), state));
        let in_use = WorkspaceError::InUse {
            workspace: "acme".into(),
            holder: "box".into(),
        };
        let checked = w.check_delete(&rt, &id).await;
        assert_eq!(
            checked.as_ref().err(),
            Some(&in_use),
            "check_delete, {state}"
        );
        let trimmed = w.reclaim_space(&rt, &id).await;
        assert_eq!(
            trimmed.as_ref().err(),
            Some(&in_use),
            "reclaim_space, {state}"
        );
        let listed = w.list_checkouts_of_unheld_volume(&rt, &id).await;
        assert_eq!(
            listed.as_ref().err(),
            Some(&in_use),
            "list checkouts, {state}"
        );
        let deleted = w.delete(&rt, &id, &report.confirm()).await;
        assert_eq!(deleted.err(), Some(in_use), "delete, {state}");
        assert_eq!(
            targets(&rt, Op::Create),
            ["box"],
            "no second sandbox, {state}"
        );
        assert_eq!(
            stub.ran_in(),
            ["box"],
            "only the check made while it ran, {state}"
        );
        assert_eq!(volumes(&rt).await, ["ws-acme"], "{state}");
    }
}

#[tokio::test]
async fn a_confirmation_only_deletes_its_own_workspace() {
    let rt = FakeRuntime::new();
    CheckStub::install(&rt, CLEAN);
    let w = Workspaces::default();
    for id in ["a", "b"] {
        rt.create_volume(VolumeSpec {
            name: ws(id).volume_name(),
            size: DiskSize::gib(1),
        })
        .await
        .unwrap();
    }
    let report = w.check_delete(&rt, &ws("a")).await.unwrap();
    let err = w
        .delete(&rt, &ws("b"), &report.confirm())
        .await
        .unwrap_err();
    assert!(matches!(err, WorkspaceError::WrongConfirmation { .. }));
    assert_eq!(rt.list_volumes().await.unwrap().len(), 2);
}

#[tokio::test]
async fn a_check_that_fails_or_is_cut_short_blocks_the_delete() {
    let rt = FakeRuntime::new();
    let stub = CheckStub::install(&rt, "R\tapi\nU\t?? x\n");
    let w = Workspaces::default();
    let id = ws("acme");
    rt.create_volume(VolumeSpec {
        name: id.volume_name(),
        size: DiskSize::gib(1),
    })
    .await
    .unwrap();
    let err = w.check_delete(&rt, &id).await.unwrap_err();
    assert!(err.to_string().contains("did not finish"), "{err}");
    assert_eq!(names(&rt).await, NONE, "the maintenance sandbox is gone");
    assert_eq!(w.holder(&id), None);

    stub.set(CLEAN);
    let report = w.check_delete(&rt, &id).await.unwrap();
    stub.set("garbage\n");
    let err = w.delete(&rt, &id, &report.confirm()).await.unwrap_err();
    assert!(matches!(err, WorkspaceError::Check { .. }), "{err:?}");
    assert_eq!(rt.list_volumes().await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_check_script_that_exits_non_zero_is_an_error() {
    let rt = FakeRuntime::new();
    rt.on_exec(|_: &mut ExecContext<'_>, r: &ExecRequest| {
        (r.program == "sh" && r.args.get(1).map(String::as_str) == Some(DELETE_CHECK_SH))
            .then(|| ExecOutput::new(3, "E\t.\tcannot enter /workspace\n", ""))
    });
    let w = Workspaces::default();
    let id = ws("acme");
    let _sb = w.create(&rt, &id, spec("box"), None).await.unwrap();
    let err = w.check_delete(&rt, &id).await.unwrap_err();
    assert!(err.to_string().contains("cannot enter"), "{err}");
}

#[tokio::test]
async fn a_check_script_error_with_terminal_controls_is_shown_without_them() {
    let rt = FakeRuntime::new();
    rt.on_exec(|_: &mut ExecContext<'_>, r: &ExecRequest| {
        (r.program == "sh" && r.args.get(1).map(String::as_str) == Some(DELETE_CHECK_SH))
            .then(|| ExecOutput::new(3, "E\t.\tbad \x1b[2Jone\n", "and \x1b]0;title\x07two\n"))
    });
    let w = Workspaces::default();
    let id = ws("acme");
    let _sb = w.create(&rt, &id, spec("box"), None).await.unwrap();
    let err = w.check_delete(&rt, &id).await.unwrap_err().to_string();
    assert!(!err.chars().any(char::is_control), "{err:?}");
    assert!(err.contains("bad ?[2Jone"), "{err}");
}

#[tokio::test]
async fn unknown_workspaces_are_not_found() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("nope");
    let err = w.reclaim_space(&rt, &id).await.unwrap_err();
    assert_eq!(
        err,
        WorkspaceError::NotFound {
            workspace: "nope".into()
        }
    );
}

#[tokio::test]
async fn a_workspace_whose_volume_is_gone_can_be_deleted_with_nothing_to_check() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    let sb = w.create(&rt, &id, spec("box"), None).await.unwrap();
    sb.stop().await.unwrap();
    rt.remove_volume(&id.volume_name()).await.unwrap();

    let report = w.check_delete(&rt, &id).await.unwrap();
    assert!(report.volume_missing && report.is_clean());
    assert_eq!(report.removes_sandbox, Some(name("box")));
    assert!(report.to_string().contains("already gone"), "{report}");

    let deleted = w.delete(&rt, &id, &report.confirm()).await.unwrap();
    assert_eq!(deleted.removed_sandbox, Some(name("box")));
    let left = rt.list().await.unwrap();
    assert_eq!(left, []);
}

#[tokio::test]
async fn a_volume_that_comes_back_after_the_check_stops_the_delete() {
    let rt = FakeRuntime::new();
    let _stub = CheckStub::install(&rt, CLEAN);
    let w = Workspaces::default();
    let id = ws("acme");
    let sb = w.create(&rt, &id, spec("box"), None).await.unwrap();
    sb.stop().await.unwrap();
    rt.remove_volume(&id.volume_name()).await.unwrap();
    let report = w.check_delete(&rt, &id).await.unwrap();

    // Restored between the check and the confirm: it may hold work the user never saw.
    rt.create_volume(VolumeSpec {
        name: id.volume_name(),
        size: DiskSize::mib(1024),
    })
    .await
    .unwrap();
    let err = w.delete(&rt, &id, &report.confirm()).await.unwrap_err();
    assert!(matches!(err, WorkspaceError::Changed { .. }), "{err}");
    assert!(rt.volume(&id.volume_name()).await.unwrap().is_some());
    assert_eq!(rt.list().await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_volume_that_vanishes_after_the_check_stops_the_delete() {
    let rt = FakeRuntime::new();
    let _stub = CheckStub::install(&rt, CLEAN);
    let w = Workspaces::default();
    let id = ws("acme");
    let sb = w.create(&rt, &id, spec("box"), None).await.unwrap();
    sb.stop().await.unwrap();
    let report = w.check_delete(&rt, &id).await.unwrap();
    rt.remove_volume(&id.volume_name()).await.unwrap();
    let err = w.delete(&rt, &id, &report.confirm()).await.unwrap_err();
    assert!(
        matches!(err, WorkspaceError::Changed { ref report, .. } if report.volume_missing),
        "{err}"
    );
}

#[tokio::test]
async fn maintenance_waits_for_a_create_in_progress() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    let att = w.prepare(&rt, &id, &name("box"), None).await.unwrap();
    let err = w.reclaim_space(&rt, &id).await.unwrap_err();
    assert!(matches!(err, WorkspaceError::InUse { ref holder, .. } if holder == "box"));
    let err = w.check_delete(&rt, &id).await.unwrap_err();
    assert!(matches!(err, WorkspaceError::InUse { .. }));
    att.abort(&rt).await.unwrap();
}

/// Answers the preparation script with `code` and `output`, checking it runs as root for `user`.
fn stub_prepare(rt: &FakeRuntime, user: SessionUser, code: i32, output: &'static str) {
    rt.on_exec(move |_: &mut ExecContext<'_>, r: &ExecRequest| {
        (r.program == "sh" && r.args.get(1).map(String::as_str) == Some(PREPARE_SH)).then(|| {
            assert_eq!(r.user.as_deref(), Some("root"));
            assert_eq!(
                r.args.iter().skip(3).collect::<Vec<_>>(),
                ["/workspace", user.name()]
            );
            ExecOutput::new(code, output, "chown: no such user\n")
        })
    });
}

#[tokio::test]
async fn prepare_layout_gives_the_volume_to_the_session_user() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    let sb = w.create(&rt, &id, spec("box"), None).await.unwrap();
    // The fake runs no shell.
    let err = w
        .prepare_layout(&sb, &id, SessionUser::Agent)
        .await
        .unwrap_err();
    assert!(matches!(err, WorkspaceError::Layout { .. }), "{err}");
    stub_prepare(&rt, SessionUser::Agent, 0, "R\t12\nD\n");
    w.prepare_layout(&sb, &id, SessionUser::Agent)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_preparation_that_fails_or_stops_short_fails_the_boot() {
    for (code, out) in [(1, "D\n"), (0, "R\t3\n"), (0, "")] {
        let rt = FakeRuntime::new();
        let w = Workspaces::default();
        let id = ws("acme");
        let sb = w.create(&rt, &id, spec("box"), None).await.unwrap();
        stub_prepare(&rt, SessionUser::Root, code, out);
        let err = w
            .prepare_layout(&sb, &id, SessionUser::Root)
            .await
            .unwrap_err();
        let text = err.to_string();
        assert!(
            text.contains("for root failed") && text.contains("no such user"),
            "{code} {out:?}: {text}"
        );
    }
}

/// Records every exec's program (and first args) in order, answering with `code` for `program`.
fn record_execs(
    rt: &FakeRuntime,
    answers: &'static [(&'static str, i32, &'static str)],
) -> Arc<Mutex<Vec<String>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s = seen.clone();
    rt.on_exec(move |_: &mut ExecContext<'_>, r: &ExecRequest| {
        let answer = answers.iter().find(|(p, _, _)| *p == r.program)?;
        s.lock().unwrap().push(format!(
            "{} {} [{}]",
            r.program,
            r.args.join(" "),
            r.user.as_deref().unwrap_or("default")
        ));
        Some(ExecOutput::new(answer.1, "", answer.2))
    });
    seen
}

fn dir(name: &str) -> puddle_types::CheckoutDir {
    puddle_types::CheckoutDir::new(name).unwrap()
}

#[tokio::test]
async fn a_clone_goes_into_its_directory_and_the_sync_after_it_runs_as_root() {
    let rt = FakeRuntime::new();
    // The workspace's own sandbox has the session user: the boot hook adds it.
    let box_spec = spec("box");
    rt.add_guest_user(&box_spec.image, "agent");
    let w = Workspaces::default();
    let id = ws("acme");
    let sb = w.create(&rt, &id, box_spec, None).await.unwrap();
    let seen = record_execs(&rt, &[("sh", 0, ""), ("sync", 0, "")]);
    let path = w
        .clone_checkout(
            &sb,
            &id,
            "https://h.example/acme/api.git",
            &dir("api-2"),
            SessionUser::Agent,
        )
        .await
        .unwrap();
    w.sync(&sb, &id).await.unwrap();
    assert_eq!(path.as_str(), "/workspace/api-2");
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert!(
        seen[0].starts_with("sh -c ")
            && seen[0].ends_with(
                " puddle-clone https://h.example/acme/api.git \
                 /workspace/.puddle/cloning/api-2 /workspace/api-2 [agent]"
            ),
        "{seen:?}"
    );
    assert_eq!(seen[1], "sync  [root]");
}

#[tokio::test]
async fn a_failed_clone_is_an_error_naming_what_git_said() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    let sb = w.create(&rt, &id, spec("box"), None).await.unwrap();
    let seen = record_execs(
        &rt,
        &[
            ("sh", 128, "fatal: repository not found\n"),
            ("sync", 0, ""),
        ],
    );
    let err = w
        .clone_checkout(
            &sb,
            &id,
            "https://h.example/acme/api.git",
            &dir("api"),
            SessionUser::Root,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, WorkspaceError::Clone { .. }), "{err}");
    assert!(err.to_string().contains("repository not found"), "{err}");
    assert_eq!(
        seen.lock().unwrap().len(),
        1,
        "a clone runs no sync of its own"
    );
    assert!(seen.lock().unwrap()[0].ends_with("[root]"));
}

#[tokio::test]
async fn a_failed_sync_is_an_error_not_a_silent_success() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    let sb = w.create(&rt, &id, spec("box"), None).await.unwrap();
    record_execs(&rt, &[("sync", 1, "sync: I/O error\n")]);
    let err = w.sync(&sb, &id).await.unwrap_err();
    assert!(matches!(err, WorkspaceError::Sync { .. }), "{err}");
    assert!(err.to_string().contains("I/O error"), "{err}");
}

/// Answers the lock-clearing script with `output`.
fn stub_clear_locks(rt: &FakeRuntime, code: i32, output: &'static str) {
    rt.on_exec(move |ctx: &mut ExecContext<'_>, r: &ExecRequest| {
        (r.program == "sh"
            && r.args.get(1).map(String::as_str) == Some(puddle_workspace::CLEAR_LOCKS_SH))
        .then(|| {
            assert_eq!(r.user.as_deref(), Some("root"));
            assert_eq!(r.args.get(3).map(String::as_str), Some("/workspace"));
            let _ = ctx;
            ExecOutput::new(code, output, "")
        })
    });
}

#[tokio::test]
async fn after_a_boot_the_layout_is_made_and_stale_locks_are_cleared() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    let sb = w.create(&rt, &id, spec("box"), None).await.unwrap();
    stub_prepare(&rt, SessionUser::Agent, 0, "D\n");
    stub_clear_locks(&rt, 0, "L\tapi/.git/index.lock\nL\tapi/.git/HEAD.lock\nD\n");
    let report = w
        .after_boot(&sb, &id, SessionUser::Agent)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        report.removed,
        ["api/.git/index.lock", "api/.git/HEAD.lock"]
    );
    assert!(!report.skipped_busy);
    let programs: Vec<_> = rt
        .calls()
        .into_iter()
        .filter_map(|c| c.detail)
        .filter(|d| d.starts_with("sh -c"))
        .map(|d| d.contains("puddle-prepare"))
        .collect();
    assert_eq!(programs, [true, false], "layout first, then the locks");
}

#[tokio::test]
async fn a_lock_clearing_failure_does_not_fail_the_boot() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    let sb = w.create(&rt, &id, spec("box"), None).await.unwrap();
    stub_prepare(&rt, SessionUser::Root, 0, "D\n");
    stub_clear_locks(&rt, 3, "E\t.\tcannot enter /workspace\n");
    let locks = w.after_boot(&sb, &id, SessionUser::Root).await.unwrap();
    let err = locks.unwrap_err();
    assert!(matches!(err, WorkspaceError::Locks { .. }), "{err}");
    assert!(err.to_string().contains("cannot enter"), "{err}");
    // Garbage output fails closed too.
    let rt2 = FakeRuntime::new();
    let sb2 = w
        .create(&rt2, &ws("other"), spec("box2"), None)
        .await
        .unwrap();
    rt2.on_exec(|_: &mut ExecContext<'_>, r: &ExecRequest| {
        (r.program == "sh").then(|| ExecOutput::new(0, "L\tx.lock\n", ""))
    });
    let err = w.clear_stale_locks(&sb2, &ws("other")).await.unwrap_err();
    assert!(err.to_string().contains("no end marker"), "{err}");
}

#[tokio::test]
async fn a_busy_guest_keeps_its_locks() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    let sb = w.create(&rt, &id, spec("box"), None).await.unwrap();
    stub_clear_locks(&rt, 0, "B\nD\n");
    let report = w.clear_stale_locks(&sb, &id).await.unwrap();
    assert!(report.skipped_busy);
    assert_eq!(report.removed_count(), 0);
}

#[tokio::test]
async fn preparing_an_existing_workspace_never_makes_a_missing_volume() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    let err = w
        .prepare_existing(&rt, &id, &name("box"))
        .await
        .unwrap_err();
    assert!(matches!(err, WorkspaceError::VolumeMissing { .. }), "{err}");
    let text = err.to_string();
    assert!(
        text.contains("ws-acme") && text.contains("no new empty volume"),
        "{text}"
    );
    assert_eq!(names(&rt).await.len(), 0);
    assert_eq!(rt.list_volumes().await.unwrap().len(), 0);
    // The failed prepare released its reservation.
    assert!(w.holder(&id).is_none());
}

#[tokio::test]
async fn preparing_an_existing_workspace_reuses_its_volume() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    let first = w.prepare(&rt, &id, &name("box"), None).await.unwrap();
    first.commit();
    let att = w.prepare_existing(&rt, &id, &name("box")).await.unwrap();
    assert!(!att.created_volume());
}

#[tokio::test]
async fn a_sandbox_that_cannot_be_removed_stops_a_delete_without_a_volume() {
    let rt = FakeRuntime::new();
    let _stub = CheckStub::install(&rt, CLEAN);
    let w = Workspaces::default();
    let id = ws("acme");
    let sb = w.create(&rt, &id, spec("box"), None).await.unwrap();
    sb.stop().await.unwrap();
    rt.remove_volume(&id.volume_name()).await.unwrap();
    let report = w.check_delete(&rt, &id).await.unwrap();
    rt.inject(
        Op::Remove,
        Fault::once(ComputeError::Runtime {
            op: "remove",
            message: "injected".into(),
        }),
    );
    let err = w.delete(&rt, &id, &report.confirm()).await.unwrap_err();
    assert!(err.to_string().contains("injected"), "{err}");
    assert_eq!(names(&rt).await, ["box"]);
}

#[tokio::test]
async fn a_returned_volume_that_cannot_be_checked_stops_the_delete_with_the_check_error() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    let sb = w.create(&rt, &id, spec("box"), None).await.unwrap();
    sb.stop().await.unwrap();
    rt.remove_volume(&id.volume_name()).await.unwrap();
    let report = w.check_delete(&rt, &id).await.unwrap();
    rt.create_volume(VolumeSpec {
        name: id.volume_name(),
        size: DiskSize::mib(1024),
    })
    .await
    .unwrap();
    // No check script is installed, so the fresh check cannot run: fail closed.
    let err = w.delete(&rt, &id, &report.confirm()).await.unwrap_err();
    assert!(matches!(err, WorkspaceError::Check { .. }), "{err}");
    assert!(rt.volume(&id.volume_name()).await.unwrap().is_some());
}

#[tokio::test]
async fn a_workspace_with_no_volume_and_no_sandbox_is_deleted_with_nothing_left_to_remove() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    let sb = w.create(&rt, &id, spec("box"), None).await.unwrap();
    sb.stop().await.unwrap();
    drop(sb);
    rt.remove(&name("box")).await.unwrap();
    w.sandbox_removed(&name("box"));
    rt.remove_volume(&id.volume_name()).await.unwrap();

    let report = w.check_delete(&rt, &id).await.unwrap();
    assert_eq!(report.removes_sandbox, None);
    let deleted = w.delete(&rt, &id, &report.confirm()).await.unwrap();
    assert_eq!(deleted.removed_sandbox, None);
}

#[tokio::test]
async fn a_stop_that_cannot_tell_whether_the_sandbox_runs_reports_the_trim_it_skipped() {
    let rt = FakeRuntime::new();
    stub_fstrim(&rt, 0);
    let w = Workspaces::default();
    let sb = w.create(&rt, &ws("acme"), spec("box"), None).await.unwrap();
    rt.inject(
        Op::Status,
        Fault::once(ComputeError::Runtime {
            op: "status",
            message: "the runtime did not answer".into(),
        }),
    );
    let report = w.stop(&sb).await.unwrap();
    assert_eq!(report.trims.len(), 1, "one entry per workspace due a trim");
    let err = report.trims[0].as_ref().unwrap_err();
    assert!(err.to_string().contains("did not answer"), "{err}");
    assert!(
        err.to_string().contains("whether the sandbox runs"),
        "{err}"
    );
    assert!(
        !targets(&rt, Op::Exec).contains(&"box".to_owned()),
        "no trim ran"
    );
    assert_eq!(sb.status().await.unwrap(), WorkspaceStatus::Stopped);
}

#[tokio::test]
async fn a_stop_the_runtime_had_to_force_says_so_in_the_report() {
    let rt = FakeRuntime::new();
    stub_fstrim(&rt, 0);
    let w = Workspaces::default();
    let sb = w.create(&rt, &ws("acme"), spec("box"), None).await.unwrap();
    rt.force_next_stop(&name("box"));
    let report = w.stop(&sb).await.unwrap();
    assert!(report.forced);
    assert!(report.trims[0].is_ok(), "the trim itself worked");
    let sb = rt.start(&name("box")).await.unwrap();
    assert!(
        !w.stop(&sb).await.unwrap().forced,
        "a clean stop is not forced"
    );
}

#[tokio::test]
async fn a_volume_that_exists_with_another_size_keeps_it_and_says_so() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    rt.create_volume(VolumeSpec {
        name: id.volume_name(),
        size: DiskSize::gib(1),
    })
    .await
    .unwrap();
    let att = w
        .prepare(&rt, &id, &name("box"), Some(DiskSize::gib(4)))
        .await
        .unwrap();
    assert_eq!(
        att.kept_size(),
        Some(puddle_workspace::KeptSize {
            requested: DiskSize::gib(4),
            actual: DiskSize::gib(1),
        })
    );
    drop(att);
    let same = w
        .prepare(&rt, &id, &name("box"), Some(DiskSize::gib(1)))
        .await
        .unwrap();
    assert_eq!(same.kept_size(), None);
}

#[tokio::test]
async fn a_lock_script_that_dies_without_a_word_of_its_own_gives_the_shells_stderr() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    let sb = w.create(&rt, &id, spec("box"), None).await.unwrap();
    rt.on_exec(|_: &mut ExecContext<'_>, r: &ExecRequest| {
        (r.program == "sh")
            .then(|| ExecOutput::new(126, "", "sh: cannot execute: Permission denied\n"))
    });
    let err = w.clear_stale_locks(&sb, &id).await.unwrap_err();
    assert!(err.to_string().contains("exited 126"), "{err}");
    assert!(err.to_string().contains("Permission denied"), "{err}");
}

#[tokio::test]
async fn a_failed_maintenance_job_and_a_leftover_sandbox_are_both_in_the_error() {
    let rt = FakeRuntime::new();
    stub_fstrim(&rt, 1);
    let w = Workspaces::default();
    let id = ws("acme");
    rt.create_volume(VolumeSpec {
        name: id.volume_name(),
        size: DiskSize::gib(1),
    })
    .await
    .unwrap();
    rt.inject(
        Op::Remove,
        Fault::once(ComputeError::Runtime {
            op: "remove",
            message: "the record is locked".into(),
        }),
    );
    let err = w.reclaim_space(&rt, &id).await.unwrap_err();
    assert!(matches!(err, WorkspaceError::Leftover { .. }), "{err}");
    let text = err.to_string();
    assert!(text.contains("not supported"), "the job's reason: {text}");
    assert!(
        text.contains("record is locked"),
        "the cleanup's reason: {text}"
    );
    assert!(text.contains("left behind"), "{text}");
    // The next run clears it, as before.
    stub_fstrim(&rt, 0);
    w.reclaim_space(&rt, &id).await.unwrap();
    assert_eq!(names(&rt).await, NONE);
}

#[tokio::test]
async fn locks_the_script_could_not_remove_are_in_the_report_and_do_not_fail_the_boot() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    let sb = w.create(&rt, &id, spec("box"), None).await.unwrap();
    stub_clear_locks(
        &rt,
        0,
        "L\tapi/.git/HEAD.lock\nE\tapi/.git/index.lock\tPermission denied\nD\n",
    );
    let report = w.clear_stale_locks(&sb, &id).await.unwrap();
    assert_eq!(report.errors, ["api/.git/index.lock: Permission denied"]);
}

#[tokio::test]
async fn a_maintenance_sandbox_that_cannot_be_removed_after_a_job_that_worked_is_the_error() {
    let rt = FakeRuntime::new();
    stub_fstrim(&rt, 0);
    let w = Workspaces::default();
    let id = ws("acme");
    rt.create_volume(VolumeSpec {
        name: id.volume_name(),
        size: DiskSize::gib(1),
    })
    .await
    .unwrap();
    rt.inject(
        Op::Remove,
        Fault::once(ComputeError::Runtime {
            op: "remove",
            message: "the record is locked".into(),
        }),
    );
    let err = w.reclaim_space(&rt, &id).await.unwrap_err();
    assert!(!matches!(err, WorkspaceError::Leftover { .. }), "{err}");
    assert!(
        err.to_string().contains("remove the maintenance sandbox"),
        "{err}"
    );
    assert!(err.to_string().contains("record is locked"), "{err}");
}

/// The fake behind a hook that records the holder of `id` at each sandbox listing.
fn spy_on_holder_at_listings(
    rt: &FakeRuntime,
    w: &Arc<Workspaces>,
    id: &WorkspaceId,
) -> (Arc<Mutex<Vec<Option<HoldKind>>>>, Spy) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (log, w, id) = (Arc::clone(&seen), Arc::clone(w), id.clone());
    let spy = Spy::new(rt.clone(), move |op| {
        if op == Op::List {
            log.lock().unwrap().push(w.holder(&id).map(|h| h.kind));
        }
        Step::Pass
    });
    (seen, spy)
}

#[tokio::test]
async fn delete_reads_the_owner_while_it_holds_the_workspace() {
    let rt = FakeRuntime::new();
    CheckStub::install(&rt, CLEAN);
    let w = Arc::new(Workspaces::default());
    let id = ws("acme");
    let sb = w.create(&rt, &id, spec("box"), None).await.unwrap();
    sb.stop().await.unwrap();
    drop(sb);
    let report = w.check_delete(&rt, &id).await.unwrap();
    let (seen, spy) = spy_on_holder_at_listings(&rt, &w, &id);
    w.delete(&spy, &id, &report.confirm()).await.unwrap();
    // The first listing is the owner's lookup; the next is the maintenance sandbox's leftover
    // check. A create that started between a lookup and the loan would be missed.
    assert_eq!(
        seen.lock().unwrap()[..2],
        [Some(HoldKind::Maintenance), Some(HoldKind::Maintenance)]
    );
    assert_eq!(names(&rt).await, NONE);
}

#[tokio::test]
async fn a_delete_that_fails_keeps_the_owner_and_a_good_one_forgets_it() {
    let rt = FakeRuntime::new();
    let stub = CheckStub::install(&rt, CLEAN);
    let w = Workspaces::default();
    let id = ws("acme");
    let sb = w.create(&rt, &id, spec("box"), None).await.unwrap();
    sb.stop().await.unwrap();
    drop(sb);
    let report = w.check_delete(&rt, &id).await.unwrap();
    stub.set(DIRTY);
    let err = w.delete(&rt, &id, &report.confirm()).await.unwrap_err();
    assert!(matches!(err, WorkspaceError::Changed { .. }), "{err:?}");
    let holder = w.holder(&id).unwrap();
    assert_eq!(
        (holder.sandbox, holder.kind),
        (name("box"), HoldKind::Attached)
    );
    let now = w.check_delete(&rt, &id).await.unwrap();
    w.delete(&rt, &id, &now.confirm()).await.unwrap();
    assert_eq!(w.holder(&id), None);
}

#[tokio::test]
async fn a_maintenance_sandbox_cut_off_with_its_request_is_down_and_the_workspace_is_free() {
    let rt = FakeRuntime::new();
    stub_fstrim(&rt, 0);
    let w = Workspaces::default();
    let id = ws("acme");
    let sb = w
        .create(&rt, &id, spec("box"), Some(DiskSize::gib(3)))
        .await
        .unwrap();
    sb.stop().await.unwrap();
    drop(sb);
    // The maintenance sandbox is up and the request is dropped before its job began, as the
    // service does when it ends the tasks it owns at shutdown. The future holds the handle.
    let spy = Spy::new(rt.clone(), |op| {
        if op == Op::Create {
            Step::HangAfter
        } else {
            Step::Pass
        }
    });
    // The owner's own create went through the fake directly; hang only the maintenance one.
    let held = w.reclaim_space(&spy, &id);
    let cut = tokio::time::timeout(Duration::from_millis(50), held).await;
    assert!(cut.is_err(), "the request never ends");
    assert_eq!(
        status(&rt, "m--acme").await,
        Some(WorkspaceStatus::Stopped),
        "dropping the handle shuts the VM down"
    );
    assert_eq!(
        w.holder(&id).unwrap().sandbox,
        name("box"),
        "no loan is left"
    );
    // The next run clears the record and works.
    stub_fstrim(&rt, 0);
    w.reclaim_space(&rt, &id).await.unwrap();
    assert_eq!(names(&rt).await, ["box"]);
}

#[tokio::test]
async fn a_dropped_delete_check_gives_the_maintenance_loan_back() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    rt.create_volume(VolumeSpec {
        name: id.volume_name(),
        size: DiskSize::gib(1),
    })
    .await
    .unwrap();
    // The runtime never answers the maintenance sandbox's creation: the request is dropped there,
    // as when it times out.
    let spy = Spy::new(rt.clone(), |op| {
        if op == Op::Create {
            Step::Hang
        } else {
            Step::Pass
        }
    });
    let held = w.check_delete(&spy, &id);
    let cut = tokio::time::timeout(Duration::from_millis(50), held).await;
    assert!(cut.is_err(), "the check never ends");
    assert_eq!(w.holder(&id), None, "the workspace is still borrowed");
    let stub = CheckStub::install(&rt, CLEAN);
    w.check_delete(&rt, &id).await.unwrap();
    assert_eq!(stub.ran_in(), ["m--acme"]);
}

#[tokio::test]
async fn an_attachment_dropped_open_logs_a_warning_and_a_committed_one_does_not() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    let (log, _guard) = puddle_test_kit::capture_logs();
    let committed = w.prepare(&rt, &id, &name("box"), None).await.unwrap();
    committed.commit();
    assert!(
        !log.text().contains("dropped without commit"),
        "{}",
        log.text()
    );
    let open = w
        .prepare(&rt, &ws("other"), &name("box2"), None)
        .await
        .unwrap();
    drop(open);
    assert!(
        log.text()
            .contains("attachment dropped without commit or abort"),
        "{}",
        log.text()
    );
}

#[tokio::test]
async fn clearing_no_locks_logs_no_cleared_line_and_clearing_some_does() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    let sb = w.create(&rt, &id, spec("box"), None).await.unwrap();
    let (log, _guard) = puddle_test_kit::capture_logs();
    stub_clear_locks(&rt, 0, "D\n");
    w.clear_stale_locks(&sb, &id).await.unwrap();
    assert!(
        !log.text().contains("stale git locks cleared"),
        "{}",
        log.text()
    );
    stub_clear_locks(&rt, 0, "L\tapi/.git/index.lock\nD\n");
    w.clear_stale_locks(&sb, &id).await.unwrap();
    assert!(
        log.text().contains("stale git locks cleared"),
        "{}",
        log.text()
    );
}

#[tokio::test]
async fn an_abort_leaves_a_stale_dir_that_was_there_before_the_prepare() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    rt.add_stale_dir("box");
    let att = w.prepare(&rt, &id, &name("box"), None).await.unwrap();
    att.abort(&rt).await.unwrap();
    assert_eq!(rt.stale_dirs().await.unwrap(), ["box"]);
}

#[tokio::test]
async fn an_abort_leaves_a_sandbox_that_is_not_down_and_still_releases_the_workspace() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    // An old volume: the abort keeps it, so the running sandbox's hold on it is no obstacle.
    rt.create_volume(VolumeSpec {
        name: id.volume_name(),
        size: DiskSize::gib(1),
    })
    .await
    .unwrap();
    let att = w.prepare(&rt, &id, &name("box"), None).await.unwrap();
    // Something started the sandbox the failed create left: removing a running sandbox is not ours to do.
    let sb = rt.create(att.add_to(spec("box"))).await.unwrap();
    assert!(rt.set_status(&name("box"), WorkspaceStatus::Running));
    att.abort(&rt).await.unwrap();
    assert_eq!(names(&rt).await, ["box"]);
    assert_eq!(status(&rt, "box").await, Some(WorkspaceStatus::Running));
    assert_eq!(w.holder(&id), None);
    drop(sb);
}

#[tokio::test]
async fn an_abort_names_a_stale_directory_listing_that_failed() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    let att = w.prepare(&rt, &id, &name("box"), None).await.unwrap();
    // `prepare` lists stale directories once; the abort's listing is the second.
    rt.inject(
        Op::StaleDirs,
        Fault::once(ComputeError::Runtime {
            op: "x",
            message: "down".into(),
        }),
    );
    let err = att.abort(&rt).await.unwrap_err();
    assert!(
        matches!(&err, WorkspaceError::Runtime { op, .. } if *op == "clean up after a failed create"),
        "{err}"
    );
    assert_eq!(w.holder(&id), None);
}

#[tokio::test]
async fn a_create_that_fails_reports_the_create_even_when_its_cleanup_fails_too() {
    let rt = FakeRuntime::new();
    let w = Workspaces::default();
    let id = ws("acme");
    rt.inject(
        Op::Create,
        Fault::once(ComputeError::ImagePull {
            image: "x".into(),
            reason: "offline".into(),
        }),
    );
    // `prepare` lists sandboxes once; the cleanup after the failed create lists the second time.
    rt.inject(
        Op::List,
        Fault::once(ComputeError::Runtime {
            op: "x",
            message: "down".into(),
        })
        .after(1),
    );
    let err = w.create(&rt, &id, spec("box"), None).await.unwrap_err();
    assert!(err.to_string().contains("offline"), "{err}");
    assert_eq!(w.holder(&id), None);
}
