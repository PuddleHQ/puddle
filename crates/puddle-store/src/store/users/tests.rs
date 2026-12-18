// SPDX-License-Identifier: AGPL-3.0-or-later
use std::sync::Arc;

use super::*;
use crate::audit::{WorkspaceOpKind, WorkspaceOpOutcome};
use crate::clock::ManualClock;
use crate::rule::Actor;
use crate::store::{AuditCursor, AuditFilter, Limits, NewWorkspaceOp};
use crate::users::UserName;

fn store() -> Store {
    Store::open_in_memory(Arc::new(ManualClock::new(5)), Limits::default()).unwrap()
}

fn ws(text: &str) -> WorkspaceId {
    WorkspaceId::new(text).unwrap()
}

fn name(text: &str) -> UserName {
    UserName::new(text).unwrap()
}

#[test]
fn a_user_being_deleted_cannot_be_given_a_workspace() {
    let store = store();
    let ann = store.add_user(&name("Ann")).unwrap().id;
    store.begin_user_delete(UserId::OWNER, ann).unwrap();
    assert!(matches!(
        store.set_workspace_owner(&ws("late"), ann),
        Err(StoreError::UnknownUser(u)) if u == ann
    ));
    assert_eq!(store.workspaces_of(ann).unwrap(), []);
}

#[test]
fn a_new_database_has_the_owner_and_nobody_else() {
    let users = store().users().unwrap();
    assert_eq!(users.len(), 1);
    assert_eq!(users[0].id, UserId::OWNER);
    assert_eq!(users[0].role, Role::Owner);
    assert_eq!(users[0].name, "owner");
}

#[test]
fn added_users_are_plain_users_with_unique_names() {
    let store = store();
    let ann = store.add_user(&name("Ann")).unwrap();
    assert_eq!(
        (ann.role, ann.name.as_str(), ann.created_at),
        (Role::User, "Ann", 5)
    );
    assert_ne!(ann.id, UserId::OWNER);
    assert_eq!(store.user(ann.id).unwrap(), ann);
    let err = store.add_user(&name("ANN")).unwrap_err();
    assert!(matches!(err, StoreError::NameRefused(_)));
    let ids: Vec<UserId> = store.users().unwrap().iter().map(|u| u.id).collect();
    assert_eq!(ids, [UserId::OWNER, ann.id]);
    assert!(matches!(
        store.user(UserId::from_stored(99)),
        Err(StoreError::UnknownUser(_))
    ));
}

#[test]
fn a_workspace_with_no_recorded_user_is_nobodys() {
    let store = store();
    assert_eq!(store.workspace_owner(&ws("box")).unwrap(), None);
    let owners = store.workspace_owners().unwrap();
    assert!(!owners.is(&ws("box"), UserId::OWNER));
}

#[test]
fn the_owners_of_a_list_name_each_workspaces_user() {
    let store = store();
    let ann = store.add_user(&name("ann")).unwrap().id;
    store.set_workspace_owner(&ws("anns"), ann).unwrap();
    let owners = store.workspace_owners().unwrap();
    assert_eq!(owners.of(&ws("anns")), Some(ann));
    assert_eq!(owners.of(&ws("nobodys")), None);
}

#[test]
fn a_workspaces_user_is_recorded_once_and_never_changes() {
    let store = store();
    let ann = store.add_user(&name("ann")).unwrap().id;
    let bob = store.add_user(&name("bob")).unwrap().id;
    store.set_workspace_owner(&ws("a"), ann).unwrap();
    store.set_workspace_owner(&ws("a"), ann).unwrap();
    assert!(matches!(
        store.set_workspace_owner(&ws("a"), bob),
        Err(StoreError::WorkspaceOwned(_))
    ));
    assert!(matches!(
        store.set_workspace_owner(&ws("b"), UserId::from_stored(99)),
        Err(StoreError::UnknownUser(_))
    ));
    assert_eq!(store.workspace_owner(&ws("a")).unwrap(), Some(ann));
    let owners = store.workspace_owners().unwrap();
    assert_eq!(
        (
            owners.is(&ws("a"), ann),
            owners.is(&ws("a"), UserId::OWNER),
            owners.is(&ws("b"), ann),
        ),
        (true, false, false)
    );
}

#[test]
fn the_sign_in_secrets_are_handed_out_once() {
    let store = store();
    assert!(store.take_account_secrets().is_some());
    assert!(store.take_account_secrets().is_none());
}

