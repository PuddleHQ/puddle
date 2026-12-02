// SPDX-License-Identifier: AGPL-3.0-or-later
//! Leak guards for the secret stores: three random canaries (an environment secret, a pasted login
//! token and a proxy password) go through every path that handles a secret, with logging at
//! trace, and none may appear in a log line, an event, an API answer, a backup or any file of the
//! data and config folders, the vault file included.

use super::*;

use puddle_secrets::StoreKind;

#[cfg(target_os = "linux")]
/// Everything under `dir` that holds `needle` as is, in base64 (at any alignment) or inside a
/// gzip stream (itself searched the same way), as the files' relative paths.
pub(super) fn files_holding(dir: &std::path::Path, needle: &str) -> Vec<String> {
    let forms = needle_forms(needle);
    let mut found = Vec::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else if std::fs::read(&path).is_ok_and(|bytes| holds(&bytes, &forms)) {
                found.push(path.strip_prefix(dir).unwrap().display().to_string());
            }
        }
    }
    found
}

#[cfg(target_os = "linux")]
/// The needle and the part of its base64 text that does not depend on the bytes around it, for
/// each of the three alignments the needle can have inside an encoded stream.
fn needle_forms(needle: &str) -> Vec<Vec<u8>> {
    use base64::Engine as _;
    let engine = base64::engine::general_purpose::STANDARD_NO_PAD;
    let mut forms = vec![needle.as_bytes().to_vec()];
    for (shift, lead) in [(0_usize, 0_usize), (1, 2), (2, 3)] {
        let mut padded = vec![0_u8; shift];
        padded.extend_from_slice(needle.as_bytes());
        let text = engine.encode(&padded);
        let end = text.len() - usize::from(padded.len() % 3 != 0);
        forms.push(text.as_bytes()[lead..end].to_vec());
    }
    forms
}

#[cfg(target_os = "linux")]
fn holds(bytes: &[u8], forms: &[Vec<u8>]) -> bool {
    use std::io::Read as _;
    if forms
        .iter()
        .any(|form| bytes.windows(form.len()).any(|w| w == form.as_slice()))
    {
        return true;
    }
    let mut inflated = Vec::new();
    bytes.starts_with(&[0x1f, 0x8b])
        && flate2::read::GzDecoder::new(bytes)
            .read_to_end(&mut inflated)
            .is_ok()
        && holds(&inflated, forms)
}

#[cfg(target_os = "linux")]
#[test]
fn the_file_search_sees_a_secret_in_base64_and_in_gzip() {
    use base64::Engine as _;
    use std::io::Write as _;
    let dir = tempfile::tempdir().unwrap();
    let needle = random_canary();
    for shift in 0..3 {
        let bytes = [
            vec![b'x'; shift],
            needle.as_bytes().to_vec(),
            b"tail".to_vec(),
        ]
        .concat();
        std::fs::write(
            dir.path().join(format!("b64-{shift}")),
            base64::engine::general_purpose::STANDARD.encode(&bytes),
        )
        .unwrap();
    }
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(needle.as_bytes()).unwrap();
    std::fs::write(dir.path().join("packed.gz"), gz.finish().unwrap()).unwrap();
    std::fs::write(dir.path().join("clean"), random_canary()).unwrap();
    let mut found = files_holding(dir.path(), &needle);
    found.sort();
    assert_eq!(found, ["b64-0", "b64-1", "b64-2", "packed.gz"]);
}

/// 32 random hex digits, built at run time so no literal secret sits in the source.
fn random_canary() -> String {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).unwrap();
    let mut hex = String::new();
    for byte in bytes {
        write!(hex, "{byte:02x}").unwrap();
    }
    hex
}

/// The folder at `dest` and the archive the API streams, both as the names and bytes of what a
/// backup holds.
fn backup_names(dest: &std::path::Path) -> Vec<String> {
    let mut names = Vec::new();
    let mut folders = vec![dest.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).unwrap().flatten() {
            if entry.path().is_dir() {
                folders.push(entry.path());
            } else {
                names.push(
                    entry
                        .path()
                        .strip_prefix(dest)
                        .unwrap()
                        .display()
                        .to_string(),
                );
            }
        }
    }
    names.sort();
    names
}

/// The names in the archive the API streams, unpacked under the rig's folder so the file search
/// covers every member too.
fn unpacked_archive(rig: &Rig, paths: &HostPaths) -> Vec<String> {
    let archive = puddle_host::backup_archive(paths).unwrap();
    let unpacked = rig.dir.path().join("unpacked");
    tar::Archive::new(flate2::read::GzDecoder::new(archive.file))
        .unpack(&unpacked)
        .unwrap();
    let members = backup_names(&unpacked);
    assert!(!members.is_empty(), "the archive holds nothing");
    members
}

