// SPDX-License-Identifier: AGPL-3.0-or-later
//! The runtime's usage sample as the API's [`WorkspaceUsage`].

use puddle_compute::{InUse, SandboxUsage};
use puddle_services::wire::{UsageFigure, WorkspaceUsage};

const MIB: u64 = 1024 * 1024;

fn figure(of: InUse) -> UsageFigure {
    UsageFigure {
        used_mib: of.used_bytes / MIB,
        total_mib: of.total_bytes / MIB,
    }
}

/// The answer for a running workspace: every figure of `sample`, or none of them when the runtime
/// has no sample.
pub(super) fn wire(cpus: u32, sample: Option<SandboxUsage>) -> WorkspaceUsage {
    WorkspaceUsage {
        running: true,
        cpus,
        cpu_percent: sample.map(|s| s.cpu_percent),
        memory: sample.and_then(|s| s.memory).map(figure),
        root_disk: sample.and_then(|s| s.root_disk).map(figure),
    }
}
