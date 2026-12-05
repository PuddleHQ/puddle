// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;
use crate::clock::ManualClock;
use crate::store::{Limits, Store};
use crate::users::{Role, UserName};

fn setup() -> (Store, AccountSecrets, Arc<ManualClock>) {
    let clock = Arc::new(ManualClock::new(1_000));
    let store = Store::open_in_memory(clock.clone(), Limits::default()).unwrap();
    let secrets = store.take_account_secrets().unwrap();
    (store, secrets, clock)
}

#[test]
fn a_password_hash_reaches_only_the_check_it_is_given() {
    let (_store, secrets, _) = setup();
    let owner = UserId::OWNER;
    assert!(
        !secrets.check_password(owner, |_| true).unwrap(),
        "no password yet"
    );
    secrets.set_password_hash(owner, "$argon2id$one").unwrap();
    let mut seen = String::new();
    assert!(
        secrets
            .check_password(owner, |hash| {
                seen = hash.to_owned();
                true
            })
            .unwrap()
    );
    assert_eq!(seen, "$argon2id$one");
    assert!(!secrets.check_password(owner, |_| false).unwrap());
    secrets.set_password_hash(owner, "$argon2id$two").unwrap();
    assert!(
        secrets
            .check_password(owner, |h| h == "$argon2id$two")
            .unwrap()
    );
    secrets.clear_password(owner).unwrap();
    assert!(!secrets.check_password(owner, |_| true).unwrap());
}

#[test]
fn a_secret_for_a_user_that_does_not_exist_is_refused() {
    let (_store, secrets, _) = setup();
    let nobody = UserId::from_stored(42);
    assert!(matches!(
        secrets.set_password_hash(nobody, "h"),
        Err(StoreError::UnknownUser(_))
    ));
    assert!(matches!(
        secrets.put_invite(nobody, &[7; 32], 5_000),
        Err(StoreError::UnknownUser(_))
    ));
}

#[test]
fn an_invite_works_once_and_not_after_it_expires() {
    let (store, secrets, clock) = setup();
    let ann = store.add_user(&UserName::new("ann").unwrap()).unwrap().id;
    assert!(matches!(
        secrets.put_invite(ann, &[1; 8], 5_000),
        Err(StoreError::InviteInvalid)
    ));
    secrets.put_invite(ann, &[1; 32], 5_000).unwrap();
    // A new invite replaces the one before.
    secrets.put_invite(ann, &[2; 32], 5_000).unwrap();
    assert_eq!(secrets.redeem_invite(&[1; 32]).unwrap(), None);
    // Looking an invite up does not use it.
    assert_eq!(secrets.invite_holder(&[2; 32]).unwrap(), Some(ann));
    assert_eq!(secrets.invite_holder(&[2; 32]).unwrap(), Some(ann));
    assert_eq!(secrets.redeem_invite(&[2; 32]).unwrap(), Some(ann));
    assert_eq!(secrets.redeem_invite(&[2; 32]).unwrap(), None, "used up");
    assert_eq!(secrets.invite_holder(&[2; 32]).unwrap(), None);
    secrets.put_invite(ann, &[3; 32], 5_000).unwrap();
    clock.set(5_000);
    assert_eq!(secrets.invite_holder(&[3; 32]).unwrap(), None, "expired");
    assert_eq!(secrets.redeem_invite(&[3; 32]).unwrap(), None, "expired");
}

#[test]
fn no_invite_is_made_for_a_user_being_deleted_and_none_is_left_behind() {
    let (store, secrets, _) = setup();
    let ann = store
        .admin_add_user(UserId::OWNER, &UserName::new("ann").unwrap())
        .unwrap()
        .id;
    secrets.put_invite(ann, &[1; 32], 5_000).unwrap();
    store.begin_user_delete(UserId::OWNER, ann).unwrap();
    // An owner's reissue that raced the delete: it runs after the first step.
    assert!(matches!(
        secrets.put_invite(ann, &[2; 32], 5_000),
        Err(StoreError::UnknownUser(_))
    ));
    assert_eq!(secrets.redeem_invite(&[2; 32]).unwrap(), None);
}

