// SPDX-License-Identifier: AGPL-3.0-or-later
//! Booting a workspace's sandbox and syncing git and editor state into it.

use std::sync::Arc;
use std::time::Duration;

use puddle_boot::{Gate, GatedSandbox};
use puddle_compute::{DiskSize, ExecRequest, ImageConfig, Runtime, Sandbox as _};
use puddle_services::{workspaces::StartFolder, workspaces::WorkspaceRecord};
use puddle_types::{GuestEnv, GuestFile, GuestPath, Problem, WorkspaceId, WorkspaceStep};

use puddle_workspace::{Layout, WorkspaceError};

use super::{GuestState, HostWorkspaces, Live, problem_key};
use crate::boot::{GuestInputs, MiseLayer, root_disk_size};
use crate::git_hosts::{
    Authors, GitProblem, SshListing, authors, credentials_problem, left_out_problem,
    never_decrypted, old_git_problem,
};
use crate::kubernetes::kubernetes_problem;
use crate::merge_notice::settle_merge_notices;
use crate::op_error::OpError;

/// Why a sandbox is booted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BootFor {
    /// A create: reports the pull and makes the volume.
    Create,
    /// A start: stays quiet about the pull and must find the volume it left.
    Start,
}

impl<R: Runtime + Clone> HostWorkspaces<R> {
    pub(super) async fn boot_new(
        &self,
        record: &WorkspaceRecord,
        created_volume: &mut bool,
        purpose: BootFor,
    ) -> Result<(), OpError> {
        let announce_pull = purpose == BootFor::Create;
        let inner = &self.inner;
        let (id, name) = (&record.id, &record.id);
        let size = DiskSize::mib(u32::try_from(record.disk_size_mib).unwrap_or(u32::MAX));
        if announce_pull {
            self.progress(name, WorkspaceStep::PreparingVolume, None);
        }
        // A start must find the volume it left; only a create makes one.
        let attachment = if purpose == BootFor::Create {
            inner
                .workspaces
                .prepare(&inner.runtime, id, &name.sandbox_name(), Some(size))
                .await
        } else {
            inner
                .workspaces
                .prepare_existing(&inner.runtime, id, &name.sandbox_name())
                .await
        }
        .map_err(|e| {
            if matches!(e, WorkspaceError::VolumeMissing { .. }) {
                self.mark_volume_missing(id);
            }
            e
        })?;
        *created_volume = attachment.created_volume();
        let (image, config) = match self.pulled_image(record, announce_pull).await {
            Ok(pulled) => pulled,
            Err(reason) => return Err(self.abort_attachment(attachment, reason).await),
        };
        self.progress(name, WorkspaceStep::Starting, None);
        let route = match self
            .publish_shell_init(id)
            .and_then(|()| inner.kit.route(name).map_err(OpError::from))
        {
            Ok(route) => route,
            Err(reason) => return Err(self.abort_attachment(attachment, reason).await),
        };
        // The CA comes after the route: a start that fails here has nothing else to take back.
        let (plan, env, guest) = match self.plan_guest_for(record, config, None).await {
            Ok(ready) => ready,
            Err(reason) => {
                route.shutdown().await;
                return Err(self.abort_attachment(attachment, reason).await);
            }
        };
        // The guests mount the code-server folder, which the host unpacks in the background.
        if inner.kit.code_server_preparing() {
            self.progress(name, WorkspaceStep::PreparingEditor, None);
        }
        if let Err(e) = inner.kit.code_server_ready().await {
            inner.injection.end(name).await;
            route.shutdown().await;
            return Err(self.abort_attachment(attachment, e.into()).await);
        }
        let spec = attachment
            .add_to(
                inner
                    .kit
                    .spec(name, image, record.memory, &env, &route)
                    .with_root_disk(root_disk_size(record.root_disk_grown_mib))
                    .with_cpus(self.cpus(name)),
            )
            .with_file_mount(inner.kit.shell_init().mount(id));
        // The agent says hello during this boot: its reports count again from here.
        inner.ports.booting(name);
        let gate = Gate::new();
        match inner
            .kit
            .hook()
            .create_kept(&inner.runtime, spec, &plan, &gate, &self.keeper(name))
            .await
        {
            Ok(gated) => {
                attachment.commit();
                inner.flavours.running(name, guest.editor.as_ref());
                inner.live.lock().await.insert(
                    name.clone(),
                    Live {
                        route,
                        gate,
                        gated: Some(Arc::new(gated)),
                        ssh: None,
                        spec_env: env,
                        guest: Some(guest),
                        rewrite: Arc::default(),
                    },
                );
                Ok(())
            }
            Err(e) => {
                // A sandbox the hook stopped again leaves the lifecycle; one it could not stop
                // stays, so the shutdown stops it.
                if !e.left_running() {
                    inner.lifecycle.release(&name.sandbox_name());
                }
                inner.injection.end(name).await;
                let reason = self.abort_attachment(attachment, e.into()).await;
                route.shutdown().await;
                Err(reason)
            }
        }
    }

