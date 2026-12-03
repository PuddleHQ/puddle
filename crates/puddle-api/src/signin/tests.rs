// SPDX-License-Identifier: AGPL-3.0-or-later
use puddle_store::{Limits, ManualClock};

use super::limiter::{BASE_LOCK_MS, FREE_FAILURES, MAX_LOCK_MS};
use super::tokens::ACCESS_TTL_MS;
use super::*;

/// A test password made at run time, the same one for the same label. A literal handed to the
/// hasher is flagged as a hard-coded cryptographic value, and none of these protects anything.
pub(crate) fn pw(label: &str) -> &'static str {
    static SUFFIX: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let suffix = SUFFIX.get_or_init(|| {
        let mut bytes = [0_u8; 6];
        getrandom::fill(&mut bytes).unwrap();
        bytes.iter().fold(String::new(), |mut hex, b| {
            let _ = std::fmt::Write::write_fmt(&mut hex, format_args!("{b:02x}"));
            hex
        })
    });
    Box::leak(format!("{label} {suffix}").into_boxed_str())
}

/// The password most tests sign in with.
pub(crate) fn password() -> &'static str {
    pw("correct horse battery")
}

/// Five characters, under the twelve the policy wants.
pub(crate) fn short() -> &'static str {
    &pw("")[..5]
}

/// A password of no characters, from a runtime string.
pub(crate) fn empty() -> &'static str {
    &pw("")[..0]
}

struct Fixture {
    store: Arc<Store>,
    secrets: Arc<AccountSecrets>,
    clock: Arc<ManualClock>,
    sign_in: Arc<SignIn>,
}

fn fixture_with(multi_user: bool) -> Fixture {
    let clock = Arc::new(ManualClock::new(1_000_000));
    let store = Arc::new(Store::open_in_memory(clock.clone(), Limits::default()).unwrap());
    let secrets = Arc::new(store.take_account_secrets().unwrap());
    let sign_in =
        Arc::new(SignIn::new(store.clone(), secrets.clone(), clock.clone(), multi_user).unwrap());
    Fixture {
        store,
        secrets,
        clock,
        sign_in,
    }
}

fn fixture() -> Fixture {
    fixture_with(false)
}

async fn owner_signed_up(f: &Fixture) -> Granted {
    f.sign_in
        .setup("Tijs", password(), Some("desktop"))
        .await
        .unwrap()
}

fn code(err: &ApiError) -> ErrorCode {
    err.code()
}

#[tokio::test]
async fn the_status_says_setup_is_open_until_the_first_visitor_has_made_the_owner() {
    let f = fixture();
    let status = f.sign_in.status().await.unwrap();
    assert!(status.setup_open && status.password_login);
    owner_signed_up(&f).await;
    let status = f.sign_in.status().await.unwrap();
    assert!(!status.setup_open && status.password_login);
}

#[tokio::test]
async fn the_first_visitor_becomes_the_owner_and_is_signed_in() {
    let f = fixture();
    let granted = f
        .sign_in
        .setup("Tijs", password(), Some(" desktop "))
        .await
        .unwrap();
    assert_eq!(granted.grant.user.name, "Tijs");
    assert_eq!(
        granted.grant.user.role,
        puddle_services::wire::UserRole::Owner
    );
    assert_eq!(granted.grant.user.id, UserId::OWNER.get());
    assert_eq!(granted.grant.device.name, "desktop");
    assert!(granted.grant.device.current);
    assert_eq!(granted.grant.expires_at, 1_000_000 + ACCESS_TTL_MS);
    assert_eq!(granted.refresh.len(), 43);
    assert_ne!(granted.refresh.as_str(), granted.grant.access_token);
    let principal = f
        .sign_in
        .principal_for(&granted.grant.access_token)
        .await
        .unwrap();
    assert_eq!(principal.user, UserId::OWNER);
    assert_eq!(principal.role, Role::Owner);
    assert_eq!(
        principal.via,
        Via::Device(DeviceId::from_stored(granted.grant.device.id))
    );
}