#[test]
fn clearing_an_invite_ends_it_and_touches_nobody_elses() {
    let (store, secrets, _) = setup();
    let ann = store.add_user(&UserName::new("ann").unwrap()).unwrap().id;
    let bob = store.add_user(&UserName::new("bob").unwrap()).unwrap().id;
    secrets.put_invite(ann, &[1; 32], 5_000).unwrap();
    secrets.put_invite(bob, &[2; 32], 5_000).unwrap();
    secrets.clear_invite(ann).unwrap();
    secrets.clear_invite(ann).unwrap();
    assert_eq!(secrets.redeem_invite(&[1; 32]).unwrap(), None);
    assert_eq!(secrets.redeem_invite(&[2; 32]).unwrap(), Some(bob));
}

#[test]
fn the_repository_never_shows_a_secret_in_its_debug_text() {
    let (_store, secrets, _) = setup();
    secrets
        .set_password_hash(UserId::OWNER, "$argon2id$x")
        .unwrap();
    assert_eq!(format!("{secrets:?}"), "AccountSecrets { .. }");
}

#[test]
fn an_invite_digest_of_exactly_the_minimum_length_is_accepted() {
    let (store, secrets, _) = setup();
    let ann = store.add_user(&UserName::new("ann").unwrap()).unwrap().id;
    let short = vec![4; MIN_INVITE_DIGEST_BYTES - 1];
    let exact = vec![5; MIN_INVITE_DIGEST_BYTES];
    assert!(matches!(
        secrets.put_invite(ann, &short, 5_000),
        Err(StoreError::InviteInvalid)
    ));
    secrets.put_invite(ann, &exact, 5_000).unwrap();
    assert_eq!(secrets.redeem_invite(&exact).unwrap(), Some(ann));
}

#[test]
fn the_first_visitor_makes_the_owner_once_and_a_reset_never_reopens_it() {
    let (store, secrets, _) = setup();
    assert!(!secrets.setup_done().unwrap());
    assert!(!secrets.has_password(UserId::OWNER).unwrap());
    secrets
        .set_password_hash(UserId::OWNER, "$argon2id$x")
        .unwrap();
    assert!(secrets.has_password(UserId::OWNER).unwrap());
    secrets.clear_password(UserId::OWNER).unwrap();
    let name = UserName::new("Tijs").unwrap();
    secrets.create_owner(&name, "$argon2id$first").unwrap();
    assert!(secrets.setup_done().unwrap());
    assert_eq!(store.user(UserId::OWNER).unwrap().name, "Tijs");
    assert!(
        secrets
            .check_password(UserId::OWNER, |h| h == "$argon2id$first")
            .unwrap()
    );
    // A second visitor is turned away and changes nothing.
    assert!(matches!(
        secrets.create_owner(&UserName::new("mallory").unwrap(), "$argon2id$evil"),
        Err(StoreError::SetupDone)
    ));
    assert_eq!(store.user(UserId::OWNER).unwrap().name, "Tijs");
    // Neither does a reset of the owner's password reopen it.
    secrets.clear_password(UserId::OWNER).unwrap();
    assert!(matches!(
        secrets.create_owner(&name, "$argon2id$again"),
        Err(StoreError::SetupDone)
    ));
    assert!(!secrets.has_password(UserId::OWNER).unwrap());
}

#[test]
fn the_owner_cannot_take_another_users_name() {
    let (store, secrets, _) = setup();
    store.add_user(&UserName::new("ann").unwrap()).unwrap();
    assert!(matches!(
        secrets.create_owner(&UserName::new("ANN").unwrap(), "$argon2id$x"),
        Err(StoreError::NameRefused(_))
    ));
    assert!(!secrets.setup_done().unwrap(), "nothing was written");
}

