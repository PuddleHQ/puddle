// SPDX-License-Identifier: AGPL-3.0-or-later
//! Turns msb's live metrics sample into the runtime-neutral [`SandboxUsage`].

use microsandbox::sandbox::SandboxMetrics;
use puddle_compute::{InUse, SandboxUsage};

/// What the guest reported in one sample.
pub(crate) struct Sample {
    pub cpu_percent: f32,
    /// Guest memory in use; meaningless when `memory_available` is `None`.
    pub memory_used: u64,
    /// Set when the guest's balloon statistics reached the host.
    pub memory_available: Option<u64>,
    pub memory_limit: u64,
    pub upper_used: Option<u64>,
    pub upper_free: Option<u64>,
}

impl From<&SandboxMetrics> for Sample {
    fn from(m: &SandboxMetrics) -> Self {
        Self {
            cpu_percent: m.cpu_percent,
            memory_used: m.memory_bytes,
            memory_available: m.memory_available_bytes,
            memory_limit: m.memory_limit_bytes,
            upper_used: m.upper_used_bytes,
            upper_free: m.upper_free_bytes,
        }
    }
}

/// The usage a sample shows. Memory is `None` until the guest reports it (msb sends 0 used
/// before that, which would read as an idle guest), and the root disk is `None` unless the guest
/// sampled both its used and free bytes.
pub(crate) fn usage_from(sample: &Sample) -> SandboxUsage {
    let memory = (sample.memory_available.is_some() && sample.memory_limit > 0).then(|| InUse {
        used_bytes: sample.memory_used.min(sample.memory_limit),
        total_bytes: sample.memory_limit,
    });
    let root_disk = sample
        .upper_used
        .zip(sample.upper_free)
        .map(|(used, free)| InUse {
            used_bytes: used,
            total_bytes: used.saturating_add(free),
        });
    SandboxUsage {
        cpu_percent: if sample.cpu_percent.is_finite() {
            sample.cpu_percent.max(0.0)
        } else {
            0.0
        },
        memory,
        root_disk,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Sample {
        Sample {
            cpu_percent: 150.0,
            memory_used: 1 << 30,
            memory_available: Some(3 << 30),
            memory_limit: 4 << 30,
            upper_used: Some(2 << 30),
            upper_free: Some(6 << 30),
        }
    }

    #[test]
    fn a_full_sample_maps_each_figure() {
        let u = usage_from(&sample());
        assert_eq!(u.cpu_percent, 150.0);
        assert_eq!(
            u.memory,
            Some(InUse {
                used_bytes: 1 << 30,
                total_bytes: 4 << 30
            })
        );
        assert_eq!(
            u.root_disk,
            Some(InUse {
                used_bytes: 2 << 30,
                total_bytes: 8 << 30
            })
        );
    }

    #[test]
    fn memory_is_missing_until_the_guest_reports_it() {
        let u = usage_from(&Sample {
            memory_available: None,
            memory_used: 0,
            ..sample()
        });
        assert_eq!(u.memory, None);
        assert!(u.root_disk.is_some());
    }

    #[test]
    fn the_root_disk_is_missing_unless_both_figures_are_there() {
        for (used, free) in [(None, Some(1)), (Some(1), None), (None, None)] {
            let u = usage_from(&Sample {
                upper_used: used,
                upper_free: free,
                ..sample()
            });
            assert_eq!(u.root_disk, None);
        }
    }

    #[test]
    fn odd_numbers_are_kept_in_range() {
        let u = usage_from(&Sample {
            cpu_percent: f32::NAN,
            memory_used: 9 << 30,
            ..sample()
        });
        assert_eq!(u.cpu_percent, 0.0);
        assert_eq!(u.memory.unwrap().used_bytes, 4 << 30);
        let none = usage_from(&Sample {
            memory_limit: 0,
            ..sample()
        });
        assert_eq!(none.memory, None);
    }
}
