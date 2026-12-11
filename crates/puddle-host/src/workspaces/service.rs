// SPDX-License-Identifier: AGPL-3.0-or-later
//! The `TerminalService` and `WorkspaceService` implementations of the host.

use futures_util::future::BoxFuture;
use puddle_compute::{DiskSize, Runtime};
use puddle_services::owned::OwnedWorkspace;
use puddle_services::workspaces::phase::{Action, admit, begin};
use puddle_services::{
    terminals::TerminalError, terminals::TerminalLink, terminals::TerminalService,
    terminals::TerminalSize,
};
use puddle_services::{
    wire::WorkspaceUsage, workspaces::AttachMode, workspaces::Attached, workspaces::DEFAULT_IMAGE,
    workspaces::DeleteCheck, workspaces::DisplayName, workspaces::GitSetup, workspaces::KeptLogins,
    workspaces::LocalCheckoutError, workspaces::LocalSource, workspaces::NewWorkspace,
    workspaces::Operation, workspaces::ShellInitCheck, workspaces::StartFolder,
    workspaces::StartFolderChange, workspaces::WorkspaceError, workspaces::WorkspaceRecord,
    workspaces::WorkspaceService, workspaces::admit_delete_fingerprint,
    workspaces::admit_grow_size,
};
use puddle_store::{AllUsers, UserId, WorkspaceOpKind, WorkspaceOpOutcome};
use puddle_types::{
    EntryId, ImageDownload, SessionUser, WorkspaceId, WorkspaceStatus, WorkspaceStep,
};

use puddle_workspace::{Import, LocalCheckout};

use super::plumbing::CreateSaveError;
use super::{
    HostWorkspaces, Room, SAVE_HINT, Slot, checkout_refusal, delete_check, kept_login_row,
    not_found, problem_key, room, workspace_error,
};
use crate::boot::root_disk_size;
use crate::op_error::OpError;

impl<R: Runtime + Clone> TerminalService for HostWorkspaces<R> {
    fn check(&self, workspace: &OwnedWorkspace) -> BoxFuture<'_, Result<(), TerminalError>> {
        let workspace = workspace.id();
        let running = self.state().slots.get(workspace).is_some_and(|s| {
            matches!(
                s.record.status,
                WorkspaceStatus::Running | WorkspaceStatus::Starting
            )
        });
        Box::pin(async move {
            if running {
                Ok(())
            } else {
                Err(TerminalError::NotRunning(
                    "the workspace is not running; start it to open a terminal".into(),
                ))
            }
        })
    }

    fn open(
        &self,
        workspace: &OwnedWorkspace,
        size: TerminalSize,
    ) -> BoxFuture<'_, Result<TerminalLink, TerminalError>> {
        let workspace = workspace.id().clone();
        Box::pin(async move {
            let identity = self
                .inner
                .ssh
                .identity()
                .map_err(|e| TerminalError::Unavailable(e.to_string()))?;
            let (gated, user) = self.terminal_target(&workspace).await?;
            let host = self.clone();
            let named = workspace.clone();
            crate::terminals::open(
                &self.inner.terminals,
                crate::terminals::Open {
                    workspace: &workspace,
                    identity: &identity,
                    user: &user.to_string(),
                    size,
                },
                move |stream| async move { gated.serve_ssh(stream).await },
                move || host.terminal_gone(&named),
            )
            .await
        })
    }
}

impl<R: Runtime + Clone> WorkspaceService for HostWorkspaces<R> {
    fn local_checkout(&self, path: &str) -> Result<LocalSource, LocalCheckoutError> {
        let found = LocalCheckout::open(std::path::Path::new(path))
            .map_err(|why| LocalCheckoutError::Refused(why.to_string()))?;
        // The runtime's own rule (owner, Puddle's folders) now, not only when the create runs.
        self.inner
            .runtime
            .check_checkout(&found.git_dir)
            .map_err(checkout_refusal)?;
        Ok(LocalSource {
            folder_name: found
                .folder
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            git_dir: found.git_dir,
            origin: found.origin,
        })
    }

