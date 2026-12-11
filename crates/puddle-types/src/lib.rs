// SPDX-License-Identifier: AGPL-3.0-or-later
//! Shared types for Puddle's crates: identifiers, wire types and errors that cross crate
//! boundaries. Keep this crate small and free of I/O, so every other crate can depend on it.
//!
//! | Item | What |
//! |---|---|
//! | [`SandboxName`], [`WorkspaceId`], [`VolumeName`], [`ImageRef`], [`CheckoutDir`] | validated names; workspace id, sandbox and volume names are DNS labels |
//! | [`GuestPath`], [`GuestFile`], [`GuestEnv`] | what providers put into a guest; the boot hook applies them |
//! | [`ApplyKind`], [`MergeSpec`], [`unmerge`] | merged files: Puddle owns only some keys of a user's file; the engine `puddle-agent` runs in the guest |
//! | [`CpuCount`] | guest vCPU count: at least 1, default 4 or half the cores (the setting and its maximum are in `puddle-settings`) |
//! | [`MemoryMib`] | guest memory size: 256 MiB to 1 TiB, default 8 GiB (the setting is in `puddle-settings`) |
//! | [`Problem`], [`Problems`] | what Puddle did on its own that failed, listed until its cause goes away |
//! | [`WorkspaceStatus`], [`Event`], [`EventSink`] | workspace states and the user-facing event stream (incl. [`Event::OomKill`]) |
//! | [`Host`], [`DomainName`] | a normalised egress destination (the proxy normalises, everyone else validates) |
//! | [`EgressRequest`], [`Decision`], [`Policy`] | what the proxy asks the rules engine and what it gets back |
//! | [`ConnectionEvent`], [`ConnectionLog`] | one connection as the proxy reports it for the audit, and where it goes (the store) |
//! | [`QueryName`] | the name of a query parameter a secret is swapped in |
//! | [`CompanySignal`] | which host signal put an address in the company network (audit `signal`) |
//! | [`LocalCategory`] | the local-destination categories (spec R-14): one toggle each, classified by `puddle-netpolicy` |
//! | [`ValidationError`] | the one error every checked constructor returns |
//!
//! Every checked type validates in its constructor *and* when deserialised, so a value of the
//! type is always valid. Names are compared and hashed as plain strings.
#![forbid(unsafe_code)]

mod connection;
mod cpus;
mod error;
mod event;
mod fill;
#[cfg(any(test, feature = "testing"))]
pub mod fixture;
mod guest;
mod hex;
mod host;
mod host_pattern;
mod image_download;
mod interception;
mod local;
mod memory;
mod merge;
mod name;
mod origin_refusal;
pub mod panic_hook;
mod percent;
mod policy;
mod problems;
mod program;
mod public_suffix;
mod query_name;
mod reason_code;
mod request_match;
mod session_user;
mod source_name;
mod source_spec;
mod tool;

pub use connection::{
    ConnectionDecision, ConnectionEvent, ConnectionLog, ConnectionOrigin, ConnectionOutcome,
    ConnectionProtocol, ConnectionReason, GitOperation, HttpRequestLine, NullConnectionLog,
    RefusedReason, request_path,
};
pub use cpus::CpuCount;
pub use error::ValidationError;
pub use event::DiskSpaceLevel;
pub use event::{
    CollectingSink, DiskKind, Event, EventSink, ForeignCredentialKind, GitAccess, LoginProblemKind,
    NullSink, PendingEnd, PendingSummary, ToolsState, UnknownTokenKind, WorkspaceStatus,
    WorkspaceStep,
};
pub use fill::{Fill, Rgb, SET_PALETTE};
pub use guest::{ApplyKind, FileMode, GuestEnv, GuestFile, GuestPath, GuestPathLit};
pub use host::{DomainName, Host, MAX_LABEL_LEN, MAX_NAME_LEN};
pub use host_pattern::HostPattern;
pub use interception::{CURATED_PASS_THROUGH, InterceptionMode};
pub use local::{CompanySignal, LocalCategory};
pub use memory::MemoryMib;
pub use merge::{
    MAX_MERGE_FILE, MergeEntry, MergeFormat, MergeRefusal, MergeSpec, Merged, Unmerged,
    parse as parse_merge_file, unmerge,
};
pub use name::{
    CheckoutDir, EntryId, ImageRef, ImageRefLit, MAINTENANCE_PREFIX, RESERVED_WORKSPACE_NAMES,
    SandboxName, VolumeName, WORKSPACE_VOLUME_PREFIX, WorkspaceId,
};

pub use source_name::{
    AccountName, HostName, HostNameLit, NameError, OrgName, StoredId, TenantId, UrlPath,
};
pub use source_spec::{AZURE_DEVOPS_HOST, SourceSpec, TokenScope};

pub use hex::hex_lower;
pub use image_download::{ImageDownload, ImageDownloadState};
pub use origin_refusal::OriginRefusal;
pub use percent::{escape_at, hex_digit, percent_decoded, percent_decoded_bytes};
pub use policy::{
    BlockReason, Decision, EgressRequest, PatternKind, PendingId, PendingOutcome, Policy,
    PolicyError, ProtocolHint, RequestRuleId, RuleId, RuleSetId, SuffixAllows, UserSetId,
};
pub use problems::{Problem, Problems};
pub use program::{PROGRAM_MAX_CHARS, Program};
pub use public_suffix::{covers_public_suffix, is_parent_of_public_suffix};
pub use query_name::{MAX_QUERY_NAME_LEN, QueryName};
pub use reason_code::{FailedRequestCode, LimitCode, PassThroughCode, ReasonCode, ReasonPrefix};
pub use request_match::{
    CanonicalPath, MAX_METHODS, MAX_PATH_PATTERN, MAX_PATH_SEGMENTS, MethodError, Methods,
    PathPattern, PathPatternError, target_path,
};
pub use session_user::SessionUser;
pub use tool::{ToolName, ToolVersion, ToolsFileHash};

/// Puddle's version: `PUDDLE_BUILD_VERSION` when the build sets it (ci/build-msi.sh stamps a CI build
/// of the unversioned develop line `0.0.<run number>`, so an upgrade test can require a newer build),
/// else the workspace manifest's.
pub const VERSION: &str = match option_env!("PUDDLE_BUILD_VERSION") {
    Some(stamped) => stamped,
    None => env!("CARGO_PKG_VERSION"),
};

/// The commit this build was made from, 9 characters: `PUDDLE_BUILD_COMMIT` when the build sets it
/// (ci/build-msi.sh stamps it from `git rev-parse`), else `dev`.
pub const COMMIT: &str = match option_env!("PUDDLE_BUILD_COMMIT") {
    Some(stamped) => stamped,
    None => "dev",
};

/// The line a Puddle binary prints for `--version`: the program name and Puddle's version.
///
/// ```
/// assert_eq!(puddle_types::version_line("puddle"), format!("puddle {}", puddle_types::VERSION));
/// ```
#[must_use]
pub fn version_line(program: &str) -> String {
    format!("{program} {VERSION}")
}

#[cfg(test)]
mod tests;
