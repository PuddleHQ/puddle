// SPDX-License-Identifier: AGPL-3.0-or-later
//! The whole host on fakes: the sandbox runtime is `FakeRuntime` with a scripted guest, the
//! machine is a fake that records what it was asked, and everything else (store, proxies, the
//! workspace service, the API, the UI route, the event stream) is the real code.
//!
//! What a green run does not prove, because the fake makes it true (each needs the VM tier or a
//! test of its own):
//! - No guest script runs: a command is matched by the identity of its script constant and
//!   answered with canned text, so a script that is broken or whose output drifts from its parser
//!   passes.
//! - The boot plan is read back by a second decoder in this file, never executed by a shell.
//! - No TLS connection is terminated and no credential is injected; `decrypts` and `stand_ins`
//!   read the host's registry.
//! - A sandbox is `Running` the moment `create` or `start` returns; `Starting`, `Draining` and
//!   `Paused` exist only where a test sets them.
//! - Dropping the owning handle stops the fake VM, a killed process does not; a kill is a panic
//!   in one host task and a restart is a second `Host` in the same process, so a static survives
//!   it unseen.
//! - Image pulls are instant, trim reports 4,096 bytes, and the terminal's `whoami` and
//!   `hostname` are the fake shell's.
//! - `Rig::start_with` writes `settings/global.json` with mise off before every start.
#![expect(
    clippy::assert_is_empty,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    reason = "a failed step fails the test; emptiness reads best as a plain assert"
)]

use puddle_host_test_support::support;

#[cfg(target_os = "linux")]
#[path = "fake_host/api_latency.rs"]
mod api_latency;
#[path = "fake_host/attach_places.rs"]
mod attach_places;
#[path = "fake_host/backup_restore.rs"]
mod backup_restore;
#[path = "fake_host/backup_round_trip.rs"]
mod backup_round_trip;
#[path = "fake_host/blocking_pool.rs"]
mod blocking_pool;
#[cfg(target_os = "linux")]
#[path = "fake_host/churn.rs"]
mod churn;
#[path = "fake_host/cleanup_and_problems.rs"]
mod cleanup_and_problems;
#[cfg(unix)]
#[path = "fake_host/company_proxy.rs"]
mod company_proxy;
#[path = "fake_host/contract.rs"]
mod contract;
#[path = "fake_host/credential_store_and_shell_init.rs"]
mod credential_store_and_shell_init;
#[path = "fake_host/delete_rename_activity.rs"]
mod delete_rename_activity;
#[path = "fake_host/direct_ssh_and_logins.rs"]
mod direct_ssh_and_logins;
#[path = "fake_host/dropped_requests.rs"]
mod dropped_requests;
#[path = "fake_host/editor_attach.rs"]
mod editor_attach;
#[path = "fake_host/editor_problems.rs"]
mod editor_problems;
#[cfg(unix)]
#[path = "fake_host/editor_unpack.rs"]
mod editor_unpack;
#[path = "fake_host/environment_and_secrets.rs"]
mod environment_and_secrets;
#[path = "fake_host/file_vault.rs"]
mod file_vault;
#[path = "fake_host/forwards_and_local_checkout.rs"]
mod forwards_and_local_checkout;
#[path = "fake_host/front.rs"]
mod front;
#[path = "fake_host/grow_room.rs"]
mod grow_room;
#[path = "fake_host/guest_boot_plan.rs"]
mod guest_boot_plan;
#[path = "fake_host/guest_problems_and_variables.rs"]
mod guest_problems_and_variables;
#[path = "fake_host/kill_points.rs"]
mod kill_points;
#[path = "fake_host/lifecycle_refusals.rs"]
mod lifecycle_refusals;
#[path = "fake_host/live_settings_changes.rs"]
mod live_settings_changes;
#[cfg(feature = "mise")] // needs the managed mise layer, dormant in the shipped build
#[path = "fake_host/managed_tools.rs"]
mod managed_tools;
#[path = "fake_host/missing_volume_and_ids.rs"]
mod missing_volume_and_ids;
#[path = "fake_host/proxy_sign_ins_and_audit.rs"]
mod proxy_sign_ins_and_audit;
#[path = "fake_host/pull_progress.rs"]
mod pull_progress;
#[path = "fake_host/repositories.rs"]
mod repositories;
#[path = "fake_host/restart_and_crash.rs"]
mod restart_and_crash;
#[path = "fake_host/restore.rs"]
mod restore;
#[path = "fake_host/restore_running.rs"]
mod restore_running;
#[path = "fake_host/root_disk.rs"]
mod root_disk;
#[path = "fake_host/rules_after_restart.rs"]
mod rules_after_restart;
#[path = "fake_host/sandbox_resources.rs"]
mod sandbox_resources;
#[cfg(target_os = "linux")]
#[path = "fake_host/secret_leaks.rs"]
mod secret_leaks;
#[path = "fake_host/shutdown.rs"]
mod shutdown;
#[path = "fake_host/start_failures_and_trust.rs"]
mod start_failures_and_trust;
#[path = "fake_host/start_folder_and_dev_cert.rs"]
mod start_folder_and_dev_cert;
#[path = "fake_host/startup_and_api.rs"]
mod startup_and_api;
#[path = "fake_host/terminals.rs"]
mod terminals;
#[cfg(feature = "mise")] // needs the managed mise layer, dormant in the shipped build
#[path = "fake_host/tools_edit.rs"]
mod tools_edit;
#[cfg(feature = "mise")] // needs the managed mise layer, dormant in the shipped build
#[path = "fake_host/tools_install.rs"]
mod tools_install;
#[path = "fake_host/upgrade_fixtures.rs"]
mod upgrade_fixtures;
#[path = "fake_host/workspace_list_at_start.rs"]
mod workspace_list_at_start;
#[path = "fake_host/workspace_usage.rs"]
mod workspace_usage;

