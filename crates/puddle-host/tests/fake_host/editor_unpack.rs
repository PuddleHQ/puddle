// SPDX-License-Identifier: AGPL-3.0-or-later
//! A release that ships as one archive is unpacked in the background; a start that needs the
//! editor's folder says so while it waits.

use super::*;
use sha2::Digest as _;

/// A release folder whose archive is a named pipe: the unpack blocks opening it until the test
/// writes the archive, so "the editor is being prepared" holds for as long as the test wants.
/// Returns the release folder, the pipe and the archive's bytes to write into it.
fn piped_release(rig: &Rig) -> (PathBuf, PathBuf, Vec<u8>) {
    let dir = rig.dir.path().join("archived-release");
    std::fs::create_dir_all(&dir).unwrap();
    let mut tar = tar::Builder::new(zstd::stream::write::Encoder::new(Vec::new(), 1).unwrap());
    let mut header = tar::Header::new_gnu();
    header.set_size(10);
    header.set_mode(0o755);
    header.set_cksum();
    tar.append_data(&mut header, "code-server", &b"#!/bin/sh\n"[..])
        .unwrap();
    let bytes = tar.into_inner().unwrap().finish().unwrap();
    let pipe = dir.join("code-server.tar.zst");
    let made = std::process::Command::new("mkfifo")
        .arg(&pipe)
        .status()
        .unwrap();
    assert!(made.success());
    let manifest = json!({"version": "9.9.9", "archive": {
        "file": "code-server.tar.zst",
        "sha256": puddle_types::hex_lower(&sha2::Sha256::digest(&bytes)),
        "files": 1,
        "bytes": 10,
    }});
    std::fs::write(dir.join("code-server.json"), manifest.to_string()).unwrap();
    (dir, pipe, bytes)
}

fn preparing_editor(workspace: &str) -> impl Fn(&serde_json::Value) -> bool + use<> {
    let workspace = workspace.to_owned();
    move |e| {
        e["type"] == "workspace_progress"
            && e["workspace"] == workspace.as_str()
            && e["step"] == "preparing_editor"
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_workspace_says_it_is_preparing_the_editor_while_the_archive_unpacks() {
    let rig = Rig::named_ids();
    let (release, pipe, bytes) = piped_release(&rig);
    let mut config = rig.config();
    config.guest.code_server = Some(release);
    let host = rig.start_with(config).await;
    let api = api(&host);
    let mut events = api.events().await;
    let reply = api.post("/api/workspaces", &new_workspace("acme")).await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    events
        .until(preparing_editor("acme"), Duration::from_secs(20))
        .await;
    std::fs::write(&pipe, bytes).unwrap();
    let end = events.until(ended("acme"), Duration::from_secs(20)).await;
    assert_eq!(end["step"], "done", "{end}");
    let steps = events.steps("acme");
    assert!(
        steps
            .windows(2)
            .any(|w| w == ["starting", "preparing_editor"]),
        "{steps:?}"
    );
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_of_a_stopped_workspace_waits_for_the_unpack_and_says_so() {
    let rig = Rig::named_ids();
    let host = rig.start().await;
    let api = api(&host);
    let mut events = api.events().await;
    create(&api, &mut events, "acme").await;
    api.post("/api/workspaces/acme/stop", "").await;
    events.until(ended("acme"), Duration::from_secs(20)).await;
    host.shutdown().await;
    drop(host);

    let (release, pipe, bytes) = piped_release(&rig);
    let mut config = rig.config();
    config.guest.code_server = Some(release);
    let host = rig.start_with(config).await;
    let api = super::api(&host);
    let mut events = api.events().await;
    let reply = api.post("/api/workspaces/acme/start", "").await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    events
        .until(preparing_editor("acme"), Duration::from_secs(20))
        .await;
    std::fs::write(&pipe, bytes).unwrap();
    let end = events.until(ended("acme"), Duration::from_secs(20)).await;
    assert_eq!(end["step"], "done", "{end}");
    let steps = events.steps("acme");
    assert!(steps.contains(&"preparing_editor".to_owned()), "{steps:?}");
    host.shutdown().await;
}
