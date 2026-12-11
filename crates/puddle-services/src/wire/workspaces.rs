// SPDX-License-Identifier: AGPL-3.0-or-later
//! Wire types of the workspaces resource.

use puddle_types::{
    CheckoutDir, DiskKind, EntryId, ImageRef, MemoryMib, SandboxName, SessionUser, WorkspaceStatus,
};
use serde::{Deserialize, Deserializer, Serialize};
use utoipa::ToSchema;

use crate::error::{ApiError, ErrorField};
use crate::workspaces as domain;

/// The long operation a workspace is in the middle of; progress comes as
/// `workspace_progress` events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceOperation {
    /// Creating the volume and cloning the repositories.
    Creating,
    /// Booting.
    Starting,
    /// Shutting down.
    Stopping,
    /// Giving freed disk space back to the host.
    Reclaiming,
    /// Removing the sandbox so the next start makes a fresh root disk.
    ResettingRootDisk,
    /// Making the root disk bigger.
    GrowingRootDisk,
    /// Cloning one repository into a running workspace; stop and delete are refused until it
    /// ends.
    Cloning,
    /// Checking for unsaved work and removing the workspace.
    Deleting,
}

impl From<domain::Operation> for WorkspaceOperation {
    fn from(op: domain::Operation) -> Self {
        match op {
            domain::Operation::Creating => Self::Creating,
            domain::Operation::Starting => Self::Starting,
            domain::Operation::Stopping => Self::Stopping,
            domain::Operation::Reclaiming => Self::Reclaiming,
            domain::Operation::ResettingRootDisk => Self::ResettingRootDisk,
            domain::Operation::GrowingRootDisk => Self::GrowingRootDisk,
            domain::Operation::Cloning => Self::Cloning,
            domain::Operation::Deleting => Self::Deleting,
        }
    }
}

/// Something the user can ask of a workspace. A workspace lists the ones its state admits now in
/// `actions`; the call for any other is refused with 409.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceAction {
    /// `POST /api/workspaces/{id}/start`.
    Start,
    /// `POST /api/workspaces/{id}/stop`.
    Stop,
    /// `POST /api/workspaces/{id}/attach`.
    Attach,
    /// `DELETE /api/workspaces/{id}`.
    Delete,
    /// `POST /api/workspaces/{id}/reclaim`.
    Reclaim,
    /// `POST /api/workspaces/{id}/reset-root-disk`.
    ResetRootDisk,
    /// `POST /api/workspaces/{id}/grow-root-disk`.
    GrowRootDisk,
    /// Adding a repository (`POST /api/workspaces/{id}/repositories`) or cloning one again.
    AddRepository,
}

impl From<domain::phase::Action> for WorkspaceAction {
    fn from(action: domain::phase::Action) -> Self {
        use domain::phase::Action;
        match action {
            Action::Start => Self::Start,
            Action::Stop => Self::Stop,
            Action::Attach => Self::Attach,
            Action::Delete => Self::Delete,
            Action::Reclaim => Self::Reclaim,
            Action::ResetRootDisk => Self::ResetRootDisk,
            Action::GrowRootDisk => Self::GrowRootDisk,
            Action::AddRepository => Self::AddRepository,
        }
    }
}

/// One repository Puddle manages for a workspace. Its identity and its Pull and Push toggles are
/// the workspace's Git settings (`GET /api/workspaces/{id}/git`), matched in the repository
/// table's spelling.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct WorkspaceRepository {
    /// The entry's id, unique within the workspace: what `/api/workspaces/{id}/repositories/{entry}`
    /// and the `clone:<id>:<entry>` problem key use. It never changes while the entry is on the
    /// list.
    pub entry: EntryId,
    /// The HTTPS address it is cloned from, without credentials.
    pub url: String,
    /// The checkout it is cloned into, directly under the volume root.
    pub directory: CheckoutDir,
    /// The branch checked out in it, from the last time Puddle listed the workspace's checkouts
    /// (when the Git tab opened or the editor attached); `null` when no listing was made since
    /// Puddle started, the checkout is not there, or HEAD is detached. Never listed just for this
    /// answer.
    #[serde(default)]
    #[schema(required = true)]
    pub branch: Option<String>,
}

