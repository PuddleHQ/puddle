// SPDX-License-Identifier: AGPL-3.0-or-later
//! Harness for tests that boot real microVMs through the msb SDK (tiers K, W and R).
//!
//! Test code only; never a dependency of product crates.
//!
//! # What a VM test gets
//!
//! [`VmEnv::from_env`] sets up one isolated msb world per test process:
//!
//! - a **per-run prefix** ([`RunPrefix`], from `PUDDLE_VM_PREFIX` or generated) that starts every
//!   sandbox name the run creates, so up to three runs can share a host and cleanup only ever
//!   touches its own sandboxes;
//! - a **private msb home** under `PUDDLE_VM_ROOT` (default: the temp dir) named after the prefix,
//!   holding msb's database, image cache, logs and a `config.json` that points at the runtime
//!   pair. The user's own `~/.microsandbox` is never read or written;
//! - the **runtime pair** (`msb` + `libkrunfw`) from `PUDDLE_VM_RUNTIME_DIR` ([`RuntimePair`]),
//!   the flat layout of msb's release archive. Ambient `MSB_*` variables are refused, because
//!   they would silently override the explicit pair;
//! - an SDK context on the private home ([`VmEnv::context`]): a test makes every SDK call through
//!   it (its collections, or the builders and handles that come from them), so nothing reaches
//!   the SDK's process-wide default context.
//!
//! # Conventions
//!
//! - VM test functions (or their test binaries) are named `vm_*`. nextest runs them only under
//!   `--profile vm`, one at a time, and never retries them (`.config/nextest.toml`).
//! - Real-machine tests (tier R: real client OS, mains power, corporate network) are named
//!   `vm_machine_*`; the CI jobs skip them, `ci/windows-e2e.ps1` runs them.
//! - Sandbox names come from [`VmEnv::sandbox_name`]; images from the constants below.
//!
//! # A browser client
//!
//! [`BrowserClient`] and [`Node`] drive headless Chromium and node beside the VM (module docs in
//! `browser.rs`); tests that use them are named `vm_browser_*` (`vm_soak_browser_*` for a soak) so the CI jobs can tell which
//! partition needs the browser installed.
//!
//! # A desktop VS Code client
//!
//! [`VsCodeRelease`], [`VsCodeLaunch`] and [`VsCodeWindow`] start the pinned desktop VS Code on
//! Remote-SSH and drive it over the DevTools Protocol (module docs in `vscode.rs`); tests that use
//! them are named `vm_vscode_*`, which `ci/vm-filter.sh` keeps out of the partitions: one job runs them. So does a test
//! that needs the runner's desktop for real browsers and the Windows trust confirmation: it is named `vm_nightly_*`.
//!
//! # Running
//!
//! ```text
//! PUDDLE_VM_RUNTIME_DIR=/path/to/msb-0.7.7 cargo nextest run -p puddle-vm-tests --profile vm
//! ```
//!
//! The `vm-linux` and `vm-windows` workflows fetch and verify the runtime with
//! `ci/fetch-msb.sh` and run exactly that.
#![forbid(unsafe_code)]

mod browser;
mod bulk;
mod driver;
mod env;
mod error;
mod flush_trace;
mod freeze;
mod host_memory;
pub mod keepalive;
pub mod load;
mod prefix;
mod pull;
mod runtime;
pub mod soak;
pub mod sockets;
mod vscode;

pub use browser::{
    BROWSER_MODULES_VAR, BrowserClient, BrowserCookie, BrowserSession, NODE_VAR, Node, NodeOutput,
    PageId, PageOutcome, PageRequest,
};
pub use bulk::{BulkHost, STALL_AFTER_BYTES};
pub use env::{Settings, VmEnv, cache_key, create_from_registry, registry_of, test_owner, within};
pub use error::HarnessError;
pub use flush_trace::{FlushTrace, Flushes, flushes_between};
pub use freeze::{FrozenProcess, Gaps, parse_ticks};
#[cfg(target_os = "linux")]
pub use host_memory::peak_resident_bytes;
pub use host_memory::resident_bytes;
pub use prefix::RunPrefix;
pub use pull::pull_with_retry;
pub use runtime::{AMBIENT_MSB_VARS, RuntimePair, refuse_ambient_msb_vars};
pub use vscode::{
    Attached, VSCODE_DIR_VAR, VsCodeLaunch, VsCodeRelease, VsCodeWindow, local_terminal_probe,
};

/// The stock devcontainer image every VM tier boots first.
pub const DEBIAN_DEVCONTAINER: &str = "mcr.microsoft.com/devcontainers/base:debian@sha256:41ff7ce12ec45f2704f27a6e091831186ad922ec8112e6339425bfefdf5a70f9";

/// Environment variable naming the directory that holds `msb` and `libkrunfw`.
pub const RUNTIME_DIR_VAR: &str = "PUDDLE_VM_RUNTIME_DIR";

/// Environment variable with the run prefix; generated when unset.
pub const PREFIX_VAR: &str = "PUDDLE_VM_PREFIX";

/// Environment variable with the directory private msb homes go under; the temp dir when unset.
pub const ROOT_VAR: &str = "PUDDLE_VM_ROOT";

/// Environment variable with the default log level of msb's sandbox runtimes (`error`, `warn`,
/// `info`, `debug` or `trace`); unset leaves them silent. The VM workflows set `debug`, so a failed
/// boot's `runtime.log` has the VMM trace.
pub const MSB_LOG_LEVEL_VAR: &str = "PUDDLE_VM_MSB_LOG_LEVEL";

/// Label every harness-created sandbox carries, with the run prefix as its value.
pub const RUN_LABEL: &str = "puddle-vm-run";
