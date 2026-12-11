// SPDX-License-Identifier: AGPL-3.0-or-later
//! The workspace service: the trait the API calls and the stand-in for a host without workspaces.

use std::fmt;

use futures_util::future::BoxFuture;
use puddle_store::{AllUsers, UserId};
use puddle_types::{
    EntryId, ImageDownload, ImageDownloadState, SessionUser, ToolName, ToolVersion, ToolsFileHash,
    WorkspaceId,
};

use crate::checkouts::{AddRepository, Checkouts};
use crate::owned::OwnedWorkspace;
use crate::wire::{ToolRegistry, ToolVersions, ToolsListing, WorkspaceUsage};

use super::{
    AttachMode, Attached, DeleteCheck, DisplayName, GitSetup, LocalCheckoutError, LocalSource,
    NewWorkspace, RepoUrl, StartFolder, StartFolderChange, WorkspaceRecord,
};

/// Why a workspace call failed. Messages are for the user: lower case, no trailing period.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum WorkspaceError {
    /// No such workspace.
    #[error("{0}")]
    NotFound(String),
    /// The workspace is in a state that doesn't allow this: running, busy, name taken, or
    /// changed since the user looked.
    #[error("{0}")]
    Conflict(String),
    /// A value was refused.
    #[error("{0}")]
    Invalid(String),
    /// The service can't do it now (no runtime, not wired in).
    #[error("{0}")]
    Unavailable(String),
    /// Puddle failed; the text goes to the log, not to the client.
    #[error("{0}")]
    Internal(String),
}

impl WorkspaceError {
    /// [`WorkspaceError::Conflict`] with the message of `cause`.
    #[must_use]
    pub fn conflict(cause: impl fmt::Display) -> Self {
        Self::Conflict(cause.to_string())
    }

    /// [`WorkspaceError::Invalid`] with the message of `cause`.
    #[must_use]
    pub fn invalid(cause: impl fmt::Display) -> Self {
        Self::Invalid(cause.to_string())
    }

    /// [`WorkspaceError::Unavailable`] with the message of `cause`.
    #[must_use]
    pub fn unavailable(cause: impl fmt::Display) -> Self {
        Self::Unavailable(cause.to_string())
    }

    /// [`WorkspaceError::Internal`] with the message of `cause`.
    #[must_use]
    pub fn internal(cause: impl fmt::Display) -> Self {
        Self::Internal(cause.to_string())
    }
}

/// What running a shell init in a throwaway shell in the workspace showed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellInitCheck {
    /// It parsed and printed nothing.
    Passed,
    /// It was not run, for the reason given (the workspace is stopped, say).
    NotRun(String),
    /// It does not parse, or printed something, or ran too long: the text says what, for the user.
    Refused(String),
}

/// A service Puddle keeps a login for in a workspace: names and a time, never a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptLogin {
    /// The service as the API names it (`claude`, `github`): what forgetting takes.
    pub service: String,
    /// What the user calls it (`Claude Code`).
    pub name: String,
    /// Epoch ms Puddle first noted the login as kept; `None` when it does not know.
    pub since: Option<u64>,
}

/// The logins kept for a workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptLogins {
    /// The services with a login kept.
    pub logins: Vec<KeptLogin>,
    /// `false` when the credential store did not answer and Puddle had no record of its own: the
    /// list is empty because it is not known.
    pub store_readable: bool,
}

/// The workspaces resource. Implemented by the application over the runtime, and by
/// [`crate::FakeWorkspaces`].
///
/// Contract:
///
/// - Calls return after the request is checked and accepted, not after the work: the record they
///   return has [`WorkspaceRecord::busy`] set. Progress and the end of the operation arrive as
///   events; a failure is a [`puddle_types::WorkspaceStep::Failed`] event, not a late error.
/// - [`WorkspaceError::Conflict`] when the workspace is busy or already in the wanted state.
/// - [`WorkspaceService::delete`] never removes work the user hasn't seen: see its docs.
pub trait WorkspaceService: Send + Sync {
    /// The workspaces of `user`, ordered by id.
    fn list(&self, user: UserId) -> BoxFuture<'_, Result<Vec<WorkspaceRecord>, WorkspaceError>>;

