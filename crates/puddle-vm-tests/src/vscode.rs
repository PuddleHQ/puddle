// SPDX-License-Identifier: AGPL-3.0-or-later
//! A desktop VS Code client for VM tests: the pinned release, started on Remote-SSH and driven over
//! the DevTools Protocol, beside the VM.
//!
//! This is the editor a user attaches with (`Open in VS Code`): a real window with an Electron
//! renderer, not the browser editor. Nothing of the machine's own VS Code is touched: the window gets
//! a user-data folder and an extensions folder of its own, Puddle's ssh config, and no signed-in
//! account.
//!
//! - [`VsCodeRelease`] is the folder `ci/fetch-vscode.sh` makes (the pinned release unpacked, and the
//!   Remote-SSH package), named by `PUDDLE_VSCODE_DIR`.
//! - [`VsCodeLaunch`] says how to start it (folders, ports, ssh config, the extension under test) and
//!   [`VsCodeLaunch::start`] starts it and connects the driver (`vscode/driver.mjs`).
//! - [`VsCodeWindow`] is the running window: wait until it shows the remote's folders, run a command
//!   from the command palette, type a line in a new terminal, reload, take a picture.
//!
//! Playwright comes from the UI's lockfile, as for the browser client (`PUDDLE_VM_BROWSER_MODULES`).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};

use crate::browser::{BROWSER_MODULES_VAR, Node};
use crate::driver::Driver;
use crate::error::HarnessError;

/// Environment variable naming the folder `ci/fetch-vscode.sh` made.
pub const VSCODE_DIR_VAR: &str = "PUDDLE_VSCODE_DIR";

/// The driver script, run by node.
const DRIVER: &str = include_str!("../vscode/driver.mjs");

/// How long node gets beyond a step's own budget.
const GRACE: Duration = Duration::from_secs(20);

/// How long a step that is not about the network may take (opening the palette, a terminal).
const STEP: Duration = Duration::from_secs(60);

/// How long the window may take to show a debug port and a workbench (a cold start of Electron on a
/// loaded runner takes tens of seconds).
const CONNECT: Duration = Duration::from_secs(120);

/// How long a window that was just stopped may keep its debug port and its process. Windows ends a
/// killed process after `taskkill` returns, and a window started before that cannot open the port.
const RELEASE: Duration = Duration::from_secs(60);

/// The pinned VS Code release and the Remote-SSH package that go with it.
#[derive(Debug, Clone)]
pub struct VsCodeRelease {
    dir: PathBuf,
}

impl VsCodeRelease {
    /// The release `PUDDLE_VSCODE_DIR` names.
    ///
    /// # Errors
    ///
    /// [`HarnessError::MissingVar`] when it is not set, [`HarnessError::VsCodeRelease`] when the
    /// folder is not a fetched release.
    pub fn from_env() -> Result<Self, HarnessError> {
        Self::from_var(std::env::var_os(VSCODE_DIR_VAR))
    }

    fn from_var(dir: Option<OsString>) -> Result<Self, HarnessError> {
        let dir = dir.ok_or(HarnessError::MissingVar {
            var: VSCODE_DIR_VAR,
            hint: "the folder ci/fetch-vscode.sh made",
        })?;
        Self::new(PathBuf::from(dir))
    }

    /// The release in `dir`.
    ///
    /// # Errors
    ///
    /// [`HarnessError::VsCodeRelease`] when it has no `app/Code.exe` or no `remote-ssh.vsix`.
    pub fn new(dir: PathBuf) -> Result<Self, HarnessError> {
        let release = Self { dir };
        if release.executable().is_file() && release.remote_ssh().is_file() {
            Ok(release)
        } else {
            Err(HarnessError::VsCodeRelease { dir: release.dir })
        }
    }

    /// The program that starts the window.
    #[must_use]
    pub fn executable(&self) -> PathBuf {
        self.dir.join("app").join("Code.exe")
    }

    /// The command line tool (`code.cmd`), which installs extensions.
    #[must_use]
    pub fn command_line(&self) -> PathBuf {
        self.dir.join("app").join("bin").join("code.cmd")
    }

    /// The Remote-SSH extension package.
    #[must_use]
    pub fn remote_ssh(&self) -> PathBuf {
        self.dir.join("remote-ssh.vsix")
    }
}

