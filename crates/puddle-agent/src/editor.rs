// SPDX-License-Identifier: AGPL-3.0-or-later
//! The browser editor's server: the agent starts code-server on the guest's loopback and keeps it
//! running for as long as the agent runs.
//!
//! The host mounts the release read-only (`/puddle/code-server`) and tells the agent where
//! (`puddle_agent_proto::editor`). The agent
//!
//! - keeps the server's user data and extensions below the data folder, on the workspace volume,
//!   so they outlive a rebuilt sandbox;
//! - makes a random password for the sandbox's boot, writes it to an owner-only file in `/run` (the
//!   host reads it to sign a window in) and hands it to the server in its environment, never on its
//!   command line. A restarted server, or a restarted agent, keeps the password while the file
//!   holds one of this boot, so a window signed in stays signed in; a rebooted sandbox gets a new
//!   one (the guest's `/run` is on its disk, so a file beside the password names its boot);
//! - passes the reconnection grace on, and turns off the server's telemetry and update check
//!   (the release is replaced only with a Puddle release);
//! - starts it again when it exits, waiting longer after each quick exit. A server that an earlier
//!   agent left running (the agent was killed; the server outlives it) is left alone: the agent
//!   waits until the port is free instead of starting a second one that cannot bind.
//!
//! With the host's request for Microsoft's server ([`ServerKind::Microsoft`]) it runs that
//! instead, after downloading it ([`crate::microsoft`]); the restart rules, the password file (there
//! the server's connection token) and the port are the same.
//!
//! Microsoft's server is also kept up to date ([`Control`]): the agent looks for a newer build at
//! start and daily, downloads and verifies it beside the running one, and starts it only when the
//! host says no window is connected ([`Control::switch`]). The previous build is kept until the new
//! one has accepted a connection; a new build that exits first is dropped for it.
//!
//! The server runs without the `VSCODE_*` variables of the agent's environment: with
//! `VSCODE_IPC_HOOK_CLI` set, code-server hands its command line to the editor that variable
//! names instead of serving.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use puddle_agent_proto::editor::{EditorServer, NEEDS_GLIBC, ServerKind};
use puddle_agent_proto::{AgentMessage, EditorProblemKind};
use tokio::process::Command;
use tokio::sync::{mpsc, watch};

use crate::account::Account;
use crate::download::{Downloader, Fetch};
use crate::microsoft;

pub use control::{Control, UpdateTimes};
pub use password::{BOOT_ID_FILE, new_password, write_password};
use password::{boot_password, write_private};

/// Where the server's user data lives, below [`EditorServer::data`].
const USER_DATA: &str = "user-data";
/// Where its extensions live, below [`EditorServer::data`].
const EXTENSIONS: &str = "extensions";
/// Its configuration file name, below [`EditorServer::data`] (it would default to `~/.config`).
const CONFIG: &str = "config.yaml";

/// A server that ran this long counts as healthy: the wait before a restart starts over.
const HEALTHY: Duration = Duration::from_secs(30);
/// How often the port of a server left by an earlier agent is looked at.
const PORT_POLL: Duration = Duration::from_secs(2);

/// How long [`has_a_peer`] waits for a connect attempt to settle.
const SETTLE: Duration = Duration::from_secs(1);
/// The longest wait between two starts.
const MAX_WAIT: Duration = Duration::from_secs(30);
/// The wait after the first refused download of Microsoft's server; each further one doubles it.
const REFUSED_WAIT: Duration = Duration::from_mins(1);
/// The longest wait between two downloads of a build that was refused.
const MAX_REFUSED_WAIT: Duration = Duration::from_hours(1);

/// How many tries in a row that fail on something other than a refusal (the network is down)
/// pass before the user is told.
const TRIES_BEFORE_REPORT: u32 = 5;

/// How long a server gets to end after `TERM` before it is killed.
const STOP_GRACE: Duration = Duration::from_secs(10);

/// The editor server's settings and the file its password goes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorConfig {
    /// How to run it.
    pub server: EditorServer,
    /// Where the password is written.
    pub password_file: PathBuf,
    /// The kernel's id of this boot ([`BOOT_ID_FILE`]). A password is kept only in the boot it was
    /// made in: the guest's `/run` is on its disk, so a file there outlives a stop and start.
    pub boot_id: PathBuf,
    /// The guest's root folder, where its loaders are looked for ([`unsupported_image`]).
    pub root: PathBuf,
}

