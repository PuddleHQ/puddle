// SPDX-License-Identifier: AGPL-3.0-or-later
//! What every sandbox is built from: Puddle's boot files, the egress route and the guest's proxy
//! and trust configuration.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use puddle_agent_proto::editor::{EditorServer, MicrosoftOptions, ServerKind};
use puddle_boot::{
    BootHook, BootPlan, GitIdentity, with_boot_mounts, with_code_server_mount, write_assets,
};
use puddle_ca::{CaCertificate, TrustBundle};
use puddle_certs::devcert::GuestDevCert;
use puddle_certs::{CorporateRoots, GuestTrust};
use puddle_compute::{DiskSize, FileMount, ImageConfig, OwnedDisk, SandboxSpec, VsockRoute};
use puddle_guest_env::{
    MiseSettings, ProxySettings, guest_proxy_config, mise_config, ssh_known_hosts_file,
};
use puddle_ipc::{IpcError, IpcRoot};
use puddle_proxy::{Proxy, Route};
use puddle_services::workspaces::StartFolder;
use puddle_settings::MiseMode;
use puddle_store::Store;
use puddle_types::{
    GuestEnv, GuestFile, GuestPath, ImageRef, MemoryMib, SessionUser, WorkspaceId, guest_path,
};
use puddle_workspace::Layout;

use crate::dev_cert::GuestCertSource;
use crate::git_hosts::{Authors, SshListing};
use crate::shell_init::{self, Copies};
use crate::{GuestSettings, HostError};

