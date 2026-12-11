// SPDX-License-Identifier: AGPL-3.0-or-later
//! Starting, stopping and deleting a workspace.

use std::sync::Arc;
use std::time::{Duration, Instant};

use puddle_boot::{BootError, Gate, GatedSandbox};
use puddle_compute::SandboxInfo;
use puddle_compute::{ComputeError, Runtime, Sandbox as _, StartRefusal, VsockRoute};
use puddle_services::terminals::EndReason;
use puddle_services::{
    workspaces::DisplayName, workspaces::Operation, workspaces::WorkspaceError,
    workspaces::WorkspaceRecord,
};
use puddle_types::{GuestEnv, GuestFile, GuestPath, ImageRef, Problem, WorkspaceId, WorkspaceStep};
use puddle_workspace::{Layout, STOP_TRIM_TIMEOUT, WORKSPACE_DIR};

use super::access::Undo;
use super::boot::BootFor;
use super::{HostWorkspaces, Leftovers, Live, RuntimeNames, State, problem_key};
use crate::boot::BootKit;
use crate::op_error::OpError;

impl<R: Runtime + Clone> HostWorkspaces<R> {
    /// Marks `id` starting and runs the start on a task the service owns; the record is the
    /// starting one. What the start API does, and what the restore of the workspaces that were
    /// running at the last quit does.
    pub(crate) fn begin_start(&self, id: &WorkspaceId) -> Result<WorkspaceRecord, WorkspaceError> {
        let ticket = self.accept(id, Operation::Starting)?;
        let record = ticket.record().clone();
        self.status_event(&record);
        let this = self.clone();
        let work = record.clone();
        self.run(ticket, async move { this.start_work(work).await });
        Ok(record)
    }