/// Most of the multi-root file that is read to see whether it lists a folder.
const WORKSPACE_FILE_PEEK: u64 = 1 << 20;

/// Whether `file` is a multi-root file that lists at least one folder. A safety net, not a parser
/// (the file is JSON with comments the user may have edited): it asks for the `folders` key and a
/// `path` entry anywhere, so a settings-only file, which the host leaves behind when it takes its
/// folders out, does not open an empty window. It cannot see a `path` that belongs to another key.
fn lists_a_folder(file: &Path) -> bool {
    use std::io::Read as _;
    let mut text = String::new();
    let read = std::fs::File::open(file)
        .and_then(|f| f.take(WORKSPACE_FILE_PEEK).read_to_string(&mut text));
    read.is_ok() && text.contains("\"folders\"") && text.contains("\"path\"")
}

/// What the server opens, looked at each time it starts: the multi-root file when there is one
/// that lists a folder, else the folder.
#[must_use]
pub fn target(server: &EditorServer) -> OsString {
    match &server.workspace_file {
        Some(file) if lists_a_folder(Path::new(file)) => OsString::from(file),
        _ => OsString::from(&server.folder),
    }
}

/// The command line of the server (without the program): the release's own flags, the target last.
#[must_use]
pub fn arguments(server: &EditorServer) -> Vec<OsString> {
    let data = Path::new(&server.data);
    let mut args: Vec<OsString> = vec![
        "--bind-addr".into(),
        format!("127.0.0.1:{}", server.port).into(),
        "--auth".into(),
        "password".into(),
        "--user-data-dir".into(),
        data.join(USER_DATA).into(),
        "--extensions-dir".into(),
        data.join(EXTENSIONS).into(),
        "--config".into(),
        data.join(CONFIG).into(),
        "--reconnection-grace-time".into(),
        server.grace_secs.to_string().into(),
        "--disable-telemetry".into(),
        "--disable-update-check".into(),
        // code-server sends a window opened without a folder to the one its last window showed,
        // over the target below; Puddle's target (the start folder or the multi-root file) wins.
        "--ignore-last-opened".into(),
        // The sandbox is the boundary, so the folder it opens is trusted: no "Trust Folder"
        // prompt, and the terminal's shell starts at once. Only this server gets the flag; a
        // desktop editor attached over SSH keeps its own prompt.
        "--disable-workspace-trust".into(),
    ];
    args.push(target(server));
    args
}

/// Whether the server must not inherit the variable `name`: editor hand-over variables, our own
/// settings, and `PORT` (which code-server reads in place of its bind address).
fn withheld(name: &str) -> bool {
    name.starts_with("VSCODE_") || name.starts_with("PUDDLE_AGENT_") || name == "PORT"
}

/// Why the server could not be made ready.
enum NotReady {
    /// A download was fetched and refused (usually a wrong hash, or an archive that is not
    /// unpacked): the build is as wrong the next time, so the retry waits [`wait_after_refusal`].
    Refused {
        /// The error, for the log.
        reason: String,
        /// What the user is told ([`microsoft::InstallError::refusal_summary`]).
        summary: String,
    },
    Other(String),
}

/// What to start: the program, its arguments, and the password for its environment (code-server
/// reads it there; Microsoft's server reads its token from a file named in the arguments).
struct Launch {
    program: PathBuf,
    args: Vec<OsString>,
    password_env: bool,
    /// Microsoft's build this runs: its commit, and whether it has yet to prove itself.
    build: Option<(String, bool)>,
}

/// The server's command: `launch`, the password in its environment when it takes one, none of
/// the variables in `inherited` that [`withheld`] names, and run as `account` with its login
/// variables when there is one (else as the agent's own user, root).
fn command(
    launch: &Launch,
    password: Option<&str>,
    inherited: impl IntoIterator<Item = String>,
    account: Option<&Account>,
) -> Command {
    let mut command = Command::new(&launch.program);
    puddle_fd_limit::start_children_at_original_limit(command.as_std_mut());
    command
        .args(&launch.args)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    // Its own process group: Microsoft's `bin/code-server` is a shell script that runs `node` without `exec`, so a
    // signal to the script alone leaves the server running and holding the port ([`stop`] ends the group).
    #[cfg(unix)]
    command.process_group(0);
    if let Some(password) = password.filter(|_| launch.password_env) {
        command.env("PASSWORD", password);
    }
    for name in inherited.into_iter().filter(|n| withheld(n)) {
        command.env_remove(name);
    }
    if let Some(account) = account {
        command.envs(account.env());
        #[cfg(target_os = "linux")]
        account.run_as(&mut command);
    }
    command
}