    fn list(&self, user: UserId) -> BoxFuture<'_, Result<Vec<WorkspaceRecord>, WorkspaceError>> {
        Box::pin(async move {
            self.refresh_disk_use().await;
            Ok(self
                .state()
                .slots
                .values()
                .filter(|s| s.record.owner == user)
                .map(|s| s.record.clone())
                .collect())
        })
    }

    fn list_every_user(
        &self,
        _: &AllUsers,
    ) -> BoxFuture<'_, Result<Vec<WorkspaceRecord>, WorkspaceError>> {
        Box::pin(async move {
            self.refresh_disk_use().await;
            Ok(self
                .state()
                .slots
                .values()
                .map(|s| s.record.clone())
                .collect())
        })
    }

    fn default_image_description(&self) -> Option<String> {
        self.default_image_note()
    }

    fn image_download(&self) -> ImageDownload {
        self.current_image_download()
    }

    fn start_image_download(&self) -> ImageDownload {
        self.start_default_image_download()
    }

    fn cancel_image_download(&self) -> ImageDownload {
        self.cancel_default_image_download()
    }

    fn names(&self) -> Vec<(WorkspaceId, String)> {
        self.state()
            .slots
            .values()
            .map(|s| (s.record.id.clone(), s.record.name.as_str().to_owned()))
            .collect()
    }

    fn refresh_disk_use<'a>(&'a self, workspace: &'a OwnedWorkspace) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            if self
                .get_record(workspace.id())
                .is_ok_and(|r| r.busy.is_none())
            {
                self.refresh_disk_use_of_one(workspace.id()).await;
            }
        })
    }

    fn get<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>> {
        Box::pin(async move { self.get_record(workspace.id()) })
    }

    fn create<'a>(
        &'a self,
        new: NewWorkspace,
        git: &'a dyn GitSetup,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>> {
        Box::pin(async move {
            let runtime_names = self.runtime_names().await?;
            let memory = match new.memory {
                Some(memory) => memory,
                None => self.default_memory().map_err(|reason| {
                    WorkspaceError::Conflict(format!(
                        "{reason}, so Puddle can't tell how much memory the new workspace gets; \
                         fix or reset the settings, or choose a memory size for it"
                    ))
                })?,
            };
            let ticket = {
                let mut state = self.state();
                if state.closed {
                    return Err(WorkspaceError::Unavailable(
                        "Puddle is shutting down".to_owned(),
                    ));
                }
                if puddle_services::workspaces::label_taken(
                    state.slots.values().map(|s| &s.record),
                    new.owner,
                    new.name.as_str(),
                    None,
                )
                .is_some()
                {
                    return Err(WorkspaceError::Conflict(format!(
                        "a workspace named {} already exists",
                        new.name
                    )));
                }
                // Drawn and reserved under one lock, so two creates never get the same id.
                let id = new
                    .id(&*self.inner.ids, |id| {
                        self.id_taken(&state, &runtime_names, id)
                    })
                    .map_err(WorkspaceError::unavailable)?;
                // Whose it is, before it is listed or announced.
                git.claim(&id, new.owner)?;
                let mut record =
                    WorkspaceRecord::new(id.clone(), new.owner, new.name.clone(), new.entries());
                record.start_folder.clone_from(&new.start_folder);
                record.image = new
                    .image
                    .as_ref()
                    .map_or_else(|| DEFAULT_IMAGE.to_owned(), |i| i.as_str().to_owned());
                record.memory = memory;
                record.created_at = self.inner.clock.now_ms();
                record.disk_size_mib =
                    u64::from(self.inner.workspaces.config().default_size.as_mib());
                record.disk_used_mib = None;
                begin(&mut record, Operation::Creating)?;
                state.slots.insert(id, Slot::new(record.clone(), true));
                self.ticket(record, Operation::Creating)
            };
            let record = ticket.record().clone();
            let id = record.id.clone();
            // A second guard: a drawn id is never one with browser data left (`id_taken`), so
            // this finds nothing unless a window wrote some since. Reserved first, so no other
            // create can be clearing the same id.
            self.clear_left_over_browser_state(&id, &new.name).await?;
            // The workspace's own CPU count goes to its settings file before the list is saved,
            // so a workspace that is listed always has it; either failure takes both back.
            let stored = match new.cpus {
                Some(cpus) => self.store_own_cpus(&id, cpus).await,
                None => Ok(()),
            };
            let saved = {
                let mut state = self.state();
                let saved =
                    stored.and_then(|()| self.persist(&state).map_err(CreateSaveError::from));
                if saved.is_err() {
                    // `git.claim` wrote the owner row, so the id is retired like a failed
                    // create's; the next save that works keeps it.
                    state.slots.remove(&id);
                    state.retired.insert(id.clone());
                }
                saved
            };
            if let Err(e) = saved {
                if new.cpus.is_some() {
                    self.forget_settings_file(&id, new.name.as_str()).await;
                }
                return Err(WorkspaceError::Unavailable(format!(
                    "{} was not created: {e}; {SAVE_HINT}",
                    new.name
                )));
            }
            // The name is reserved and the list saved: set up what the clones need first.
            git.set_up(&record.id, &new.repositories).await;
            self.status_event(&record);
            let imports: Vec<Import> = new
                .repositories
                .iter()
                .filter_map(|r| {
                    r.local.as_ref().map(|git_dir| Import {
                        git_dir: git_dir.clone(),
                        directory: r.repository.directory.clone(),
                        url: r.repository.url.as_str().to_owned(),
                    })
                })
                .collect();
            let this = self.clone();
            let work = record.clone();
            self.run(ticket, async move { this.create_work(work, imports).await });
            Ok(record)
        })
    }

    fn start<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>> {
        Box::pin(async move {
            let id = workspace.id();
            let ticket = self.accept(id, Operation::Starting)?;
            let record = ticket.record().clone();
            self.status_event(&record);
            let this = self.clone();
            let work = record.clone();
            self.run(ticket, async move { this.start_work(work).await });
            Ok(record)
        })
    }

    fn stop<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>> {
        Box::pin(async move {
            let id = workspace.id();
            let ticket = self.accept(id, Operation::Stopping)?;
            let record = ticket.record().clone();
            self.status_event(&record);
            // A stopped workspace is the one a user deletes next: have the delete check's image
            // ready by then.
            self.warm_maintenance_image();
            let this = self.clone();
            let work = record.clone();
            self.run(ticket, async move {
                this.inner.reports.pause(&work.id);
                this.stop_work(work).await
            });
            Ok(record)
        })
    }

    fn reclaim<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>> {
        Box::pin(async move {
            let id = workspace.id();
            let ticket = self.accept(id, Operation::Reclaiming)?;
            let record = ticket.record().clone();
            let this = self.clone();
            let work = record.clone();
            self.run(ticket, async move {
                this.progress(&work.id, WorkspaceStep::Reclaiming, None);
                this.inner
                    .workspaces
                    .reclaim_space(&this.inner.runtime, &work.id)
                    .await
                    .map(|_| ())
                    .map_err(OpError::from)
            });
            Ok(record)
        })
    }

    fn reset_root_disk<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>> {
        Box::pin(async move {
            let id = workspace.id();
            let ticket = self.accept(id, Operation::ResettingRootDisk)?;
            let record = ticket.record().clone();
            let this = self.clone();
            let work = record.clone();
            self.run(ticket, async move {
                this.progress(&work.id, WorkspaceStep::ResettingRootDisk, None);
                this.reset_root_disk_work(&work.id).await
            });
            Ok(record)
        })
    }

    fn grow_root_disk<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
        size_mib: u32,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>> {
        Box::pin(async move {
            let id = workspace.id();
            let size = DiskSize::mib(size_mib);
            let current = {
                let state = self.state();
                let slot = state.slots.get(id).ok_or_else(|| not_found(id))?;
                // The reported size lags a grow that applies at the next start; the saved one
                // does not, so the larger of the two is what a request has to beat.
                let saved = u64::from(root_disk_size(slot.record.root_disk_grown_mib).as_mib());
                slot.record
                    .root_disk_size_mib
                    .map_or(saved, |r| r.max(saved))
            };
            admit_grow_size(size_mib, current)?;
            let added = (u64::from(size_mib) - current) * 1024 * 1024;
            let space = self.inner.space.clone();
            let free = tokio::task::spawn_blocking(move || space.free_bytes())
                .await
                .ok()
                .and_then(Result::ok);
            let room = match free {
                Some(free) => room(added, free),
                None => Room::Plenty,
            };
            if room == Room::TooBig {
                return Err(WorkspaceError::Invalid(format!(
                    "this computer has {} GiB free, which is less than the {} GiB this adds to \
                     the root disk; choose a smaller size or free some space",
                    free.unwrap_or(0) / (1024 * 1024 * 1024),
                    added / (1024 * 1024 * 1024)
                )));
            }
            let ticket = self.accept(id, Operation::GrowingRootDisk)?;
            let record = ticket.record().clone();
            let this = self.clone();
            let work = record.clone();
            self.run(ticket, async move {
                this.grow_root_disk_work(work, current, size, room).await
            });
            Ok(record)
        })
    }

    fn usage<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<WorkspaceUsage, WorkspaceError>> {
        Box::pin(async move {
            let id = workspace.id();
            let status = self.status_of(id).ok_or_else(|| not_found(id))?;
            if status != WorkspaceStatus::Running {
                return Ok(WorkspaceUsage::stopped(u32::from(self.cpus(id).get())));
            }
            // A runtime that has no sample yet (the first second of a boot, a sandbox that went
            // down since the status was read) leaves every figure out: the page says so.
            let sample = self.inner.runtime.usage(&id.sandbox_name()).await;
            if let Err(e) = &sample {
                tracing::debug!(workspace = %id, error = %e, "no usage sample");
            }
            Ok(super::usage::wire(
                u32::from(self.cpus(id).get()),
                sample.ok(),
            ))
        })
    }

    fn delete_check<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<DeleteCheck, WorkspaceError>> {
        Box::pin(async move {
            let id = workspace.id();
            if !self.state().slots.contains_key(id) {
                return Err(not_found(id));
            }
            let (this, target) = (self.clone(), id.clone());
            let report = self
                .maintenance_job(async move {
                    this.inner
                        .workspaces
                        .check_delete(&this.inner.runtime, &target)
                        .await
                })
                .await?
                .map_err(|e| workspace_error(&e))?;
            Ok(delete_check(&report))
        })
    }

    fn delete<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
        fingerprint: Option<&'a str>,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>> {
        Box::pin(async move {
            let id = workspace.id();
            let ticket = self.accept(id, Operation::Deleting)?;
            let record = ticket.record().clone();
            // The check runs before the call returns, so a refusal reaches the caller.
            // The ticket goes with the check: a request dropped while it runs leaves the
            // workspace busy until the check's sandbox is gone.
            let (this, target) = (self.clone(), id.clone());
            let (ticket, checked) = self
                .maintenance_job(async move {
                    let checked = this
                        .inner
                        .workspaces
                        .check_delete(&this.inner.runtime, &target)
                        .await;
                    (ticket, checked)
                })
                .await?;
            let verdict = match checked {
                Err(e) => Err(workspace_error(&e)),
                Ok(report) => {
                    let fresh = delete_check(&report);
                    admit_delete_fingerprint(&record, fingerprint, &fresh).map(|()| report)
                }
            };
            // The entry leaves the saved list before the volume goes, so a delete that can't be
            // saved deletes nothing.
            let verdict = verdict.and_then(|report| {
                let mut state = self.state();
                if let Some(slot) = state.slots.get_mut(id) {
                    slot.deleting = true;
                }
                if report.volume_missing
                    && let Some(slot) = state.slots.get_mut(id)
                {
                    slot.delete_note = Some("deleted; its volume was already gone");
                }
                match self.persist(&state) {
                    Ok(()) => Ok(report),
                    Err(e) => Err(WorkspaceError::Unavailable(format!(
                        "{} was not deleted: {e}; {SAVE_HINT}",
                        record.name
                    ))),
                }
            });
            let report = match verdict {
                Ok(report) => report,
                Err(e) => return Err(e),
            };
            let this = self.clone();
            let work = record.clone();
            self.run(ticket, async move { this.delete_work(work, report).await });
            Ok(record)
        })
    }

    fn rename<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
        name: DisplayName,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>> {
        Box::pin(async move {
            let id = workspace.id();
            let record = {
                let mut state = self.state();
                if state.closed {
                    return Err(WorkspaceError::Unavailable(
                        "Puddle is shutting down".to_owned(),
                    ));
                }
                puddle_services::workspaces::check_rename(
                    state.slots.values().map(|s| &s.record),
                    id,
                    &name,
                )?;
                let slot = state.slots.get_mut(id).ok_or_else(|| not_found(id))?;
                let before = std::mem::replace(&mut slot.record.name, name);
                if let Err(e) = self.persist(&state) {
                    // Nothing changes when the list can't be saved, so a restart doesn't undo a
                    // rename the user was told about.
                    if let Some(slot) = state.slots.get_mut(id) {
                        slot.record.name = before;
                    }
                    let name = state.slots.get(id).map(|s| s.record.id.clone());
                    drop(state);
                    let reason = format!("the workspace was not renamed: {e}; {SAVE_HINT}");
                    if let Some(name) = name {
                        self.record_op(
                            WorkspaceOpKind::Rename,
                            &name,
                            WorkspaceOpOutcome::Failed,
                            Some(reason.clone()),
                        );
                    }
                    return Err(WorkspaceError::Unavailable(reason));
                }
                let record = state
                    .slots
                    .get(id)
                    .map(|s| s.record.clone())
                    .ok_or_else(|| not_found(id))?;
                drop(state);
                let detail = format!("renamed to {}", record.name);
                self.record_op(
                    WorkspaceOpKind::Rename,
                    &record.id,
                    WorkspaceOpOutcome::Succeeded,
                    Some(detail),
                );
                record
            };
            self.follow_rename(&record).await;
            self.recheck_start_folder(&record).await;
            Ok(record)
        })
    }

    fn set_start_folder<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
        start_folder: Option<StartFolder>,
    ) -> BoxFuture<'a, Result<StartFolderChange, WorkspaceError>> {
        Box::pin(async move {
            let id = workspace.id();
            let record = {
                let mut state = self.state();
                if state.closed {
                    return Err(WorkspaceError::Unavailable(
                        "Puddle is shutting down".to_owned(),
                    ));
                }
                puddle_services::workspaces::check_start_folder_change(
                    state.slots.values().map(|s| &s.record),
                    id,
                )?;
                let slot = state.slots.get_mut(id).ok_or_else(|| not_found(id))?;
                let before = std::mem::replace(&mut slot.record.start_folder, start_folder);
                if let Err(e) = self.persist(&state) {
                    // Nothing changes when the list can't be saved.
                    if let Some(slot) = state.slots.get_mut(id) {
                        slot.record.start_folder = before;
                    }
                    return Err(WorkspaceError::Unavailable(format!(
                        "the start folder was not changed: {e}; {SAVE_HINT}"
                    )));
                }
                state
                    .slots
                    .get(id)
                    .map(|s| s.record.clone())
                    .ok_or_else(|| not_found(id))?
            };
            let exists = self.follow_start_folder(&record).await;
            if record.status != WorkspaceStatus::Running {
                // A stopped workspace is looked at when it starts; the old problem ends now.
                for kind in ["start-folder", "start-folder-file"] {
                    self.inner.problems.clear(&problem_key(kind, &record.id));
                }
            }
            Ok(StartFolderChange::new(record, exists))
        })
    }

    fn set_session_user<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
        user: SessionUser,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>> {
        Box::pin(async move {
            let id = workspace.id();
            let mut state = self.state();
            if state.closed {
                return Err(WorkspaceError::Unavailable(
                    "Puddle is shutting down".to_owned(),
                ));
            }
            puddle_services::workspaces::check_session_user_change(
                state.slots.values().map(|s| &s.record),
                id,
            )?;
            let slot = state.slots.get_mut(id).ok_or_else(|| not_found(id))?;
            let before = std::mem::replace(&mut slot.record.session_user, user);
            if let Err(e) = self.persist(&state) {
                // Nothing changes when the list can't be saved.
                if let Some(slot) = state.slots.get_mut(id) {
                    slot.record.session_user = before;
                }
                return Err(WorkspaceError::Unavailable(format!(
                    "the user the workspace runs as was not changed: {e}; {SAVE_HINT}"
                )));
            }
            state
                .slots
                .get(id)
                .map(|s| s.record.clone())
                .ok_or_else(|| not_found(id))
        })
    }

    fn attach<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
        mode: AttachMode,
    ) -> BoxFuture<'a, Result<Attached, WorkspaceError>> {
        Box::pin(async move {
            let id = workspace.id();
            let record = self.get_record(id)?;
            admit(&record, Action::Attach)?;
            self.recheck_start_folder(&record).await;
            match mode {
                AttachMode::Browser => Ok(self.attach_browser(&record).await),
                AttachMode::Desktop => Ok(match self.desktop_target(&record).await {
                    Err(reason) => Attached::not_opened(reason.to_string()),
                    Ok(target) => match self.inner.launcher.open_desktop(&record, &target).await {
                        Ok(()) => Attached::opened(),
                        Err(err) => Attached::not_opened(err.to_string()),
                    }
                    .with_open_uri(target.open_uri()),
                }),
            }
        })
    }

    fn kept_logins<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<KeptLogins, WorkspaceError>> {
        Box::pin(async move {
            let id = workspace.id();
            let record = self.get_record(id)?;
            let list = self.inner.injection.kept_logins(&record.id).await;
            Ok(KeptLogins {
                logins: list
                    .logins
                    .into_iter()
                    .map(|login| kept_login_row(&login))
                    .collect(),
                store_readable: list.store_answered,
            })
        })
    }

    fn forget_login<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
        service: &'a str,
    ) -> BoxFuture<'a, Result<(), WorkspaceError>> {
        Box::pin(async move {
            let id = workspace.id();
            let record = self.get_record(id)?;
            match self.inner.injection.forget_login(&record.id, service).await {
                Ok(true) => Ok(()),
                Ok(false) => Err(WorkspaceError::NotFound(format!(
                    "no login service {service:?}"
                ))),
                Err(error) => Err(WorkspaceError::Unavailable(error.to_string())),
            }
        })
    }

    fn check_shell_init<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
        script: &'a str,
    ) -> BoxFuture<'a, Result<ShellInitCheck, WorkspaceError>> {
        Box::pin(async move {
            let id = workspace.id();
            let record = self.get_record(id)?;
            let running = self
                .inner
                .live
                .lock()
                .await
                .get(&record.id)
                .and_then(|live| live.gated.clone());
            let Some(gated) = running else {
                return Ok(ShellInitCheck::NotRun(format!(
                    "{} is not running; Puddle checks the script when it starts",
                    record.name
                )));
            };
            match self.run_shell_init_check(&record.id, &gated, script).await {
                Ok(None) => Ok(ShellInitCheck::Passed),
                Ok(Some(why)) => Ok(ShellInitCheck::Refused(why)),
                Err(reason) => Err(WorkspaceError::unavailable(reason)),
            }
        })
    }

    fn orphan_volumes(&self) -> BoxFuture<'_, Result<Vec<WorkspaceId>, WorkspaceError>> {
        Box::pin(async move { self.orphan_volume_ids().await })
    }

    fn restore_orphan<'a>(
        &'a self,
        id: &'a WorkspaceId,
        owner: UserId,
        repository: Option<puddle_services::workspaces::RepoUrl>,
        git: &'a dyn GitSetup,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>> {
        Box::pin(async move { self.restore_orphan_volume(id, owner, repository, git).await })
    }

    fn known_branches(
        &self,
        workspace: &OwnedWorkspace,
    ) -> std::collections::BTreeMap<String, String> {
        self.known_branches_of(workspace.id())
    }

    fn checkouts<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<puddle_services::checkouts::Checkouts, WorkspaceError>> {
        Box::pin(async move { self.checkouts_of(workspace.id()).await })
    }

    fn tools<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<puddle_services::wire::ToolsListing, WorkspaceError>> {
        Box::pin(async move { self.tools_of(workspace.id()).await })
    }

    fn set_tool<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
        name: &'a puddle_types::ToolName,
        version: &'a puddle_types::ToolVersion,
        hash: &'a puddle_types::ToolsFileHash,
    ) -> BoxFuture<'a, Result<puddle_services::wire::ToolsListing, WorkspaceError>> {
        Box::pin(async move { self.set_tool_in(workspace.id(), name, version, hash).await })
    }

    fn remove_tool<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
        name: &'a puddle_types::ToolName,
        hash: &'a puddle_types::ToolsFileHash,
    ) -> BoxFuture<'a, Result<puddle_services::wire::ToolsListing, WorkspaceError>> {
        Box::pin(async move { self.remove_tool_in(workspace.id(), name, hash).await })
    }

    fn tool_registry<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<puddle_services::wire::ToolRegistry, WorkspaceError>> {
        Box::pin(async move { self.tool_registry_of(workspace.id()).await })
    }

    fn tool_versions<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
        name: &'a puddle_types::ToolName,
    ) -> BoxFuture<'a, Result<puddle_services::wire::ToolVersions, WorkspaceError>> {
        Box::pin(async move { self.tool_versions_of(workspace.id(), name).await })
    }

    fn install_tools<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<(), WorkspaceError>> {
        Box::pin(async move { self.request_tool_install(workspace.id()) })
    }

    fn add_repository<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
        add: puddle_services::checkouts::AddRepository,
        git: &'a dyn GitSetup,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>> {
        Box::pin(async move { self.add_repository_to(workspace.id(), add, git).await })
    }

    fn clone_again<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
        entry: &'a EntryId,
        git: &'a dyn GitSetup,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>> {
        Box::pin(async move { self.clone_entry_again(workspace.id(), entry, git).await })
    }

    fn remove_repository<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
        entry: &'a EntryId,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>> {
        Box::pin(async move { self.remove_entry(workspace.id(), entry) })
    }

    fn settings_changed(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move { self.apply_direct_ssh().await })
    }
}