    pub(super) async fn start_work(&self, record: WorkspaceRecord) -> Result<(), OpError> {
        let inner = &self.inner;
        let name = &record.id;
        let began = Instant::now();
        self.progress(name, WorkspaceStep::Starting, None);
        inner.problems.clear(&problem_key("forced-stop", name));
        inner.problems.clear(&problem_key("start-refused", name));
        inner.problems.clear(&problem_key("restore-refused", name));
        self.check_memory_for_start(&record).await;
        inner.reports.begin(name, &record.name);
        let sandbox = inner
            .runtime
            .list()
            .await?
            .into_iter()
            .find(|s| s.name == name.as_str());
        let exists = sandbox.is_some();
        // A sandbox an older Puddle made mounts the volume at `/workspaces/<id>`. msb cannot move
        // the mount, and a new sandbox would lose the root disk (the home folder, installed
        // packages): the sandbox is kept and a boot step shows the volume at the mount point too.
        let older = sandbox.as_ref().and_then(older_volume_mount);
        let older_mount = older
            .as_ref()
            .and_then(|at| Layout::new().ok()?.older_mount_step(at));
        let moved = older.is_some() && older_mount.is_none();
        let mut route_alive = inner.live.lock().await.contains_key(name);
        if let Some(sandbox) = sandbox.filter(|_| !route_alive && !moved) {
            // An earlier run of Puddle made it: it is kept when this run can serve its route.
            route_alive = self.adopt_sandbox(name, &sandbox.routes).await?;
        }
        let looked = began.elapsed();
        tracing::debug!(workspace = %name, sandbox_exists = exists, route_alive, moved, "workspace start: what was found");
        let restarted =
            exists && route_alive && !moved && self.restart_in_place(&record, older_mount).await?;
        if let Some(at) = older.as_ref().filter(|_| restarted) {
            tracing::info!(workspace = %name, older = %at, "kept the sandbox an older Puddle made; its volume is bound at {WORKSPACE_DIR} too");
        }
        if moved {
            // A runtime cannot move the mount of a sandbox it already made.
            self.progress(
                name,
                WorkspaceStep::Starting,
                Some(format!(
                    "the workspace's sandbox mounts its volume at an older folder, so it is made \
                     again with the volume at {WORKSPACE_DIR}; the volume with your work is kept, \
                     what was installed outside it is not"
                )),
            );
        } else if exists && route_alive && !restarted {
            // The root disk goes with the old sandbox (home directory, installed packages); the
            // volume with the work stays. Say so: this is Puddle's own doing.
            self.progress(
                name,
                WorkspaceStep::Starting,
                Some(
                    "the workspace's variables could not be applied to its sandbox, so it is made \
                     again; the volume with your work is kept, what was installed outside it is not"
                        .to_owned(),
                ),
            );
        }
        if !restarted {
            if exists {
                inner.runtime.remove(&name.sandbox_name()).await?;
                inner.workspaces.sandbox_removed(&name.sandbox_name());
            }
            // A route left from an earlier boot belongs to a sandbox that no longer exists.
            self.quiesce(name, true).await;
            let mut created_volume = false;
            tracing::debug!(workspace = %name, "workspace start: booting a new sandbox");
            self.boot_new(&record, &mut created_volume, BootFor::Start)
                .await?;
            if exists {
                // The progress notice above ends with the start; this one stays.
                self.raise_rebuilt(&record.id, moved, route_alive);
            }
        }
        let booted = began.elapsed();
        tracing::debug!(workspace = %name, restarted_in_place = restarted, boot_ms = millis(booted), "workspace start: sandbox up, settling");
        if let Err(reason) = self.settle(&record).await {
            return Err(self.undo_boot(&record, Undo::Keep, reason).await);
        }
        // Where a slow start went (a restart took 128 s in a first-day walk, with nothing to say
        // which part): the boot of the virtual machine, or what runs after it.
        let (look_ms, boot_ms) = (millis(looked), millis(booted.saturating_sub(looked)));
        let (settle_ms, total_ms) = (
            millis(began.elapsed().saturating_sub(booted)),
            millis(began.elapsed()),
        );
        // What the guest's own clock says of the boot: splits `boot_ms` into the guest's share and the host's.
        let (guest_boot_ms, guest_init_ms, guest_ready_ms) = self.guest_boot_ms(name).await;
        tracing::info!(workspace = %name, restarted_in_place = restarted, look_ms, boot_ms, settle_ms, total_ms, guest_boot_ms, guest_init_ms, guest_ready_ms, "workspace start timings");
        self.refresh_checkouts_later(&record.id);
        Ok(())
    }

    /// Takes over the sandbox an earlier run of Puddle made, so it starts again with its root disk
    /// (home directory, installed packages): binds the workspace's route and keeps the sandbox only
    /// if that is the endpoint the sandbox was made with (`routes`, from the runtime). Otherwise
    /// (a sandbox from before routes were stable) nothing is kept and the caller makes a new
    /// sandbox on the same volume, as before. A name another process holds is an error, not
    /// "otherwise": making the sandbox again would drop its root disk.
    async fn adopt_sandbox(
        &self,
        name: &WorkspaceId,
        routes: &[VsockRoute],
    ) -> Result<bool, OpError> {
        let inner = &self.inner;
        // A sandbox whose volume is gone cannot start: the new-sandbox path refuses that with the
        // volume-missing state, which is the answer to give.
        match inner.runtime.list_volumes().await {
            Ok(volumes)
                if volumes
                    .iter()
                    .any(|v| v.name == name.volume_name().as_str()) => {}
            _ => return Ok(false),
        }
        let route = inner.kit.route(name)?;
        if !BootKit::serves(routes, &route) {
            route.shutdown().await;
            self.progress(
                name,
                WorkspaceStep::Starting,
                Some(
                    "its sandbox was made with a route this run of Puddle cannot serve, so it \
                     is made again; the volume with your work is kept, what was installed \
                     outside it is not"
                        .to_owned(),
                ),
            );
            return Ok(false);
        }
        inner.live.lock().await.insert(
            name.clone(),
            Live {
                route,
                gate: Gate::new(),
                gated: None,
                ssh: None,
                guest: None,
                // What the sandbox has is not known: an empty set makes the next start write the
                // variables (a no-op in the runtime when they are the same).
                spec_env: GuestEnv::default(),
                rewrite: Arc::default(),
            },
        );
        Ok(true)
    }