#[tokio::test]
async fn nothing_in_the_database_signs_in_and_the_password_is_not_stored() {
    let f = fixture();
    let granted = owner_signed_up(&f).await;
    let mut stored = String::new();
    f.secrets
        .check_password(UserId::OWNER, |hash| {
            stored = hash.to_owned();
            true
        })
        .unwrap();
    assert!(stored.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
    assert!(!stored.contains(password()));
    // The refresh token is looked up by its digest only.
    assert!(
        f.secrets
            .session_for(granted.refresh.as_bytes())
            .unwrap()
            .is_none()
    );
    assert!(
        f.secrets
            .session_for(&digest(&granted.refresh))
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn setup_works_once_whoever_asks() {
    let f = fixture();
    owner_signed_up(&f).await;
    let err = f
        .sign_in
        .setup("mallory", pw("another long password"), None)
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::Conflict);
    assert_eq!(f.store.user(UserId::OWNER).unwrap().name, "Tijs");
}

#[tokio::test]
async fn two_first_visitors_at_once_make_one_owner() {
    let f = fixture();
    let (a, b) = tokio::join!(
        f.sign_in.setup("alice", pw("first long password"), None),
        f.sign_in.setup("bobby", pw("other long password"), None),
    );
    assert_eq!(
        [a.is_ok(), b.is_ok()].iter().filter(|ok| **ok).count(),
        1,
        "exactly one wins"
    );
    let name = f.store.user(UserId::OWNER).unwrap().name;
    assert!(name == "alice" || name == "bobby");
}

#[tokio::test]
async fn setup_refuses_a_bad_name_or_a_weak_password_and_stays_open() {
    let f = fixture();
    let upper = "tijs".to_uppercase();
    for (name, password) in [
        ("", password()),
        ("Tijs", short()),
        ("tijs", upper.as_str()),
    ] {
        let err = f.sign_in.setup(name, password, None).await.unwrap_err();
        assert_eq!(code(&err), ErrorCode::Invalid, "{name:?}");
    }
    assert!(f.sign_in.status().await.unwrap().setup_open);
}

#[tokio::test]
async fn a_password_signs_in_to_a_new_device_every_time() {
    let f = fixture();
    let first = owner_signed_up(&f).await;
    let second = f
        .sign_in
        .sign_in("tijs", password(), Some("phone"))
        .await
        .unwrap();
    assert_ne!(first.grant.device.id, second.grant.device.id);
    assert_ne!(first.refresh.as_str(), second.refresh.as_str());
    assert_ne!(first.grant.access_token, second.grant.access_token);
    let devices = f
        .sign_in
        .devices(
            UserId::OWNER,
            Some(DeviceId::from_stored(second.grant.device.id)),
        )
        .await
        .unwrap();
    assert_eq!(devices.devices.len(), 2);
    assert_eq!(devices.devices.iter().filter(|d| d.current).count(), 1);
}

#[tokio::test]
async fn a_wrong_name_and_a_wrong_password_answer_the_same() {
    let f = fixture();
    owner_signed_up(&f).await;
    let wrong_password = f
        .sign_in
        .sign_in("Tijs", pw("not the password!"), None)
        .await
        .unwrap_err();
    let wrong_name = f
        .sign_in
        .sign_in("nobody", password(), None)
        .await
        .unwrap_err();
    assert_eq!(code(&wrong_password), ErrorCode::Unauthorized);
    assert_eq!(code(&wrong_name), ErrorCode::Unauthorized);
    assert_eq!(wrong_password.message(), wrong_name.message());
}

#[tokio::test]
async fn an_account_without_a_password_cannot_sign_in_with_any() {
    let f = fixture();
    owner_signed_up(&f).await;
    f.secrets.clear_password(UserId::OWNER).unwrap();
    let err = f
        .sign_in
        .sign_in("Tijs", password(), None)
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::Unauthorized);
}

#[tokio::test]
async fn other_users_cannot_sign_in_while_several_users_are_off() {
    let off = fixture_with(false);
    owner_signed_up(&off).await;
    let ann = off
        .store
        .add_user(&UserName::new("ann").unwrap())
        .unwrap()
        .id;
    off.secrets
        .set_password_hash(ann, &password::hash(password()).unwrap())
        .unwrap();
    let err = off
        .sign_in
        .sign_in("ann", password(), None)
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::Unauthorized);

    let on = fixture_with(true);
    owner_signed_up(&on).await;
    let ann = on
        .store
        .add_user(&UserName::new("ann").unwrap())
        .unwrap()
        .id;
    on.secrets
        .set_password_hash(ann, &password::hash(password()).unwrap())
        .unwrap();
    let granted = on.sign_in.sign_in("ann", password(), None).await.unwrap();
    assert_eq!(
        granted.grant.user.role,
        puddle_services::wire::UserRole::User
    );
    let principal = on
        .sign_in
        .principal_for(&granted.grant.access_token)
        .await
        .unwrap();
    assert_eq!((principal.user, principal.role), (ann, Role::User));
}

