// SPDX-License-Identifier: AGPL-3.0-or-later
use std::sync::Arc;

use puddle_secrets::{MemoryStore, Secret, StoredId};
use puddle_store::{EnvDraft, EnvName, EnvScope, Limits, ManualClock, SecretHost};

use super::*;

fn id(text: &str) -> StoredId {
    StoredId::new(text).unwrap()
}

fn put(vault: &dyn SecretStore, name: &str) {
    vault.set(&id(name), &Secret::new("value".into())).unwrap();
}

/// A shared memory store: one handle for the run that crashed, one for the run after it.
struct Shared(Arc<MemoryStore>);

impl SecretStore for Shared {
    fn get(&self, id: &StoredId) -> Result<Option<Secret>, puddle_secrets::StoreError> {
        self.0.get(id)
    }
    fn set(&self, id: &StoredId, s: &Secret) -> Result<(), puddle_secrets::StoreError> {
        self.0.set(id, s)
    }
    fn delete(&self, id: &StoredId) -> Result<(), puddle_secrets::StoreError> {
        self.0.delete(id)
    }
    fn keep_local(&self, id: &StoredId) -> Result<(), puddle_secrets::StoreError> {
        self.0.keep_local(id)
    }
}

#[test]
fn a_sweep_removes_what_no_identity_or_variable_names_and_keeps_the_rest() {
    let store = Store::open_in_memory(Arc::new(ManualClock::new(1)), Limits::default()).unwrap();
    store
        .set_env(
            puddle_store::UserId::OWNER,
            &EnvScope::Global,
            &EnvName::new("TOKEN").unwrap(),
            EnvDraft::secret(
                id("env-named"),
                vec![SecretHost::new("a.example.com").unwrap()],
            )
            .unwrap(),
        )
        .unwrap();
    let disk = Arc::new(MemoryStore::new());
    let earlier = IndexedStore::new(Shared(disk.clone()));
    for name in ["env-named", "env-orphan", "tok-orphan"] {
        put(&earlier, name);
    }
    let later = IndexedStore::new(Shared(disk));
    assert_eq!(
        sweep(&later, &store, &[]),
        Ok(Sweep {
            removed: 2,
            stuck: 0
        })
    );
    assert!(later.get(&id("env-named")).unwrap().is_some());
    assert!(later.get(&id("env-orphan")).unwrap().is_none());
    assert!(later.get(&id("tok-orphan")).unwrap().is_none());
}

#[test]
fn a_sweep_keeps_the_proxy_sign_ins_which_no_row_names() {
    let store = Store::open_in_memory(Arc::new(ManualClock::new(1)), Limits::default()).unwrap();
    let disk = Arc::new(MemoryStore::new());
    // An earlier run wrote a sign-in and an orphan; this run sweeps.
    let earlier = Arc::new(IndexedStore::new(Shared(disk.clone())));
    let passwords = crate::ProxyPasswords::new(earlier.clone());
    let proxy = puddle_upstream::ProxyAddr::new("proxy.corp", 8080);
    passwords
        .set(&proxy, "alice", &puddle_types::fixture::password("vault"))
        .unwrap();
    put(earlier.as_ref(), "tok-orphan");
    let later = Arc::new(IndexedStore::new(Shared(disk)));
    assert_eq!(
        sweep(later.as_ref(), &store, &[]),
        Ok(Sweep {
            removed: 1,
            stuck: 0
        })
    );
    let again = crate::ProxyPasswords::new(later);
    assert_eq!(again.load().unwrap(), 1);
}

#[test]
fn a_sweep_keeps_the_saved_logins_of_the_listed_workspaces_and_removes_the_rest() {
    let store = Store::open_in_memory(Arc::new(ManualClock::new(1)), Limits::default()).unwrap();
    let disk = Arc::new(MemoryStore::new());
    let (listed, gone) = (
        WorkspaceId::new("acme").unwrap(),
        WorkspaceId::new("gone").unwrap(),
    );
    let earlier = IndexedStore::new(Shared(disk.clone()));
    let builtin = puddle_logins::builtin();
    let kept = puddle_logins::saved_login_ids(&listed, builtin);
    let dropped = puddle_logins::saved_login_ids(&gone, builtin);
    for id in kept.iter().chain(&dropped) {
        put(&earlier, id.as_str());
    }
    let later = IndexedStore::new(Shared(disk));
    assert_eq!(
        sweep(&later, &store, std::slice::from_ref(&listed)),
        Ok(Sweep {
            removed: dropped.len(),
            stuck: 0
        })
    );
    assert!(kept.iter().all(|id| later.get(id).unwrap().is_some()));
    assert!(dropped.iter().all(|id| later.get(id).unwrap().is_none()));
}