impl From<domain::Repository> for WorkspaceRepository {
    fn from(r: domain::Repository) -> Self {
        Self {
            entry: r.entry,
            url: r.url.as_str().to_owned(),
            directory: r.directory,
            branch: None,
        }
    }
}

/// A workspace: its own disk with the repositories Puddle manages for it (and anything else the
/// user put there), and the sandbox that runs it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Workspace {
    /// The id every path, query parameter, event and rule scope uses. It never changes; a
    /// rename changes `name` only.
    pub id: String,
    /// What the user calls the workspace: display text of 1 to 60 characters, renamed with
    /// `PATCH /api/workspaces/{id}`. It names nothing else; use `id` for that.
    #[schema(min_length = 1, max_length = 60)]
    pub name: String,
    /// The repositories Puddle manages for it, in the order they were added (0 to 100).
    pub repositories: Vec<WorkspaceRepository>,
    /// Where new terminals land and what the editor opens: a path under the volume, or `null`
    /// for the volume root.
    #[schema(required = true)]
    pub start_folder: Option<String>,
    /// The guest user its sessions, browser editor and clones run as: `agent` (with passwordless
    /// `sudo`) for a workspace made since non-root sessions came in, `root` for one made before or
    /// switched back. A change applies at the next start (`PUT
    /// /api/workspaces/{id}/session-user`).
    pub session_user: SessionUser,
    /// The image its workspace boots.
    pub image: String,
    /// Memory in MiB, applied at the next start.
    pub memory_mib: u32,
    /// The workspace's state.
    pub status: WorkspaceStatus,
    /// The operation in progress; `null` when idle.
    #[schema(required = true)]
    pub busy: Option<WorkspaceOperation>,
    /// What the workspace's state admits now, from the same rules the calls are checked by:
    /// offer these and grey out the rest. Empty while an operation runs.
    pub actions: Vec<WorkspaceAction>,
    /// Epoch ms it was created.
    pub created_at: u64,
    /// The disk's size in MiB: the most the workspace can hold.
    pub disk_size_mib: u64,
    /// What the disk holds in MiB; `null` when not known.
    #[schema(required = true)]
    pub disk_used_mib: Option<u64>,
    /// The root disk's size in MiB: the most the home directory, tool caches and installed
    /// packages can take. `null` when not known.
    #[schema(required = true)]
    pub root_disk_size_mib: Option<u64>,
    /// What the root disk holds in MiB; `null` when not known. A root disk that is nearly full
    /// can be reset (`POST /api/workspaces/{id}/reset-root-disk`).
    #[schema(required = true)]
    pub root_disk_used_mib: Option<u64>,
    /// Epoch ms the guest gave `root_disk_used_mib`; `null` when it has not since this workspace
    /// was made. A stopped workspace shows the figure as the last reading from then.
    #[serde(default)]
    #[schema(required = true)]
    pub root_disk_read_at: Option<u64>,
    /// Which disks are at or over the warning threshold (`ui.disk_warning_percent` in the global
    /// settings): `root`, `volume`, both or neither.
    #[schema(required = true)]
    pub disk_warnings: Vec<DiskKind>,
    /// Whether direct SSH is on for this workspace (its effective setting, `direct_ssh` in the
    /// settings). The workspace is then "trusted": desktop VS Code and other SSH tools can
    /// connect, and what runs in the workspace can reach this computer through them.
    pub direct_ssh: bool,
    /// Why `direct_ssh` is only a guess: the settings could not be read, so it counts as off.
    /// `null` when the settings were read.
    #[schema(required = true)]
    pub settings_error: Option<String>,
    /// Deprecated and always `false`: the first-connect notice is the "Allow direct SSH"
    /// confirmation now. Read `direct_ssh` instead.
    #[deprecated(note = "always false; read `direct_ssh`")]
    pub first_connect_notice_due: bool,
    /// The workspace's accent colour (its effective `accent` setting); `null` is none. Settings
    /// that could not be read show none.
    #[serde(default)]
    #[schema(required = true)]
    pub accent: Option<crate::wire::AccentColour>,
    /// Which identity each repository of a new workspace got and why, one per repository of the
    /// request, in its order. Only the answer to creating a workspace fills it; every other answer
    /// has an empty list, and the Git tab shows the same afterwards.
    #[serde(default)]
    #[schema(required = true)]
    pub identities: Vec<crate::wire::NewWorkspaceIdentity>,
    /// The hosts creating the workspace, or adding a repository to it, allowed for it because no
    /// rule decided them (each is a rule made by the create, on the Rules screen). Only those
    /// answers fill it; every other answer has an empty list.
    #[serde(default)]
    #[schema(required = true)]
    pub allowed_hosts: Vec<crate::wire::AllowedHost>,
}