    /// Starts the stopped sandbox again, with the workspace's variables as they are now: a changed
    /// set is written to the stopped sandbox first (`Runtime::set_env`), so the root disk (home
    /// directory, installed packages) is kept. `Ok(false)` only when that write failed: the caller
    /// then makes a new sandbox on the same volume, the volume holding the work, not the sandbox.
    pub(super) async fn restart_in_place(
        &self,
        record: &WorkspaceRecord,
        older_mount: Option<GuestFile>,
    ) -> Result<bool, OpError> {
        let inner = &self.inner;
        let name = &record.id;
        let image = ImageRef::new(&record.image)?;
        let config = self.image_config(&image).await?;
        self.publish_shell_init(&record.id)?;
        let (plan, spec_env, guest) = self.plan_guest_for(record, config, older_mount).await?;
        let made_with = inner
            .live
            .lock()
            .await
            .get(name)
            .map(|live| live.spec_env.clone());
        if made_with.is_some_and(|env| env != spec_env) {
            if let Err(e) = inner.runtime.set_env(&name.sandbox_name(), &spec_env).await {
                tracing::warn!(workspace = %name, error = %e, "the changed variables could not be applied to the stopped sandbox");
                inner.injection.end(name).await;
                return Ok(false);
            }
            if let Some(live) = inner.live.lock().await.get_mut(name) {
                live.spec_env = spec_env;
            }
        }
        let started = self.start_planned(record, &plan).await;
        match started {
            Ok(gated) => {
                inner.flavours.running(name, guest.editor.as_ref());
                if let Some(live) = inner.live.lock().await.get_mut(name) {
                    live.gated = Some(Arc::new(gated));
                    live.guest = Some(guest);
                }
                Ok(true)
            }
            Err(reason) => {
                inner.injection.end(name).await;
                Err(reason)
            }
        }
    }

    /// Starts the stopped sandbox of `record` through the boot hook with `plan`.
    pub(super) async fn start_planned(
        &self,
        record: &WorkspaceRecord,
        plan: &puddle_boot::BootPlan,
    ) -> Result<GatedSandbox<R::Sandbox>, OpError> {
        let inner = &self.inner;
        let name = &record.id;
        // The sandbox mounts the code-server folder, which the host's background unpack replaces:
        // starting before it ended would run the guest on a folder removed under it.
        if inner.kit.code_server_preparing() {
            self.progress(name, WorkspaceStep::PreparingEditor, None);
        }
        inner.kit.code_server_ready().await?;
        let gate = inner
            .live
            .lock()
            .await
            .get(name)
            .map(|l| l.gate.clone())
            .ok_or_else(|| OpError::NoRoute(name.clone()))?;
        // The agent says hello during this boot: its reports count again from here.
        inner.ports.booting(name);
        // The memory setting applies at the next start (ADR 0006 and the memory setting).
        inner
            .runtime
            .set_memory(&name.sandbox_name(), record.memory)
            .await?;
        // The cpus setting applies at the next start, like the memory.
        inner
            .runtime
            .set_cpus(&name.sandbox_name(), self.cpus(name))
            .await?;
        inner
            .kit
            .hook()
            .start_kept(
                &inner.runtime,
                &name.sandbox_name(),
                plan,
                &gate,
                &self.keeper(name),
            )
            .await
            .map_err(|e| {
                // A sandbox the hook stopped again leaves the lifecycle; one it could not stop
                // stays, so the shutdown stops it.
                if !e.left_running() {
                    inner.lifecycle.release(&name.sandbox_name());
                }
                if let BootError::Compute(ComputeError::StartRefused { cause, .. }) = &e {
                    self.raise_start_refused(name, *cause);
                }
                OpError::from(e)
            })
    }