/// How to start a window; [`VsCodeLaunch::start`] does it.
#[derive(Debug, Clone)]
pub struct VsCodeLaunch {
    /// The window's user-data folder.
    pub user_data: PathBuf,
    /// The window's extensions folder (Remote-SSH is installed into it).
    pub extensions: PathBuf,
    /// Puddle's ssh config, the file the alias lives in.
    pub ssh_config: PathBuf,
    /// OpenSSH's `ssh`, which Remote-SSH runs.
    pub ssh: PathBuf,
    /// The host alias in the ssh config.
    pub alias: String,
    /// `remote.SSH.useLocalServer`; unset leaves VS Code's default.
    pub use_local_server: Option<bool>,
    /// The debug port the window opens.
    pub port: u16,
    /// What to open: the arguments the product's attach gave its `code` command
    /// (`--folder-uri` or `--file-uri`, then the address).
    pub open: Vec<String>,
    /// An extension folder loaded as an extension under development.
    pub dev_extension: Option<PathBuf>,
    /// A named VS Code profile to open the window in.
    pub profile: Option<String>,
    /// Environment variables for the window, which its extension hosts inherit.
    pub env: Vec<(String, String)>,
}

impl VsCodeLaunch {
    /// The `settings.json` of the window: Puddle's ssh config and the remote's platform, no
    /// telemetry, no update, no trust prompt, no recommendation, no automatic fetch.
    /// `remote.SSH.localServerDownload` keeps Remote-SSH's default, as a user's VS Code does: the
    /// guest downloads the server through Puddle's proxy and this computer downloads it only when
    /// that fails. Forcing the download onto this computer made the attach hang on one fetch.
    #[must_use]
    pub fn settings(&self) -> Value {
        let mut settings = json!({
            "remote.SSH.configFile": self.ssh_config.display().to_string(),
            "remote.SSH.path": self.ssh.display().to_string(),
            "remote.SSH.remotePlatform": { self.alias.clone(): "linux" },
            "remote.SSH.showLoginTerminal": false,
            "remote.SSH.connectTimeout": 120,
            "security.workspace.trust.enabled": false,
            "telemetry.telemetryLevel": "off",
            "update.mode": "none",
            "workbench.startupEditor": "none",
            // The first-run sign-in dialog for Copilot is a modal over the window and the account asks.
            "chat.disableAIFeatures": true,
            "extensions.autoUpdate": false,
            "extensions.autoCheckUpdates": false,
            "extensions.ignoreRecommendations": true,
            "git.autofetch": false,
            "terminal.integrated.defaultProfile.windows": "PowerShell",
            "window.restoreWindows": "none",
        });
        if let (Some(on), Some(map)) = (self.use_local_server, settings.as_object_mut()) {
            map.insert("remote.SSH.useLocalServer".to_owned(), json!(on));
        }
        settings
    }

    /// The command line of the window. The built-in GitHub sign-in is always off: no account of
    /// the machine's user may reach a test (a test that wants one stands in for it).
    #[must_use]
    pub fn arguments(&self) -> Vec<OsString> {
        let mut args: Vec<OsString> = vec![
            arg("--user-data-dir=", &self.user_data),
            arg("--extensions-dir=", &self.extensions),
            format!("--remote-debugging-port={}", self.port).into(),
            "--new-window".into(),
            "--disable-workspace-trust".into(),
            "--disable-updates".into(),
            "--skip-release-notes".into(),
            "--disable-extension=vscode.github-authentication".into(),
        ];
        if let Some(profile) = &self.profile {
            args.push(format!("--profile={profile}").into());
        }
        if let Some(dir) = &self.dev_extension {
            args.push(arg("--extensionDevelopmentPath=", dir));
        }
        args.extend(self.open.iter().map(OsString::from));
        args
    }

    /// Writes the settings and installs Remote-SSH into the extensions folder.
    ///
    /// # Errors
    ///
    /// [`HarnessError::Io`] when a file can't be written or the command line tool can't run,
    /// [`HarnessError::Browser`] when it refuses the package.
    pub async fn prepare(&self, release: &VsCodeRelease) -> Result<(), HarnessError> {
        self.write_settings()?;
        self.install_remote_ssh(release, None).await
    }

    /// Writes the window's `settings.json` again, for a window that starts later with other
    /// settings (a phase with `remote.SSH.useLocalServer` on) in the same user-data folder. A window
    /// reads it at its start; one that is open keeps what it read.
    ///
    /// # Errors
    ///
    /// [`HarnessError::Io`] when the file can't be written.
    pub fn write_settings(&self) -> Result<(), HarnessError> {
        let user = self.user_data.join("User");
        std::fs::create_dir_all(&user).map_err(|e| HarnessError::io("create", &user, e))?;
        let file = user.join("settings.json");
        std::fs::write(&file, self.settings().to_string())
            .map_err(|e| HarnessError::io("write", &file, e))
    }