#[test]
fn a_store_that_does_not_answer_is_left_alone_and_the_sweep_says_so() {
    let store = Store::open_in_memory(Arc::new(ManualClock::new(1)), Limits::default()).unwrap();
    let disk = Arc::new(MemoryStore::new());
    put(&IndexedStore::new(Shared(disk.clone())), "tok-a");
    disk.break_it();
    assert_eq!(
        sweep(&IndexedStore::new(Shared(disk.clone())), &store, &[]),
        Err("the credential store did not answer")
    );
    disk.heal();
    assert!(disk.get(&id("tok-a")).unwrap().is_some());
}

#[test]
fn a_sweep_also_keeps_listed_and_named_values_on_this_computer() {
    let store = Store::open_in_memory(Arc::new(ManualClock::new(1)), Limits::default()).unwrap();
    store
        .set_env(
            puddle_store::UserId::OWNER,
            &EnvScope::Global,
            &EnvName::new("TOKEN").unwrap(),
            EnvDraft::secret(
                id("env-named"),
                vec![SecretHost::new("a.example.com").unwrap()],
            )
            .unwrap(),
        )
        .unwrap();
    let disk = Arc::new(MemoryStore::new());
    put(&IndexedStore::new(Shared(disk.clone())), "env-listed");
    let later = IndexedStore::new(Shared(disk.clone()));
    sweep(&later, &store, &[]).unwrap();
    let kept = disk.kept_local();
    assert!(kept.contains(&"env-listed".to_owned()));
    assert!(kept.contains(&"env-named".to_owned()));
    assert!(kept.contains(&"puddle-index".to_owned()));
}

#[test]
fn a_store_that_cannot_be_rewritten_does_not_stop_the_sweep() {
    let store = Store::open_in_memory(Arc::new(ManualClock::new(1)), Limits::default()).unwrap();
    let broken = MemoryStore::new();
    broken.break_it();
    keep_local(&broken, [id("a")].iter());
    assert_eq!(sweep(&broken, &store, &[]), Ok(Sweep::default()));
}

#[tokio::test]
async fn the_background_sweep_runs_off_the_async_threads() {
    let store =
        Arc::new(Store::open_in_memory(Arc::new(ManualClock::new(1)), Limits::default()).unwrap());
    let disk = Arc::new(MemoryStore::new());
    put(&IndexedStore::new(Shared(disk.clone())), "tok-a");
    let sweep = sweep_in_background(
        Arc::new(IndexedStore::new(Shared(disk.clone()))),
        store,
        Vec::new(),
        Arc::new(Problems::new(Arc::new(puddle_types::NullSink))),
    );
    sweep.await.unwrap();
    puddle_test_kit::eventually("the sweep ran", std::time::Duration::from_secs(5), || {
        disk.get(&id("tok-a")).unwrap().is_none()
    })
    .await;
}

/// A store that will not delete one id.
struct Stuck(Arc<MemoryStore>);

impl SecretStore for Stuck {
    fn get(&self, id: &StoredId) -> Result<Option<Secret>, puddle_secrets::StoreError> {
        self.0.get(id)
    }
    fn set(&self, id: &StoredId, s: &Secret) -> Result<(), puddle_secrets::StoreError> {
        self.0.set(id, s)
    }
    fn delete(&self, id: &StoredId) -> Result<(), puddle_secrets::StoreError> {
        if id.as_str() == "tok-stuck" {
            return Err(puddle_secrets::StoreError);
        }
        self.0.delete(id)
    }
}

fn problems() -> Problems {
    Problems::new(Arc::new(puddle_types::NullSink))
}