    /// Raises the problem that a start made the sandbox of `name` again, so its root disk (the
    /// home folder, installed packages) is gone and only the volume with the work is left.
    /// It stays until the workspace is deleted, or a later rebuild replaces it.
    fn raise_rebuilt(&self, name: &WorkspaceId, moved: bool, route_alive: bool) {
        let why = if moved {
            "its sandbox mounted the volume at an older folder that cannot be bound at the new one"
        } else if !route_alive {
            "its sandbox was made with a route this run of Puddle cannot serve"
        } else {
            "the workspace's variables could not be applied to its sandbox"
        };
        self.inner.problems.raise(
            Problem::new(
                problem_key("rebuilt", name),
                format!("{} was made again", self.label(name)),
                format!(
                    "Puddle made its sandbox again at the last start because {why}. The volume \
                     with your work is kept. What was installed outside it (the home folder, \
                     installed packages and toolchains) is gone: install it again."
                ),
            )
            .about(name.clone()),
        );
    }

    /// Waits until `id` has no operation in progress, then says whether it is running. A workspace
    /// that no longer exists is not running.
    pub(crate) async fn started_within(&self, id: &WorkspaceId, poll: Duration) -> bool {
        while self.is_busy(id) {
            tokio::time::sleep(poll).await;
        }
        self.status_of(id) == Some(puddle_types::WorkspaceStatus::Running)
    }

    /// Raises the problem that the start of the workspaces that were running at the last quit did
    /// not start `name`, with the reason. A start of it by the user takes the notice back.
    pub(crate) fn raise_restore_refused(&self, name: &WorkspaceId, why: &str) {
        self.inner.problems.raise(
            Problem::new(
                problem_key("restore-refused", name),
                format!("{name} was not started again", name = self.label(name)),
                format!(
                    "It was running when Puddle quit and the setting to start those again is on, \
                     but {why}. Start it by hand when that is fixed."
                ),
            )
            .about(name.clone()),
        );
    }

    /// Raises the problem that the runtime refused to start `name` and why.
    pub(super) fn raise_start_refused(&self, name: &WorkspaceId, cause: StartRefusal) {
        self.inner.problems.raise(
            Problem::new(
                problem_key("start-refused", name),
                format!("{name} was not started", name = self.label(name)),
                format!(
                    "The runtime refused to start it, and nothing was attached: {cause}. {}",
                    cause.way_out()
                ),
            )
            .about(name.clone()),
        );
    }

    pub(super) async fn stop_work(&self, record: WorkspaceRecord) -> Result<(), OpError> {
        let name = &record.id;
        let began = Instant::now();
        tracing::debug!(workspace = %name, "workspace stop: ending terminals and windows, then trim and stop");
        // The terminals end first, with the stop as their reason, while the guest can still answer.
        self.inner.terminals.end(name, EndReason::Stopped);
        // The windows go first, so the editor can disconnect and the guest end its extension hosts
        // before the stop (best effort: the close is asked for, not waited for).
        self.inner.launcher.close_browser(name).await;
        let _guest = self.hold_guest(name).await;
        let gated = self.gated(name).await?;
        self.save_root_disk_at_stop(name).await;
        self.progress(name, WorkspaceStep::Reclaiming, None);
        // A failed trim only costs disk space; the VM still stops, and the user is told.
        let trim_key = problem_key("trim", name);
        let trim = trim_within(
            STOP_TRIM_TIMEOUT,
            &record.id,
            self.inner.workspaces.trim(gated.ungated(), &record.id),
        )
        .await;
        match trim {
            Ok(_) => self.inner.problems.clear(&trim_key),
            Err(e) => {
                tracing::warn!(workspace = %record.id, error = %e, "trim before stop failed");
                self.inner.problems.raise(
                    Problem::new(
                        trim_key,
                        format!(
                            "{name}'s disk was not trimmed when it stopped",
                            name = self.label(name)
                        ),
                        format!(
                            "{e}. The workspace stopped normally. Its disk file stays larger \
                             than the data in it until a later stop, or Reclaim space, trims it."
                        ),
                    )
                    .about(name.clone()),
                );
            }
        }
        self.progress(name, WorkspaceStep::Stopping, None);
        let requested = began.elapsed();
        gated.stop().await?;
        let shut_down = began.elapsed();
        if gated.ungated().stopped_by_force() {
            self.inner.problems.raise(
                Problem::new(
                    problem_key("forced-stop", name),
                    format!(
                        "{name} did not shut down in time and was ended by force",
                        name = self.label(name)
                    ),
                    "Files it had not written to its disk yet may be missing. Start it again \
                     and check the repositories with git status.",
                )
                .about(name.clone()),
            );
        }
        self.quiesce(name, false).await;
        self.inner.reports.end(name);
        // Where a stop went: what runs before the stop is asked for (terminals, windows, the
        // trim), the sandbox's own shutdown, and what the host lets go of after it.
        let (request_ms, shutdown_ms) = (
            millis(requested),
            millis(shut_down.saturating_sub(requested)),
        );
        let (release_ms, total_ms) = (
            millis(began.elapsed().saturating_sub(shut_down)),
            millis(began.elapsed()),
        );
        tracing::info!(workspace = %name, request_ms, shutdown_ms, release_ms, total_ms, "workspace stop timings");
        Ok(())
    }