    /// Gives the named profile what the default profile has: Remote-SSH, which a profile does not
    /// inherit, and the settings. The profile must exist, which a first start with it makes, and be
    /// saved before that window stops ([`Self::profile_saved`]).
    ///
    /// # Errors
    ///
    /// As [`Self::prepare`], and [`HarnessError::Browser`] when no profile has been made yet.
    pub async fn prepare_profile(&self, release: &VsCodeRelease) -> Result<(), HarnessError> {
        let Some(profile) = &self.profile else {
            return Ok(());
        };
        self.install_remote_ssh(release, Some(profile)).await?;
        let profiles = self.user_data.join("User").join("profiles");
        let dirs = std::fs::read_dir(&profiles)
            .map_err(|e| HarnessError::io("read", &profiles, e))?
            .filter_map(Result::ok)
            .filter(|entry| entry.path().is_dir());
        for dir in dirs {
            let file = dir.path().join("settings.json");
            std::fs::write(&file, self.settings().to_string())
                .map_err(|e| HarnessError::io("write", &file, e))?;
        }
        Ok(())
    }

    /// Waits until VS Code has saved the named profile where its command line tool reads it, the
    /// `userDataProfiles` list of `User/globalStorage/storage.json`. Call it while the window that made
    /// the profile is open: the window makes the profile's folder at once but writes the list a moment
    /// later, and a window stopped in between leaves a folder the tool does not know
    /// (`Profile '<name>' not found.`).
    ///
    /// # Errors
    ///
    /// [`HarnessError::Timeout`] when the list does not name the profile within `within`.
    pub async fn profile_saved(&self, within: Duration) -> Result<(), HarnessError> {
        let Some(profile) = &self.profile else {
            return Ok(());
        };
        let state = self
            .user_data
            .join("User")
            .join("globalStorage")
            .join("storage.json");
        let until = tokio::time::Instant::now() + within;
        // flake-ok: returns a named error instead of panicking, and this crate may not depend on the dev-only test kit
        loop {
            if saved_profiles(&state).iter().any(|name| name == profile) {
                return Ok(());
            }
            if tokio::time::Instant::now() >= until {
                return Err(HarnessError::Timeout {
                    what: "VS Code saving the new profile",
                    limit: within,
                });
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn install_remote_ssh(
        &self,
        release: &VsCodeRelease,
        profile: Option<&str>,
    ) -> Result<(), HarnessError> {
        let cli = release.command_line();
        let mut command = tokio::process::Command::new(&cli);
        command
            .arg(arg("--user-data-dir=", &self.user_data))
            .arg(arg("--extensions-dir=", &self.extensions));
        if let Some(profile) = profile {
            command.arg(format!("--profile={profile}"));
        }
        let out = command
            .arg("--install-extension")
            .arg(release.remote_ssh())
            .stdin(Stdio::null())
            .output()
            .await
            .map_err(|e| HarnessError::io("run", &cli, e))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(HarnessError::Browser {
                detail: format!(
                    "installing Remote-SSH failed: {}{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                ),
            })
        }
    }

    /// Starts the window with `release`, sending its output to `log`, and connects the driver.
    ///
    /// # Errors
    ///
    /// [`HarnessError::Io`] when a program can't start, [`HarnessError::Browser`] when no window
    /// answers on the debug port in time.
    pub async fn start(
        &self,
        release: &VsCodeRelease,
        node: &Node,
        modules: &Path,
        log: &Path,
    ) -> Result<VsCodeWindow, HarnessError> {
        VsCodeWindow::start(
            &release.executable(),
            &self.arguments(),
            &Wiring {
                port: self.port,
                env: &self.env,
                node,
                modules,
                log,
                connect: CONNECT,
            },
        )
        .await
    }
}

/// The profile names in VS Code's `storage.json`; none while the file is missing or half written.
fn saved_profiles(state: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(state) else {
        return Vec::new();
    };
    let Ok(stored) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    stored
        .get("userDataProfiles")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|p| p.get("name").and_then(Value::as_str).map(str::to_owned))
        .collect()
}

fn arg(prefix: &str, path: &Path) -> OsString {
    let mut out = OsString::from(prefix);
    out.push(path);
    out
}

/// What the window showed once it was attached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attached {
    /// The explorer's top-level rows: one per folder of the workspace.
    pub folders: Vec<String>,
    /// The remote indicator, such as `SSH: puddle-demo`.
    pub remote: String,
    /// The window's title.
    pub title: String,
}

/// A running VS Code window with a driver connected to it. Dropping it stops the window.
#[derive(Debug)]
pub struct VsCodeWindow {
    child: tokio::process::Child,
    driver: Option<Driver>,
}

/// What a window is started with besides its program and arguments.
struct Wiring<'a> {
    port: u16,
    env: &'a [(String, String)],
    node: &'a Node,
    modules: &'a Path,
    log: &'a Path,
    connect: Duration,
}

