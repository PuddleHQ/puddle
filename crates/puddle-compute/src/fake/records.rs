// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the fake keeps per sandbox and per volume.

use puddle_types::{CpuCount, GuestEnv, WorkspaceStatus};

use super::exec::Files;
use crate::{DiskSize, RootDiskUse, SandboxSpec, SandboxUsage};

pub(crate) struct VolumeRecord {
    pub(super) size: DiskSize,
    /// What the volume "takes on the host", as a test sets it; `None` is a runtime that cannot say.
    pub(super) used: Option<DiskSize>,
    pub(super) files: Files,
}

pub(super) struct SandboxRecord {
    pub(super) spec: SandboxSpec,
    pub(super) status: WorkspaceStatus,
    pub(super) boot: u64,
    pub(super) files: Files,
    /// What the root disk "holds on the host", as a test sets it; `None` is a runtime that
    /// cannot say.
    pub(super) root_disk: Option<RootDiskUse>,
    /// A size [`crate::Runtime::grow_root_disk`] left for the next boot (the runtime could not grow
    /// live), applied by [`SandboxRecord::boot`].
    pub(super) pending_root: Option<DiskSize>,
    /// What a test set [`crate::Runtime::usage`] to answer; `None` answers a quiet guest that uses a
    /// quarter of its memory.
    pub(super) usage: Option<SandboxUsage>,
    /// The variables the guest booted with: a [`crate::Runtime::set_env`] on a running sandbox only
    /// shows at the next boot, as on a real guest.
    pub(super) booted_env: GuestEnv,
}

impl SandboxRecord {
    /// The reported root disk capacity becomes `size`.
    pub(super) fn grow_reported(&mut self, size: DiskSize) {
        if let Some(root) = &mut self.root_disk {
            root.size = size;
        }
    }

    /// The guest's view of its memory at boot, like the kernel's `/proc/meminfo`.
    pub(super) fn boot(&mut self, boot: u64) {
        self.status = WorkspaceStatus::Running;
        self.boot = boot;
        self.booted_env = self.spec.env.clone();
        if let Some(size) = self.pending_root.take() {
            self.grow_reported(size);
        }
        let kib = u64::from(self.spec.memory.get()) * 1024;
        self.files.insert(
            MEMINFO.to_owned(),
            format!("MemTotal:       {kib} kB\n").into_bytes(),
        );
        let last = self.spec.cpus.map_or(1, CpuCount::get).saturating_sub(1);
        let online = if last == 0 {
            "0\n".to_owned()
        } else {
            format!("0-{last}\n")
        };
        self.files
            .insert(CPUS_ONLINE.to_owned(), online.into_bytes());
    }
}

/// Where the fake writes `MemTotal` at every boot.
const MEMINFO: &str = "/proc/meminfo";

/// Where the fake writes the online CPU range at every boot.
const CPUS_ONLINE: &str = "/sys/devices/system/cpu/online";