    /// Deletes the workspace's settings document. A failure is a notice (the file stays). A new
    /// workspace has a new id, so it never inherits a stuck file.
    /// Under the settings repository's lock, so a settings change that read the file before this
    /// removal cannot write it back after.
    pub(super) async fn forget_settings_file(&self, id: &WorkspaceId, name: &str) -> bool {
        let inner = &self.inner;
        let key = problem_key("settings", id);
        let _lock = inner.settings.lock().await;
        match inner.settings.delete_workspace(id) {
            Ok(()) => {
                inner.problems.clear(&key);
                true
            }
            Err(e) => {
                inner.problems.raise(Problem::new(
                    key,
                    format!("{name}'s settings were not deleted"),
                    format!(
                        "{e}. No later workspace gets the id {id}, so none inherits them; delete \
                     the file by hand to tidy up."
                    ),
                ));
                false
            }
        }
    }

    /// Deletes what the browser editor kept under `name`: the front's half of Microsoft's secret
    /// key and the windows' browser data. Returns what could not be deleted, one reason each.
    pub(super) async fn clear_browser_state(&self, name: &WorkspaceId) -> Vec<String> {
        let inner = &self.inner;
        let mut failed = Vec::new();
        // The windows first: one still open could mint the key again after it was forgotten.
        if let Err(e) = inner.launcher.forget_browser(name).await {
            failed.push(e.to_string());
        }
        if let Err(e) = inner.front_halves.forget(name) {
            failed.push(format!("the editor's secret key could not be deleted: {e}"));
        }
        failed
    }

    /// The names the runtime has for volumes and sandboxes, which a new id must not meet.
    pub(super) async fn runtime_names(&self) -> Result<RuntimeNames, WorkspaceError> {
        let unavailable = |e: ComputeError| {
            WorkspaceError::Unavailable(format!(
                "Puddle cannot list the runtime's disks and sandboxes, so it cannot pick an id \
                 no earlier workspace used: {e}"
            ))
        };
        let volumes = self
            .inner
            .runtime
            .list_volumes()
            .await
            .map_err(unavailable)?;
        let sandboxes = self.inner.runtime.list().await.map_err(unavailable)?;
        Ok(RuntimeNames {
            volumes: volumes.into_iter().map(|v| v.name).collect(),
            sandboxes: sandboxes.into_iter().map(|s| s.name).collect(),
        })
    }