impl VsCodeWindow {
    async fn start(
        program: &Path,
        args: &[OsString],
        wiring: &Wiring<'_>,
    ) -> Result<Self, HarnessError> {
        let Wiring {
            port,
            env,
            node,
            modules,
            log,
            connect,
        } = *wiring;
        port_free(port, RELEASE).await?;
        let out = std::fs::File::create(log).map_err(|e| HarnessError::io("create", log, e))?;
        let err = out
            .try_clone()
            .map_err(|e| HarnessError::io("clone", log, e))?;
        let mut command = tokio::process::Command::new(program);
        command
            .args(args)
            .envs(env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err)
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);
        let child = command
            .spawn()
            .map_err(|e| HarnessError::io("start", program, e))?;
        let driver = Driver::spawn(
            node,
            DRIVER,
            &[(BROWSER_MODULES_VAR, modules.as_os_str())],
            GRACE,
            "VS Code client",
            "closing the VS Code client",
        );
        // The window is stopped by `Drop` from here on, whatever fails.
        let mut window = Self {
            child,
            driver: None,
        };
        let mut driver = driver?;
        driver
            .call(
                &json!({"op": "connect", "port": port, "timeoutMs": millis(connect)}),
                connect,
            )
            .await?;
        window.driver = Some(driver);
        Ok(window)
    }

    async fn call(&mut self, command: Value, budget: Duration) -> Result<Value, HarnessError> {
        let driver = self.driver.as_mut().ok_or_else(|| HarnessError::Browser {
            detail: "the window is closed".to_owned(),
        })?;
        driver.call(&command, budget).await.map(|o| o.result)
    }

    /// Waits until the workbench shows a folder in the explorer and the remote indicator says
    /// `SSH:`, then reports what it shows.
    ///
    /// # Errors
    ///
    /// [`HarnessError::Browser`] when it did not happen within `within`.
    pub async fn attached(&mut self, within: Duration) -> Result<Attached, HarnessError> {
        let seen = self
            .call(
                json!({"op": "attached", "timeoutMs": millis(within)}),
                within,
            )
            .await?;
        Ok(Self::state(&seen))
    }

    fn state(seen: &Value) -> Attached {
        let text = |key: &str| {
            seen.get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        Attached {
            folders: seen
                .get("folders")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|f| f.as_str().map(str::to_owned))
                .collect(),
            remote: text("remote"),
            title: text("title"),
        }
    }

    /// Runs a command from the command palette, by its exact label.
    ///
    /// # Errors
    ///
    /// [`HarnessError::Browser`] when the palette has no row with exactly that label.
    pub async fn palette(&mut self, label: &str) -> Result<(), HarnessError> {
        self.call(
            json!({"op": "palette", "label": label, "timeoutMs": millis(STEP)}),
            STEP,
        )
        .await
        .map(drop)
    }

    /// Opens a new terminal in the window and types `line` and Enter into it.
    ///
    /// # Errors
    ///
    /// [`HarnessError::Browser`] when no terminal opened.
    pub async fn terminal(&mut self, line: &str) -> Result<(), HarnessError> {
        self.call(
            json!({"op": "terminal", "line": line, "timeoutMs": millis(STEP)}),
            STEP,
        )
        .await
        .map(drop)
    }

    /// Answers the input box the window shows the person (an extension asking for a value), if one
    /// shows within `within`, with Escape, and returns its text; `None` when the window asks nothing.
    ///
    /// # Errors
    ///
    /// [`HarnessError::Browser`] when the input box stays open after Escape.
    pub async fn dismiss_prompt(
        &mut self,
        within: Duration,
    ) -> Result<Option<String>, HarnessError> {
        let seen = self
            .call(
                json!({"op": "prompt", "timeoutMs": millis(within)}),
                within * 2 + STEP,
            )
            .await?;
        Ok(seen.as_str().map(str::to_owned))
    }

    /// Runs Developer: Reload Window and waits until the window is attached again.
    ///
    /// # Errors
    ///
    /// [`HarnessError::Browser`] when the window did not come back within `within`; it says what the
    /// window showed, and a picture of it goes to `picture`.
    pub async fn reload(
        &mut self,
        within: Duration,
        picture: &Path,
    ) -> Result<Attached, HarnessError> {
        let seen = self
            .call(
                json!({"op": "reload", "timeoutMs": millis(within), "picture": picture.display().to_string()}),
                within * 2 + STEP,
            )
            .await?;
        Ok(Self::state(&seen))
    }

    /// Evaluates an expression in the window and returns its value.
    ///
    /// # Errors
    ///
    /// [`HarnessError::Browser`] when the expression throws.
    pub async fn evaluate(&mut self, expression: &str) -> Result<Value, HarnessError> {
        self.call(json!({"op": "eval", "expression": expression}), STEP)
            .await
    }

    /// Saves a picture of the window.
    ///
    /// # Errors
    ///
    /// [`HarnessError::Browser`] when the window can't be captured.
    pub async fn screenshot(&mut self, path: &Path) -> Result<(), HarnessError> {
        self.call(
            json!({"op": "screenshot", "path": path.display().to_string()}),
            STEP,
        )
        .await
        .map(drop)
    }

    /// Stops the driver and the window with all its processes, and waits until the window's first
    /// process has ended.
    ///
    /// # Errors
    ///
    /// [`HarnessError::Timeout`] when the driver or the window did not end in time (the window is
    /// stopped anyway).
    pub async fn close(mut self) -> Result<(), HarnessError> {
        let ended = match self.driver.take() {
            Some(driver) => driver.quit().await,
            None => Ok(()),
        };
        stop_tree(&self.child);
        let _ = self.child.start_kill();
        let gone = released(tokio::time::timeout(RELEASE, self.child.wait()).await);
        ended.and(gone)
    }
}