impl Workspace {
    /// The workspace as the API shows it, with whether direct SSH is on for it.
    #[must_use]
    pub fn new(record: domain::WorkspaceRecord, direct_ssh: bool) -> Self {
        let actions = domain::phase::actions(&record)
            .into_iter()
            .map(Into::into)
            .collect();
        let domain::WorkspaceRecord {
            id,
            name,
            repositories,
            start_folder,
            session_user,
            image,
            memory,
            status,
            busy,
            created_at,
            disk_size_mib,
            disk_used_mib,
            root_disk_size_mib,
            root_disk_used_mib,
            root_disk_read_at,
            ..
        } = record;
        #[expect(deprecated, reason = "the field stays on the wire, always false")]
        Self {
            id: id.to_string(),
            name: name.to_string(),
            repositories: repositories.into_iter().map(Into::into).collect(),
            start_folder: start_folder.map(|f| f.as_str().to_owned()),
            session_user,
            image,
            memory_mib: memory.get(),
            status,
            busy: busy.map(Into::into),
            actions,
            created_at,
            disk_size_mib,
            disk_used_mib,
            root_disk_size_mib,
            root_disk_used_mib,
            root_disk_read_at,
            disk_warnings: Vec::new(),
            direct_ssh,
            settings_error: None,
            first_connect_notice_due: false,
            accent: None,
            identities: Vec::new(),
            allowed_hosts: Vec::new(),
        }
    }

    /// The same workspace, with the branch each repository's checkout had at the last listing
    /// (`branches` maps a checkout directory to its branch).
    #[must_use]
    pub fn with_branches(mut self, branches: &std::collections::BTreeMap<String, String>) -> Self {
        for repository in &mut self.repositories {
            repository.branch = branches.get(repository.directory.as_str()).cloned();
        }
        self
    }

    /// The same workspace, with the disks that are at or over the warning threshold.
    #[must_use]
    pub fn with_disk_warnings(mut self, warnings: Vec<DiskKind>) -> Self {
        self.disk_warnings = warnings;
        self
    }

    /// The same workspace, with what its Git settings started with (the answer to creating it).
    #[must_use]
    pub fn with_identities(mut self, identities: Vec<crate::wire::NewWorkspaceIdentity>) -> Self {
        self.identities = identities;
        self
    }

    /// The same workspace, with the hosts its create allowed.
    #[must_use]
    pub fn with_allowed_hosts(mut self, hosts: Vec<crate::wire::AllowedHost>) -> Self {
        self.allowed_hosts = hosts;
        self
    }

    /// The same workspace, with its accent colour.
    #[must_use]
    pub fn with_accent(mut self, accent: Option<crate::wire::AccentColour>) -> Self {
        self.accent = accent;
        self
    }

    /// The same workspace, with the reason its settings could not be read (if they could not).
    #[must_use]
    pub fn with_settings_error(mut self, error: Option<String>) -> Self {
        self.settings_error = error;
        self
    }
}

/// `GET /api/workspaces`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct WorkspaceList {
    /// Every workspace, ordered by id.
    pub workspaces: Vec<Workspace>,
}

