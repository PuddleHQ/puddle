// SPDX-License-Identifier: AGPL-3.0-or-later
//! The headless host's file vault.

#[cfg(target_os = "linux")]
use super::secret_leaks::files_holding;
#[cfg(target_os = "linux")]
use super::*;

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_headless_host_keeps_an_environment_secret_a_pasted_token_and_a_proxy_sign_in_in_the_file_vault()
 {
    let rig = Rig::new();
    rig.file_vault.store(true, Ordering::SeqCst);
    let proxy = puddle_upstream::ProxyAddr::new("proxy.corp", 8080);
    let sign_in = fixture::password("vault");
    let token = "ghp_CANARY-pasted-token-in-the-file-vault";

    let host = rig.start().await;
    proxy_sign_ins_loaded(&host, 0).await;
    let first = api(&host);
    put_env(
        &first,
        "/api/env/GLOBAL_TOKEN",
        secret_body(Some(REAL), &["api.example.org"]),
    )
    .await;
    add_github_identity(&first, token).await;
    host.proxy_passwords().set(&proxy, "svc", &sign_in).unwrap();
    assert!(
        problems_of(&first).await.is_empty(),
        "no credential-store problem"
    );
    let record = std::fs::read_to_string(rig.dir.path().join("data/secrets/store.json")).unwrap();
    assert!(record.contains("\"store\": \"file\""), "{record}");
    host.shutdown().await;
    drop(host);

    // The values are in the vault file and nowhere else: not in the memory store the other tests
    // hand in, and no file of the run holds one in the clear.
    assert!(rig.secrets.ids().is_empty());
    for canary in [REAL, token, sign_in.as_str()] {
        assert_eq!(files_holding(rig.dir.path(), canary), Vec::<String>::new());
    }
    let vault_file = puddle_secrets::vault_path(&rig.dir.path().join("data"));
    assert!(vault_file.is_file());
    let held = open_the_vault(&rig, &vault_file).await;
    for canary in [REAL, token] {
        assert!(
            held.iter().any(|value| value == canary),
            "{canary} not in the vault"
        );
    }

    // A start without the flag reads the record, opens the same vault and finds the sign-in.
    rig.without_headless_flag.store(true, Ordering::SeqCst);
    let again = rig.start().await;
    proxy_sign_ins_loaded(&again, 1).await;
    assert_eq!(
        again.proxy_passwords().proxies(),
        [(proxy, "svc".to_owned())]
    );
    assert!(problems_of(&api(&again)).await.is_empty());
    again.shutdown().await;
    drop(again);

    // A vault whose key is gone does not stop the host: it starts, says why secrets cannot be
    // saved, and leaves the vault file as it was.
    let before = std::fs::read(&vault_file).unwrap();
    std::fs::remove_file(rig.dir.path().join("config/puddle/vault.key")).unwrap();
    let keyless = rig.start().await;
    let problems = problems_of(&api(&keyless)).await;
    assert!(
        problems.iter().any(|p| p.0 == "credential-store"),
        "{problems:?}"
    );
    assert_eq!(std::fs::read(&vault_file).unwrap(), before);
    keyless.shutdown().await;
}

#[cfg(target_os = "linux")]
/// Every value in the vault at `file`, opened with the key the rig's host kept in its config
/// folder: what a restart of the host would read.
async fn open_the_vault(rig: &Rig, file: &std::path::Path) -> Vec<String> {
    let keys = puddle_secrets::VaultKeys::new(
        &rig.dir.path().join("config"),
        file,
        puddle_secrets::ToolPaths::default(),
    );
    let found = keys.find_or_make().await.unwrap();
    let vault = puddle_secrets::FileVault::open(file, found.key).unwrap();
    vault
        .ids()
        .unwrap()
        .iter()
        .filter_map(|id| {
            vault
                .get(&puddle_secrets::StoredId::new(id.as_str()).unwrap())
                .unwrap()
        })
        .map(|secret| secret.expose().to_owned())
        .collect()
}
