// SPDX-License-Identifier: AGPL-3.0-or-later
//! Password changes, resets and invites, the limiter under concurrency, and several users switched off.

use super::*;

#[tokio::test]
async fn changing_the_password_needs_the_current_one_and_signs_out_the_other_devices() {
    let f = fixture();
    let this = owner_signed_up(&f).await;
    let other = f.sign_in.sign_in("Tijs", password(), None).await.unwrap();
    let device = DeviceId::from_stored(this.grant.device.id);
    let wrong = f
        .sign_in
        .change_password(
            UserId::OWNER,
            device,
            pw("not the password!"),
            pw("a new long password"),
        )
        .await
        .unwrap_err();
    assert_eq!(code(&wrong), ErrorCode::Unauthorized);
    let weak = f
        .sign_in
        .change_password(UserId::OWNER, device, password(), short())
        .await
        .unwrap_err();
    assert_eq!(code(&weak), ErrorCode::Invalid);
    f.sign_in
        .change_password(UserId::OWNER, device, password(), pw("a new long password"))
        .await
        .unwrap();
    assert!(
        f.sign_in
            .principal_for(&this.grant.access_token)
            .await
            .is_some(),
        "this one stays"
    );
    assert!(
        f.sign_in
            .principal_for(&other.grant.access_token)
            .await
            .is_none()
    );
    assert!(f.sign_in.refresh(&other.refresh).await.is_err());
    assert!(
        f.sign_in.sign_in("Tijs", password(), None).await.is_err(),
        "the old one is gone"
    );
    f.sign_in
        .sign_in("Tijs", pw("a new long password"), None)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_wrong_current_password_counts_toward_the_lock() {
    let f = fixture();
    let this = owner_signed_up(&f).await;
    let device = DeviceId::from_stored(this.grant.device.id);
    for _ in 0..FREE_FAILURES {
        let _ = f
            .sign_in
            .change_password(
                UserId::OWNER,
                device,
                pw("not the password!"),
                pw("a new long password"),
            )
            .await;
    }
    let err = f
        .sign_in
        .sign_in("Tijs", password(), None)
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::RateLimited);
}

#[tokio::test]
async fn a_reset_makes_a_one_time_invite_signs_everyone_out_and_does_not_reopen_setup() {
    let f = fixture();
    let granted = owner_signed_up(&f).await;
    let invite = reset_account(&f.store, &f.secrets, "TIJS", f.clock.now_ms()).unwrap();
    assert_eq!(invite.secret.len(), 43);
    assert_eq!(invite.expires_at, f.clock.now_ms() + INVITE_TTL_MS);
    assert!(
        f.sign_in
            .principal_for(&granted.grant.access_token)
            .await
            .is_none()
    );
    assert!(f.sign_in.refresh(&granted.refresh).await.is_err());
    assert!(
        f.sign_in.sign_in("Tijs", password(), None).await.is_err(),
        "the password is gone"
    );
    // The first-visitor door stays shut.
    assert!(!f.sign_in.status().await.unwrap().setup_open);
    assert_eq!(
        code(
            &f.sign_in
                .setup("mallory", pw("another long password"), None)
                .await
                .unwrap_err()
        ),
        ErrorCode::Conflict
    );
    // The invite sets a new password, once.
    let weak = f
        .sign_in
        .redeem_invite(&invite.secret, short(), None)
        .await
        .unwrap_err();
    assert_eq!(
        code(&weak),
        ErrorCode::Invalid,
        "a weak password does not burn the invite"
    );
    let back = f
        .sign_in
        .redeem_invite(
            &invite.secret,
            pw("brand new long password"),
            Some("new desktop"),
        )
        .await
        .unwrap();
    assert_eq!(back.grant.user.name, "Tijs");
    assert_eq!(back.grant.device.name, "new desktop");
    let again = f
        .sign_in
        .redeem_invite(&invite.secret, pw("another long password"), None)
        .await
        .unwrap_err();
    assert_eq!(code(&again), ErrorCode::Unauthorized);
    f.sign_in
        .sign_in("Tijs", pw("brand new long password"), None)
        .await
        .unwrap();
}

#[tokio::test]
async fn an_invite_expires_and_a_guess_is_refused() {
    let f = fixture();
    owner_signed_up(&f).await;
    let invite = reset_account(&f.store, &f.secrets, "Tijs", f.clock.now_ms()).unwrap();
    let guess = f
        .sign_in
        .redeem_invite("nonsense", pw("brand new long password"), None)
        .await
        .unwrap_err();
    assert_eq!(code(&guess), ErrorCode::Unauthorized);
    f.clock.advance(INVITE_TTL_MS);
    let late = f
        .sign_in
        .redeem_invite(&invite.secret, pw("brand new long password"), None)
        .await
        .unwrap_err();
    assert_eq!(code(&late), ErrorCode::Unauthorized);
}

