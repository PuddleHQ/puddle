// SPDX-License-Identifier: AGPL-3.0-or-later
use puddle_compute::{InUse, SandboxUsage};
use puddle_services::wire::{UsageFigure, WorkspaceUsage};

use super::usage::wire;

const MIB: u64 = 1024 * 1024;

#[test]
fn a_sample_becomes_mib_figures() {
    let got = wire(
        4,
        Some(SandboxUsage {
            cpu_percent: 37.5,
            memory: Some(InUse {
                used_bytes: 1536 * MIB + 5,
                total_bytes: 4096 * MIB,
            }),
            root_disk: None,
        }),
    );
    assert_eq!(
        got,
        WorkspaceUsage {
            running: true,
            cpus: 4,
            cpu_percent: Some(37.5),
            memory: Some(UsageFigure {
                used_mib: 1536,
                total_mib: 4096
            }),
            root_disk: None,
        }
    );
}

#[test]
fn no_sample_leaves_every_figure_out_but_says_running() {
    assert_eq!(
        wire(4, None),
        WorkspaceUsage {
            running: true,
            ..WorkspaceUsage::stopped(4)
        }
    );
}