/// One repository of `POST /api/workspaces`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewRepositoryRequest {
    /// The repository to clone, as an `https://` URL without credentials. An SSH address
    /// (`git@host:path`, `ssh://`) of GitHub, GitLab, Bitbucket or Azure DevOps is kept as its
    /// HTTPS address; one of any other host is refused with a message that says so. With `local_path` it
    /// may be left out or empty: the checkout's `origin` remote gives it (an SSH remote of
    /// GitHub, GitLab, Bitbucket or Azure DevOps in its HTTPS form).
    #[serde(default)]
    pub url: String,
    /// A git checkout on this computer to start from, as an absolute path to its folder (or its
    /// `.git`). Only its `.git` directory is read, read-only, by a short-lived sandbox with no
    /// network that clones it: every commit, branch and tag comes along; uncommitted changes and
    /// untracked files (an `.env`) stay on this computer. The clone's `origin` is `url`. A
    /// worktree's or submodule's `.git` file and a bare repository are refused with the reason.
    #[serde(default)]
    pub local_path: Option<String>,
    /// The checkout's directory under the volume root; left out or `null` is the folder's name
    /// for a `local_path`, else the last part of the address (`api` for
    /// `https://github.com/acme/api.git`), or `src` when that is no usable name.
    #[serde(default)]
    pub directory: Option<String>,
    /// The identity that serves it (`id` of `GET /api/identities`); left out or `null` is the
    /// identity that covers its owner, else the default identity.
    #[serde(default)]
    pub identity_id: Option<i64>,
    /// Pull on its new repository table row; left out or `null` is on. A row the table already
    /// has keeps its toggles.
    #[serde(default)]
    pub pull: Option<bool>,
    /// Push on its new repository table row; left out or `null` is on.
    #[serde(default)]
    pub push: Option<bool>,
    /// Why a push to it cannot succeed, when the listing it was picked from said so; kept on its
    /// new repository table row. Left out or `null` is none known.
    #[serde(default)]
    pub push_block: Option<super::PushBlock>,
}

/// A field a request may no longer send: present whatever its value, `null` included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retired;

fn retired<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Retired>, D::Error> {
    serde::de::IgnoredAny::deserialize(deserializer).map(|_| Some(Retired))
}

/// `POST /api/workspaces`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewWorkspaceRequest {
    /// What the user calls the workspace: display text of 1 to 60 characters, spaces at the
    /// ends dropped, no line breaks or control characters. Another live workspace's name (ignoring
    /// case) is `409`. The answer carries the new workspace's `id`.
    #[schema(min_length = 1, max_length = 60)]
    pub name: String,
    /// The repositories to clone, in order (0 to 100); left out is none. The list is checked
    /// whole before anything exists.
    #[serde(default)]
    #[schema(max_items = 100)]
    pub repositories: Vec<NewRepositoryRequest>,
    /// Where new terminals land and what the editor opens: a path under the volume (relative,
    /// `/` between its parts, at most 255 bytes, not inside `.puddle`); left out or `null` is the
    /// volume root.
    #[serde(default)]
    pub start_folder: Option<String>,
    /// The image to boot; left out or `null` is the default devcontainer image.
    #[serde(default)]
    pub image: Option<String>,
    /// Memory in MiB (256 to 1048576); left out or `null` is the default.
    #[serde(default)]
    #[schema(minimum = 256, maximum = 1_048_576)]
    pub memory_mib: Option<u32>,
    /// The workspace's own vCPU count (at least 1, at most the global maximum, which
    /// `GET /api/settings` reports as `effective_limits.max_cpus`); left out or `null` follows
    /// the global default. Stored as the workspace's own setting, so it applies from the first start.
    #[serde(default)]
    #[schema(minimum = 1)]
    pub cpus: Option<u8>,
    /// Replaced by `repositories`; a body that sends it is refused with a message saying so.
    #[serde(default, deserialize_with = "retired", skip_serializing)]
    // skip-ok: leaves the retired field out of the contract; no test is skipped.
    #[schema(ignore)]
    pub repo_url: Option<Retired>,
}

/// The refusal of a repository list, at the entry and input it is about.
fn list_refusal(error: &domain::RepositoryListError) -> ApiError {
    let refusal = ApiError::invalid(error);
    match error.place() {
        Some((row, field)) => refusal.at_row(row, field),
        None => refusal.at_field(ErrorField::RepoUrl),
    }
}

impl NewWorkspaceRequest {
    /// The `local_path` of every repository that has one.
    #[must_use]
    pub fn local_paths(&self) -> Vec<String> {
        self.repositories
            .iter()
            .filter_map(|r| r.local_path.clone())
            .collect()
    }

