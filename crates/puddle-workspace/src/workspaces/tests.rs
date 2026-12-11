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

fn info_held_by(holder: Option<&str>) -> VolumeInfo {
    VolumeInfo {
        name: "ws-acme".to_owned(),
        size: DiskSize::mib(1),
        used: None,
        holder: holder.map(str::to_owned),
    }
}

fn in_use(err: &WorkspaceError) -> (&str, &str) {
    match err {
        WorkspaceError::InUse { workspace, holder } => (workspace, holder),
        other => panic!("not InUse: {other:?}"),
    }
}

#[test]
fn a_volume_nobody_holds_has_no_running_holder_and_one_held_by_a_puddle_sandbox_names_it() {
    let w = Workspaces::default();
    let id = WorkspaceId::new("acme").unwrap();
    assert_eq!(w.running_holder(&id, &info_held_by(None)).unwrap(), None);
    assert_eq!(
        w.running_holder(&id, &info_held_by(Some("acme-box")))
            .unwrap(),
        Some(SandboxName::new("acme-box").unwrap())
    );
}

#[test]
fn a_volume_held_under_a_name_puddle_could_not_have_made_is_in_use_by_that_name() {
    let w = Workspaces::default();
    let id = WorkspaceId::new("acme").unwrap();
    let err = w
        .running_holder(&id, &info_held_by(Some("Not A Name!")))
        .unwrap_err();
    assert_eq!(in_use(&err), ("acme", "Not A Name!"));
}

#[test]
fn a_workspace_being_created_or_maintained_is_in_use_by_that_sandbox() {
    let w = Workspaces::default();
    let id = WorkspaceId::new("acme").unwrap();
    let creating = SandboxName::new("acme-box").unwrap();
    assert_eq!(w.registry.reserve(&id, &creating), Ok(false));
    let err = w.running_holder(&id, &info_held_by(None)).unwrap_err();
    assert_eq!(in_use(&err), ("acme", "acme-box"));

    let other = SandboxName::new("m--other").unwrap();
    let err = w.borrow(&id, &other).unwrap_err();
    assert_eq!(in_use(&err), ("acme", "acme-box"));
}

#[test]
fn a_workspace_a_maintenance_sandbox_has_cannot_be_lent_to_a_second() {
    let w = Workspaces::default();
    let id = WorkspaceId::new("acme").unwrap();
    let first = SandboxName::new("m--acme").unwrap();
    let second = SandboxName::new("m--acme2").unwrap();
    assert_eq!(w.borrow(&id, &first), Ok(()));
    let err = w.borrow(&id, &second).unwrap_err();
    assert_eq!(in_use(&err), ("acme", "m--acme"));
}