/// The account the server runs as, looked up with `read`: `None` for root, the agent's own user.
/// A session user the guest does not list (the boot hook adds it, so it was removed or cannot be read afterwards) leaves the server
/// running as root, so the editor still opens; the agent's log and the host (through `control`)
/// say why.
fn account(
    server: &EditorServer,
    control: &Control,
    read: impl FnOnce(&str) -> io::Result<Account>,
) -> Option<Account> {
    if server.user.is_root() {
        control.session_user_found();
        return None;
    }
    match read(server.user.name()) {
        Ok(account) => {
            control.session_user_found();
            Some(account)
        }
        Err(err) => {
            tracing::error!(user = %server.user, error = %err, "the editor server runs as root: its user is missing");
            control.session_user_missing(&format!(
                "the session user {} is missing in the guest ({err}), so the editor server runs as root",
                server.user
            ));
            None
        }
    }
}

/// Gives `account` the folders the agent made for the server and the password file (Microsoft's
/// server reads its token from it), so the server can write its data and read its token.
fn give_to(account: &Account, config: &EditorConfig) -> io::Result<()> {
    let data = Path::new(&config.server.data);
    let own_data = match config.server.kind {
        ServerKind::CodeServer => USER_DATA,
        ServerKind::Microsoft { .. } => microsoft::SERVER_DATA,
    };
    for path in [data, &data.join(own_data), &data.join(EXTENSIONS)] {
        account.own(path)?;
    }
    account.own(&config.password_file)
}

/// What the agent starts for `config`: code-server from the mounted release, or Microsoft's
/// server from the build on the volume (fetched first when there is none).
async fn launch(
    config: &EditorConfig,
    fetch: &impl Fetch,
    control: &Control,
) -> Result<Launch, NotReady> {
    let server = &config.server;
    match server.kind {
        ServerKind::CodeServer => Ok(Launch {
            program: Path::new(&server.dir).join("bin/code-server"),
            args: arguments(server),
            password_env: true,
            build: None,
        }),
        ServerKind::Microsoft { telemetry, .. } => {
            microsoft::prepare(server).map_err(|e| NotReady::Other(e.to_string()))?;
            let platform = microsoft::platform(std::env::consts::ARCH)
                .map_err(|e| NotReady::Other(e.to_string()))?;
            if microsoft::current_build(&control.builds).is_none() {
                // Not while an update download runs: it may be fetching this very build.
                let _work = control.work.lock().await;
                microsoft::ensure_build(fetch, platform, &control.builds)
                    .await
                    .map_err(|e| {
                        let reason = e.to_string();
                        if e.is_refusal() {
                            NotReady::Refused {
                                reason,
                                summary: e.refusal_summary(),
                            }
                        } else {
                            NotReady::Other(reason)
                        }
                    })?;
            }
            // The build to run, read together with the restart request it answers.
            let (build, on_trial) = control.claim().ok_or_else(|| {
                NotReady::Other("the editor server build vanished from the volume".to_owned())
            })?;
            let commit = build
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            Ok(Launch {
                build: Some((commit, on_trial)),
                program: build.join(microsoft::PROGRAM),
                args: microsoft::arguments(
                    server,
                    telemetry,
                    &config.password_file,
                    &target(server),
                ),
                password_env: false,
            })
        }
    }
}

/// The wait before start number `quick` (the number of quick exits in a row, 1 for the first).
#[must_use]
pub fn wait_after(quick: u32) -> Duration {
    Duration::from_secs(u64::from(quick.min(30)))
        .max(Duration::from_secs(1))
        .min(MAX_WAIT)
}

/// The wait before download number `refused` (the number of refused downloads in a row, 1 for the
/// first): a minute, doubling up to an hour.
#[must_use]
pub fn wait_after_refusal(refused: u32) -> Duration {
    REFUSED_WAIT
        .saturating_mul(2_u32.saturating_pow(refused.saturating_sub(1).min(16)))
        .min(MAX_REFUSED_WAIT)
}