#[test]
fn a_refresh_digest_finds_its_device_until_that_is_revoked_or_expires() {
    let (store, secrets, clock) = setup();
    let device = store.add_device(UserId::OWNER, "desktop", 5_000).unwrap();
    assert!(matches!(
        secrets.put_session(device.id, &[1; 4]),
        Err(StoreError::SessionDigestInvalid)
    ));
    assert!(
        secrets
            .put_session(device.id, &[9; MIN_INVITE_DIGEST_BYTES])
            .unwrap()
    );
    assert!(secrets.put_session(device.id, &[1; 32]).unwrap());
    let found = secrets.session_for(&[1; 32]).unwrap().unwrap();
    assert_eq!(found.device, device.id);
    assert_eq!(found.user, UserId::OWNER);
    assert_eq!(found.role, Role::Owner);
    assert_eq!(secrets.session_for(&[2; 32]).unwrap(), None);
    // A new token replaces the old one.
    secrets.put_session(device.id, &[3; 32]).unwrap();
    assert_eq!(secrets.session_for(&[1; 32]).unwrap(), None);
    assert!(secrets.session_for(&[3; 32]).unwrap().is_some());
    clock.set(5_000);
    assert_eq!(secrets.session_for(&[3; 32]).unwrap(), None, "expired");
    clock.set(1_000);
    store.revoke_device(UserId::OWNER, device.id).unwrap();
    assert_eq!(secrets.session_for(&[3; 32]).unwrap(), None, "revoked");
    assert!(
        !secrets.put_session(device.id, &[6; 32]).unwrap(),
        "a revoked device gets no token"
    );
    assert_eq!(secrets.session_for(&[6; 32]).unwrap(), None);
    assert!(
        !secrets
            .put_session(DeviceId::from_stored(9_999), &[7; 32])
            .unwrap(),
        "an unknown device gets no token"
    );
}

#[test]
fn revoking_a_device_forgets_its_refresh_token_and_only_for_its_owner() {
    let (store, secrets, _) = setup();
    let ann = store.add_user(&UserName::new("ann").unwrap()).unwrap().id;
    let hers = store.add_device(ann, "hers", 5_000).unwrap();
    secrets.put_session(hers.id, &[1; 32]).unwrap();
    // Someone else's revoke changes nothing, and the token stays.
    assert!(!store.revoke_device(UserId::OWNER, hers.id).unwrap());
    assert!(secrets.session_for(&[1; 32]).unwrap().is_some());
    assert!(store.revoke_device(ann, hers.id).unwrap());
    // The token row is gone, not only hidden by the revoked flag.
    store.break_database("UPDATE devices SET revoked_at = NULL");
    assert_eq!(secrets.session_for(&[1; 32]).unwrap(), None);

    let mine = store.add_device(UserId::OWNER, "mine", 5_000).unwrap();
    secrets.put_session(mine.id, &[2; 32]).unwrap();
    assert_eq!(
        store.revoke_devices_of(UserId::OWNER, None).unwrap(),
        vec![mine.id]
    );
    store.break_database("UPDATE devices SET revoked_at = NULL");
    assert_eq!(secrets.session_for(&[2; 32]).unwrap(), None);
}

#[test]
fn a_failing_database_is_an_error_for_the_owner_steps() {
    let (store, secrets, _) = setup();
    store.break_database("ALTER TABLE account_passwords RENAME TO passwords_gone");
    assert!(secrets.has_password(UserId::OWNER).is_err());
    let (store, secrets, _) = setup();
    store.break_database("ALTER TABLE users RENAME TO users_gone");
    let name = UserName::new("Tijs").unwrap();
    assert!(secrets.create_owner(&name, "$argon2id$x").is_err());
    // A step made conditional on a checked password fails as an error, not as "changed".
    let (store, secrets, _) = setup();
    let checked = secrets
        .set_password_hash(UserId::OWNER, "$argon2id$x")
        .unwrap();
    store.break_database("ALTER TABLE account_passwords RENAME TO passwords_gone");
    assert!(secrets.add_device(&checked, "desktop", 9_000).is_err());
    assert!(
        secrets
            .change_password(&checked, "$argon2id$y", None)
            .is_err()
    );
}