/// Why a sandbox's boot inputs could not be made. The messages are for the user.
#[derive(Debug, thiserror::Error)]
pub(crate) enum BootInputError {
    /// The egress route's endpoint could not be opened.
    #[error(transparent)]
    Route(#[from] IpcError),
    /// The workspace's stable route is not available (another process holds the name).
    #[error(
        "the route of workspace {workspace} is not available ({source}); starting it with another \
         route would make its sandbox again and drop what was installed outside its volume, so it \
         is not started: close what holds the name (another Puddle, or a program using the same \
         endpoint) and start it again"
    )]
    RouteUnavailable {
        /// The workspace.
        workspace: WorkspaceId,
        /// Why the endpoint could not be bound.
        #[source]
        source: IpcError,
    },
    /// The session user's home is not a guest path.
    #[error(transparent)]
    Home(#[from] puddle_types::ValidationError),
    /// A guest file could not be rendered.
    #[error(transparent)]
    GuestFiles(#[from] puddle_guest_env::ConfigError),
    /// The boot plan is refused.
    #[error(transparent)]
    Plan(#[from] puddle_boot::PlanError),
    /// The workspace's folders could not be worked out.
    #[error(transparent)]
    Layout(#[from] puddle_workspace::WorkspaceError),
}

/// The guest vsock port the agent connects to; the route of every sandbox listens behind it.
pub(crate) const AGENT_ROUTE_PORT: u32 = 5000;

/// Folder below the guest-share root that holds the files every sandbox mounts.
const ASSET_DIR: &str = "puddle";

/// The folder below a workspace's `.puddle` that holds the editor server's user data and
/// extensions.
const EDITOR_DATA_DIR: &str = "code-server";

/// The same for Microsoft's server, which keeps its own data, its extensions and its downloaded
/// builds there (never mixed with code-server's).
const MICROSOFT_DATA_DIR: &str = "vscode-server";

/// Folder below the guest-share root with one folder per workspace for its shell init.
const SHELL_INIT_DIR: &str = "shell-init";

/// Where Docker keeps its data in the guest.
const DOCKER_DATA_DIR: &str = "/var/lib/docker";

/// How big Docker's own disk is. The file behind it is sparse, so the host only spends what the
/// guest writes; the ceiling is what Docker can fill before it reports a full disk.
const DOCKER_DISK_SIZE: DiskSize = DiskSize::gib(20);

/// How big a new workspace's root disk is. The image file is sparse (NTFS sparse flag on Windows,
/// holes on Linux), so a fresh disk costs about what a 4 GiB one did and the host spends more only
/// as the guest writes; the size is the ceiling for packages, tool caches and `/home`. A workspace
/// made before this size existed keeps the 4 GiB it was made with.
const WORKSPACE_ROOT_DISK_SIZE: DiskSize = DiskSize::gib(16);

/// The root disk a workspace's sandbox is made with: the default, or the size the user grew it to
/// when that is more, so a reset or a made-again sandbox keeps what was grown.
pub(crate) fn root_disk_size(grown_mib: Option<u32>) -> DiskSize {
    grown_mib.map_or(WORKSPACE_ROOT_DISK_SIZE, |mib| {
        WORKSPACE_ROOT_DISK_SIZE.max(DiskSize::mib(mib))
    })
}

/// The disk Docker's data lives on: one per sandbox, deleted with it.
fn docker_disk() -> OwnedDisk {
    OwnedDisk {
        guest: guest_path!(DOCKER_DATA_DIR),
        size: DOCKER_DISK_SIZE,
    }
}

/// The stable endpoint of `workspace`, or why it cannot be had.
fn stable_listener(
    ipc: &IpcRoot,
    workspace: &WorkspaceId,
) -> Result<puddle_ipc::Listener, BootInputError> {
    ipc.listen_named(workspace.as_str())
        .map_err(|source| BootInputError::RouteUnavailable {
            workspace: workspace.clone(),
            source,
        })
}

/// The pieces shared by every sandbox of this host.
pub(crate) struct BootKit {
    proxy: Arc<Proxy>,
    ipc: IpcRoot,
    hook: BootHook,
    assets: Vec<FileMount>,
    agent: PathBuf,
    /// The code-server release as the guests mount it (inside the guest share), when bundled.
    code_server: Option<CodeServer>,
    roots: CorporateRoots,
    git: Option<GitIdentity>,
    shell_init: Copies,
    dev_cert: Option<Arc<dyn GuestCertSource>>,
}

/// Where the agent listens for the guest's SSH clients when the workspace uses the user's SSH
/// agent for a host.
const GUEST_SSH_AGENT_SOCKET: &str = "/run/puddle/ssh-agent.sock";

/// How long a start waits for the development certificate: the system's one-time confirmation
/// may be open on the user's desktop. After that the workspace starts without it (and gets it at
/// its next start).
const DEV_CERT_WAIT: std::time::Duration = std::time::Duration::from_secs(120);

/// What differs from one sandbox to the next, besides the image: the CA the sandbox's guest
/// trusts, who commits, and the user's own variables.
pub(crate) struct GuestInputs<'a> {
    /// This start's CA certificate (public), added to the guest's trust bundle.
    pub(crate) ca: &'a CaCertificate,
    /// The commit authors: the fallback and the rules by remote.
    pub(crate) authors: &'a Authors,
    /// This start's SSH host keys and the names they are listed under, when Git over SSH is on.
    pub(crate) ssh: Option<&'a SshListing>,
    /// The user's variables for this workspace, a secret as its stand-in. They sit under Puddle's
    /// own (the proxy and trust variables win), except that a `JAVA_TOOL_OPTIONS`, `MAVEN_ARGS`,
    /// `GRADLE_USER_HOME` or `DOCKER_CONFIG` of the user's is kept and Puddle's setting is added to
    /// it, as it is to the image's.
    pub(crate) env: &'a GuestEnv,
    /// The browser editor's server for this workspace, when the host bundles one.
    pub(crate) editor: Option<&'a EditorServer>,
    /// The development certificate and its key, when the host has one for this start.
    pub(crate) dev_cert: Option<&'a GuestDevCert>,
    /// The volume's mount point.
    pub(crate) root: &'a GuestPath,
    /// Where login shells land; `None` is the volume root.
    pub(crate) start_folder: Option<&'a StartFolder>,
    /// The editor defaults (theme, font size, extensions, key bindings) the agent merges into the
    /// editor's settings, when any is set.
    pub(crate) editor_defaults: Option<&'a GuestFile>,
    /// The guest user sessions run as: the boot hook adds it, and per-user settings go to its
    /// home.
    pub(crate) session_user: SessionUser,
    /// Whether the guest gets its SSH agent socket, which carries each client to the user's agent
    /// on the host (for the hosts the workspace has it on for).
    pub(crate) ssh_agent: bool,
    /// The managed mise layer, when it is on for this workspace.
    pub(crate) mise: Option<&'a MiseLayer>,
    /// The boot step that binds the volume at its mount point in a sandbox an older Puddle made
    /// with the volume elsewhere; it runs before every other step.
    pub(crate) older_mount: Option<&'a GuestFile>,
    /// The workspace's name, which an interactive bash prompt shows instead of the guest's host
    /// name (the id).
    pub(crate) label: &'a str,
}

/// Where the managed mise layer lives in one workspace and what it may trust.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MiseLayer {
    /// `/workspace/.puddle/mise`.
    pub(crate) dir: GuestPath,
    /// The workspace's volume when the repository's own code is trusted (`repo_code`).
    pub(crate) trusted: Option<GuestPath>,
}

impl MiseLayer {
    /// The layer for `mode`; `None` while the layer is off.
    pub(crate) fn of(mode: MiseMode) -> Result<Option<Self>, BootInputError> {
        let MiseMode::On { trust } = mode else {
            return Ok(None);
        };
        let layout = Layout::new()?;
        Ok(Some(Self {
            dir: layout.mise_dir()?,
            trusted: trust.then(|| layout.mount().clone()),
        }))
    }
}

impl BootKit {
    /// Writes the boot files and a copy of the agent below `guest_share` (the only place msb
    /// mounts from) and gathers the rest.
    pub(crate) fn new(
        guest_share: &Path,
        guest: &GuestSettings,
        proxy: Arc<Proxy>,
        roots: &CorporateRoots,
        store: Arc<Store>,
        state_dir: &Path,
    ) -> Result<Self, HostError> {
        let io = |what: &str, e: std::io::Error| HostError::GuestFiles(format!("{what}: {e}"));
        if !guest.agent_binary.is_file() {
            return Err(HostError::AgentMissing {
                path: guest.agent_binary.clone(),
            });
        }
        let dir = guest_share.join(ASSET_DIR);
        let assets = write_assets(&dir).map_err(|e| io("write the boot files", e))?;
        let agent = dir.join("puddle-agent");
        // Copy beside the target and rename over it, so a sandbox booting from the old file
        // never sees half of the new one.
        let partial = dir.join("puddle-agent.partial");
        std::fs::copy(&guest.agent_binary, &partial).map_err(|e| io("copy the agent", e))?;
        std::fs::rename(&partial, &agent).map_err(|e| io("install the agent", e))?;
        let code_server = guest
            .code_server
            .as_deref()
            .map(|release| CodeServer::begin(release, &dir))
            .transpose()
            .map_err(|e| HostError::GuestFiles(format!("install code-server: {e}")))?;
        // Stable routes keep every sandbox across a restart of this process. Without them the
        // routes would be random and a restart would rebuild every sandbox and drop its root
        // disk, so Puddle does not start (the error names the folder or file to look at).
        let ipc = IpcRoot::stable(state_dir).map_err(|e| {
            let cause =
                std::error::Error::source(&e).map_or_else(String::new, |c| format!(": {c}"));
            HostError::GuestFiles(format!("no stable sandbox routes: {e}{cause}"))
        })?;
        Ok(Self {
            proxy,
            ipc,
            hook: BootHook::new().with_timeout(guest.boot_timeout),
            assets,
            agent,
            code_server,
            roots: roots.clone(),
            git: guest.git_identity.clone(),
            shell_init: Copies::new(guest_share.join(SHELL_INIT_DIR), store),
            dev_cert: None,
        })
    }

    /// The folders that carry each workspace's shell init to its guest.
    pub(crate) fn shell_init(&self) -> &Copies {
        &self.shell_init
    }

    /// The same kit whose sandboxes are given the development certificate `source` makes.
    pub(crate) fn with_dev_cert(mut self, source: Arc<dyn GuestCertSource>) -> Self {
        self.dev_cert = Some(source);
        self
    }

    /// The development certificate for a start, read now so a renewed one reaches the guest at
    /// its next boot. `None` without a source, when it cannot be made (logged) or when the
    /// system's confirmation stays unanswered for [`DEV_CERT_WAIT`].
    pub(crate) async fn dev_cert(&self) -> Option<GuestDevCert> {
        crate::dev_cert::certificate_within(self.dev_cert.clone()?, DEV_CERT_WAIT).await
    }

    pub(crate) fn hook(&self) -> &BootHook {
        &self.hook
    }

    /// Starts the egress route of `workspace`: an owner-only endpoint served by the shared proxy,
    /// the same one at every run of Puddle, so a sandbox made by an earlier run finds its route
    /// where its spec says. A name that cannot be had (taken by another process) is an error: a
    /// random endpoint would make the sandbox again and drop its root disk (installed tools, home
    /// folder), so the start is refused instead. It lives as long as the returned [`Route`].
    pub(crate) fn route(&self, workspace: &WorkspaceId) -> Result<Route, BootInputError> {
        let listener = stable_listener(&self.ipc, workspace)?;
        Ok(self.proxy.serve_route(listener, workspace.clone()))
    }

    /// Whether a sandbox made with `routes` starts with `route`: its agent route is this endpoint.
    pub(crate) fn serves(routes: &[VsockRoute], route: &Route) -> bool {
        routes
            .iter()
            .any(|r| r.guest_port == AGENT_ROUTE_PORT && r.host == route.endpoint().path())
    }

    /// The boot plan and the environment for a sandbox of `image`. The same inputs give the same
    /// plan, so running it again in the running guest changes only what `guest` changed.
    pub(crate) fn plan(
        &self,
        image: &ImageConfig,
        guest: &GuestInputs<'_>,
    ) -> Result<(BootPlan, GuestEnv), BootInputError> {
        // The user's variables count as the image's here, so the few that Puddle adds to (not
        // replaces) keep the user's value and the files that follow `GRADLE_USER_HOME` and
        // `DOCKER_CONFIG` land where the user pointed them.
        let mut image_env = image.env.clone();
        image_env.extend(guest.env.iter().map(|(k, v)| (k.to_owned(), v.to_owned())));
        let user = guest.session_user;
        let ssh_agent = guest
            .ssh_agent
            .then(|| GuestPath::new(GUEST_SSH_AGENT_SOCKET))
            .transpose()?;
        let settings = ProxySettings {
            home: GuestPath::new(user.home())?,
            ssh_agent: ssh_agent.clone(),
            ..ProxySettings::default()
        };
        let proxy = guest_proxy_config(&settings, &image_env)?;
        let mut trust =
            GuestTrust::new(&self.roots, &TrustBundle::new().with(guest.ca.clone())).for_user(user);
        if let Some(dev) = guest.dev_cert {
            trust = trust.with_dev_cert(dev.clone());
        }
        let mut env = guest.env.clone();
        env.extend(&proxy.env);
        env.extend(&trust.env());
        let mise = guest
            .mise
            .map(|layer| {
                mise_config(&MiseSettings {
                    dir: layer.dir.clone(),
                    ceiling: GuestPath::new("/")?,
                    trusted: layer.trusted.clone(),
                    image_path: image_env
                        .iter()
                        .rev()
                        .find(|(name, _)| name == "PATH")
                        .map(|(_, value)| value.clone()),
                })
                .map_err(BootInputError::from)
            })
            .transpose()?;
        if let Some(mise) = &mise {
            env.extend(&mise.env);
        }
        let mut builder = BootPlan::builder(image)
            .session_user(user)
            .env(&env)
            .files(proxy.files)
            .files(trust.guest_files())
            .files(mise.map(|m| m.files).unwrap_or_default())
            .file(shell_init::loader())
            .file(puddle_boot::prompt_name_file(guest.label))
            .file(puddle_boot::start_folder_file(
                guest.root,
                &crate::editor_file::start_path(guest.root, guest.start_folder),
            ));
        if let Some(step) = guest.older_mount {
            builder = builder.file(step.clone()).step(step.path().clone());
        }
        if let Some(file) = guest.editor_defaults {
            builder = builder.file(file.clone());
        }
        if let Some(lines) = guest.ssh.and_then(SshListing::lines) {
            builder = builder.file(ssh_known_hosts_file(&lines)?);
        }
        for step in trust.boot_steps() {
            builder = builder.step(step);
        }
        // The first identity's author, else the one the host was configured with.
        if let Some(author) = guest.authors.fallback.as_ref().or(self.git.as_ref()) {
            builder = builder.git_identity(author.clone());
        }
        for rule in &guest.authors.rules {
            builder = builder.git_author_rule(rule.clone());
        }
        if let Some(editor) = guest.editor {
            for (name, value) in editor.env() {
                builder = builder.agent_env(name, value);
            }
        }
        if let Some(socket) = &ssh_agent {
            builder = builder
                .agent_env("PUDDLE_AGENT_SSH_AGENT", socket.as_str())
                .agent_env("PUDDLE_AGENT_SSH_AGENT_USER", user.name());
        }
        let plan = builder.build()?;
        Ok((plan, env))
    }

    /// The spec of a new sandbox: image, memory, environment, the route, Puddle's mounts and the
    /// disk of its own that Docker's data lives on, so the layers never sit on the guest's overlay
    /// root nor on the workspace volume.
    pub(crate) fn spec(
        &self,
        name: &WorkspaceId,
        image: ImageRef,
        memory: MemoryMib,
        env: &GuestEnv,
        route: &Route,
    ) -> SandboxSpec {
        let spec = SandboxSpec::new(name.sandbox_name(), image)
            .with_memory(memory)
            .with_env(env)
            .with_route(VsockRoute::new(AGENT_ROUTE_PORT, route.endpoint().path()))
            .with_owned_disk(docker_disk());
        let spec = with_boot_mounts(spec, self.assets.clone(), Some(&self.agent));
        match &self.code_server {
            Some(release) => with_code_server_mount(spec, &release.path),
            None => spec,
        }
    }

    /// Waits until the code-server release is in place for the guests to mount (at once when
    /// this host bundles none or the folder was complete). A sandbox's spec names the folder, so
    /// a start waits here before it makes one; the host itself does not wait, because the copy
    /// can take minutes on a slow disk and the API has to be up before that.
    pub(crate) async fn code_server_ready(&self) -> Result<(), HostError> {
        match &self.code_server {
            Some(server) => server.ready().await,
            None => Ok(()),
        }
    }

    /// Whether a start would wait for the code-server folder now: its unpack or copy is still
    /// running.
    pub(crate) fn code_server_preparing(&self) -> bool {
        self.code_server.as_ref().is_some_and(CodeServer::preparing)
    }

    /// How the browser editor's server `kind` runs: its data on the volume, the
    /// volume as the folder it opens. `None` for
    /// code-server when this host bundles none; Microsoft's server needs nothing bundled (the
    /// guest downloads it).
    pub(crate) fn editor(
        &self,
        grace_secs: u32,
        kind: ServerKind,
    ) -> Result<Option<EditorServer>, BootInputError> {
        if self.code_server.is_none() && kind == ServerKind::CodeServer {
            return Ok(None);
        }
        let layout = Layout::new()?;
        let data = layout.puddle_dir()?;
        let mount = layout.mount().to_string();
        let server = match kind {
            ServerKind::CodeServer => {
                EditorServer::new(format!("{data}/{EDITOR_DATA_DIR}"), mount, grace_secs)
            }
            ServerKind::Microsoft {
                telemetry,
                auto_update,
            } => EditorServer::microsoft(
                format!("{data}/{MICROSOFT_DATA_DIR}"),
                mount,
                grace_secs,
                MicrosoftOptions {
                    telemetry,
                    auto_update,
                },
            ),
        };
        Ok(Some(server))
    }

    pub(crate) fn ipc(&self) -> &IpcRoot {
        &self.ipc
    }
}

/// The folder below the guest share that holds the code-server release the guests mount. It has
/// one name for every release: a sandbox keeps the mount source it was made with, so a name that
/// changed with the version would make every sandbox of an earlier run unstartable after an
/// update (and a restart that keeps sandboxes would have to make them again).
const CODE_SERVER_DIR: &str = "code-server";

/// Puts the code-server release at `release` in [`CODE_SERVER_DIR`] below `dir` (inside the guest
/// share, the only place msb mounts from) and returns where. A folder that is complete for this
/// release is reused; another release replaces it in place, which is safe because this runs when
/// the host starts, before any sandbox of this run exists (one host runs per data folder, and the
/// sandboxes of an earlier run are stopped). An installed release is one archive, which is
/// unpacked; a development run's release is a folder, whose files are hard-linked where the
/// folders share a disk, else copied.
#[cfg(test)]
fn install_code_server(release: &Path, dir: &Path) -> std::io::Result<PathBuf> {
    let (target, copy) = begin_code_server_install(release, dir)?;
    if let Some(copy) = copy {
        copy.run()?;
    }
    Ok(target)
}

/// The cheap half of [`install_code_server`]: the release's version is checked, the old layout
/// goes, and the answer is where the release will be and the copy that still has to run (none
/// when the folder is complete for this release).
fn begin_code_server_install(
    release: &Path,
    dir: &Path,
) -> std::io::Result<(PathBuf, Option<CodeServerCopy>)> {
    let manifest = std::fs::read_to_string(release.join("code-server.json"))?;
    let parsed = serde_json::from_str::<serde_json::Value>(&manifest).ok();
    parsed
        .as_ref()
        .and_then(|m| m.get("version")?.as_str().map(ToOwned::to_owned))
        .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit() || b == b'.'))
        .ok_or_else(|| {
            std::io::Error::other(format!(
                "{} has no usable version",
                release.join("code-server.json").display()
            ))
        })?;
    let archive = parsed
        .as_ref()
        .map(code_server_archive::Archive::of)
        .transpose()?
        .flatten();
    let target = dir.join(CODE_SERVER_DIR);
    remove_legacy_releases(dir);
    // The marker holds the manifest, and the manifest the archive's SHA-256: an unchanged archive
    // finds its folder complete.
    let done = target.join(INSTALLED_MARKER);
    if std::fs::read_to_string(&done).is_ok_and(|installed| installed == manifest) {
        return Ok((target, None));
    }
    let copy = CodeServerCopy {
        release: release.to_path_buf(),
        archive,
        partial: dir.join(format!("{CODE_SERVER_DIR}.partial")),
        target: target.clone(),
        manifest,
    };
    Ok((target, Some(copy)))
}