/// Puts code-server's cached copy of the multi-root file in place for the window address the host
/// named (see `workspace_cache`), so a window does not start from an empty copy.
pub(crate) fn fill_workspace_cache(server: &EditorServer) {
    if server.kind == ServerKind::CodeServer {
        workspace_cache::fill(server, &Path::new(&server.data).join(USER_DATA));
    }
}

/// Makes the data folders. The server makes the rest.
fn prepare(server: &EditorServer) -> io::Result<()> {
    for sub in [USER_DATA, EXTENSIONS] {
        std::fs::create_dir_all(Path::new(&server.data).join(sub))?;
    }
    Ok(())
}

/// What a code-server window shows in its first open: the colour theme follows the colour scheme
/// of the browser that shows it (the system's, as Puddle's own window does), with VS Code's
/// default dark and light themes. Without it the window opens in the light theme on a dark system.
/// Telemetry and experiments are off, so the editor does not call `mobile.events.data.microsoft.com`
/// and `default.exp-tas.com` and a new user is not asked about Microsoft hosts they never used
/// (the hosts stay ordinary traffic, `docs/spec/rules.md` R-1).
const FIRST_SETTINGS: &str = r#"{
    "window.autoDetectColorScheme": true,
    "workbench.preferredDarkColorTheme": "Default Dark Modern",
    "workbench.preferredLightColorTheme": "Default Light Modern",
    "telemetry.telemetryLevel": "off",
    "workbench.enableExperiments": false
}
"#;

/// Writes [`FIRST_SETTINGS`] as code-server's user settings when the file does not exist yet, so
/// a setting the user changed (or a file the settings sync brought) is never overwritten. Returns
/// the paths it made, for the caller to hand to the server's user.
fn seed_first_settings(server: &EditorServer) -> io::Result<Vec<PathBuf>> {
    let dir = Path::new(&server.data).join(USER_DATA).join("User");
    let file = dir.join("settings.json");
    if file.exists() {
        return Ok(Vec::new());
    }
    std::fs::create_dir_all(&dir)?;
    write_private(&file, FIRST_SETTINGS)?;
    Ok(vec![dir, file])
}

/// Runs the server and starts it again whenever it exits; never returns.
pub async fn run(config: EditorConfig, control: Arc<Control>) {
    run_controlled(config, Downloader::system(), control).await;
}

/// [`run`], with `fetch` for what Microsoft's server needs from the network and a control of its
/// own.
pub async fn run_with(config: EditorConfig, fetch: impl Fetch) {
    let control = Control::new(&config.server);
    run_controlled(config, fetch, control).await;
}

/// [`run_with`], with the `control` the host's messages reach.
pub async fn run_controlled(config: EditorConfig, fetch: impl Fetch, control: Arc<Control>) {
    let fetch = Arc::new(fetch);
    let updating = control
        .updates
        .then(|| tokio::spawn(update_loop(Arc::clone(&control), Arc::clone(&fetch))));
    serve_forever(&config, &*fetch, &control).await;
    if let Some(updating) = updating {
        updating.abort();
    }
}

/// Ends a problem that is set, once; one that is not is left alone, so nothing is sent.
fn end(problem: &watch::Sender<Option<String>>) {
    problem.send_if_modified(|problem| problem.take().is_some());
}

/// Sends every change of the problems (a [`Control::install_problem`], a
/// [`Control::update_problem`] and a [`Control::session_user_problem`]) to the host as an [`AgentMessage::EditorStatus`]. Returns when
/// `out` closes.
pub async fn forward_editor_problems(
    mut install: watch::Receiver<Option<String>>,
    mut update: watch::Receiver<Option<String>>,
    mut session_user: watch::Receiver<Option<String>>,
    out: mpsc::Sender<AgentMessage>,
) {
    loop {
        let message = tokio::select! {
            changed = install.changed() => {
                if changed.is_err() { return; }
                AgentMessage::editor_status(
                    EditorProblemKind::Install,
                    install.borrow_and_update().as_deref(),
                )
            }
            changed = update.changed() => {
                if changed.is_err() { return; }
                AgentMessage::editor_status(
                    EditorProblemKind::Update,
                    update.borrow_and_update().as_deref(),
                )
            }
            changed = session_user.changed() => {
                if changed.is_err() { return; }
                AgentMessage::editor_status(
                    EditorProblemKind::SessionUser,
                    session_user.borrow_and_update().as_deref(),
                )
            }
        };
        if out.send(message).await.is_err() {
            return;
        }
    }
}