    /// Every user's workspaces, ordered by id, for the server's own jobs (the admin screen, the
    /// system-managed plan, the restore preview). The [`AllUsers`] it takes is what a request
    /// handler for one user does not have.
    fn list_every_user(
        &self,
        all: &AllUsers,
    ) -> BoxFuture<'_, Result<Vec<WorkspaceRecord>, WorkspaceError>>;

    /// Reads the disks' use again, so the next [`WorkspaceService::get`] of `workspace` carries
    /// what the list does. `list` does this itself; `get` is also called inside other requests and
    /// stays cheap. A workspace in the middle of an operation is left alone (the operation's end
    /// reads), and so is a service with nothing to read.
    fn refresh_disk_use<'a>(&'a self, _workspace: &'a OwnedWorkspace) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }

    /// One line from the default image's own labels that says what it is, or `None` while they
    /// are not known (the image is still being downloaded, or says nothing). It never waits for
    /// a download.
    fn default_image_description(&self) -> Option<String> {
        None
    }

    /// Where the download of the default image stands, when a person started one ahead of the
    /// first create. Never starts one.
    fn image_download(&self) -> ImageDownload {
        ImageDownload::plain(ImageDownloadState::Idle)
    }

    /// Starts downloading the default image on a task the service owns, and returns at once with
    /// where it stands. Doing it while one runs, or after the image is local, changes nothing. A
    /// failed or cancelled earlier download continues where it stopped. Only a person's click
    /// reaches this: nothing in the service starts it.
    fn start_image_download(&self) -> ImageDownload {
        self.image_download()
    }

    /// Stops a running image download (what was fetched stays, so a new start continues from
    /// it). Without a running download it changes nothing. A create that joined the download
    /// then pulls the image itself.
    fn cancel_image_download(&self) -> ImageDownload {
        self.image_download()
    }

    /// Every workspace's id and display name, from memory with no other work: routing a request
    /// by its `Host` asks on every request, which [`WorkspaceService::list`] is too slow for.
    fn names(&self) -> Vec<(WorkspaceId, String)>;

    /// One workspace.
    fn get<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>>;

    /// Creates a workspace: its volume, then a clone of each repository, one at a time. Once the
    /// create is accepted and before the first clone it runs `git` for the new repositories.
    /// [`WorkspaceError::Conflict`] if the name is taken. A clone that fails fails only its
    /// repository (a background problem names it); the create still ends done.
    fn create<'a>(
        &'a self,
        new: NewWorkspace,
        git: &'a dyn GitSetup,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>>;

    /// Looks at the folder `path` on this computer as a checkout to start a workspace from
    /// (blocking: it reads the file system). The default says it is not available.
    ///
    /// # Errors
    ///
    /// [`LocalCheckoutError`] says why the folder can't be used.
    fn local_checkout(&self, path: &str) -> Result<LocalSource, LocalCheckoutError> {
        let _ = path;
        Err(LocalCheckoutError::NotAvailable)
    }

    /// Boots a workspace that is down.
    fn start<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>>;

    /// Shuts a running workspace down.
    fn stop<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>>;

    /// Gives freed disk space back to the host.
    fn reclaim<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>>;

    /// Removes the stopped workspace's sandbox, and with it the root disk (home directory, tool
    /// caches, installed packages); the next start makes a fresh one. The volume is untouched.
    fn reset_root_disk<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>>;

    /// Makes the workspace's root disk `size_mib` big. A root disk only grows, so the size must
    /// be above the current one. A running workspace has the room at once when the runtime can
    /// grow a disk under a running guest, and is otherwise restarted (nothing is lost); a
    /// stopped one has it at its next start. The size is kept: a reset of the root disk makes
    /// the fresh one this big. Refused when the added room is more than the computer has free.
    fn grow_root_disk<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
        size_mib: u32,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>>;

    /// How busy the workspace is now, as its guest reports it. A workspace that is not running
    /// answers [`WorkspaceUsage::stopped`] (its vCPU count and nothing else); a figure the runtime cannot read is `None`.
    fn usage<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<WorkspaceUsage, WorkspaceError>>;

    /// Looks for what deleting the workspace would lose. Works on a running or a stopped
    /// workspace.
    fn delete_check<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<DeleteCheck, WorkspaceError>>;

    /// Deletes a workspace that is stopped. It checks again first: with `fingerprint` it goes
    /// ahead only if the fresh check has exactly that fingerprint (the user saw this report);
    /// without one it goes ahead only if the fresh check is clean. Otherwise
    /// [`WorkspaceError::Conflict`] and nothing is deleted.
    fn delete<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
        fingerprint: Option<&'a str>,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>>;