/// The slow half of the install: the release's files into the guest share.
struct CodeServerCopy {
    release: PathBuf,
    /// The archive to unpack; `None` for a release that is a plain folder.
    archive: Option<code_server_archive::Archive>,
    partial: PathBuf,
    target: PathBuf,
    manifest: String,
}

impl CodeServerCopy {
    fn run(self) -> std::io::Result<()> {
        self.run_with(&puddle_fs::free_bytes)
    }

    /// [`Self::run`] with the drive's free space read by `free`. A folder left half done by an
    /// earlier run (power lost, Puddle killed) is removed first, and so is this run's on a
    /// failure: the next start begins again.
    fn run_with(self, free: &dyn Fn(&Path) -> std::io::Result<u64>) -> std::io::Result<()> {
        if self.partial.exists() {
            std::fs::remove_dir_all(&self.partial)?;
        }
        tracing::info!(from = %self.release.display(), to = %self.target.display(), "installing code-server for the guests");
        let started = std::time::Instant::now();
        let filled = self.fill_partial(free);
        if let Err(e) = filled {
            if let Err(left) = std::fs::remove_dir_all(&self.partial)
                && left.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!(path = %self.partial.display(), error = %left, "the half-installed code-server folder could not be removed; the next start removes it");
            }
            return Err(e);
        }
        std::fs::write(self.partial.join(INSTALLED_MARKER), &self.manifest)?;
        if self.target.exists() {
            std::fs::remove_dir_all(&self.target)?;
        }
        std::fs::rename(&self.partial, &self.target)?;
        tracing::info!(
            elapsed_ms = started.elapsed().as_millis(),
            unpacked = self.archive.is_some(),
            "code-server installed for the guests"
        );
        Ok(())
    }

    fn fill_partial(&self, free: &dyn Fn(&Path) -> std::io::Result<u64>) -> std::io::Result<()> {
        let Some(archive) = &self.archive else {
            return link_or_copy_tree(&self.release, &self.partial, &|from, to| {
                std::fs::hard_link(from, to)
            });
        };
        let share = self.partial.parent().unwrap_or(&self.partial);
        if code_server_archive::check_room(share, archive, free(share)?).is_err()
            && self.target.exists()
        {
            // The folder of the release this one replaces goes anyway; its space counts.
            std::fs::remove_dir_all(&self.target)?;
        }
        code_server_archive::check_room(share, archive, free(share)?)?;
        code_server_archive::unpack(&self.release.join(&archive.file), archive, &self.partial)
    }
}