/// Looks for a newer build now and then, and stages what it finds. Never returns.
async fn update_loop(control: Arc<Control>, fetch: Arc<impl Fetch>) {
    let Ok(platform) = microsoft::platform(std::env::consts::ARCH) else {
        return;
    };
    tokio::time::sleep(control.times.first).await;
    let mut refused = 0_u32;
    let mut failed = 0_u32;
    loop {
        let looked = {
            let _work = control.work.lock().await;
            let looked = microsoft::stage_update(&*fetch, platform, &control.builds).await;
            // A rollback during this download could not clean up; `work` is still held here.
            if control
                .cleanup_owed
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                let _pointers = control.pointers_lock();
                microsoft::clean_up(&control.builds);
            }
            looked
        };
        let is_ok = looked.is_ok();
        let wait = match looked {
            Ok(microsoft::Update::UpToDate) => {
                tracing::debug!("the editor server is the newest build");
                control.times.every
            }
            Ok(microsoft::Update::Staged(commit)) => {
                tracing::info!(%commit, "a newer editor server build is ready for the next quiet moment");
                control.times.every
            }
            Err(err) if err.is_refusal() => {
                refused = refused.saturating_add(1);
                failed = 0;
                tracing::warn!(%err, refused, "a newer editor server build was refused");
                control.update_failed(&format!(
                    "a newer build was refused: {}",
                    err.refusal_summary()
                ));
                wait_after_refusal(refused).max(control.times.retry)
            }
            Err(err) => {
                failed = failed.saturating_add(1);
                tracing::warn!(%err, failed, "could not look for a newer editor server build");
                // A look that fails now and then (the network was down a while) is not news.
                if failed >= TRIES_BEFORE_REPORT {
                    control
                        .update_failed(&format!("looking for a newer build keeps failing: {err}"));
                }
                control.times.retry
            }
        };
        if is_ok {
            refused = 0;
            failed = 0;
            control.update_worked();
        }
        tokio::time::sleep(wait).await;
    }
}

/// The loader directories of a guest, relative to its root.
const LOADER_DIRS: [&str; 4] = ["lib", "lib64", "usr/lib", "usr/lib64"];

/// Whether the guest under `root` has musl's loader and no glibc loader: neither editor server
/// starts there, because the node they bundle is linked against glibc. Alpine with `gcompat` has
/// a glibc loader name and counts as glibc.
#[must_use]
pub fn musl_without_glibc(root: &Path) -> bool {
    let (mut musl, mut glibc) = (false, false);
    for dir in LOADER_DIRS {
        let Ok(entries) = std::fs::read_dir(root.join(dir)) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            musl |= name.starts_with("ld-musl-");
            glibc |= name.starts_with("ld-linux-");
        }
    }
    musl && !glibc
}

/// What the host is told of an image the editor cannot run in, `None` for any other.
#[must_use]
pub fn unsupported_image(root: &Path) -> Option<&'static str> {
    musl_without_glibc(root).then_some(NEEDS_GLIBC)
}