use std::fmt::Write as _;
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use puddle_api::{UiAssets, UiFile};
use puddle_certs::{CorporateRoots, SOURCES, StoreSnapshot};
use puddle_compute::fake::{ExecContext, FakeRuntime, Fault, Op};
use puddle_compute::{ExecOutput, ExecRequest, ImageConfig, Runtime};
use puddle_host::{
    FreeSpaceTiming, GuestSettings, Host, HostConfig, HostError, HostPaths, PREPARE_STEPS,
    Platform, Prepared, RewriteGate, RuntimeFactory, RuntimeInputs, SHUTDOWN_STEPS, START_STEPS,
    Step, prepare,
};
use puddle_netpolicy::EndpointKind;
use puddle_runtime::{RuntimeLayout, RuntimeVersion};
use puddle_secrets::{MemoryStore, SecretStore as _};
use puddle_services::workspaces::WorkspaceService as _;
use puddle_services::{
    workspaces::BrowserTarget, workspaces::DesktopTarget, workspaces::LaunchError,
    workspaces::Launcher, workspaces::WorkspaceRecord,
};
use puddle_test_kit::{eventually, next_event_matching, no_event_matching};
use puddle_types::fixture;
use puddle_types::{
    DiskSpaceLevel, Event, EventSink, GuestEnv, GuestPath, ImageRef, SandboxName, WorkspaceId,
    WorkspaceStatus,
};
use puddle_upstream::{Discovery, FakeOs, Mode, ProxyConfig};
use puddle_workspace::{
    CLEAR_LOCKS_SH, CLONE_SH, DELETE_CHECK_SH, FINISH_IMPORT_SH, OLDER_MOUNT_SH,
    OLDER_MOUNT_STEP_GUEST, PREPARE_SH,
};
use rustls::pki_types::pem::PemObject;
use serde_json::json;
use support::{Api, TestDevCert, ended, hermetic_options};

#[path = "fake_host/guest.rs"]
mod guest;
#[path = "fake_host/helpers.rs"]
mod helpers;
#[path = "fake_host/launcher.rs"]
mod launcher;
#[path = "fake_host/rig.rs"]
mod rig;

use guest::*;
use helpers::*;
use launcher::*;
use rig::*;
