// SPDX-License-Identifier: AGPL-3.0-or-later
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