/// `puddle secrets migrate --to <to>`; the command blocks, so it runs off the async threads.
async fn migrate(
    paths: &HostPaths,
    setup: &puddle_host::SecretSetup,
    to: StoreKind,
) -> puddle_host::MigrateOutcome {
    let (paths, setup) = (paths.clone(), setup.clone());
    tokio::task::spawn_blocking(move || puddle_host::vault_migrate(&paths, &setup, to).unwrap())
        .await
        .unwrap()
}

/// Checks that the store holds every canary: the positive control, so the greps look at a store
/// that held them.
fn assert_held(store: &MemoryStore, canaries: &[&String]) {
    let held: Vec<String> = store
        .ids()
        .iter()
        .filter_map(|id| {
            store
                .get(&puddle_secrets::StoredId::new(id.as_str()).unwrap())
                .unwrap()
        })
        .map(|secret| secret.expose().to_owned())
        .collect();
    for canary in canaries {
        assert!(
            held.iter().any(|value| value.contains(canary.as_str())),
            "{canary} did not reach the operating system's store"
        );
    }
}

/// `puddle doctor --no-boot` on this rig's data folder.
fn doctor_report(rig: &Rig, data: &std::path::Path) -> puddle_doctor::Report {
    let probe = puddle_doctor::SystemProbe::new(
        rig.dir.path().join("runtime"),
        RuntimeVersion::built_for(),
        puddle_runtime::DevOverride::from_env(),
    )
    .with_data_dir(data)
    .with_sealed_key_search(rig.dir.path().join("config"), "")
    .with_az_search_path(Some(std::ffi::OsString::new()));
    puddle_doctor::diagnose(
        &probe,
        &puddle_doctor::Options {
            boot: false,
            ..puddle_doctor::Options::default()
        },
        puddle_types::VERSION,
    )
}

/// Text of what the API answers for every read that could mention a secret.
async fn api_answers(api: &Api) -> String {
    let mut text = String::new();
    for path in [
        "/api/problems",
        "/api/env",
        "/api/workspaces",
        "/api/workspaces/acme/env",
        "/api/identities",
        "/api/credentials",
        "/api/rules",
        "/api/audit",
        "/api/network-health",
        "/api/settings",
        "/api/workspaces/acme",
        // A read that fails: an error text could quote what the call carried.
        "/api/workspaces/missing",
    ] {
        let reply = api.get(path).await;
        writeln!(text, "{path} {}\n{}", reply.status, reply.body).unwrap();
    }
    text
}

/// The positive control of `guest_has`: a canary that only a command's argument carries (the
/// address of a clone) is found, so the guard looks at what the guest commands were given and not
/// only at the names of the commands.
#[tokio::test(flavor = "multi_thread")]
async fn the_guest_leak_guard_finds_a_canary_in_a_command_argument() {
    let canary = random_canary();
    let rig = Rig::named_ids();
    let host = rig.start().await;
    let api = api(&host);
    let mut events = api.events().await;
    let body = json!({
        "name": "acme",
        "repositories": [{"url": format!("https://example.org/{canary}/api.git")}],
    })
    .to_string();
    let reply = api.post("/api/workspaces", &body).await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    events.until(ended("acme"), Duration::from_secs(20)).await;
    assert!(
        guest_has(&rig, &canary),
        "the canary in a clone's address is not seen by the guard"
    );
    assert!(
        !guest_has(&rig, &random_canary()),
        "an unplanted canary is found"
    );
    host.shutdown().await;
}

