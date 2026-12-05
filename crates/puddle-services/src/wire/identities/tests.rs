// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

fn repo() -> store::RepoRef {
    store::RepoRef::new("github.com", "acme", "shop").unwrap()
}

#[test]
fn only_a_repository_nobody_covers_has_a_warning_naming_the_identity_and_the_place() {
    let start = |basis, label: Option<&str>| store::GitStart {
        identity: label.map(|l| (store::IdentityId(1), l.to_owned())),
        basis,
    };
    let covered =
        NewWorkspaceIdentity::from_store(&start(store::StartBasis::Covers, Some("Work")), &repo());
    assert_eq!(covered.warning, None);
    assert_eq!(covered.identity.as_deref(), Some("Work"));

    let default = NewWorkspaceIdentity::from_store(
        &start(store::StartBasis::Default, Some("Personal")),
        &repo(),
    );
    assert_eq!(default.basis, NewWorkspaceIdentityBasis::Default);
    let text = default.warning.unwrap();
    assert!(
        text.contains("Personal") && text.contains("github.com/acme"),
        "{text}"
    );

    let none =
        NewWorkspaceIdentity::from_store(&start(store::StartBasis::NoIdentity, None), &repo());
    assert_eq!(
        (none.identity, none.basis),
        (None, NewWorkspaceIdentityBasis::None)
    );
    assert!(none.warning.unwrap().contains("no default identity"));
}

#[test]
fn an_identity_the_user_chose_has_no_warning_whether_or_not_it_covers_the_repository() {
    let chosen = NewWorkspaceIdentity::from_store(
        &store::GitStart {
            identity: Some((store::IdentityId(1), "Work".to_owned())),
            basis: store::StartBasis::Chosen,
        },
        &repo(),
    );
    assert_eq!(chosen.basis, NewWorkspaceIdentityBasis::Chosen);
    assert_eq!(chosen.warning, None);
    assert_eq!(chosen.identity.as_deref(), Some("Work"));
}

#[test]
fn a_last_read_names_what_asked_for_it() {
    let source = SourceSpec::Gh {
        host: HostName::new("github.com").unwrap(),
        account: AccountName::new("octo").unwrap(),
    };
    for (by, expected) in [
        (puddle_secrets::ReadUse::Injection, CheckedBy::Injection),
        (
            puddle_secrets::ReadUse::RepositoryList,
            CheckedBy::RepositoryList,
        ),
        (puddle_secrets::ReadUse::Test, CheckedBy::Test),
    ] {
        let read = puddle_secrets::LastRead {
            at: std::time::UNIX_EPOCH + std::time::Duration::from_millis(4_200),
            by,
            problem: None,
        };
        let check = LastCheck::from_read(&source, &read);
        assert_eq!(check.by, expected);
        assert!(check.readable);
        assert_eq!(check.checked_at, 4_200);
    }
}

#[test]
fn a_push_block_survives_the_trip_through_the_store_form() {
    assert_eq!(
        PushBlock::from(store::PushBlock::Archived),
        PushBlock::Archived
    );
    assert_eq!(PushBlock::from(store::PushBlock::Read), PushBlock::Read);
}

#[test]
fn a_wire_push_block_maps_to_its_store_form() {
    assert_eq!(
        store::PushBlock::from(PushBlock::Archived),
        store::PushBlock::Archived
    );
    assert_eq!(
        store::PushBlock::from(PushBlock::Read),
        store::PushBlock::Read
    );
}