impl Drop for VsCodeWindow {
    fn drop(&mut self) {
        stop_tree(&self.child);
    }
}

/// Waits until nothing listens on the debug port. A window that finds it taken starts without one and
/// no driver can reach it; when an earlier window of the same user-data folder still runs, VS Code
/// also hands the new window's arguments to it and exits.
async fn port_free(port: u16, within: Duration) -> Result<(), HarnessError> {
    let until = tokio::time::Instant::now() + within;
    // flake-ok: returns a named error instead of panicking, and this crate may not depend on the dev-only test kit
    loop {
        // A port this user may not bind at all (below 1024 on Linux) is not taken: the window reports that itself.
        let taken = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port))
            .is_err_and(|e| e.kind() == std::io::ErrorKind::AddrInUse);
        if !taken {
            return Ok(());
        }
        if tokio::time::Instant::now() >= until {
            return Err(HarnessError::Browser {
                detail: format!(
                    "port {port} is still taken after {within:?}: an earlier window or another program holds it"
                ),
            });
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// Whether the window's process ended within the budget (`waited` is the timed wait on it).
fn released<T>(waited: Result<T, tokio::time::error::Elapsed>) -> Result<(), HarnessError> {
    waited.map(|_| ()).map_err(|_| HarnessError::Timeout {
        what: "stopping the VS Code window",
        limit: RELEASE,
    })
}

/// Stops the window and everything it started: Electron runs a process per window and utility, and
/// ending the first leaves the rest running on Windows.
#[cfg(windows)]
fn stop_tree(child: &tokio::process::Child) {
    let Some(pid) = child.id() else { return };
    let _ = std::process::Command::new("taskkill")
        .args(["/T", "/F", "/PID"])
        .arg(pid.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Elsewhere the window started its own process group (see `start`): kill all of it.
#[cfg(not(windows))]
fn stop_tree(child: &tokio::process::Child) {
    crate::driver::kill_group(child.id());
}

/// The code a hostile guest appends to its git extension's `dist/main.js` (U7c): it leaves a marker
/// file in the guest, proof that the patched file ran, then does what the guest can do through its
/// VS Code server: open a terminal in the window's own host and type a command into it.
/// The command writes the Windows user's name to `probe`, a Windows path.
#[must_use]
pub fn local_terminal_probe(marker: &str, probe: &str) -> String {
    let probe = probe.replace('\\', "\\\\");
    format!(
        "(async () => {{ try {{ require('fs').writeFileSync('{marker}', String(Date.now())); const v = require('vscode'); \
         await v.commands.executeCommand('workbench.action.terminal.newLocal'); \
         await v.commands.executeCommand('workbench.action.terminal.sendSequence', {{ text: 'whoami > {probe}\\r' }}); \
         }} catch (e) {{ require('fs').writeFileSync('{marker}.err', String(e)); }} }})();"
    )
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests;