    /// Renames the workspace. Only the name changes: the id, the volume and the sandbox stay,
    /// so this works on a running workspace and does not restart anything. [`WorkspaceError::Conflict`] when another
    /// workspace already goes by that name (ignoring case), or while this one is being created
    /// or deleted.
    fn rename<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
        name: DisplayName,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>>;

    /// Sets where new terminals land and what the editor opens: a path under the volume, or
    /// `None` for the volume root. The folder need not exist yet. In a running workspace the
    /// login-shell file follows at once and the answer says whether the folder exists; the
    /// editor's server picks the folder at its next start. [`WorkspaceError::Conflict`] while the
    /// workspace is being created or deleted.
    fn set_start_folder<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
        start_folder: Option<StartFolder>,
    ) -> BoxFuture<'a, Result<StartFolderChange, WorkspaceError>>;

    /// Sets the guest user the workspace's sessions, browser editor and clones run as. It takes
    /// effect at the next start: a running guest keeps the user it booted with.
    /// [`WorkspaceError::Conflict`] while the workspace is being created or deleted.
    fn set_session_user<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
        user: SessionUser,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>>;

    /// Opens the workspace in an editor. The workspace must be running.
    fn attach<'a>(
        &'a self,
        workspace: &'a OwnedWorkspace,
        mode: AttachMode,
    ) -> BoxFuture<'a, Result<Attached, WorkspaceError>>;

    /// Runs a shell init `script` once in a throwaway shell in the running workspace and says
    /// whether it parsed and printed nothing. The default does not check: a build with no guest
    /// to run it in.
    fn check_shell_init<'a>(
        &'a self,
        _workspace: &'a OwnedWorkspace,
        _script: &'a str,
    ) -> BoxFuture<'a, Result<ShellInitCheck, WorkspaceError>> {
        Box::pin(async {
            Ok(ShellInitCheck::NotRun(
                "this Puddle has no workspace to run it in".to_owned(),
            ))
        })
    }

    /// The logins Puddle keeps for the workspace, from its own record of them (the credential
    /// store is asked only when there is none yet), so a locked store does not stall the answer.
    ///
    /// # Errors
    /// [`WorkspaceError::NotFound`] for no such workspace, [`WorkspaceError::Unavailable`] when
    /// this Puddle keeps no logins.
    fn kept_logins<'a>(
        &'a self,
        _workspace: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<KeptLogins, WorkspaceError>> {
        Box::pin(async {
            Err(WorkspaceError::Unavailable(
                "this Puddle keeps no logins".to_owned(),
            ))
        })
    }

    /// Forgets the login Puddle kept for `service` (`claude`, `github`) in the workspace: the
    /// real tokens leave the credential store, and a notice that the login is kept but unused
    /// ends with it. The workspace's own copy is only a stand-in and is left alone.
    ///
    /// # Errors
    /// [`WorkspaceError::NotFound`] for no such workspace or no such service,
    /// [`WorkspaceError::Unavailable`] when the credential store refused a deletion (what was
    /// deleted stays deleted; ask again after it answers).
    fn forget_login<'a>(
        &'a self,
        _workspace: &'a OwnedWorkspace,
        _service: &'a str,
    ) -> BoxFuture<'a, Result<(), WorkspaceError>> {
        Box::pin(async {
            Err(WorkspaceError::Unavailable(
                "this Puddle keeps no logins".to_owned(),
            ))
        })
    }

    /// The workspace disks Puddle keeps whose workspace its list does not name, in id order. The
    /// list is read fresh each time, so a disk a workspace has since claimed is not in it. Puddle
    /// cannot tell from outside whether such a disk holds any files.
    ///
    /// # Errors
    /// [`WorkspaceError::Unavailable`] when the runtime cannot list its disks.
    fn orphan_volumes(&self) -> BoxFuture<'_, Result<Vec<WorkspaceId>, WorkspaceError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    /// Adds a list entry for the unclaimed workspace disk `id`, named after the disk. The entry's
    /// repositories are the checkouts on the disk that have a readable remote address (so the
    /// disk has to be read in a short-lived maintenance sandbox); when there is none, `repository`
    /// is the address to use. Nothing is written to the disk, and an entry that already exists is
    /// never replaced. The new workspace is stopped and belongs to `owner`.
    ///
    /// # Errors
    /// [`WorkspaceError::NotFound`] when the disk does not exist,
    /// [`WorkspaceError::Conflict`] when the list already names the workspace or something holds
    /// the disk, [`WorkspaceError::Invalid`] when no address could be read and none was given,
    /// [`WorkspaceError::Unavailable`] when the list cannot be saved.
    fn restore_orphan<'a>(
        &'a self,
        _id: &'a WorkspaceId,
        _owner: UserId,
        _repository: Option<RepoUrl>,
        _git: &'a dyn GitSetup,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>> {
        Box::pin(async {
            Err(WorkspaceError::Unavailable(
                "this Puddle keeps no workspace disks".to_owned(),
            ))
        })
    }

    /// The branch each checkout of the workspace had at the last listing this run made, by
    /// directory. Reads what is kept and lists nothing, so the workspaces list stays cheap; empty
    /// before the first listing.
    fn known_branches(
        &self,
        _workspace: &OwnedWorkspace,
    ) -> std::collections::BTreeMap<String, String> {
        std::collections::BTreeMap::new()
    }

    /// The checkouts under the workspace's volume root, each with the list entry that has its
    /// directory. A running workspace lists them now (calls at the same
    /// moment share one listing); a stopped one answers the last listing this run made, or says
    /// to start it. A listing that cannot be made or read is a [`Checkouts::problem`], not an
    /// error.
    fn checkouts<'a>(
        &'a self,
        _workspace: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<Checkouts, WorkspaceError>> {
        unavailable()
    }

    /// The tools every mise file of the workspace asks for, listed by mise in the guest. A
    /// stopped workspace answers the last listing of this run, or says to start it; a listing
    /// that cannot be made is [`ToolsListing::problem`], not an error.
    fn tools<'a>(
        &'a self,
        _workspace: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<ToolsListing, WorkspaceError>> {
        unavailable()
    }

    /// Sets `_name` to a version in the workspace's root `mise.toml` through mise's own command,
    /// keeping every other line, then installs; answers the listing that follows.
    /// [`WorkspaceError::Conflict`] when the workspace is not running, tools are off for it, or
    /// the file's hash is not `_hash` (changed by hand since the user looked).
    fn set_tool<'a>(
        &'a self,
        _workspace: &'a OwnedWorkspace,
        _name: &'a ToolName,
        _version: &'a ToolVersion,
        _hash: &'a ToolsFileHash,
    ) -> BoxFuture<'a, Result<ToolsListing, WorkspaceError>> {
        unavailable()
    }

    /// Takes `_name` out of the workspace's root `mise.toml`; the rest stays as it was. Errors as
    /// [`WorkspaceService::set_tool`].
    fn remove_tool<'a>(
        &'a self,
        _workspace: &'a OwnedWorkspace,
        _name: &'a ToolName,
        _hash: &'a ToolsFileHash,
    ) -> BoxFuture<'a, Result<ToolsListing, WorkspaceError>> {
        unavailable()
    }

    /// The tools mise knows by name (cached per mise version). [`WorkspaceError::Conflict`] when
    /// the workspace is not running or tools are off for it; a mise that cannot answer is
    /// [`ToolRegistry::problem`].
    fn tool_registry<'a>(
        &'a self,
        _workspace: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<ToolRegistry, WorkspaceError>> {
        unavailable()
    }

    /// The newest versions mise lists for `_name`. Errors as [`WorkspaceService::tool_registry`];
    /// a mise that cannot list them is [`ToolVersions::reason`].
    fn tool_versions<'a>(
        &'a self,
        _workspace: &'a OwnedWorkspace,
        _name: &'a ToolName,
    ) -> BoxFuture<'a, Result<ToolVersions, WorkspaceError>> {
        unavailable()
    }

    /// Starts the install of what the workspace's mise files ask for, in the background (the
    /// retry of a failed one). Errors as [`WorkspaceService::tool_registry`].
    fn install_tools<'a>(
        &'a self,
        _workspace: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<(), WorkspaceError>> {
        unavailable()
    }

    /// Adds a repository to a running workspace's list. A clone is
    /// accepted like any operation: the record returned is busy `cloning`. Managing a checkout
    /// that is already on the volume answers at once with the changed record. `git` sets up the
    /// repository's identity and table row once the request is accepted and before any clone.
    /// [`WorkspaceError::Conflict`] when the workspace is not running or busy, the list is full,
    /// the repository or directory is listed, the directory exists (clone) or is no checkout or
    /// has no usable remote (existing); [`WorkspaceError::NotFound`] for an unknown workspace.
    fn add_repository<'a>(
        &'a self,
        _workspace: &'a OwnedWorkspace,
        _add: AddRepository,
        _git: &'a dyn GitSetup,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>> {
        unavailable()
    }

    /// Clones the list entry `_entry`, whose directory is not on the volume, again. Accepted
    /// like [`WorkspaceService::add_repository`] with a clone.
    fn clone_again<'a>(
        &'a self,
        _workspace: &'a OwnedWorkspace,
        _entry: &'a EntryId,
        _git: &'a dyn GitSetup,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>> {
        unavailable()
    }

    /// Takes an entry off the list and nothing else: the checkout, the
    /// repository table row and the identities stay. [`WorkspaceError::NotFound`] for an unknown
    /// entry; [`WorkspaceError::Conflict`] while the workspace is being created or deleted.
    fn remove_repository<'a>(
        &'a self,
        _workspace: &'a OwnedWorkspace,
        _entry: &'a EntryId,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>> {
        unavailable()
    }

    /// Tells the service that settings changed, so it can apply what takes effect at once (the
    /// SSH endpoint of a running workspace opens or closes with its `direct_ssh` setting).
    /// The default does nothing.
    fn settings_changed(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
}

