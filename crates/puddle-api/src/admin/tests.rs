// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

#[test]
fn a_workspace_is_up_while_its_sandbox_runs_or_is_coming_or_going() {
    for up in [
        WorkspaceStatus::Starting,
        WorkspaceStatus::Running,
        WorkspaceStatus::Draining,
        WorkspaceStatus::Paused,
    ] {
        assert!(is_up(up), "{up:?}");
    }
    for down in [
        WorkspaceStatus::Created,
        WorkspaceStatus::Stopped,
        WorkspaceStatus::Crashed,
        WorkspaceStatus::VolumeMissing,
    ] {
        assert!(!is_up(down), "{down:?}");
    }
}

#[test]
fn counts_saturate_instead_of_wrapping() {
    assert_eq!(count(3), 3);
    assert_eq!(count(usize::MAX), u32::MAX);
}

#[test]
fn only_a_missing_user_answers_404_when_a_delete_looks_the_user_up() {
    let id = UserId::from_stored(7);
    let missing = user_lookup_error(StoreError::UnknownUser(id), id);
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    let broken = user_lookup_error(StoreError::SetupDone, id);
    assert_ne!(broken.status(), StatusCode::NOT_FOUND);
}

#[test]
fn a_workspace_uses_its_data_disk_and_its_root_disk() {
    let record = |data, root| {
        let mut record = WorkspaceRecord::new(
            WorkspaceId::new("box").unwrap(),
            UserId::OWNER,
            puddle_services::workspaces::DisplayName::parse("box").unwrap(),
            Vec::new(),
        );
        record.disk_used_mib = data;
        record.root_disk_used_mib = root;
        record
    };
    assert_eq!(mib_used(&record(Some(3), Some(4))), 7);
    assert_eq!(mib_used(&record(Some(3), None)), 3);
    assert_eq!(mib_used(&record(None, Some(5))), 5);
    assert_eq!(mib_used(&record(None, None)), 0);
    assert_eq!(mib_used(&record(Some(u64::MAX), Some(1))), u64::MAX);
}