async fn serve_forever(config: &EditorConfig, fetch: &impl Fetch, control: &Arc<Control>) {
    let server = &config.server;
    if let Some(reason) = unsupported_image(&config.root) {
        tracing::warn!(reason, "no editor server can run in this image");
        control.install_failed(reason);
        return;
    }
    if server.kind == ServerKind::CodeServer {
        let program = Path::new(&server.dir).join("bin/code-server");
        if !program.is_file() {
            // A sandbox made before the host bundled the server has no such mount; it gets one
            // when it is made again.
            tracing::warn!(program = %program.display(), "no editor server in this sandbox: it was made without the code-server mount");
            return;
        }
    }
    let mut quick = 0_u32;
    let mut refused = 0_u32;
    let mut unready = 0_u32;
    loop {
        let launched = launch(config, fetch, control).await;
        let started = Instant::now();
        match launched {
            Ok(launch) => {
                control.install_worked();
                match start_once(config, &launch, control).await {
                    Ok(status) => tracing::warn!(%status, "the editor server exited"),
                    Err(err) => tracing::error!(error = %err, "the editor server could not run"),
                }
            }
            // A refused download is retried rarely: the build is as wrong next time, and each try
            // downloads hundreds of MB.
            Err(NotReady::Refused { reason, summary }) => {
                refused = refused.saturating_add(1);
                unready = 0;
                let wait = wait_after_refusal(refused);
                tracing::error!(%reason, ?wait, refused, "the editor server download was refused; trying again later");
                control.install_failed(&summary);
                // A restart request (a build staged and switched to) ends the wait early.
                tokio::select! {
                    () = tokio::time::sleep(wait) => {}
                    () = control.restart.notified() => {}
                }
                continue;
            }
            // Counted as a quick exit: a missing network must not be retried every second.
            Err(NotReady::Other(reason)) => {
                tracing::error!(%reason, "the editor server could not be made ready");
                unready = unready.saturating_add(1);
                // A network that is down for a few seconds clears itself; one that stays down is
                // what the user must hear of.
                if unready >= TRIES_BEFORE_REPORT {
                    control.install_failed(&format!("the download keeps failing: {reason}"));
                }
                quick = quick.saturating_add(1);
                tokio::time::sleep(wait_after(quick)).await;
                continue;
            }
        }
        refused = 0;
        unready = 0;
        quick = if started.elapsed() >= HEALTHY {
            1
        } else {
            quick.saturating_add(1)
        };
        let wait = wait_after(quick);
        tracing::info!(
            port = server.port,
            ?wait,
            "starting the editor server again"
        );
        tokio::time::sleep(wait).await;
    }
}