    /// Makes this start's CA for `record`'s workspace, registers what it decrypts and its secrets'
    /// stand-ins and plans the guest's boot with the CA in its trust, the authors of the
    /// workspace's identities, its environment and its saved start folder, plus `older_mount`'s
    /// step for a sandbox an older Puddle made. A start that fails after this must call
    /// `Injection::end`.
    pub(super) async fn plan_guest_for(
        &self,
        record: &WorkspaceRecord,
        image: ImageConfig,
        older_mount: Option<GuestFile>,
    ) -> Result<(puddle_boot::BootPlan, GuestEnv, GuestState), OpError> {
        let name = &record.id;
        let terminals = crate::editor_file::terminal_folder(record);
        let session_user = record.session_user;
        let label = record.label();
        let inner = &self.inner;
        let capture = crate::logins::capture_enabled(inner.settings.as_ref(), name);
        let editor = inner
            .kit
            .editor(self.reconnection_grace(name), self.editor_kind())?
            .map(|server| server.with_user(session_user));
        let mode = crate::settings_read::mise_or_off(inner.settings.as_ref(), name);
        let mise = MiseLayer::of(mode)?;
        let began = inner.injection.begin(name, capture).await?;
        let wanted = authors(&began.git);
        self.report_git_settings(name, &began.git, &wanted);
        let root = Layout::new()?.mount().clone();
        let state = GuestState {
            label: label.to_owned(),
            editor,
            image,
            ca: began.certificate,
            authors: wanted,
            ssh: began.ssh,
            env: began.env,
            dev_cert: inner.kit.dev_cert().await,
            start_folder: terminals,
            root,
            editor_folder: None,
            editor_defaults: self.editor_defaults_file(name),
            session_user,
            ssh_agent: began.ssh_agent,
            mise,
            older_mount,
        };
        match inner.kit.plan(
            &state.image,
            &GuestInputs {
                ca: &state.ca,
                authors: &state.authors,
                ssh: state.ssh.as_ref(),
                env: &state.env,
                editor: state.editor.as_ref(),
                dev_cert: state.dev_cert.as_ref(),
                root: &state.root,
                start_folder: state.start_folder.as_ref(),
                editor_defaults: state.editor_defaults.as_ref(),
                session_user: state.session_user,
                ssh_agent: state.ssh_agent,
                mise: state.mise.as_ref(),
                older_mount: state.older_mount.as_ref(),
                label: &state.label,
            },
        ) {
            Ok((plan, env)) => Ok((plan, env, state)),
            Err(reason) => {
                inner.injection.end(name).await;
                Err(reason.into())
            }
        }
    }

    /// A change to `name`'s Git settings (an identity attached, detached or edited, a coverage
    /// changed): what the running workspace decrypts follows at once, and its guest gets the
    /// authors of the new identities. A workspace that does not run reads the settings at its
    /// next start.
    pub(crate) async fn git_changed(&self, name: &WorkspaceId) {
        if self.decrypt_changed(name).await.is_some() {
            self.rewrite_authors(name).await;
        }
    }

    /// Recomputes what the running `name` decrypts from the database: the next connection sees
    /// the new set. The settings of a workspace that does not run, or that cannot be read, change
    /// nothing here.
    pub(crate) async fn decrypt_changed(
        &self,
        name: &WorkspaceId,
    ) -> Option<puddle_store::WorkspaceGit> {
        let problems = &self.inner.problems;
        match self.inner.injection.resync(name).await {
            Ok(git) => {
                GitProblem::DecryptSync.settle(problems, name, None);
                if let Some(git) = &git {
                    self.report_credentials(name, git);
                }
                git
            }
            Err(reason) => {
                GitProblem::DecryptSync.settle(
                    problems,
                    name,
                    Some((
                        format!(
                            "Puddle could not update what {name} decrypts",
                            name = self.label(name)
                        ),
                        format!(
                            "{reason}. {name} keeps the credentials it had; the next change to its \
                             identities tries again.",
                            name = self.label(name)
                        ),
                    )),
                );
                None
            }
        }
    }