#[test]
fn a_sweep_that_leaves_a_value_behind_raises_a_problem_until_a_later_sweep_removes_it() {
    let store = Store::open_in_memory(Arc::new(ManualClock::new(1)), Limits::default()).unwrap();
    let disk = Arc::new(MemoryStore::new());
    let earlier = IndexedStore::new(Shared(disk.clone()));
    put(&earlier, "tok-stuck");
    put(&earlier, "tok-gone");
    let list = problems();

    report(
        sweep(&IndexedStore::new(Stuck(disk.clone())), &store, &[]),
        &list,
    );
    let raised = list.list();
    assert_eq!(raised.len(), 1, "{raised:?}");
    assert_eq!(raised[0].key, SWEEP_PROBLEM);
    assert_eq!(
        raised[0].title,
        "Puddle could not remove 1 leftover value from the credential store"
    );
    assert!(disk.get(&id("tok-gone")).unwrap().is_none());

    // The store lets it go on the next start: the problem ends by itself.
    report(
        sweep(&IndexedStore::new(Shared(disk.clone())), &store, &[]),
        &list,
    );
    assert_eq!(list.list(), Vec::new());
    assert!(disk.get(&id("tok-stuck")).unwrap().is_none());
}

#[test]
fn a_sweep_that_cannot_run_raises_a_problem_naming_why_and_a_clean_one_raises_none() {
    let store = Store::open_in_memory(Arc::new(ManualClock::new(1)), Limits::default()).unwrap();
    let disk = Arc::new(MemoryStore::new());
    put(&IndexedStore::new(Shared(disk.clone())), "tok-a");
    let list = problems();

    disk.break_it();
    report(
        sweep(&IndexedStore::new(Shared(disk.clone())), &store, &[]),
        &list,
    );
    let raised = list.list();
    assert_eq!(raised.len(), 1);
    assert!(raised[0].detail.contains("credential store did not answer"));
    disk.heal();

    report(
        sweep(&IndexedStore::new(Shared(disk.clone())), &store, &[]),
        &list,
    );
    assert_eq!(list.list(), Vec::new());
    report(sweep(&IndexedStore::new(Shared(disk)), &store, &[]), &list);
    assert_eq!(list.list(), Vec::new());
}

#[test]
fn a_store_that_refuses_a_write_raises_one_problem_naming_the_cause_and_the_restart() {
    let list = problems();
    for (health, title) in [
        (StoreHealth::NoProvider, "no credential store is running"),
        (StoreHealth::Locked, "the credential store is locked"),
    ] {
        report_health(health, true, &list);
        let raised = list.list();
        assert_eq!(raised.len(), 1, "{raised:?}");
        assert_eq!(raised[0].key, STORE_PROBLEM);
        assert!(raised[0].title.contains(title), "{}", raised[0].title);
        assert!(raised[0].detail.contains("restart Puddle"));
    }
    assert!(list.list()[0].detail.contains("gnome-keyring-daemon"));
}

#[test]
fn a_working_store_raises_no_problem_and_clears_a_standing_one() {
    let list = problems();
    report_health(StoreHealth::Locked, false, &list);
    assert_eq!(list.list().len(), 1);
    report_health(StoreHealth::Working, false, &list);
    assert_eq!(list.list(), Vec::new());
}

#[tokio::test]
async fn the_startup_check_raises_for_a_locked_store_and_stays_quiet_for_a_healthy_one() {
    let locked = Arc::new(MemoryStore::new());
    locked.break_it();
    let list = Arc::new(problems());
    run_check(Probe::Store(locked), None, None, list.clone())
        .await
        .unwrap();
    let raised = list.list();
    assert_eq!(raised.len(), 1);
    assert_eq!(raised[0].key, STORE_PROBLEM);

    let healthy = Arc::new(MemoryStore::new());
    let quiet = Arc::new(problems());
    run_check(Probe::Store(healthy.clone()), None, None, quiet.clone())
        .await
        .unwrap();
    assert_eq!(quiet.list(), Vec::new());
    assert_eq!(healthy.ids(), Vec::<String>::new());
}

#[tokio::test]
async fn a_decision_that_cannot_be_written_does_not_fail_the_check_or_raise_a_problem() {
    let data = tempfile::NamedTempFile::new().unwrap();
    let decision = WriteWhenWorking {
        data: data.path().to_path_buf(),
        rule: puddle_secrets::Rule::Headless,
    };
    let list = Arc::new(problems());
    run_check(
        Probe::Store(Arc::new(MemoryStore::new())),
        Some(decision),
        None,
        list.clone(),
    )
    .await
    .unwrap();
    assert_eq!(list.list(), Vec::new());
}

#[tokio::test]
async fn shutdown_does_not_wait_for_ever_for_a_sweep_the_keyring_holds_up() {
    let (release, held) = std::sync::mpsc::channel::<()>();
    let sweep = tokio::task::spawn_blocking(move || {
        let _ = held.recv();
    });
    let end = finish_sweep(sweep, std::time::Duration::from_millis(50)).await;
    assert_eq!(end, SweepEnd::StillRunning);
    drop(release);
}