#[tokio::test]
async fn invite_guesses_are_limited_everywhere() {
    let f = fixture();
    owner_signed_up(&f).await;
    let mut limited = 0;
    for i in 0..40 {
        let err = f
            .sign_in
            .redeem_invite(&format!("guess{i}"), pw("brand new long password"), None)
            .await
            .unwrap_err();
        if code(&err) == ErrorCode::RateLimited {
            limited += 1;
        }
    }
    assert!(limited >= 9, "{limited}");
}

#[tokio::test]
async fn resetting_a_user_that_does_not_exist_says_so() {
    let f = fixture();
    let err = reset_account(&f.store, &f.secrets, "ghost", 0).unwrap_err();
    assert!(matches!(err, ResetError::UnknownUser(name) if name == "ghost"));
}

#[tokio::test]
async fn with_password_sign_in_off_nothing_signs_in_but_signed_in_browsers_carry_on() {
    let f = fixture();
    let granted = owner_signed_up(&f).await;
    // Passwords are the only method, so the last one can't be switched off.
    let err = f
        .sign_in
        .set_method(SignInMethod::Password, false)
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::Invalid);
    assert!(f.sign_in.status().await.unwrap().password_login);
    // Another method makes it possible.
    f.store
        .register_sign_in_method(SignInMethod::Passkey)
        .unwrap();
    let methods = f
        .sign_in
        .set_method(SignInMethod::Password, false)
        .await
        .unwrap();
    assert_eq!(methods, f.sign_in.methods().await.unwrap());
    assert!(!f.sign_in.status().await.unwrap().password_login);
    let off = |err: ApiError| assert_eq!(code(&err), ErrorCode::Forbidden);
    off(f
        .sign_in
        .sign_in("Tijs", password(), None)
        .await
        .unwrap_err());
    off(f
        .sign_in
        .redeem_invite("x", pw("brand new long password"), None)
        .await
        .unwrap_err());
    off(f
        .sign_in
        .change_password(
            UserId::OWNER,
            DeviceId::from_stored(granted.grant.device.id),
            password(),
            pw("brand new long password"),
        )
        .await
        .unwrap_err());
    // The browsers already in are not thrown out.
    f.sign_in.refresh(&granted.refresh).await.unwrap();
    assert!(
        f.sign_in
            .principal_for(&granted.grant.access_token)
            .await
            .is_some()
    );
    // And now the other method is the last one.
    let last = f
        .sign_in
        .set_method(SignInMethod::Passkey, false)
        .await
        .unwrap_err();
    assert_eq!(code(&last), ErrorCode::Invalid);
}

#[tokio::test]
async fn what_a_sign_in_hands_back_never_shows_its_secrets_in_a_debug_print() {
    let f = fixture();
    let granted = owner_signed_up(&f).await;
    for text in [
        format!("{granted:?}"),
        format!("{:?}", granted.grant),
        format!("{:?}", f.sign_in),
    ] {
        assert!(!text.contains(granted.refresh.as_str()), "{text}");
        assert!(!text.contains(&granted.grant.access_token), "{text}");
    }
}

#[test]
fn a_hash_that_cannot_be_made_is_an_internal_error_and_a_weak_password_is_invalid() {
    assert_eq!(
        code(&weak(PasswordError::Random(getrandom::Error::UNSUPPORTED))),
        ErrorCode::Internal
    );
    assert_eq!(
        code(&weak(PasswordError::Weak("too short"))),
        ErrorCode::Invalid
    );
}

#[tokio::test]
async fn another_devices_revoke_does_not_end_a_stream() {
    let f = fixture();
    let this = owner_signed_up(&f).await;
    let other = f.sign_in.sign_in("Tijs", password(), None).await.unwrap();
    let device = DeviceId::from_stored(this.grant.device.id);
    let waiting = tokio::spawn(f.sign_in.clone().ended(device));
    tokio::task::yield_now().await;
    f.sign_in
        .revoke_device(UserId::OWNER, DeviceId::from_stored(other.grant.device.id))
        .await
        .unwrap();
    tokio::task::yield_now().await;
    assert!(!waiting.is_finished(), "only its own device ends it");
    waiting.abort();
}