    /// The checked request for a workspace of `owner`; `identity_exists` says whether an identity
    /// id names one, and
    /// `locals` holds what the service found at each [`NewWorkspaceRequest::local_paths`].
    ///
    /// # Errors
    /// An invalid-request [`ApiError`] (422) when a value is not valid.
    pub fn into_new(
        self,
        owner: puddle_store::UserId,
        identity_exists: impl Fn(puddle_store::IdentityId) -> bool,
        locals: &std::collections::BTreeMap<
            String,
            Result<domain::LocalSource, domain::LocalCheckoutError>,
        >,
    ) -> Result<domain::NewWorkspace, ApiError> {
        if self.repo_url.is_some() {
            return Err(ApiError::invalid(
                "repo_url was replaced by repositories, a list of {url}",
            )
            .at_field(ErrorField::RepoUrl));
        }
        let drafts: Vec<domain::RepositoryDraft> = self
            .repositories
            .into_iter()
            .map(|r| domain::RepositoryDraft {
                url: r.url,
                directory: r.directory,
                identity: r.identity_id.map(puddle_store::IdentityId),
                pull: r.pull,
                push: r.push,
                push_block: r.push_block.map(Into::into),
                local: r.local_path,
            })
            .collect();
        let repositories = domain::check_repositories_with(&drafts, identity_exists, locals)
            .map_err(|e| list_refusal(&e))?;
        let start_folder = self
            .start_folder
            .as_deref()
            .map(domain::StartFolder::parse)
            .transpose()
            .map_err(|e| ApiError::invalid(e).at_field(ErrorField::StartFolder))?;
        let image = self
            .image
            .as_deref()
            .map(ImageRef::new)
            .transpose()
            .map_err(|e| ApiError::invalid(e).at_field(ErrorField::Image))?;
        let memory = self
            .memory_mib
            .map(MemoryMib::new)
            .transpose()
            .map_err(|e| ApiError::invalid(e).at_field(ErrorField::MemoryMib))?;
        let cpus = self
            .cpus
            .map(|c| puddle_types::CpuCount::new(u32::from(c)))
            .transpose()
            .map_err(|e| ApiError::invalid(e).at_field(ErrorField::Cpus))?;
        let name = domain::DisplayName::parse(&self.name)
            .map_err(|e| ApiError::invalid(e).at_field(ErrorField::Name))?;
        Ok(domain::NewWorkspace {
            owner,
            name,
            repositories,
            start_folder,
            image,
            memory,
            cpus,
        })
    }
}

/// A bounded list of lines from the unsaved-work check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct FindingList {
    /// The first items.
    pub items: Vec<String>,
    /// How many more there are.
    pub more: u64,
}

impl From<domain::Listing> for FindingList {
    fn from(l: domain::Listing) -> Self {
        Self {
            items: l.items,
            more: l.more,
        }
    }
}

/// What one checkout holds that is not on a remote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RepoFindings {
    /// The checkout's directory in the workspace.
    pub dir: String,
    /// Whether nothing in it would be lost.
    pub clean: bool,
    /// Uncommitted changes and untracked files (`git status --porcelain` lines).
    pub uncommitted: FindingList,
    /// Commits on no remote branch (`<hash> <subject>`).
    pub unpushed: FindingList,
    /// Stashes.
    pub stashes: FindingList,
}

/// `GET /api/workspaces/{id}/delete-check`: what deleting the workspace would lose. Text comes
/// from the guest: escape it when rendering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct DeleteCheck {
    /// The workspace's id.
    pub workspace: String,
    /// Whether deleting loses nothing the check can see.
    pub clean: bool,
    /// Every checkout, clean or not.
    pub repos: Vec<RepoFindings>,
    /// Data outside any checkout.
    pub other: FindingList,
    /// What could not be checked. Anything here makes `clean` false.
    pub errors: Vec<String>,
    /// The stopped workspace that is removed together with the workspace.
    #[schema(required = true)]
    pub removes_sandbox: Option<SandboxName>,
    /// The workspace's volume is already gone: nothing was inspected and deleting loses
    /// nothing. `clean` is `true` then.
    pub volume_missing: bool,
    /// Identifies exactly this report: send it back in the delete request, which is refused if
    /// the workspace has changed since.
    pub fingerprint: String,
}