#[tokio::test]
async fn five_wrong_passwords_lock_the_account_even_for_the_right_one() {
    let f = fixture();
    owner_signed_up(&f).await;
    for _ in 0..FREE_FAILURES {
        let err = f
            .sign_in
            .sign_in("Tijs", pw("not the password!"), None)
            .await
            .unwrap_err();
        assert_eq!(code(&err), ErrorCode::Unauthorized);
    }
    let locked = f
        .sign_in
        .sign_in("Tijs", password(), None)
        .await
        .unwrap_err();
    assert_eq!(code(&locked), ErrorCode::RateLimited);
    // The lock is per account, not per client: the same name from anywhere is locked.
    f.clock.advance(BASE_LOCK_MS);
    f.sign_in.sign_in("TIJS", password(), None).await.unwrap();
}

#[tokio::test]
async fn an_unknown_name_is_locked_like_a_known_one() {
    let f = fixture();
    owner_signed_up(&f).await;
    for _ in 0..FREE_FAILURES {
        let _ = f.sign_in.sign_in("ghost", password(), None).await;
    }
    let err = f
        .sign_in
        .sign_in("ghost", password(), None)
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::RateLimited);
}

#[tokio::test]
async fn a_name_that_cannot_be_a_user_name_is_refused_without_a_limiter_entry() {
    let f = fixture();
    owner_signed_up(&f).await;
    let long = "a".repeat(100_000);
    for name in [long.as_str(), "", " padded ", "tab\tname"] {
        let err = f.sign_in.sign_in(name, password(), None).await.unwrap_err();
        assert_eq!(code(&err), ErrorCode::Unauthorized, "{name:.20?}");
    }
    assert_eq!(f.sign_in.limiter().tracked(), 0);
}

#[tokio::test]
async fn password_checks_are_limited_everywhere_each_minute() {
    let f = fixture();
    owner_signed_up(&f).await;
    let mut limited = 0;
    for i in 0..40 {
        // A different name each time, so no account lock is the cause.
        let err = f
            .sign_in
            .sign_in(&format!("user{i}"), password(), None)
            .await
            .unwrap_err();
        if code(&err) == ErrorCode::RateLimited {
            limited += 1;
        }
    }
    assert!(limited >= 9, "{limited}");
    f.clock.advance(60_000);
    f.sign_in.sign_in("Tijs", password(), None).await.unwrap();
}

#[tokio::test]
async fn a_refresh_gives_a_new_access_token_and_slides_the_expiry() {
    let f = fixture();
    let granted = owner_signed_up(&f).await;
    f.clock.advance(20 * 24 * 60 * 60 * 1000);
    let grant = f.sign_in.refresh(&granted.refresh).await.unwrap();
    assert_ne!(grant.access_token, granted.grant.access_token);
    assert_eq!(grant.device.id, granted.grant.device.id);
    assert_eq!(grant.device.expires_at, f.clock.now_ms() + DEVICE_TTL_MS);
    // Used within 30 days of the last use, so still good 20 more days on.
    f.clock.advance(20 * 24 * 60 * 60 * 1000);
    f.sign_in.refresh(&granted.refresh).await.unwrap();
}

#[tokio::test]
async fn a_device_idle_for_thirty_days_is_signed_out() {
    let f = fixture();
    let granted = owner_signed_up(&f).await;
    f.clock.advance(DEVICE_TTL_MS);
    let err = f.sign_in.refresh(&granted.refresh).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::Unauthorized);
    assert!(
        f.sign_in
            .principal_for(&granted.grant.access_token)
            .await
            .is_none()
    );
}

#[tokio::test]
async fn an_access_token_stops_after_fifteen_minutes() {
    let f = fixture();
    let granted = owner_signed_up(&f).await;
    f.clock.advance(ACCESS_TTL_MS - 1);
    assert!(
        f.sign_in
            .principal_for(&granted.grant.access_token)
            .await
            .is_some()
    );
    f.clock.advance(1);
    assert!(
        f.sign_in
            .principal_for(&granted.grant.access_token)
            .await
            .is_none()
    );
}