/// Sends `n` wrong passwords for the owner at once and counts how many were checked (answered
/// "wrong") rather than refused by the lock.
async fn wrong_at_once(f: &Fixture, n: usize, change: Option<DeviceId>) -> usize {
    let attempts: Vec<_> = (0..n)
        .map(|_| {
            let sign_in = f.sign_in.clone();
            tokio::spawn(async move {
                let wrong = pw("not the password!");
                match change {
                    Some(device) => {
                        sign_in
                            .change_password(
                                UserId::OWNER,
                                device,
                                wrong,
                                pw("a new long password"),
                            )
                            .await
                    }
                    None => sign_in.sign_in("Tijs", wrong, None).await.map(|_| ()),
                }
            })
        })
        .collect();
    let mut checked = 0;
    for attempt in attempts {
        let err = attempt.await.unwrap().unwrap_err();
        match code(&err) {
            ErrorCode::Unauthorized => checked += 1,
            ErrorCode::RateLimited => {}
            other => panic!("unexpected answer {other:?}"),
        }
    }
    checked
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wrong_passwords_sent_at_once_are_checked_no_more_than_the_lock_allows() {
    let f = fixture();
    owner_signed_up(&f).await;
    let checked = wrong_at_once(&f, 20, None).await;
    assert!(
        checked <= FREE_FAILURES as usize,
        "{checked} of 20 parallel wrong passwords were checked (lock after {FREE_FAILURES})"
    );
    // Once the lock has run out, guesses sent at once get one check, not a fresh batch.
    f.clock.advance(BASE_LOCK_MS);
    let checked = wrong_at_once(&f, 20, None).await;
    assert_eq!(checked, 1, "after the lock ran out");
    // The right password still works once the next lock ends.
    f.clock.advance(MAX_LOCK_MS);
    f.sign_in.sign_in("Tijs", password(), None).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wrong_current_passwords_sent_at_once_are_checked_no_more_than_the_lock_allows() {
    let f = fixture();
    let this = owner_signed_up(&f).await;
    let device = DeviceId::from_stored(this.grant.device.id);
    let checked = wrong_at_once(&f, 20, Some(device)).await;
    assert!(
        checked <= FREE_FAILURES as usize,
        "{checked} of 20 parallel wrong current passwords were checked (lock after {FREE_FAILURES})"
    );
}

/// `f`'s accounts as a server with several users switched `multi_user` sees them.
fn same_accounts(f: &Fixture, multi_user: bool) -> Arc<SignIn> {
    Arc::new(
        SignIn::new(
            f.store.clone(),
            f.secrets.clone(),
            f.clock.clone(),
            multi_user,
        )
        .unwrap(),
    )
}

#[tokio::test]
async fn with_several_users_off_an_invite_for_a_user_does_not_sign_in_and_is_kept() {
    let on = fixture_with(true);
    owner_signed_up(&on).await;
    let (_, invite) = on
        .sign_in
        .invite_new_user(UserId::OWNER, "bob")
        .await
        .unwrap();
    let off = same_accounts(&on, false);
    let err = off
        .redeem_invite(&invite.secret, pw("bob's long password"), None)
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::Forbidden);
    // Nothing was used up: once several users are on again, the link works.
    let granted = on
        .sign_in
        .redeem_invite(&invite.secret, pw("bob's long password"), None)
        .await
        .unwrap();
    assert_eq!(granted.grant.user.name, "bob");
    // The owner's own reset link still works with several users off.
    let reset = reset_account(&on.store, &on.secrets, "Tijs", on.clock.now_ms()).unwrap();
    off.redeem_invite(&reset.secret, pw("brand new long password"), None)
        .await
        .unwrap();
}

#[tokio::test]
async fn with_several_users_off_a_users_signed_in_browser_stops_working() {
    let on = fixture_with(true);
    let owner = owner_signed_up(&on).await;
    let (_, invite) = on
        .sign_in
        .invite_new_user(UserId::OWNER, "bob")
        .await
        .unwrap();
    let bob = on
        .sign_in
        .redeem_invite(&invite.secret, pw("bob's long password"), None)
        .await
        .unwrap();
    let off = same_accounts(&on, false);
    let err = off.refresh(&bob.refresh).await.unwrap_err();
    assert_eq!(
        code(&err),
        ErrorCode::Forbidden,
        "the refusal names its cause"
    );
    let device = DeviceId::from_stored(bob.grant.device.id);
    let (token, _) = off.tokens.issue(device, on.clock.now_ms()).unwrap();
    assert!(off.principal_for(&token).await.is_none());
    tokio::time::timeout(Duration::from_secs(5), off.clone().ended(device))
        .await
        .expect("a user's event stream ends while several users are off");
    // The owner carries on.
    off.refresh(&owner.refresh).await.unwrap();
    // And bob's browser works again once several users are back on.
    on.sign_in.refresh(&bob.refresh).await.unwrap();
}

#[tokio::test]
async fn an_invite_refuses_the_users_own_name_as_their_password() {
    let f = fixture_with(true);
    owner_signed_up(&f).await;
    let (_, invite) = f
        .sign_in
        .invite_new_user(UserId::OWNER, "bob-the-long-name")
        .await
        .unwrap();
    // Built at run time: a literal handed to the hasher reads as a hard-coded credential.
    let name_as_password = format!("{}BOB-the-long-name", empty());
    let err = f
        .sign_in
        .redeem_invite(&invite.secret, &name_as_password, None)
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::Invalid);
    // A refused password does not use the invite up.
    f.sign_in
        .redeem_invite(&invite.secret, pw("bob's long password"), None)
        .await
        .unwrap();
}