    /// Tells the user about the credentials of `git` that Puddle never uses.
    pub(super) fn report_credentials(&self, name: &WorkspaceId, git: &puddle_store::WorkspaceGit) {
        let hosts = never_decrypted(git);
        GitProblem::Credentials.settle(
            &self.inner.problems,
            name,
            credentials_problem(&self.label(name), &hosts),
        );
    }

    /// Tells the user about what the Git settings of `name` ask for that Puddle cannot carry out.
    pub(super) fn report_git_settings(
        &self,
        name: &WorkspaceId,
        git: &puddle_store::WorkspaceGit,
        wanted: &Authors,
    ) {
        self.report_credentials(name, git);
        GitProblem::LeftOut.settle(
            &self.inner.problems,
            name,
            left_out_problem(&self.label(name), wanted),
        );
    }

    /// After a boot: Kubernetes tools in the guest are a problem on the workspace, since its
    /// kernel cannot route their Services. A stop ends it, so a start that finds none has none.
    pub(super) fn settle_kubernetes(&self, name: &WorkspaceId, report: &puddle_boot::BootReport) {
        if let Some(problem) =
            kubernetes_problem(name, &self.label(name), &report.kubernetes_tools())
        {
            self.inner.problems.raise(problem);
        }
    }

    /// After the hook ran (a boot or a rewrite of the plan in the running guest): each file of the
    /// user's that Puddle merges settings into and could not parse is a notice on the workspace.
    /// The file is left as it is, and the run goes on. A file the hook no longer leaves ends its
    /// notice, so a repair is noticed at the next run and a stop ends them all.
    pub(super) fn settle_merge_notices(
        &self,
        name: &WorkspaceId,
        report: &puddle_boot::BootReport,
    ) {
        settle_merge_notices(
            &self.inner.problems,
            name,
            &self.label(name),
            &report.left_files(),
        );
    }

    /// After the hook ran with `wanted` authors: a guest whose git is too old for the author rules
    /// is a problem on the workspace.
    pub(super) fn settle_git_version(
        &self,
        name: &WorkspaceId,
        report: &puddle_boot::BootReport,
        wanted: &Authors,
    ) {
        GitProblem::OldGit.settle(
            &self.inner.problems,
            name,
            old_git_problem(&self.label(name), report.git_version(), wanted),
        );
    }

    /// Runs the boot plan again in the running guest when its authors differ from what the guest
    /// holds (the hook is idempotent: only the author files change).
    ///
    /// The settings are read once the guest is ours alone, not when the change arrived: the
    /// workspace's change queue runs one rewrite for every change that waited behind a running one,
    /// and `settle` runs one more after a boot.
    pub(crate) async fn rewrite_authors(&self, name: &WorkspaceId) {
        let inner = &self.inner;
        let rewrite = {
            let live = inner.live.lock().await;
            match live.get(name) {
                Some(entry) => Arc::clone(&entry.rewrite),
                None => return, // not registered yet
            }
        };
        let _one_at_a_time = rewrite.lock().await;
        let _held = match &inner.rewrite_gate {
            Some(gate) => Some(gate(name).await),
            None => None,
        };
        let (gated, guest) = {
            let live = inner.live.lock().await;
            match live
                .get(name)
                .and_then(|e| Some((e.gated.clone()?, e.guest.clone()?)))
            {
                Some(running) => running,
                // Not booted yet (the start reads the settings itself, and `settle` looks again)
                // or stopped.
                None => return, // not up yet
            }
        };
        // The caller's own read of the settings worked, so this one failing is news: say so.
        let git = match inner.injection.git(name).await {
            Ok(git) => git,
            Err(reason) => {
                self.raise_author_sync(name, &reason);
                return;
            }
        };
        let wanted = authors(&git);
        self.report_git_settings(name, &git, &wanted);
        // The keys stay the start's; the names they are listed under follow the identities.
        let listing = guest
            .ssh
            .as_ref()
            .map(|held| SshListing::for_git(Arc::clone(&held.keys), &git));
        if guest.authors == wanted
            && guest.ssh.as_ref().map(|s| &s.hosts) == listing.as_ref().map(|s| &s.hosts)
        {
            return;
        }
        let replanned = GuestState {
            authors: wanted.clone(),
            ssh: listing.clone(),
            ..guest
        };
        match self.run_plan_report(name, &gated, &replanned).await {
            Ok(_) => {
                GitProblem::AuthorSync.settle(&inner.problems, name, None);
                if let Some(entry) = inner.live.lock().await.get_mut(name)
                    && let Some(state) = entry.guest.as_mut()
                {
                    state.authors = wanted;
                    state.ssh = listing;
                }
            }
            Err(reason) => self.raise_author_sync(name, &reason),
        }
    }

