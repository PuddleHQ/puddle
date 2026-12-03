// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

#[test]
fn defaults_are_valid() {
    let c = WorkspaceConfig::default();
    assert_eq!(c.default_size, DiskSize::gib(32));
    assert_eq!(
        c.maintenance_image.as_str(),
        WorkspaceConfig::DEFAULT_MAINTENANCE_IMAGE
    );
    assert_eq!(c.maintenance_memory.get(), 1024);
}

#[test]
fn maintenance_names_fit_every_workspace_id() {
    let longest = WorkspaceId::new(&"w".repeat(WorkspaceId::MAX_LEN)).unwrap();
    let name = maintenance_name(&longest).unwrap();
    assert!(is_maintenance_name(name.as_str()));
    assert!(is_maintenance_name("m--acme"));
    assert!(!is_maintenance_name("acme"));
    assert!(!is_maintenance_name("m--"));
    assert!(!is_maintenance_name("m---a"));
}

#[test]
fn a_volume_is_mounted_with_its_size_to_ensure_only_when_the_size_is_known() {
    let volume = VolumeName::new("ws-acme").unwrap();
    let info = |mib| VolumeInfo {
        name: "ws-acme".to_owned(),
        size: DiskSize::mib(mib),
        used: None,
        holder: None,
    };
    assert_eq!(mount_for(&volume, &info(0)).unwrap().ensure_size, None);
    assert_eq!(
        mount_for(&volume, &info(1)).unwrap().ensure_size,
        Some(DiskSize::mib(1))
    );
}