#[tokio::test]
async fn shutdown_reports_a_sweep_that_panicked_and_one_that_finished() {
    let panicked = tokio::task::spawn_blocking(|| panic!("keyring exploded"));
    assert_eq!(
        finish_sweep(panicked, std::time::Duration::from_secs(20)).await,
        SweepEnd::Panicked
    );
    let finished = tokio::task::spawn_blocking(|| {});
    assert_eq!(
        finish_sweep(finished, std::time::Duration::from_secs(20)).await,
        SweepEnd::Finished
    );
}

#[test]
fn a_retry_answers_and_leaves_the_problem_matching_the_store() {
    // The problem stands exactly when the store refuses; no real credential store is touched.
    for refuses in [true, false] {
        let store = Arc::new(MemoryStore::new());
        if refuses {
            store.break_it();
        }
        let list = Arc::new(problems());
        let retry = StoreRetry {
            probe: Probe::Store(store),
            problems: list.clone(),
            proxy_passwords: None,
        };
        let working = retry.retry().expect("the host wires a check");
        let standing = list.list().iter().any(|p| p.key == STORE_PROBLEM);
        assert_eq!(working, !refuses);
        assert_eq!(standing, refuses);
    }
}

#[tokio::test]
async fn a_file_vault_that_takes_no_write_raises_the_vault_problem_and_a_skipped_check_nothing() {
    let broken = Arc::new(MemoryStore::new());
    broken.break_it();
    let list = Arc::new(problems());
    run_check(Probe::File(broken), None, None, list.clone())
        .await
        .unwrap();
    let raised = list.list();
    assert_eq!(raised.len(), 1, "{raised:?}");
    assert!(raised[0].title.contains("file vault does not take a write"));

    let quiet = Arc::new(problems());
    run_check(Probe::Skip, None, None, quiet.clone())
        .await
        .unwrap();
    assert_eq!(quiet.list(), Vec::new());
}

#[tokio::test]
async fn the_warning_path_runs_for_a_start_that_deserves_it_and_raises_no_problem_for_a_working_store()
 {
    let healthy = Arc::new(MemoryStore::new());
    let list = Arc::new(problems());
    run_check(
        Probe::Store(healthy),
        None,
        Some(LoginSession::NotGraphical),
        list.clone(),
    )
    .await
    .unwrap();
    assert_eq!(
        list.list(),
        Vec::new(),
        "a warning is a log line, not a problem"
    );
}

#[test]
fn the_warning_says_whether_the_login_is_graphical_and_whether_the_store_works() {
    let (logs, _guard) = puddle_test_kit::capture_logs_at(tracing::Level::TRACE);
    warn_without_headless_flag(LoginSession::NotGraphical, StoreHealth::Working);
    let text = logs.text();
    // The advice names `puddle serve --headless` only in a build that has the command.
    let advice = if puddle_doctor::SERVE_BUILT_IN {
        "Puddle was started without --headless"
    } else {
        "Unlock the keyring after every reboot"
    };
    assert_eq!(
        text.contains("serve") || text.contains("--headless"),
        puddle_doctor::SERVE_BUILT_IN,
        "{text}"
    );
    assert!(
        text.contains(advice)
            && text.contains("graphical_session=false")
            && text.contains("store_works=true"),
        "{text}"
    );
    // A graphical login with a store that works has nothing to warn about.
    let (logs, _guard) = puddle_test_kit::capture_logs_at(tracing::Level::TRACE);
    warn_without_headless_flag(LoginSession::Graphical, StoreHealth::Working);
    assert_eq!(logs.text(), "");
}

#[test]
fn a_retry_that_finds_the_store_working_reads_the_proxy_sign_ins_again() {
    use puddle_upstream::CredentialSource as _;
    let store = Arc::new(MemoryStore::new());
    let proxy = puddle_upstream::ProxyAddr::new("proxy.corp", 8080);
    crate::ProxyPasswords::new(store.clone())
        .set(
            &proxy,
            "alice",
            &puddle_types::fixture::canary("proxy-password"),
        )
        .unwrap();
    // The next start finds the store locked: the sign-ins stay unread.
    store.break_it();
    let passwords = crate::ProxyPasswords::new(store.clone());
    let list = Arc::new(problems());
    crate::host::read_proxy_passwords(&passwords, &list);
    assert!(list.list().iter().any(|p| p.key == "proxy-sign-in-store"));
    assert!(passwords.credentials(&proxy).is_none());

    store.heal();
    let retry = StoreRetry {
        probe: Probe::Store(store),
        problems: list.clone(),
        proxy_passwords: Some(passwords.clone()),
    };
    assert_eq!(retry.retry(), Some(true));
    assert_eq!(passwords.credentials(&proxy).unwrap().user(), "alice");
    assert_eq!(list.list(), Vec::new(), "the sign-in problem ended too");
}