    /// Tells the user the commit authors in `name` could not be updated and why.
    pub(super) fn raise_author_sync(&self, name: &WorkspaceId, reason: &dyn std::fmt::Display) {
        GitProblem::AuthorSync.settle(
            &self.inner.problems,
            name,
            Some((
                format!(
                    "Puddle could not update the commit authors in {name}",
                    name = self.label(name)
                ),
                format!(
                    "{reason}. The workspace keeps the authors it had; the next change to its \
                     identities tries again."
                ),
            )),
        );
    }

    /// Whether `path` is a directory in the guest; `Err` when the guest could not be asked.
    async fn is_guest_dir(
        gated: &GatedSandbox<R::Sandbox>,
        path: &GuestPath,
    ) -> Result<bool, impl std::fmt::Display> {
        let request = ExecRequest::new(
            "sh",
            ["-c", "[ -d \"$1\" ]", "puddle-start-folder", path.as_str()].map(str::to_owned),
        )
        .as_user("root")
        .with_timeout(Duration::from_secs(10))
        .with_max_output(ExecRequest::PROBE_MAX_OUTPUT);
        gated
            .ungated()
            .exec(request)
            .await
            .map(|output| output.status.success())
    }

    /// Looks in the guest for the start folder. A missing one never fails anything:
    /// terminals and the editor open the volume root, and a problem on the workspace names the
    /// folder and the ways out until it exists or the setting changes. `None` for the volume
    /// root, or when the guest could not be asked (the problem stays as it was).
    pub(super) async fn check_start_folder(
        &self,
        name: &WorkspaceId,
        gated: &GatedSandbox<R::Sandbox>,
        root: &GuestPath,
        start: Option<&StartFolder>,
    ) -> Option<bool> {
        let key = problem_key("start-folder", name);
        let Some(folder) = start else {
            self.inner.problems.clear(&key);
            return None;
        };
        let path = crate::editor_file::start_path(root, start);
        let exists = match Self::is_guest_dir(gated, &path).await {
            Ok(exists) => exists,
            Err(e) => {
                tracing::warn!(workspace = %name, error = %e, "the start folder was not looked for");
                self.inner.problems.raise(
                    Problem::new(
                        key,
                        format!(
                            "Puddle could not look for {name}'s start folder {folder}",
                            name = self.label(name)
                        ),
                        format!(
                            "{e}. New terminals and the editor may not open it; Puddle looks \
                             again at every start and attach."
                        ),
                    )
                    .about(name.clone()),
                );
                return None;
            }
        };
        if exists {
            self.inner.problems.clear(&key);
        } else {
            self.inner.problems.raise(
                Problem::new(
                    key,
                    format!(
                        "{name}'s start folder {folder} does not exist",
                        name = self.label(name)
                    ),
                    format!(
                        "New terminals and the editor open the volume root instead. Create the \
                         folder {folder} in the workspace, or change the start folder in the \
                         workspace's settings; Puddle looks again at every start and attach."
                    ),
                )
                .about(name.clone()),
            );
        }
        Some(exists)
    }