#[test]
fn an_audit_record_carries_its_workspaces_user_and_a_filter_keeps_to_one_user() {
    let store = store();
    let ann = store.add_user(&name("ann")).unwrap().id;
    store.set_workspace_owner(&ws("annbox"), ann).unwrap();
    store
        .set_workspace_owner(&ws("ownerbox"), UserId::OWNER)
        .unwrap();
    for workspace in ["annbox", "ownerbox"] {
        store
            .record_workspace_op(&NewWorkspaceOp {
                op: WorkspaceOpKind::Create,
                workspace: Some(ws(workspace)),
                user: None,
                outcome: WorkspaceOpOutcome::Succeeded,
                actor: Actor::Api,
                detail: None,
            })
            .unwrap();
    }
    let lines = |user: Option<UserId>| -> Vec<String> {
        let filter = AuditFilter {
            user,
            ..AuditFilter::default()
        };
        store
            .audit_query_every_user(
                &crate::testing::all_users(),
                &filter,
                AuditCursor::After(0),
                10,
            )
            .unwrap()
            .into_iter()
            .map(|(_, line)| line)
            .collect()
    };
    let anns = lines(Some(ann));
    assert_eq!(anns.len(), 1);
    assert!(anns[0].contains("annbox"), "{}", anns[0]);
    let owners = lines(Some(UserId::OWNER));
    assert_eq!(owners.len(), 1);
    assert!(owners[0].contains("ownerbox"), "{}", owners[0]);
    assert_eq!(lines(None).len(), 2);
}

/// What the user list (and the admin screen) is built from has exactly these fields: a new one
/// fails to compile here, so a credential cannot be added to it unnoticed.
#[test]
fn a_user_carries_no_credential() {
    let User {
        id,
        role,
        name,
        created_at,
    } = store().user(UserId::OWNER).unwrap();
    assert_eq!(
        (id, role, name.as_str(), created_at > 0),
        (UserId::OWNER, Role::Owner, "owner", true)
    );
}

/// A database that fails to read or write is an error, never a guess at the owner.
#[test]
fn a_failing_database_is_an_error() {
    let gone = store();
    gone.break_database("ALTER TABLE users RENAME TO users_gone");
    assert!(gone.add_user(&name("ann")).is_err());
    assert!(gone.set_workspace_owner(&ws("a"), UserId::OWNER).is_err());
    let unreadable = store();
    unreadable.break_database("ALTER TABLE workspace_owners RENAME TO owners_gone");
    assert!(
        unreadable
            .set_workspace_owner(&ws("a"), UserId::OWNER)
            .is_err()
    );
    let unwritable = store();
    unwritable.break_database(
        "CREATE TRIGGER no_owner BEFORE INSERT ON workspace_owners
         BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    );
    assert!(
        unwritable
            .set_workspace_owner(&ws("a"), UserId::OWNER)
            .is_err()
    );
}

#[test]
fn a_stored_role_that_is_unknown_is_corruption() {
    assert_eq!(role_of(3, "user").unwrap(), Role::User);
    assert!(matches!(
        role_of(3, "admin"),
        Err(StoreError::Corrupt {
            table: "users",
            id: 3,
            ..
        })
    ));
}

#[test]
fn a_released_workspace_is_nobodys_and_another_user_can_take_it() {
    let store = store();
    let ann = store.add_user(&name("ann")).unwrap().id;
    let bob = store.add_user(&name("bob")).unwrap().id;
    store.set_workspace_owner(&ws("a"), ann).unwrap();
    assert!(!store.release_workspace_owner(&ws("a"), bob).unwrap());
    assert_eq!(store.workspace_owner(&ws("a")).unwrap(), Some(ann));
    assert!(store.release_workspace_owner(&ws("a"), ann).unwrap());
    assert_eq!(store.workspace_owner(&ws("a")).unwrap(), None);
    store.set_workspace_owner(&ws("a"), bob).unwrap();
}

#[test]
fn whose_a_workspace_is_is_read_while_a_write_holds_the_connection() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(
        Store::open(
            &dir.path().join("puddle.db"),
            Arc::new(ManualClock::new(5)),
            Limits::default(),
        )
        .unwrap(),
    );
    let ann = store.add_user(&name("Ann")).unwrap().id;
    store.set_workspace_owner(&ws("anns"), ann).unwrap();

    // A write in progress, as a connection record's commit on a busy disk is: it holds the
    // writer's connection for as long as the disk makes it wait.
    let mut writer = lock(&store.conn);
    let write = crate::store::write_tx(&mut writer).unwrap();
    write
        .execute(
            "INSERT INTO workspace_owners (workspace_id, user_id) VALUES ('later', ?1)",
            [ann.get()],
        )
        .unwrap();

    let (done, answered) = std::sync::mpsc::channel();
    let reader = Arc::clone(&store);
    std::thread::spawn(move || {
        let _ = done.send((
            reader.workspace_owner(&ws("anns")),
            reader.workspace_owner(&ws("later")),
            reader.workspace_owners(),
        ));
    });
    // Generous: a lookup that waited for the write would never answer while it is held.
    let (anns, later, all) = answered
        .recv_timeout(std::time::Duration::from_secs(30))
        .expect("the lookups answered while a write held the connection");
    assert_eq!(anns.unwrap(), Some(ann));
    assert_eq!(
        later.unwrap(),
        None,
        "a write not yet committed is not seen"
    );
    let all = all.unwrap();
    assert_eq!(all.of(&ws("anns")), Some(ann));
    assert_eq!(all.of(&ws("later")), None);

    write.commit().unwrap();
    drop(writer);
    assert_eq!(
        store.workspace_owner(&ws("later")).unwrap(),
        Some(ann),
        "a committed write is seen by the next lookup"
    );
}