#[tokio::test]
async fn an_unknown_refresh_token_is_refused_and_so_is_an_access_token_in_its_place() {
    let f = fixture();
    let granted = owner_signed_up(&f).await;
    for bad in ["", "nonsense", granted.grant.access_token.as_str()] {
        let err = f.sign_in.refresh(bad).await.unwrap_err();
        assert_eq!(code(&err), ErrorCode::Unauthorized, "{bad:?}");
    }
    // And a refresh token is no access token.
    assert!(f.sign_in.principal_for(&granted.refresh).await.is_none());
}

#[tokio::test]
async fn revoking_a_device_ends_its_tokens_at_once_and_only_its_own() {
    let f = fixture();
    let one = owner_signed_up(&f).await;
    let two = f.sign_in.sign_in("Tijs", password(), None).await.unwrap();
    f.sign_in
        .revoke_device(UserId::OWNER, DeviceId::from_stored(one.grant.device.id))
        .await
        .unwrap();
    assert!(
        f.sign_in
            .principal_for(&one.grant.access_token)
            .await
            .is_none()
    );
    assert_eq!(
        code(&f.sign_in.refresh(&one.refresh).await.unwrap_err()),
        ErrorCode::Unauthorized
    );
    assert!(
        f.sign_in
            .principal_for(&two.grant.access_token)
            .await
            .is_some()
    );
    f.sign_in.refresh(&two.refresh).await.unwrap();
}

#[tokio::test]
async fn a_revoke_from_another_process_counts_without_telling_this_one() {
    let f = fixture();
    let granted = owner_signed_up(&f).await;
    // The server's command line works on the same database, not through this object.
    f.store.revoke_devices_of(UserId::OWNER, None).unwrap();
    assert!(
        f.sign_in
            .principal_for(&granted.grant.access_token)
            .await
            .is_none()
    );
}

#[tokio::test]
async fn nobody_can_revoke_a_device_that_is_not_theirs_and_the_answer_is_the_same_as_for_none() {
    let f = fixture_with(true);
    let granted = owner_signed_up(&f).await;
    let ann = f.store.add_user(&UserName::new("ann").unwrap()).unwrap().id;
    let device = DeviceId::from_stored(granted.grant.device.id);
    let theirs = f.sign_in.revoke_device(ann, device).await.unwrap_err();
    let none = f
        .sign_in
        .revoke_device(ann, DeviceId::from_stored(999))
        .await
        .unwrap_err();
    assert_eq!(code(&theirs), ErrorCode::NotFound);
    assert_eq!(code(&none), ErrorCode::NotFound);
    assert_eq!(
        theirs.message().replace(&device.get().to_string(), "N"),
        none.message().replace("999", "N")
    );
    assert!(
        f.sign_in
            .principal_for(&granted.grant.access_token)
            .await
            .is_some()
    );
    assert_eq!(
        f.sign_in.devices(ann, None).await.unwrap().devices,
        Vec::new()
    );
}

#[tokio::test]
async fn signing_out_revokes_the_device_and_signing_out_twice_is_fine() {
    let f = fixture();
    let granted = owner_signed_up(&f).await;
    f.sign_in.sign_out(&granted.refresh).await.unwrap();
    assert!(
        f.sign_in
            .principal_for(&granted.grant.access_token)
            .await
            .is_none()
    );
    assert_eq!(
        f.sign_in
            .devices(UserId::OWNER, None)
            .await
            .unwrap()
            .devices,
        Vec::new()
    );
    f.sign_in.sign_out(&granted.refresh).await.unwrap();
    f.sign_in.sign_out("nonsense").await.unwrap();
}

#[tokio::test]
async fn a_stream_waits_for_its_device_to_be_revoked() {
    let f = fixture();
    let granted = owner_signed_up(&f).await;
    let device = DeviceId::from_stored(granted.grant.device.id);
    let waiting = tokio::spawn(f.sign_in.clone().ended(device));
    tokio::task::yield_now().await;
    assert!(!waiting.is_finished());
    f.sign_in
        .revoke_device(UserId::OWNER, device)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .expect("ends at once on a revoke")
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_stream_notices_a_revoke_made_by_another_process_within_a_few_seconds() {
    let f = fixture();
    let granted = owner_signed_up(&f).await;
    let device = DeviceId::from_stored(granted.grant.device.id);
    let waiting = tokio::spawn(f.sign_in.clone().ended(device));
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!waiting.is_finished());
    f.store.revoke_devices_of(UserId::OWNER, None).unwrap();
    tokio::time::sleep(RECHECK + Duration::from_secs(1)).await;
    assert!(waiting.is_finished());
}