impl From<domain::DeleteCheck> for DeleteCheck {
    fn from(check: domain::DeleteCheck) -> Self {
        let clean = check.is_clean();
        Self {
            workspace: check.workspace.to_string(),
            clean,
            repos: check
                .repos
                .into_iter()
                .map(|r| RepoFindings {
                    clean: r.is_clean(),
                    dir: r.dir,
                    uncommitted: r.uncommitted.into(),
                    unpushed: r.unpushed.into(),
                    stashes: r.stashes.into(),
                })
                .collect(),
            other: check.other.into(),
            errors: check.errors,
            removes_sandbox: check.removes_sandbox,
            volume_missing: check.volume_missing,
            fingerprint: check.fingerprint,
        }
    }
}

/// `DELETE /api/workspaces/{id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteWorkspaceRequest {
    /// Must be `true`: the user confirmed.
    pub confirm: bool,
    /// The `fingerprint` of the delete check the user saw. Left out or `null` means "I saw
    /// nothing to lose": the delete goes ahead only if a fresh check is clean.
    #[serde(default)]
    pub fingerprint: Option<String>,
}

/// One workspace a lookup found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct WorkspaceMatch {
    /// The workspace's id.
    pub id: String,
    /// The workspace's name.
    pub name: String,
}

/// The answer when a lookup text names two workspaces: one's id is the other's name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct WorkspaceLookupConflict {
    /// Always `conflict`.
    pub error: crate::ErrorCode,
    /// Names both workspaces and asks for the id.
    pub message: String,
    /// Every workspace the text names, with its id.
    pub matches: Vec<WorkspaceMatch>,
}

/// `PATCH /api/workspaces/{id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RenameWorkspaceRequest {
    /// The new name: 1 to 60 characters, spaces at the ends dropped, no line breaks or control
    /// characters. Required.
    #[schema(min_length = 1, max_length = 60)]
    pub name: String,
}

impl RenameWorkspaceRequest {
    /// Checks the request and converts it to its name.
    ///
    /// # Errors
    /// An invalid-request [`ApiError`] (422) when a value is not valid.
    pub fn into_name(self) -> Result<domain::DisplayName, ApiError> {
        domain::DisplayName::parse(&self.name)
            .map_err(|e| ApiError::invalid(e).at_field(ErrorField::Name))
    }
}

/// `POST /api/workspaces/{id}/grow-root-disk`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct GrowRootDiskRequest {
    /// The new root disk size in MiB. It must be above the current size: a root disk only grows.
    /// Required.
    #[schema(minimum = 1)]
    pub size_mib: u32,
}

/// `PUT /api/workspaces/{id}/session-user`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionUserRequest {
    /// `agent` (passwordless `sudo`, `sudo -i` for a root shell) or `root`.
    pub session_user: SessionUser,
}

/// How to open the workspace in an editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AttachMode {
    /// VS Code on the desktop.
    Desktop,
    /// VS Code in the browser.
    Browser,
}

impl From<AttachMode> for domain::AttachMode {
    fn from(mode: AttachMode) -> Self {
        match mode {
            AttachMode::Desktop => Self::Desktop,
            AttachMode::Browser => Self::Browser,
        }
    }
}

/// `POST /api/workspaces/{id}/attach`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AttachRequest {
    /// Where to open it.
    pub mode: AttachMode,
}

/// What an attach did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct AttachResponse {
    /// Whether Puddle opened an editor itself. Never for a browser signed in from another
    /// computer: an editor would open on the host's screen, not on the asker's.
    pub opened: bool,
    /// Why nothing was opened, when that is not an error (for example VS Code is not
    /// installed, or the client is not on the host computer).
    #[schema(required = true)]
    pub message: Option<String>,
    /// A `vscode://` link that opens the workspace in the desktop editor of whoever follows it,
    /// through the ssh entry Puddle wrote on the host. Present for a desktop attach from the host
    /// computer, whether or not a window opened; `null` for a browser attach and for a client on
    /// another computer, where that ssh entry does not exist.
    #[schema(required = true)]
    pub open_uri: Option<String>,
}

impl From<domain::Attached> for AttachResponse {
    fn from(a: domain::Attached) -> Self {
        Self {
            opened: a.opened,
            message: a.message,
            open_uri: a.open_uri,
        }
    }
}
