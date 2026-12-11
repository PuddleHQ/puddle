// SPDX-License-Identifier: AGPL-3.0-or-later
// measurement touch
//! Puddle's desktop shell (desktop): a Tauri 2 app that runs the API in-process and shows
//! the single-page app in its main window.
//!
//! # Design
//!
//! * The page is not served by Tauri. The API serves it from `http://127.0.0.1:<port>/` (feature
//!   `embedded-ui` of `puddle-api`), so the page and the API share one origin: no CORS, SSE works,
//!   and a browser tab runs the same code as the window.
//! * The main window (label `main`, [`window::MAIN_LABEL`]) gets the API token from a start-up
//!   script ([`window::init_script`]) and has **one Tauri permission**: `dialog:allow-open`, for the
//!   create form's "Choose folder" button. The SPA is a remote page to Tauri, so `capabilities/main.json`
//!   names the API's loopback origin (`http://127.0.0.1:*`) under `remote`; no other window gets
//!   it, and the file never uses `windows: ["*"]`. `build.rs` ships an app ACL manifest, so an app
//!   command is refused to everyone until a capability names it. The ACL tests in `tests/acl.rs`
//!   enforce all of this.
//! * The window stays on the API's origin ([`navigation::OriginPolicy`]). Web addresses elsewhere
//!   go to the default browser, called from Rust; everything else is dropped. A link that goes
//!   nowhere (the opener failed, or the window refused it) is raised as a background problem
//!   ([`links`]), which the page shows as a notice.
//! * The backend is the Puddle host, the same one `puddle serve` runs, in this process
//!   ([`backend::Source`]). Its synchronous phase runs in [`run`] before Tauri starts a thread,
//!   inside the job that ends the workspaces' machines with the shell if it dies. A debug build
//!   with the `fixture` feature shows the in-memory fixture instead when `PUDDLE_APP_FIXTURE=1`.
//! * An attach in the browser opens a workspace's editor window through [`launcher::AppLauncher`],
//!   the host's [`puddle_services::workspaces::Launcher`] in this app: the shell signs in for the window and opens it.
//! * Quitting runs [`shell::stop`]: the workspaces' editor windows close, then the host trims and
//!   stops every workspace before its API ends.
//! * The tray, the close and minimize buttons, the badge and the operating-system notifications
//!   run in Rust ([`desktop`]), driven by [`backend::Backend::events`] and the settings; the page
//!   calls no Tauri API for any of them. A panic writes a crash file ([`crash`]), nothing is sent.
// Not `forbid` on Windows: `accelerators` and `webview_environment` make WebView2 COM calls.
#![cfg_attr(not(windows), forbid(unsafe_code))]

#[cfg(windows)]
mod accelerators;
pub mod autostart;
pub mod backend;
pub mod badge;
pub mod crash;
pub mod desktop;
pub mod download;
#[cfg(feature = "fixture")]
mod fixture;
pub mod icon;
pub mod launcher;
pub mod links;
pub mod navigation;
pub mod notify;
mod quit;
mod quit_shortcut;
pub mod sandbox_window;
pub mod shell;
mod signals;
pub mod tray;
pub mod tray_workspaces;
#[cfg(windows)]
mod webview_environment;
pub mod window;

pub use shell::{Options, ShellError, context, report_startup_failure, run, with_plugins};