#[test]
fn a_retry_with_nothing_to_check_has_no_answer_and_a_file_vault_is_checked_like_the_store() {
    let skipped = StoreRetry {
        probe: Probe::Skip,
        problems: Arc::new(problems()),
        proxy_passwords: None,
    };
    assert_eq!(skipped.retry(), None);

    let broken = Arc::new(MemoryStore::new());
    broken.break_it();
    let list = Arc::new(problems());
    let file = StoreRetry {
        probe: Probe::File(broken),
        problems: list.clone(),
        proxy_passwords: None,
    };
    assert_eq!(file.retry(), Some(false));
    assert_eq!(list.list().len(), 1);

    let healthy = StoreRetry {
        probe: Probe::File(Arc::new(MemoryStore::new())),
        problems: list.clone(),
        proxy_passwords: None,
    };
    assert_eq!(healthy.retry(), Some(true));
    assert_eq!(list.list(), Vec::new(), "a working vault ends the problem");
}

#[test]
fn the_headless_advice_is_worded_for_a_build_with_and_without_the_serve_command() {
    assert!(headless_advice(true).contains("puddle serve --headless"));
    let without = headless_advice(false);
    assert!(
        !without.contains("puddle serve") && !without.contains("--headless"),
        "{without}"
    );
    assert!(without.contains("keyring"), "{without}");
}

#[test]
fn a_sweep_from_one_data_folder_leaves_the_secrets_another_folder_stored() {
    let os = Arc::new(MemoryStore::new());
    let folder_a = tempfile::tempdir().unwrap();
    let folder_b = tempfile::tempdir().unwrap();
    put(
        scoped_vault(Shared(os.clone()), folder_a.path()).as_ref(),
        "tok-a",
    );

    let vault_b = scoped_vault(Shared(os.clone()), folder_b.path());
    put(vault_b.as_ref(), "tok-b");
    let again_b = scoped_vault(Shared(os.clone()), folder_b.path());
    let store = Store::open_in_memory(Arc::new(ManualClock::new(1)), Limits::default()).unwrap();
    let swept = sweep(again_b.as_ref(), &store, &[]).unwrap();

    assert_eq!(swept.removed, 1, "only folder B's own value goes");
    assert!(os.get(&id("tok-a")).unwrap().is_some());
    assert!(os.get(&id("tok-b")).unwrap().is_none());
}

#[test]
fn a_data_folder_keeps_one_credential_scope_and_two_folders_never_share_one() {
    let folder_a = tempfile::tempdir().unwrap();
    let folder_b = tempfile::tempdir().unwrap();
    let first = credential_scope(folder_a.path());
    assert_eq!(credential_scope(folder_a.path()), first);
    assert_ne!(credential_scope(folder_b.path()), first);
    assert!(first.bytes().all(|b| b.is_ascii_hexdigit()));
}

#[test]
fn a_folder_that_cannot_keep_a_scope_file_still_gets_a_stable_scope_of_its_own() {
    let dir = tempfile::tempdir().unwrap();
    // A file where the data folder's parent must be: nothing can be written below it.
    std::fs::write(dir.path().join("blocker"), b"x").unwrap();
    let unwritable = dir.path().join("blocker").join("data");
    let scope = credential_scope(&unwritable);
    assert_eq!(scope.len(), SCOPE_LEN);
    assert!(scope.bytes().all(|b| b.is_ascii_hexdigit()), "{scope}");
    assert_eq!(credential_scope(&unwritable), scope);
    assert_ne!(
        credential_scope(&dir.path().join("blocker").join("other")),
        scope
    );
}

#[test]
fn a_scope_file_that_holds_something_else_is_replaced_by_a_new_scope() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join(SCOPE_FILE);
    std::fs::write(&file, "not a scope").unwrap();
    let scope = credential_scope(folder.path());
    assert_eq!(scope.len(), SCOPE_LEN);
    assert!(scope.bytes().all(|b| b.is_ascii_hexdigit()), "{scope}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), scope);
}