    /// Whether `id` is in use or was ever used: listed or retired, a volume `ws-<id>`, a
    /// sandbox `<id>` or `m--<id>`, or anything Puddle's data folder keys by it (browser data,
    /// the front's key half, a settings file, a login marker). A settings file that cannot be
    /// read counts as there.
    pub(super) fn id_taken(&self, state: &State, runtime: &RuntimeNames, id: &WorkspaceId) -> bool {
        let inner = &self.inner;
        state.slots.contains_key(id)
            || state.retired.contains(id)
            || runtime.volumes.contains(id.volume_name().as_str())
            || runtime.sandboxes.contains(id.as_str())
            || runtime
                .sandboxes
                .contains(&format!("{}{id}", puddle_workspace::MAINTENANCE_PREFIX))
            || inner.launcher.has_browser_data(id)
            || inner.front_halves.has(id)
            || !matches!(inner.settings.load_workspace(id), Ok(None))
            || puddle_logins::Marker::for_workspace(&inner.login_markers, id).exists()
    }

    /// The editor's origin is `<id>.localhost`, so a workspace with this id would reach the
    /// browser data an earlier one left (a delete cut short, or made where no window could clean
    /// it). No window can exist for a workspace that is still being created: clear it once the id is reserved.
    pub(super) async fn clear_left_over_browser_state(
        &self,
        id: &WorkspaceId,
        name: &DisplayName,
    ) -> Result<(), WorkspaceError> {
        let failed = self.clear_browser_state(id).await;
        if failed.is_empty() {
            self.inner.problems.clear(&problem_key("browser-data", id));
            return Ok(());
        }
        // The create is refused; the id it reserved is retired like a failed create's.
        let mut state = self.state();
        state.slots.remove(id);
        state.retired.insert(id.clone());
        // Saved now: no entry carries this id, so a crash before the next save would forget it.
        if let Err(e) = self.persist(&state) {
            tracing::warn!(workspace = %id, error = %e, "the retired id was not saved after a refused create");
        }
        drop(state);
        Err(WorkspaceError::Conflict(format!(
            "browser data left under the id {id} could not be removed ({}), and the new \
             workspace would inherit it; {name} was not created. Close its editor windows and \
             try again",
            failed.join("; ")
        )))
    }

    /// Deletes what the browser editor kept for a deleted workspace. A failure is a notice: the
    /// data stays under an id no later workspace gets.
    pub(super) async fn forget_browser_state(&self, id: &WorkspaceId, name: &str) -> bool {
        let inner = &self.inner;
        let key = problem_key("browser-data", id);
        let failed = self.clear_browser_state(id).await;
        if failed.is_empty() {
            inner.problems.clear(&key);
            true
        } else {
            inner.problems.raise(Problem::new(
                key,
                format!("{name}'s browser editor data was not deleted"),
                format!(
                    "{}. No later workspace gets the id {id}, so none reaches it; to tidy up, \
                     close the editor windows and delete its folders under webview and front in \
                     Puddle's data folder.",
                    failed.join("; ")
                ),
            ));
            false
        }
    }

    pub(super) async fn delete_work(
        &self,
        record: WorkspaceRecord,
        report: puddle_workspace::DeleteReport,
    ) -> Result<(), OpError> {
        let inner = &self.inner;
        tracing::debug!(workspace = %record.id, "workspace delete: starting");
        self.progress(&record.id, WorkspaceStep::Checking, None);
        inner.launcher.close_browser(&record.id).await;
        let _guest = self.hold_guest(&record.id).await;
        self.progress(&record.id, WorkspaceStep::Removing, None);
        inner
            .workspaces
            .delete(&inner.runtime, &record.id, &report.confirm())
            .await?;
        self.quiesce(&record.id, true).await;
        // The workspace never starts again: the stopped set drops its id.
        self.inner.ports.forgotten(&record.id).await;
        self.inner.reports.forget(&record.id);
        inner.kit.shell_init().forget(&record.id);
        inner
            .problems
            .clear_prefix(&format!("{}:", problem_key("clone", &record.id)));
        inner.problems.clear(&problem_key("rebuilt", &record.id));
        // A step that failed is a notice; the sweep at the next start tries it again. When all
        // went, `conclude` notes the id as cleaned and the next start skips it.
        let gone = self
            .forget_leftovers(&record.id, record.name.as_str())
            .await;
        if gone && let Some(slot) = self.state().slots.get_mut(&record.id) {
            slot.leftovers = Leftovers::Gone;
        }
        Ok(())
    }