/// The code-server release as the guests mount it, and whether its copy has finished.
struct CodeServer {
    path: PathBuf,
    /// `None` when the folder was complete at the start.
    installing: Option<Arc<Install>>,
}

/// How a copy ended; the error is shared because every waiting start reports it.
type Outcome = Result<(), Arc<std::io::Error>>;

/// The outcome of a copy running on its own thread; reading it blocks until the copy ended.
#[derive(Default)]
struct Install {
    outcome: std::sync::OnceLock<Outcome>,
}

impl Install {
    fn finish(&self, outcome: Outcome) {
        // Each copy ends once, so the cell is empty here.
        let _ = self.outcome.set(outcome);
    }

    fn wait(&self) -> Outcome {
        self.outcome.wait().clone()
    }

    fn outcome(&self) -> Option<Outcome> {
        self.outcome.get().cloned()
    }
}

impl CodeServer {
    /// Checks the release and starts its copy on a thread of its own, so the host does not
    /// wait for it.
    fn begin(release: &Path, dir: &Path) -> std::io::Result<Self> {
        let (path, copy) = begin_code_server_install(release, dir)?;
        let installing = copy.map(|copy| {
            let install = Arc::new(Install::default());
            let ended = install.clone();
            let spawned = std::thread::Builder::new()
                .name("code-server-install".into())
                .spawn({
                    let ended = ended.clone();
                    move || {
                        let outcome = copy.run().map_err(Arc::new);
                        if let Err(reason) = &outcome {
                            tracing::error!(%reason, "code-server could not be installed for the guests");
                        }
                        ended.finish(outcome);
                    }
                });
            if let Err(e) = spawned {
                ended.finish(Err(Arc::new(e)));
            }
            install
        });
        Ok(Self { path, installing })
    }