#[test]
fn a_step_that_depends_on_a_checked_password_loses_to_a_reset_a_change_or_a_deletion() {
    let (store, secrets, _) = setup();
    let ann = store.add_user(&UserName::new("ann").unwrap()).unwrap().id;
    secrets.set_password_hash(ann, "$argon2id$one").unwrap();
    let checked = secrets
        .verify_password(ann, |h| h == "$argon2id$one")
        .unwrap()
        .unwrap();
    assert_eq!(checked.user(), ann);
    let shown = format!("{checked:?}");
    // The messages never repeat the print: a failing check must not echo a hash.
    assert!(shown.starts_with("CheckedPassword"), "names its type");
    assert!(shown.contains(&format!("{ann:?}")), "names its user");
    assert!(!shown.contains("argon2id"), "never shows the hash");
    assert!(secrets.verify_password(ann, |_| false).unwrap().is_none());
    // Unchanged: both steps go through.
    let device = secrets
        .add_device(&checked, "desktop", 9_000)
        .unwrap()
        .unwrap();
    assert!(
        secrets
            .change_password(&checked, "$argon2id$two", Some(device.id))
            .unwrap()
            .is_some()
    );
    // The password changed since the check: neither goes through.
    assert!(
        secrets
            .add_device(&checked, "desktop", 9_000)
            .unwrap()
            .is_none()
    );
    assert!(
        secrets
            .change_password(&checked, "$argon2id$three", None)
            .unwrap()
            .is_none()
    );
    // A reset took it away.
    let checked = secrets.verify_password(ann, |_| true).unwrap().unwrap();
    secrets.clear_password(ann).unwrap();
    assert!(
        secrets
            .add_device(&checked, "desktop", 9_000)
            .unwrap()
            .is_none()
    );
    assert!(
        secrets
            .change_password(&checked, "$argon2id$four", None)
            .unwrap()
            .is_none()
    );
    assert!(!secrets.has_password(ann).unwrap());
    // The deletion began.
    let checked = secrets.set_password_hash(ann, "$argon2id$five").unwrap();
    assert!(secrets.has_password(ann).unwrap());
    store.begin_user_delete(UserId::OWNER, ann).unwrap();
    assert!(
        !secrets.has_password(ann).unwrap(),
        "a user being deleted has no password to find, so sign-in runs the decoy check"
    );
    assert!(
        secrets
            .add_device(&checked, "desktop", 9_000)
            .unwrap()
            .is_none()
    );
    assert!(
        secrets
            .change_password(&checked, "$argon2id$six", None)
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        secrets.set_password_hash(ann, "$argon2id$seven"),
        Err(StoreError::UnknownUser(_))
    ));
    assert_eq!(
        store.devices(ann).unwrap().len(),
        1,
        "only the first device"
    );
}

#[test]
fn a_user_being_deleted_has_no_session_and_no_invite() {
    let (store, secrets, _) = setup();
    let ann = store.add_user(&UserName::new("ann").unwrap()).unwrap().id;
    let device = store.add_device(ann, "desktop", 9_000).unwrap();
    secrets.put_session(device.id, &[4; 32]).unwrap();
    secrets.put_invite(ann, &[5; 32], 9_000).unwrap();
    assert!(secrets.session_for(&[4; 32]).unwrap().is_some());
    assert!(store.device_session(device.id).unwrap().is_some());
    store.begin_user_delete(UserId::OWNER, ann).unwrap();
    assert!(secrets.session_for(&[4; 32]).unwrap().is_none());
    assert!(store.device_session(device.id).unwrap().is_none());
    assert_eq!(secrets.invite_holder(&[5; 32]).unwrap(), None);
    assert_eq!(secrets.redeem_invite(&[5; 32]).unwrap(), None);
    assert!(matches!(
        store.add_device(ann, "phone", 9_000),
        Err(StoreError::UnknownUser(_))
    ));
}

#[test]
fn a_user_being_deleted_signs_in_by_no_route() {
    let (store, secrets, _) = setup();
    let ann = store
        .admin_add_user(UserId::OWNER, &UserName::new("ann").unwrap())
        .unwrap()
        .id;
    secrets.set_password_hash(ann, "$argon2id$ann").unwrap();
    let device = store.add_device(ann, "phone", 50_000).unwrap().id;
    secrets.put_session(device, &[3; 32]).unwrap();
    secrets.put_invite(ann, &[4; 32], 50_000).unwrap();
    assert!(secrets.session_for(&[3; 32]).unwrap().is_some());
    assert!(store.device_session(device).unwrap().is_some());
    // Only the first step of a delete: the caller's lock-out steps never ran.
    store.begin_user_delete(UserId::OWNER, ann).unwrap();
    assert_eq!(secrets.session_for(&[3; 32]).unwrap(), None);
    assert_eq!(store.device_session(device).unwrap(), None);
    assert!(!secrets.check_password(ann, |_| true).unwrap());
    assert_eq!(secrets.redeem_invite(&[4; 32]).unwrap(), None);
    // The owner, never deleted, still signs in.
    secrets
        .set_password_hash(UserId::OWNER, "$argon2id$o")
        .unwrap();
    assert!(secrets.check_password(UserId::OWNER, |_| true).unwrap());
}