#[expect(
    clippy::too_many_lines,
    reason = "one story through every path a secret takes, read top to bottom"
)]
#[tokio::test(flavor = "multi_thread")]
async fn no_secret_reaches_a_log_an_event_an_answer_a_backup_or_a_file_in_the_clear() {
    let logs = support::capture_logs();
    let env_secret = random_canary();
    let login_token = random_canary();
    let proxy_password = random_canary();
    let canaries = [&env_secret, &login_token, &proxy_password];
    let proxy = puddle_upstream::ProxyAddr::new("proxy.corp", 8080);
    let rig = Rig::named_ids();
    rig.file_vault.store(true, Ordering::SeqCst);
    let data = rig.dir.path().join("data");
    let mut seen = String::new();

    // A headless start: the three values go in, a workspace starts and stops with them.
    let host = rig.start().await;
    proxy_sign_ins_loaded(&host, 0).await;
    let first = api(&host);
    let mut events = first.events().await;
    put_env(
        &first,
        "/api/env/GLOBAL_TOKEN",
        secret_body(Some(&env_secret), &["api.example.org"]),
    )
    .await;
    add_github_identity(&first, &login_token).await;
    // The proxy password goes in through the API, and the API's own answers to that write and to
    // a write that fails are read like every other answer.
    let signed_in = first
        .put(
            "/api/proxy-sign-ins",
            &json!({"proxy": proxy.to_string(), "user": "svc", "password": proxy_password})
                .to_string(),
        )
        .await;
    assert_eq!(signed_in.status, 200, "{}", signed_in.body);
    let refused = first
        .put(
            "/api/env/BAD NAME",
            &secret_body(Some(&env_secret), &["api.example.org"]).to_string(),
        )
        .await;
    assert!(refused.status >= 400, "{}", refused.body);
    writeln!(
        seen,
        "{}\n{}\n{}\n{}",
        signed_in.status, signed_in.body, refused.status, refused.body
    )
    .unwrap();
    create(&first, &mut events, "acme").await;
    first.post("/api/workspaces/acme/stop", "").await;
    events.until(ended("acme"), Duration::from_secs(20)).await;
    first.post("/api/workspaces/acme/start", "").await;
    events.until(ended("acme"), Duration::from_secs(20)).await;
    seen.push_str(&api_answers(&first).await);
    seen.push_str(&serde_json::to_string(&events.seen).unwrap());
    host.shutdown().await;
    drop(host);

    // The same values move to the operating system's store and back, as `puddle secrets migrate`
    // does with the host stopped.
    let os = Arc::new(MemoryStore::new());
    let mut options = hermetic_options();
    options.secret_setup.key_home = Some(rig.dir.path().join("config"));
    options.secret_setup.tools = Some(puddle_secrets::ToolPaths::default());
    options.secret_setup.os_store = Some(os.clone());
    let setup = options.secret_setup;
    let paths = HostPaths::new(data.clone());
    let to_os = migrate(&paths, &setup, StoreKind::Os).await;
    write!(seen, "{to_os:?}").unwrap();
    // The positive control: the values did move, so the greps below look at a store that held them.
    assert_held(&os, &canaries);
    assert_eq!(
        files_holding(rig.dir.path(), &env_secret),
        Vec::<String>::new()
    );
    let to_file = migrate(&paths, &setup, StoreKind::File).await;
    write!(seen, "{to_file:?}").unwrap();
    let (status_paths, status_setup) = (paths.clone(), setup.clone());
    let status = tokio::task::spawn_blocking(move || {
        puddle_host::vault_status(&status_paths, &status_setup).unwrap()
    })
    .await
    .unwrap();
    write!(seen, "{status:?}").unwrap();

    // A restart (the start-up sweep reads every id), as a recorded install does it.
    rig.without_headless_flag.store(true, Ordering::SeqCst);
    let again = rig.start().await;
    proxy_sign_ins_loaded(&again, 1).await;
    let second = api(&again);
    let mut second_events = second.events().await;
    seen.push_str(&api_answers(&second).await);
    assert!(problems_of(&second).await.is_empty());
    // An operation of the second host, whose events are read up to its end, and one that fails.
    second.post("/api/workspaces/acme/start", "").await;
    second_events
        .until(ended("acme"), Duration::from_secs(20))
        .await;
    let failed = second.post("/api/workspaces/missing/start", "").await;
    assert!(failed.status >= 400, "{}", failed.body);
    write!(seen, "{}", failed.body).unwrap();
    seen.push_str(&serde_json::to_string(&second_events.seen).unwrap());
    again.shutdown().await;
    drop(again);

    // A backup, as a folder and as the archive the API streams.
    let dest = rig.dir.path().join("backup");
    puddle_host::backup(&paths, &dest).unwrap();
    let names = backup_names(&dest);
    assert!(
        names
            .iter()
            .all(|n| !n.contains("secrets") && !n.contains("vault") && !n.contains("store.json")),
        "{names:?}"
    );
    assert_eq!(
        unpacked_archive(&rig, &paths),
        names,
        "the archive and the folder backup differ"
    );

    // The doctor, as text and as JSON.
    let report = doctor_report(&rig, &data);
    seen.push_str(&report.to_text());
    seen.push_str(&report.to_json());
    assert!(
        report.to_text().contains("file vault"),
        "the doctor looked at the vault: {}",
        report.to_text()
    );

    // Nothing holds a canary in the clear.
    let logged = String::from_utf8_lossy(&logs.lock().unwrap()).into_owned();
    for canary in canaries {
        let canary = canary.as_str();
        assert!(!logged.contains(canary), "{canary} is in a log line");
        assert!(
            !seen.contains(canary),
            "{canary} is in an event, an answer, a report or an outcome"
        );
        assert!(!guest_has(&rig, canary), "{canary} reached the guest");
        assert_eq!(
            files_holding(rig.dir.path(), canary),
            Vec::<String>::new(),
            "{canary} is in a file (the vault holds it encrypted)"
        );
    }
    assert!(puddle_secrets::vault_path(&data).is_file());
}