    /// Whether its unpack or copy is still running.
    fn preparing(&self) -> bool {
        self.installing
            .as_ref()
            .is_some_and(|install| install.outcome().is_none())
    }

    async fn ready(&self) -> Result<(), HostError> {
        let Some(install) = &self.installing else {
            return Ok(());
        };
        let outcome = if let Some(done) = install.outcome() {
            done
        } else {
            let install = install.clone();
            tokio::task::spawn_blocking(move || install.wait())
                .await
                .unwrap_or_else(|e| Err(Arc::new(std::io::Error::other(e))))
        };
        outcome.map_err(|e| HostError::GuestFiles(format!("install code-server: {e}")))
    }
}

/// Removes what earlier versions of Puddle left below `dir`: the `code-server-<version>` folders
/// (a sandbox of that time is made again at its next start, since its route is not a stable one
/// either). Failing to remove one only leaves it for the next start.
fn remove_legacy_releases(dir: &Path) {
    let legacy: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("code-server-"))
        .map(|e| e.path())
        .collect();
    for path in legacy {
        let gone = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        if let Err(err) = gone {
            tracing::warn!(path = %path.display(), %err, "an old code-server release could not be removed");
        }
    }
}

/// Written last: a folder with it is complete.
const INSTALLED_MARKER: &str = ".puddle-installed";

fn link_or_copy_tree(
    from: &Path,
    to: &Path,
    link: &dyn Fn(&Path, &Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let (src, dst) = (entry.path(), to.join(entry.file_name()));
        if entry.file_type()?.is_dir() {
            link_or_copy_tree(&src, &dst, link)?;
        } else if link(&src, &dst).is_err() {
            std::fs::copy(&src, &dst)?;
        }
    }
    Ok(())
}

mod code_server_archive;

#[cfg(test)]
mod tests;