#[test]
fn redeeming_an_invite_sets_the_password_and_signs_out_every_device_together() {
    let (store, secrets, _) = setup();
    let ann = store.add_user(&UserName::new("ann").unwrap()).unwrap().id;
    let old = store.add_device(ann, "old", 9_000).unwrap();
    secrets.put_session(old.id, &[4; 32]).unwrap();
    secrets.put_invite(ann, &[1; 32], 5_000).unwrap();
    let (checked, ended) = secrets
        .redeem_invite_with_password(&[1; 32], "$argon2id$new")
        .unwrap()
        .unwrap();
    assert_eq!(checked.user(), ann);
    assert_eq!(ended, vec![old.id]);
    assert_eq!(store.devices(ann).unwrap(), []);
    assert_eq!(secrets.session_for(&[4; 32]).unwrap(), None);
    assert!(
        secrets
            .check_password(ann, |h| h == "$argon2id$new")
            .unwrap()
    );
    assert_eq!(secrets.invite_holder(&[1; 32]).unwrap(), None, "used up");
    assert!(
        secrets
            .redeem_invite_with_password(&[1; 32], "$argon2id$again")
            .unwrap()
            .is_none(),
        "works once"
    );
    assert!(
        secrets
            .check_password(ann, |h| h == "$argon2id$new")
            .unwrap()
    );
}

#[test]
fn an_invite_that_does_not_work_is_removed_and_changes_nothing_else() {
    let (store, secrets, clock) = setup();
    let ann = store.add_user(&UserName::new("ann").unwrap()).unwrap().id;
    let device = store.add_device(ann, "kept", 90_000).unwrap();
    secrets.put_invite(ann, &[1; 32], 5_000).unwrap();
    clock.set(5_000);
    assert!(
        secrets
            .redeem_invite_with_password(&[1; 32], "$argon2id$x")
            .unwrap()
            .is_none()
    );
    assert!(!secrets.has_password(ann).unwrap());
    assert_eq!(store.devices(ann).unwrap(), vec![device]);
    clock.set(1_000);
    assert_eq!(secrets.invite_holder(&[1; 32]).unwrap(), None, "removed");
}

#[test]
fn a_failed_redeem_leaves_the_invite_in_place() {
    let (store, secrets, _) = setup();
    let ann = store.add_user(&UserName::new("ann").unwrap()).unwrap().id;
    secrets.put_invite(ann, &[1; 32], 5_000).unwrap();
    // The password table is gone: the write fails after the invite was deleted in the same
    // transaction, so the delete must roll back.
    store.break_database("ALTER TABLE account_passwords RENAME TO passwords_gone");
    assert!(
        secrets
            .redeem_invite_with_password(&[1; 32], "$argon2id$x")
            .is_err()
    );
    assert_eq!(secrets.invite_holder(&[1; 32]).unwrap(), Some(ann));
}

#[test]
fn a_password_change_revokes_the_other_devices_in_the_same_transaction() {
    let (store, secrets, _) = setup();
    let ann = store.add_user(&UserName::new("ann").unwrap()).unwrap().id;
    secrets.set_password_hash(ann, "$argon2id$one").unwrap();
    let checked = secrets.verify_password(ann, |_| true).unwrap().unwrap();
    let keep = store.add_device(ann, "keep", 9_000).unwrap();
    let other = store.add_device(ann, "other", 9_000).unwrap();
    secrets.put_session(other.id, &[5; 32]).unwrap();
    assert_eq!(
        secrets
            .change_password(&checked, "$argon2id$two", Some(keep.id))
            .unwrap(),
        Some(vec![other.id])
    );
    assert_eq!(store.devices(ann).unwrap(), vec![keep]);
    assert_eq!(secrets.session_for(&[5; 32]).unwrap(), None);
    assert!(
        secrets
            .check_password(ann, |h| h == "$argon2id$two")
            .unwrap()
    );

    // A failing revoke undoes the new password.
    let checked = secrets.verify_password(ann, |_| true).unwrap().unwrap();
    store.break_database("ALTER TABLE account_sessions RENAME TO sessions_gone");
    // Another device exists, so the revoke reaches the sessions table.
    let third = store.add_device(ann, "third", 9_000).unwrap();
    assert!(
        secrets
            .change_password(&checked, "$argon2id$three", None)
            .is_err()
    );
    assert!(
        secrets
            .check_password(ann, |h| h == "$argon2id$two")
            .unwrap()
    );
    assert!(store.devices(ann).unwrap().iter().any(|d| d.id == third.id));
}
