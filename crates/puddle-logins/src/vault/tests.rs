// SPDX-License-Identifier: AGPL-3.0-or-later
use puddle_secrets::MemoryStore;

use std::path::Path;

use super::*;
use crate::marker::Marker;
use crate::profile::{CLAUDE, GITHUB};

fn workspace(name: &str) -> WorkspaceId {
    WorkspaceId::new(name).unwrap()
}

fn vault(store: &Arc<MemoryStore>, name: &str) -> Vault {
    Vault::new(store.clone(), &workspace(name))
}

#[test]
fn a_pair_round_trips_and_a_missing_one_is_none() {
    let store = Arc::new(MemoryStore::new());
    let v = vault(&store, "alpha");
    assert!(v.read(&GITHUB, Role::Access).unwrap().is_none());
    v.write(&GITHUB, Role::Access, "gho_standin", "gho_CANARY-real")
        .unwrap();
    let saved = v.read(&GITHUB, Role::Access).unwrap().unwrap();
    assert_eq!(saved.stand_in, "gho_standin");
    assert_eq!(&*saved.real, "gho_CANARY-real");
    v.write(&GITHUB, Role::Access, "gho_standin", "gho_CANARY-newer")
        .unwrap();
    assert_eq!(
        &*v.read(&GITHUB, Role::Access).unwrap().unwrap().real,
        "gho_CANARY-newer"
    );
    v.delete(&GITHUB, Role::Access).unwrap();
    v.delete(&GITHUB, Role::Access).unwrap();
    assert!(v.read(&GITHUB, Role::Access).unwrap().is_none());
}

#[test]
fn each_workspace_profile_and_role_has_an_entry_of_its_own() {
    let store = Arc::new(MemoryStore::new());
    let (a, b) = (vault(&store, "alpha"), vault(&store, "beta"));
    a.write(&GITHUB, Role::Access, "s1", "r1").unwrap();
    assert!(b.read(&GITHUB, Role::Access).unwrap().is_none());
    assert!(a.read(&GITHUB, Role::Refresh).unwrap().is_none());
    assert!(a.read(&CLAUDE, Role::Access).unwrap().is_none());
    b.write(&GITHUB, Role::Access, "s2", "r2").unwrap();
    assert_eq!(
        a.read(&GITHUB, Role::Access).unwrap().unwrap().stand_in,
        "s1"
    );
}

#[test]
fn entry_names_fit_the_store_for_the_longest_workspace_name() {
    let long = "a".repeat(WorkspaceId::MAX_LEN);
    for profile in crate::profile::builtin() {
        for role in profile.roles() {
            let id = slot_id(&workspace(&long), profile.id, role).unwrap();
            assert!(id.as_str().len() <= 64, "{id}");
            assert!(id.as_str().starts_with("login-"));
        }
    }
    assert_ne!(
        slot_id(&WorkspaceId::new("alpha").unwrap(), "github", Role::Access),
        slot_id(&WorkspaceId::new("alphb").unwrap(), "github", Role::Access)
    );
}

#[test]
fn an_unavailable_store_is_an_error_and_a_damaged_entry_is_another() {
    let store = Arc::new(MemoryStore::new());
    let v = vault(&store, "alpha");
    let id = slot_id(&WorkspaceId::new("alpha").unwrap(), "github", Role::Access).unwrap();
    store.set(&id, &Secret::new("not json".into())).unwrap();
    assert_eq!(
        v.read(&GITHUB, Role::Access).err(),
        Some(VaultError::Damaged)
    );
    store
        .set(
            &id,
            &Secret::new(r#"{"v":9,"stand_in":"a","real":"b"}"#.into()),
        )
        .unwrap();
    assert_eq!(
        v.read(&GITHUB, Role::Access).err(),
        Some(VaultError::Damaged)
    );
    store.break_it();
    assert_eq!(
        v.read(&GITHUB, Role::Access).err(),
        Some(VaultError::Unavailable)
    );
    assert_eq!(
        v.write(&GITHUB, Role::Access, "s", "r"),
        Err(VaultError::Unavailable)
    );
    assert_eq!(
        v.delete(&GITHUB, Role::Access),
        Err(VaultError::Unavailable)
    );
}

#[test]
fn every_entry_a_workspace_writes_is_named_as_its_saved_login_and_no_other_workspaces() {
    let store = Arc::new(MemoryStore::new());
    let alpha = vault(&store, "alpha");
    for profile in crate::builtin() {
        for (slot, _) in profile.slots() {
            alpha.write(profile, slot, "stand-in", "real").unwrap();
        }
    }
    let written = store.ids();
    let mut listed: Vec<String> = saved_login_ids(&workspace("alpha"), crate::builtin())
        .iter()
        .map(|id| id.as_str().to_owned())
        .collect();
    listed.sort();
    assert_eq!(listed, written);
    for id in &written {
        let id = StoredId::new(id.as_str()).unwrap();
        assert!(is_saved_login_of(&id, &workspace("alpha")), "{id:?}");
        assert!(!is_saved_login_of(&id, &workspace("beta")), "{id:?}");
    }
    for other in ["tok-alpha", "login-", "proxy-list", "env-login-x"] {
        let id = StoredId::new(other).unwrap();
        assert!(!is_saved_login_of(&id, &workspace("alpha")), "{other}");
    }
}

#[test]
fn entry_names_follow_the_workspace_id_and_not_a_display_name() {
    // The type takes an id only, so a display name cannot be passed; two workspaces with the
    // same id are the same workspace whatever they are called, and another id is another one.
    let renamed = workspace("alpha");
    let same_id = workspace("alpha");
    let other = workspace("alphb");
    let slot = |ws: &WorkspaceId| slot_id(ws, "github", Role::Access).unwrap();
    assert_eq!(slot(&renamed), slot(&same_id));
    assert_ne!(slot(&renamed), slot(&other));
    assert!(is_saved_login_of(&slot(&renamed), &same_id));
    assert!(!is_saved_login_of(&slot(&renamed), &other));
    let dir = Path::new("kept");
    assert_eq!(
        Marker::for_workspace(dir, &renamed).path(),
        Marker::for_workspace(dir, &same_id).path()
    );
    assert_ne!(
        Marker::for_workspace(dir, &renamed).path(),
        Marker::for_workspace(dir, &other).path()
    );
}
