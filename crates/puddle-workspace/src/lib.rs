// SPDX-License-Identifier: AGPL-3.0-or-later
//! Workspace volume lifecycle (ADR 0006).
//!
//! Each workspace is a named msb disk volume `ws-<id>` (ext4), mounted at `/workspace` in its sandbox.
//! The volume outlives its sandboxes: rebuilding a sandbox reattaches it. Code gets in by
//! cloning inside the guest, into a subdirectory (the volume root also holds Puddle's `.puddle`).
//!
//! | Need | Call |
//! |---|---|
//! | create or reuse the volume, attach it to a new sandbox | [`Workspaces::create`], or [`Workspaces::prepare`] → [`Attachment`] around your own create (the boot hook) |
//! | one writer: refuse a second attach naming the holder | built into `prepare`: [`WorkspaceError::InUse`] |
//! | a failed create leaves nothing (record, stale dir, new volume) | [`Attachment::abort`] |
//! | paths in the guest, the clone command (the checkout's name is a [`puddle_types::CheckoutDir`]) | [`Layout`] |
//! | clone a checkout, then `sync` once after the last (a VMM kill right after a clone can lose the repo) | [`Workspaces::clone_checkout`], [`Workspaces::sync`] |
//! | after every boot: Puddle's directory, and stale git locks of a crash cleared | [`Workspaces::after_boot`] ([`Workspaces::clear_stale_locks`]) |
//! | `fstrim` before stop; "reclaim space" | [`Workspaces::stop`], [`Workspaces::reclaim_space`] |
//! | list the checkouts on the volume, or read one (the guest's list; its output is hostile input) | [`Workspaces::list_checkouts`], [`Workspaces::read_checkout`], [`Workspaces::exists_on_volume`] |
//! | delete after listing unsaved work, with explicit confirmation | [`Workspaces::check_delete`] → [`DeleteReport::confirm`] → [`Workspaces::delete`] |
//! | reconcile after a restart | [`Workspaces::adopt`], [`is_maintenance_name`] |
//!
//! A workspace no sandbox runs with is checked or trimmed in a short-lived maintenance sandbox
//! (`m--<id>`, [`WorkspaceConfig::maintenance_image`]) that is removed again afterwards.
//!
//! ```
//! # tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
//! use puddle_compute::fake::FakeRuntime;
//! use puddle_compute::{Runtime, SandboxSpec};
//! use puddle_types::{ImageRef, SandboxName, WorkspaceId};
//! use puddle_workspace::{WorkspaceError, Workspaces};
//!
//! let rt = FakeRuntime::new();
//! let workspaces = Workspaces::default();
//! let id = WorkspaceId::new("acme").unwrap();
//! let image = ImageRef::new(FakeRuntime::DEBIAN).unwrap();
//! let spec = |n: &str| SandboxSpec::new(SandboxName::new(n).unwrap(), image.clone());
//!
//! let _first = workspaces.create(&rt, &id, spec("one"), None).await.unwrap();
//! let refused = workspaces.create(&rt, &id, spec("two"), None).await.unwrap_err();
//! assert_eq!(refused.to_string(), r#"workspace "acme" is in use by sandbox "one""#);
//! assert!(matches!(refused, WorkspaceError::InUse { .. }));
//! # });
//! ```
#![forbid(unsafe_code)]

mod check;
mod checkouts;
mod error;
mod guest_output;
mod guest_text;
mod import;
mod layout;
mod locks;
mod registry;
mod trim;
mod workspaces;

pub use check::{
    CHECK_TIMEOUT, DELETE_CHECK_SH, DeleteConfirmation, DeleteReport, Findings, Listing, MAX_ITEMS,
    MAX_REPOS, RepoReport,
};
pub use checkouts::{
    CHECKOUTS_SH, CHECKOUTS_TIMEOUT, CheckoutList, FoundCheckout, MAX_CHECKOUTS, MAX_FIELD,
    RemoteNote,
};
pub use error::WorkspaceError;
pub use import::{
    CheckoutRefusal, FINISH_IMPORT_SH, Import, LocalCheckout, https_form, import_mount,
};
pub use layout::{
    CLONE_SH, LOST_AND_FOUND, Layout, OLDER_MOUNT_SH, OLDER_MOUNT_STEP_GUEST, PREPARE_SH,
    PUDDLE_DIR, WORKSPACE_DIR,
};
pub use locks::{CLEAR_LOCKS_SH, CLEAR_LOCKS_TIMEOUT, LockReport, MAX_LOCKS};
pub use registry::{HoldKind, Holder};
pub use trim::{STOP_TRIM_TIMEOUT, TRIM_TIMEOUT, TrimReport};
pub use workspaces::{
    Attachment, Deleted, ImportReport, KeptSize, MAINTENANCE_PREFIX, StopReport, WorkspaceConfig,
    Workspaces, is_maintenance_name,
};