    /// The start folder of the running `record` changed: the login-shell file is written again
    /// (the hook is idempotent) and the folder is looked for. `None` when the workspace does not
    /// run, or the folder cannot be looked for.
    pub(super) async fn follow_start_folder(&self, record: &WorkspaceRecord) -> Option<bool> {
        let name = &record.id;
        let inner = &self.inner;
        let rewrite = inner
            .live
            .lock()
            .await
            .get(name)
            .map(|e| Arc::clone(&e.rewrite))?;
        let _one_at_a_time = rewrite.lock().await;
        let (gated, guest) = {
            let live = inner.live.lock().await;
            live.get(name)
                .and_then(|e| Some((e.gated.clone()?, e.guest.clone()?)))?
        };
        let replanned = GuestState {
            start_folder: crate::editor_file::terminal_folder(record),
            ..guest
        };
        let key = problem_key("start-folder-file", name);
        match self.run_plan(name, &gated, &replanned).await {
            Ok(()) => {
                inner.problems.clear(&key);
                if let Some(state) = inner
                    .live
                    .lock()
                    .await
                    .get_mut(name)
                    .and_then(|e| e.guest.as_mut())
                {
                    state.start_folder.clone_from(&replanned.start_folder);
                }
            }
            Err(reason) => {
                tracing::warn!(workspace = %name, %reason, "the start folder is not updated in the guest");
                inner.problems.raise(
                    Problem::new(
                        key,
                        format!(
                            "Puddle could not move {name}'s terminals to the new start folder",
                            name = self.label(name)
                        ),
                        format!(
                            "{reason}. The setting is saved; new terminals start where they did \
                             until the workspace starts again."
                        ),
                    )
                    .about(name.clone()),
                );
            }
        }
        self.check_start_folder(name, &gated, &replanned.root, record.start_folder.as_ref())
            .await
    }

    /// A rename of `record`'s workspace: the running guest's prompt shows the new name from its
    /// next terminal on, through the boot plan run again. A stopped workspace reads the name at
    /// its next start. The prompt is cosmetic, so a guest that does not answer only gets a log
    /// line.
    pub(super) async fn follow_rename(&self, record: &WorkspaceRecord) {
        let name = &record.id;
        let inner = &self.inner;
        let Some(rewrite) = inner
            .live
            .lock()
            .await
            .get(name)
            .map(|e| Arc::clone(&e.rewrite))
        else {
            return;
        };
        let _one_at_a_time = rewrite.lock().await;
        let Some((gated, guest)) = ({
            let live = inner.live.lock().await;
            live.get(name)
                .and_then(|e| Some((e.gated.clone()?, e.guest.clone()?)))
        }) else {
            return;
        };
        if guest.label == record.label() {
            return;
        }
        let replanned = GuestState {
            label: record.label().to_owned(),
            ..guest
        };
        match self.run_plan(name, &gated, &replanned).await {
            Ok(()) => {
                if let Some(state) = inner
                    .live
                    .lock()
                    .await
                    .get_mut(name)
                    .and_then(|e| e.guest.as_mut())
                {
                    state.label = replanned.label;
                }
            }
            Err(reason) => {
                tracing::warn!(workspace = %name, %reason, "the prompt in the workspace's terminals keeps the old name");
            }
        }
    }

    /// At an attach and a rename: checks the start folder still exists, so the editor opens a folder
    /// that is there. The editor never opens a generated multi-root file; one an earlier version
    /// wrote has Puddle's lines taken out of it by the boot hook at the next start, because no plan
    /// lists it any more.
    pub(super) async fn recheck_start_folder(&self, record: &WorkspaceRecord) {
        let name = &record.id;
        let inner = &self.inner;
        let Some(rewrite) = inner
            .live
            .lock()
            .await
            .get(name)
            .map(|e| Arc::clone(&e.rewrite))
        else {
            return;
        };
        let _one_at_a_time = rewrite.lock().await;
        let Some((gated, guest)) = ({
            let live = inner.live.lock().await;
            live.get(name)
                .and_then(|e| Some((e.gated.clone()?, e.guest.clone()?)))
        }) else {
            return;
        };
        self.check_start_folder(name, &gated, &guest.root, record.start_folder.as_ref())
            .await;
        // With no start folder the editor opens the one repository, as the terminals do, while
        // its folder is there (the root while it is not, with no problem raised).
        let editor_folder = match crate::editor_file::terminal_folder(record) {
            Some(folder) if record.start_folder.is_none() => {
                let path = crate::editor_file::start_path(&guest.root, Some(&folder));
                Self::is_guest_dir(&gated, &path)
                    .await
                    .is_ok_and(|exists| exists)
                    .then_some(folder)
            }
            _ => None,
        };
        if let Some(state) = inner
            .live
            .lock()
            .await
            .get_mut(name)
            .and_then(|e| e.guest.as_mut())
        {
            state.editor_folder = editor_folder;
        }
    }
}
