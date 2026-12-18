// SPDX-License-Identifier: AGPL-3.0-or-later
//! How busy a running workspace is, on the wire. Every field is always present (ADR 0002).

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// How much of something is in use, in MiB.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UsageFigure {
    /// In use now.
    pub used_mib: u64,
    /// What there is.
    pub total_mib: u64,
}

/// What the workspace's guest reports of its own CPU, memory and root disk, sampled about once a
/// second. A figure the guest has not reported is `null`: the page says "not available" rather
/// than showing zero.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceUsage {
    /// The workspace runs and so has figures. A stopped one answers `false` and `null` for the
    /// rest: its configured sizes are on the workspace itself.
    pub running: bool,
    /// The vCPUs the workspace has (its setting; a running one keeps what it booted with until
    /// it restarts), also when it is stopped.
    pub cpus: u32,
    /// The guest's CPU use over the last sample: 100 is one vCPU fully busy, so the most it
    /// reads is 100 times the workspace's vCPU count. `null` when not available.
    #[schema(required = true)]
    pub cpu_percent: Option<f32>,
    /// Guest memory in use, of the memory the workspace has. `null` until the guest reports it.
    #[schema(required = true)]
    pub memory: Option<UsageFigure>,
    /// The root disk as the guest sees it (what `df` says), which falls when files are deleted,
    /// unlike the space the disk image takes on this computer. `null` when not available.
    #[schema(required = true)]
    pub root_disk: Option<UsageFigure>,
}

impl WorkspaceUsage {
    /// What a workspace that is not running answers.
    #[must_use]
    pub const fn stopped(cpus: u32) -> Self {
        Self {
            running: false,
            cpus,
            cpu_percent: None,
            memory: None,
            root_disk: None,
        }
    }
}