/// Waits for the server on `port` to accept a connection (it is then a build worth keeping) and
/// records that. Has no time limit: a slow build that listens late must still be confirmed, or a
/// later exit of it would roll back to the previous build and reject this one for good. The
/// caller aborts it when the server exits.
async fn confirm_when_listening(control: Arc<Control>, port: u16, commit: String) {
    while !port_taken(port).await {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let _work = control.work.lock().await;
    let _pointers = control.pointers_lock();
    if let Err(err) = microsoft::confirm(&control.builds, &commit) {
        tracing::warn!(%err, "could not record that the editor server build started");
    }
}

/// After a server exited: a build that exited before it ever accepted a connection is dropped
/// for the build it replaced.
///
/// `work` is only tried: a download of a newer build can hold it for minutes, and the editor must
/// not stay down meanwhile. The clean-up of the folders no pointer names is then left to the download's holder, which
/// runs it before it lets go of `work` (`cleanup_owed`), since it would delete the download's
/// folders.
fn settle_trial(control: &Control, commit: &str) {
    // Set before the try, so a holder that is still going sees it before it lets go.
    control
        .cleanup_owed
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let work = control.work.try_lock();
    let _pointers = control.pointers_lock();
    let clean_up = work.is_ok();
    if clean_up {
        control
            .cleanup_owed
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }
    match microsoft::roll_back(&control.builds, commit, clean_up) {
        Ok(true) => {
            tracing::error!(
                "the new editor server build exited before it started; running the previous one again"
            );
            control.update_failed(
                "the newer build exited before it started, so the previous one runs again",
            );
        }
        Ok(false) => {}
        Err(err) => {
            tracing::warn!(%err, "could not go back to the previous editor server build");
            control.update_failed(&format!(
                "the newer build exited before it started and the previous one could not be restored: {err}"
            ));
        }
    }
}

/// Ends `child` and everything it started with `TERM`, `KILL` after [`STOP_GRACE`]. The server runs in its own
/// process group ([`command`]) because the program may be a script whose `node` outlives a signal to the script.
async fn stop(child: &mut tokio::process::Child) -> io::Result<std::process::ExitStatus> {
    #[cfg(target_os = "linux")]
    let group = child
        .id()
        .and_then(|p| i32::try_from(p).ok())
        .map(|p| nix::unistd::Pid::from_raw(-p));
    #[cfg(target_os = "linux")]
    if let Some(group) = group {
        // Gone already is as good as ended.
        let _ = nix::sys::signal::kill(group, nix::sys::signal::Signal::SIGTERM);
    }
    #[cfg(target_os = "linux")]
    let deadline = Instant::now() + STOP_GRACE;
    let status = if let Ok(status) = tokio::time::timeout(STOP_GRACE, child.wait()).await {
        status
    } else {
        child.start_kill()?;
        child.wait().await
    };
    // The program ended; what it started may still be ending (or never got the signal).
    #[cfg(target_os = "linux")]
    if let Some(group) = group {
        while nix::sys::signal::kill(group, None).is_ok() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        // Nothing left to kill is the usual case.
        let _ = nix::sys::signal::kill(group, nix::sys::signal::Signal::SIGKILL);
    }
    status
}

/// Whether something already accepts connections on the server's port.
async fn port_taken(port: u16) -> bool {
    match tokio::net::TcpStream::connect(("127.0.0.1", port)).await {
        Ok(stream) => has_a_peer(&stream).await,
        Err(_) => false,
    }
}

/// Whether a connect that reported success reached a listener. `Ok` is not enough on loopback: the
/// kernel joins a socket to itself when its source port happens to be the one it dials (nothing
/// listens there, so the port is free), and tokio can report `Ok` for an attempt that is still in
/// flight and then refused. Both look like a taken port, which delays the start by [`PORT_POLL`]
/// (or, while confirming a build, records a build that never listened). An attempt still unsettled
/// after [`SETTLE`] counts as taken, as every `Ok` did before.
async fn has_a_peer(stream: &tokio::net::TcpStream) -> bool {
    let deadline = Instant::now() + SETTLE;
    loop {
        match (stream.peer_addr(), stream.local_addr()) {
            (Ok(peer), Ok(local)) => return peer != local,
            (Err(err), _)
                if err.kind() == io::ErrorKind::NotConnected
                    && stream.take_error().ok().flatten().is_none() =>
            {
                if Instant::now() >= deadline {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            _ => return false,
        }
    }
}

/// Returns once `taken` says nothing answers on `port` (the probe is asked every [`PORT_POLL`]).
async fn wait_until_free<Fut>(port: u16, mut taken: impl FnMut(u16) -> Fut)
where
    Fut: Future<Output = bool>,
{
    let mut warned = false;
    while taken(port).await {
        if !warned {
            tracing::warn!(
                port,
                "the editor port is taken (by a server an earlier agent started?); waiting for it to be free"
            );
            warned = true;
        }
        tokio::time::sleep(PORT_POLL).await;
    }
}

async fn start_once(
    config: &EditorConfig,
    launch: &Launch,
    control: &Arc<Control>,
) -> io::Result<std::process::ExitStatus> {
    if config.server.kind == ServerKind::CodeServer {
        prepare(&config.server)?;
    }
    wait_until_free(config.server.port, port_taken).await;
    let password = boot_password(config)?;
    let account = account(&config.server, control, Account::read);
    if let Some(account) = &account {
        give_to(account, config)?;
    }
    if config.server.kind == ServerKind::CodeServer {
        for path in seed_first_settings(&config.server)? {
            if let Some(account) = &account {
                account.own(&path)?;
            }
        }
    }
    if config.server.kind == ServerKind::CodeServer {
        fill_workspace_cache(&config.server);
        defaults::merge_at_start(&config.server, &launch.program, account.as_ref())?;
    }
    let inherited = std::env::vars_os().filter_map(|(k, _)| k.into_string().ok());
    let mut child = command(launch, Some(&password), inherited, account.as_ref()).spawn()?;
    tracing::info!(
        port = config.server.port,
        grace_secs = config.server.grace_secs,
        "the editor server started"
    );
    let confirming = launch.build.as_ref().map(|(commit, _)| {
        tokio::spawn(confirm_when_listening(
            Arc::clone(control),
            config.server.port,
            commit.clone(),
        ))
    });
    let mut replaced = false;
    let status = tokio::select! {
        status = child.wait() => status,
        () = control.restart.notified() => {
            tracing::info!("stopping the editor server to run its newer build");
            replaced = true;
            stop(&mut child).await
        }
    };
    if let Some(confirming) = confirming {
        confirming.abort();
    }
    // A build that ended on its own before it accepted a connection is not worth keeping; one
    // that was stopped to make room for the next is not a failure.
    if let Some((commit, true)) = &launch.build
        && !replaced
    {
        settle_trial(control, commit);
    }
    status
}

mod control;
mod defaults;
mod password;
mod workspace_cache;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod update_tests;