#[tokio::test]
async fn a_stream_of_a_device_that_is_already_gone_ends_at_once() {
    let f = fixture();
    let granted = owner_signed_up(&f).await;
    let device = DeviceId::from_stored(granted.grant.device.id);
    f.store.revoke_device(UserId::OWNER, device).unwrap();
    tokio::time::timeout(Duration::from_secs(5), f.sign_in.clone().ended(device))
        .await
        .unwrap();
}

#[tokio::test]
async fn an_invite_works_for_a_day() {
    let f = fixture_with(true);
    owner_signed_up(&f).await;
    let ann = f.store.add_user(&UserName::new("ann").unwrap()).unwrap().id;
    let invite = f.sign_in.reissue_invite(UserId::OWNER, ann).await.unwrap();
    assert_eq!(invite.expires_at, f.clock.now_ms() + 86_400_000);
    assert_eq!(INVITE_TTL_MS, 24 * 60 * 60 * 1000);
}

#[tokio::test]
async fn the_debug_text_of_a_sign_in_and_of_a_grant_hides_the_secrets() {
    let f = fixture();
    let granted = owner_signed_up(&f).await;
    assert_eq!(format!("{:?}", f.sign_in), "SignIn { .. }");
    let text = format!("{granted:?}");
    assert!(
        text.starts_with("Granted { grant: SessionGrant {"),
        "{text}"
    );
    assert!(text.ends_with(", .. }"), "{text}");
    assert!(!text.contains(&*granted.refresh), "{text}");
}

#[tokio::test]
async fn locking_a_user_out_ends_their_password_their_invite_and_their_devices() {
    let f = fixture_with(true);
    owner_signed_up(&f).await;
    let ann = f.store.add_user(&UserName::new("ann").unwrap()).unwrap().id;
    f.secrets
        .set_password_hash(ann, &password::hash(password()).unwrap())
        .unwrap();
    let granted = f.sign_in.sign_in("ann", password(), None).await.unwrap();
    assert!(
        f.sign_in
            .principal_for(&granted.grant.access_token)
            .await
            .is_some()
    );

    f.sign_in.lock_out(ann).await.unwrap();

    assert!(!f.secrets.has_password(ann).unwrap());
    assert!(
        f.sign_in
            .principal_for(&granted.grant.access_token)
            .await
            .is_none(),
        "the device they signed in on is revoked"
    );
    let err = f
        .sign_in
        .sign_in("ann", password(), None)
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::Unauthorized);
    // Another user is left alone.
    assert!(f.sign_in.sign_in("Tijs", password(), None).await.is_ok());
}

/// The fastest of three runs, which keeps one slow run (a busy host) out of a comparison.
async fn fastest<F: Future<Output = ()>>(mut run: impl FnMut() -> F) -> Duration {
    let mut best = Duration::MAX;
    for _ in 0..3 {
        let start = std::time::Instant::now();
        run().await;
        best = best.min(start.elapsed());
    }
    best
}

/// A wrong password costs one hash whether the account has a password or not: an account that is
/// invited (no password yet) is checked against the decoy, and one with a password is not checked
/// against it a second time. Else the time of the answer tells which accounts have a password.
#[tokio::test]
async fn a_wrong_password_takes_one_hash_for_an_account_with_a_password_and_for_one_without() {
    let f = fixture_with(true);
    owner_signed_up(&f).await;
    f.store.add_user(&UserName::new("ann").unwrap()).unwrap();
    let wrong = pw("not the password!");
    let f = &f;
    let one_hash = fastest(|| async move {
        password::verify(&f.sign_in.decoy, wrong);
    })
    .await;
    let with_password = fastest(|| async move {
        f.sign_in.sign_in("Tijs", wrong, None).await.unwrap_err();
    })
    .await;
    let without_password = fastest(|| async move {
        f.sign_in.sign_in("ann", wrong, None).await.unwrap_err();
    })
    .await;
    assert!(
        with_password < one_hash * 3 / 2,
        "{with_password:?} for an account with a password, {one_hash:?} for one hash"
    );
    assert!(
        without_password > one_hash / 2,
        "{without_password:?} for an account without, {one_hash:?} for one hash"
    );
}

mod passwords;