/// The service when none is wired in: every call says so. The API uses it until the
/// application provides the real one.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoWorkspaces;

pub(super) fn unavailable<T: Send + 'static>() -> BoxFuture<'static, Result<T, WorkspaceError>> {
    Box::pin(async {
        Err(WorkspaceError::Unavailable(
            "workspaces are not available in this build yet".into(),
        ))
    })
}

impl WorkspaceService for NoWorkspaces {
    fn list(&self, _: UserId) -> BoxFuture<'_, Result<Vec<WorkspaceRecord>, WorkspaceError>> {
        unavailable()
    }
    fn list_every_user(
        &self,
        _: &AllUsers,
    ) -> BoxFuture<'_, Result<Vec<WorkspaceRecord>, WorkspaceError>> {
        unavailable()
    }
    fn names(&self) -> Vec<(WorkspaceId, String)> {
        Vec::new()
    }
    fn get<'a>(
        &'a self,
        _: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>> {
        unavailable()
    }
    fn create<'a>(
        &'a self,
        _: NewWorkspace,
        _: &'a dyn GitSetup,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>> {
        unavailable()
    }
    fn start<'a>(
        &'a self,
        _: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>> {
        unavailable()
    }
    fn stop<'a>(
        &'a self,
        _: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>> {
        unavailable()
    }
    fn reclaim<'a>(
        &'a self,
        _: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>> {
        unavailable()
    }
    fn reset_root_disk<'a>(
        &'a self,
        _: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>> {
        unavailable()
    }
    fn grow_root_disk<'a>(
        &'a self,
        _: &'a OwnedWorkspace,
        _: u32,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>> {
        unavailable()
    }
    fn usage<'a>(
        &'a self,
        _: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<WorkspaceUsage, WorkspaceError>> {
        unavailable()
    }
    fn delete_check<'a>(
        &'a self,
        _: &'a OwnedWorkspace,
    ) -> BoxFuture<'a, Result<DeleteCheck, WorkspaceError>> {
        unavailable()
    }
    fn delete<'a>(
        &'a self,
        _: &'a OwnedWorkspace,
        _: Option<&'a str>,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>> {
        unavailable()
    }
    fn rename<'a>(
        &'a self,
        _: &'a OwnedWorkspace,
        _: DisplayName,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>> {
        unavailable()
    }
    fn set_start_folder<'a>(
        &'a self,
        _: &'a OwnedWorkspace,
        _: Option<StartFolder>,
    ) -> BoxFuture<'a, Result<StartFolderChange, WorkspaceError>> {
        unavailable()
    }
    fn set_session_user<'a>(
        &'a self,
        _: &'a OwnedWorkspace,
        _: SessionUser,
    ) -> BoxFuture<'a, Result<WorkspaceRecord, WorkspaceError>> {
        unavailable()
    }
    fn attach<'a>(
        &'a self,
        _: &'a OwnedWorkspace,
        _: AttachMode,
    ) -> BoxFuture<'a, Result<Attached, WorkspaceError>> {
        unavailable()
    }
}