    /// Removes what a deleted workspace left under its id outside the runtime: its rules, its
    /// identities, its environment and the values of its own secrets, its settings file and the
    /// browser editor's data. Every step finds nothing the second time, so the sweep at start
    /// can run it again for any retired id; a step that fails is a notice and the next start
    /// tries again. Returns whether every step found its part gone.
    pub(super) async fn forget_leftovers(&self, id: &WorkspaceId, label: &str) -> bool {
        let values = self.inner.injection.forget(id).await;
        let settings = self.forget_settings_file(id, label).await;
        let browser = self.forget_browser_state(id, label).await;
        values && settings && browser
    }

    /// Finishes what a delete that did not end left behind, for every retired id not yet
    /// cleaned: a sandbox still named after it, and the leftovers [`Self::forget_leftovers`]
    /// removes. An id whose every part is gone is noted as cleaned in the book, so later starts
    /// skip it. Run once in the background at start. A retired id belongs to nobody, so nothing
    /// here can touch a workspace the user has.
    pub(crate) async fn sweep_retired(&self) {
        let left: Vec<WorkspaceId> = {
            let state = self.state();
            state.retired.difference(&state.cleaned).cloned().collect()
        };
        for id in left {
            let sandbox = self.remove_left_sandbox(&id).await;
            let leftovers = self.forget_leftovers(&id, id.as_str()).await;
            if sandbox && leftovers {
                let mut state = self.state();
                state.cleaned.insert(id.clone());
                if let Err(e) = self.persist(&state) {
                    tracing::warn!(workspace = %id, error = %e, "a cleaned retired id was not saved; the next start cleans it again");
                }
            }
        }
    }

    /// Removes the sandbox a deleted workspace left, if there is one. A failure is a notice.
    /// Returns whether no sandbox is left.
    pub(super) async fn remove_left_sandbox(&self, id: &WorkspaceId) -> bool {
        let key = problem_key("left-sandbox", id);
        match self.inner.runtime.remove(&id.sandbox_name()).await {
            Ok(()) | Err(ComputeError::NotFound { .. }) => {
                self.inner.problems.clear(&key);
                true
            }
            Err(e) => {
                self.inner.problems.raise(Problem::new(
                    key,
                    format!("The sandbox of the deleted workspace {id} was not removed"),
                    format!("{e}. Puddle tries again the next time it starts."),
                ));
                false
            }
        }
    }
}

/// `d` in whole milliseconds, for a log line.
pub(super) fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// Where `sandbox` mounts its volume when that is not [`WORKSPACE_DIR`], as in one an older
/// Puddle made (`/workspaces/<id>`). `None` when it mounts a volume at [`WORKSPACE_DIR`], and when
/// the runtime cannot tell.
fn older_volume_mount(sandbox: &SandboxInfo) -> Option<GuestPath> {
    if sandbox
        .volume_mounts
        .iter()
        .any(|m| m.as_str() == WORKSPACE_DIR)
    {
        return None;
    }
    sandbox.volume_mounts.first().cloned()
}

/// Waits for `trim` at most `limit`. A guest that never answers (a frozen VM) gives the same
/// [`puddle_workspace::WorkspaceError::Trim`] a failed trim does, so the stop goes on without it.
async fn trim_within(
    limit: Duration,
    workspace: &WorkspaceId,
    trim: impl Future<Output = Result<puddle_workspace::TrimReport, puddle_workspace::WorkspaceError>>,
) -> Result<puddle_workspace::TrimReport, puddle_workspace::WorkspaceError> {
    tokio::time::timeout(limit, trim)
        .await
        .unwrap_or_else(|_elapsed| {
            Err(puddle_workspace::WorkspaceError::Trim {
                workspace: workspace.to_string(),
                reason: format!("the guest did not answer within {} s", limit.as_secs()),
            })
        })
}

#[cfg(test)]
mod trim_within_tests;