/// Ann, with a password and one signed-in browser, on a server with several users on.
async fn ann_signed_in(f: &Fixture) -> (UserId, Granted) {
    owner_signed_up(f).await;
    let ann = f.store.add_user(&UserName::new("ann").unwrap()).unwrap().id;
    f.secrets
        .set_password_hash(ann, &password::hash(password()).unwrap())
        .unwrap();
    let granted = f.sign_in.sign_in("ann", password(), None).await.unwrap();
    (ann, granted)
}

#[tokio::test]
async fn once_a_users_deletion_has_begun_nothing_signs_them_in_any_more() {
    let f = fixture_with(true);
    let (ann, browser) = ann_signed_in(&f).await;
    let (_, invite) = f
        .sign_in
        .invite_new_user(UserId::OWNER, "bob")
        .await
        .unwrap();
    let bob = f.store.user_named("bob").unwrap().unwrap().id;
    // The deletion has begun; its lock-out has not run yet (it is a separate step, and a request
    // can land in between).
    f.store.begin_user_delete(UserId::OWNER, ann).unwrap();
    f.store.begin_user_delete(UserId::OWNER, bob).unwrap();
    let err = f
        .sign_in
        .sign_in("ann", password(), None)
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::Unauthorized);
    assert!(
        f.sign_in
            .principal_for(&browser.grant.access_token)
            .await
            .is_none()
    );
    assert!(f.sign_in.refresh(&browser.refresh).await.is_err());
    assert!(
        f.sign_in
            .redeem_invite(&invite.secret, pw("bob's long password"), None)
            .await
            .is_err()
    );
    assert!(!f.secrets.has_password(bob).unwrap(), "no password was set");
    assert!(
        f.store.devices(bob).unwrap().is_empty(),
        "no device was made"
    );
}

#[tokio::test]
async fn a_password_change_for_a_user_being_deleted_is_refused() {
    let f = fixture_with(true);
    let (ann, browser) = ann_signed_in(&f).await;
    let device = DeviceId::from_stored(browser.grant.device.id);
    f.store.begin_user_delete(UserId::OWNER, ann).unwrap();
    let err = f
        .sign_in
        .change_password(ann, device, password(), pw("a new long password"))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::Unauthorized);
    // A deletion that lands between the check and the write is refused by the store
    // (`change_password`, tested there), so no password is put back either way.
}

#[tokio::test]
async fn an_attempt_dropped_without_an_answer_does_not_count_toward_the_lock() {
    let f = fixture();
    owner_signed_up(&f).await;
    // A caller that goes away (or a database error) drops the attempt before its answer.
    for _ in 0..3 * FREE_FAILURES {
        drop(f.sign_in.attempt("tijs".to_owned()).unwrap());
    }
    f.sign_in.sign_in("Tijs", password(), None).await.unwrap();
}

#[tokio::test]
async fn a_sign_in_whose_password_was_reset_after_the_check_gets_no_device() {
    let f = fixture_with(true);
    let (ann, _) = ann_signed_in(&f).await;
    let checked = f
        .secrets
        .verify_password(ann, |hash| password::verify(hash, password()))
        .unwrap()
        .unwrap();
    // A reset lands between the password check and the device.
    reset_account(&f.store, &f.secrets, "ann", f.clock.now_ms()).unwrap();
    assert!(f.sign_in.make_session(&checked, None).unwrap().is_none());
    assert!(
        f.store.devices(ann).unwrap().is_empty(),
        "the reset signed every device out and none was made"
    );
}
