// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a create tells the card while the image downloads.

use puddle_compute::{PullPhase, PullProgress};

use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn a_create_that_downloads_its_image_reports_the_bytes_and_then_the_unpack() {
    let rig = Rig::named_ids();
    let mib = 1024 * 1024;
    rig.runtime.script_pull(vec![
        PullProgress {
            phase: PullPhase::Downloading,
            done: 0,
            total: Some(100 * mib),
        },
        PullProgress {
            phase: PullPhase::Downloading,
            done: 40 * mib,
            total: Some(100 * mib),
        },
        PullProgress {
            phase: PullPhase::Downloading,
            done: 100 * mib,
            total: Some(100 * mib),
        },
        PullProgress {
            phase: PullPhase::Unpacking,
            done: 0,
            total: None,
        },
    ]);
    let host = rig.start().await;
    let api = api(&host);
    let mut events = api.events().await;
    create(&api, &mut events, "acme").await;

    let counts: Vec<(String, Option<u64>, Option<u64>)> = events
        .seen
        .iter()
        .filter(|e| e["type"] == "workspace_progress" && !e["bytes_done"].is_null())
        .map(|e| {
            (
                e["step"].as_str().unwrap().to_owned(),
                e["bytes_done"].as_u64(),
                e["bytes_total"].as_u64(),
            )
        })
        .collect();
    assert_eq!(
        counts,
        [
            ("pulling_image".to_owned(), Some(0), Some(100 * mib)),
            ("pulling_image".to_owned(), Some(40 * mib), Some(100 * mib)),
            ("pulling_image".to_owned(), Some(100 * mib), Some(100 * mib)),
            ("unpacking_image".to_owned(), Some(0), None),
        ]
    );
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_does_not_announce_an_image_pull() {
    let rig = Rig::named_ids();
    let host = rig.start().await;
    let api = api(&host);
    let mut events = api.events().await;
    create(&api, &mut events, "acme").await;
    stop_and_wait(&api, &mut events, "acme").await;
    rig.runtime.script_pull(vec![PullProgress {
        phase: PullPhase::Downloading,
        done: 1,
        total: Some(2),
    }]);
    let before = events.seen.len();
    api.post("/api/workspaces/acme/start", "").await;
    events.until(ended("acme"), Duration::from_secs(20)).await;
    assert!(
        events.seen[before..]
            .iter()
            .all(|e| e["step"] != "pulling_image" && e["step"] != "unpacking_image"),
        "{:?}",
        &events.seen[before..]
    );
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_default_image_is_described_from_its_labels_once_the_host_has_read_them() {
    let rig = Rig::named_ids();
    rig.runtime.add_image(
        &ImageRef::new(puddle_services::workspaces::DEFAULT_IMAGE).unwrap(),
        ImageConfig {
            labels: [
                ("dev.containers.id", "base-debian"),
                ("dev.containers.variant", "trixie"),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect(),
            ..ImageConfig::default()
        },
    );
    let host = rig.start().await;
    let api = api(&host);
    // The first ask starts the download and does not wait for it.
    let first = api.get("/api/workspaces/default-image").await.json();
    assert_eq!(first["image"], puddle_services::workspaces::DEFAULT_IMAGE);
    eventually("the labels are read", APPLY, || {
        host.workspaces().default_image_description().as_deref()
            == Some("Debian trixie dev container")
    })
    .await;
    let line = api.get("/api/workspaces/default-image").await.json();
    assert_eq!(line["description"], "Debian trixie dev container");
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_download_of_the_default_image_leaves_no_description_and_the_next_ask_tries_again()
{
    let rig = Rig::named_ids();
    rig.runtime.add_image(
        &ImageRef::new(puddle_services::workspaces::DEFAULT_IMAGE).unwrap(),
        ImageConfig {
            labels: [("dev.containers.id", "base-debian")]
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect(),
            ..ImageConfig::default()
        },
    );
    rig.runtime.inject(
        Op::PullImage,
        Fault::once(puddle_compute::ComputeError::ImagePull {
            image: puddle_services::workspaces::DEFAULT_IMAGE.into(),
            reason: "offline".into(),
        }),
    );
    let host = rig.start().await;
    let api = api(&host);
    let first = api.get("/api/workspaces/default-image").await.json();
    assert_eq!(first["image"], puddle_services::workspaces::DEFAULT_IMAGE);
    // The failed download is tried again by a later ask, which this loop makes until it reads.
    eventually("the retry reads the labels", APPLY, || {
        host.workspaces().default_image_description().is_some()
    })
    .await;
    let pulls = rig
        .runtime
        .calls()
        .iter()
        .filter(|c| {
            c.op == Op::PullImage
                && c.target.as_deref() == Some(puddle_services::workspaces::DEFAULT_IMAGE)
        })
        .count();
    assert_eq!(pulls, 2, "one failed download and the retry");
    host.shutdown().await;
}

fn mib(n: u64) -> u64 {
    n * 1024 * 1024
}

fn download_of(api_reply: &support::Reply) -> (String, Option<u64>, Option<u64>) {
    let body = api_reply.json();
    (
        body["state"].as_str().unwrap().to_owned(),
        body["bytes_done"].as_u64(),
        body["bytes_total"].as_u64(),
    )
}

fn scripted_download(rig: &Rig) {
    rig.runtime.script_pull(vec![
        PullProgress {
            phase: PullPhase::Downloading,
            done: 0,
            total: Some(mib(100)),
        },
        PullProgress {
            phase: PullPhase::Downloading,
            done: mib(60),
            total: Some(mib(100)),
        },
    ]);
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_downloads_until_the_download_is_asked_for() {
    let rig = Rig::named_ids();
    scripted_download(&rig);
    let host = rig.start().await;
    let api = api(&host);
    assert_eq!(download_of(&api.get("/api/image-download").await).0, "idle");
    let default_pulls = || {
        rig.runtime
            .calls()
            .iter()
            .filter(|c| c.op == Op::PullImage)
            .count()
    };
    assert_eq!(default_pulls(), 0);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_started_download_reports_its_bytes_and_ends_ready_and_a_later_create_shows_no_pull() {
    let rig = Rig::named_ids();
    scripted_download(&rig);
    let host = rig.start().await;
    let api = api(&host);
    let mut events = api.events().await;
    let started = api.post("/api/image-download", "").await;
    assert_eq!(started.status, 200, "{}", started.body);
    events
        .until(
            |e| e["type"] == "image_download_changed" && e["download"]["state"] == "ready",
            Duration::from_secs(20),
        )
        .await;
    let counts: Vec<(Option<u64>, Option<u64>)> = events
        .seen
        .iter()
        .filter(|e| {
            e["type"] == "image_download_changed" && e["download"]["state"] == "downloading"
        })
        .map(|e| {
            (
                e["download"]["bytes_done"].as_u64(),
                e["download"]["bytes_total"].as_u64(),
            )
        })
        .collect();
    assert_eq!(
        counts,
        [
            (Some(0), None),
            (Some(0), Some(mib(100))),
            (Some(mib(60)), Some(mib(100)))
        ]
    );
    assert_eq!(
        download_of(&api.get("/api/image-download").await).0,
        "ready"
    );

    let before = events.seen.len();
    create(&api, &mut events, "acme").await;
    assert!(
        events.seen[before..]
            .iter()
            .all(|e| e["step"] != "pulling_image" && e["step"] != "unpacking_image"),
        "{:?}",
        &events.seen[before..]
    );
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_create_while_the_download_runs_joins_it_and_shows_its_bytes() {
    let rig = Rig::named_ids();
    scripted_download(&rig);
    let mut held = rig.runtime.hold_next_call(Op::PullImage);
    let host = rig.start().await;
    let api = api(&host);
    let mut events = api.events().await;
    api.post("/api/image-download", "").await;
    held.wait_reached().await;

    let made = api.post("/api/workspaces", &new_workspace("acme")).await;
    assert_eq!(made.status, 202, "{}", made.body);
    events
        .until(
            |e| e["type"] == "workspace_progress" && e["bytes_done"] == mib(60),
            Duration::from_secs(20),
        )
        .await;
    drop(held);
    let end = events.until(ended("acme"), Duration::from_secs(20)).await;
    assert_eq!(end["step"], "done", "{end}");
    let pulls = rig
        .runtime
        .calls()
        .iter()
        .filter(|c| c.op == Op::PullImage)
        .count();
    assert_eq!(
        pulls, 2,
        "the download's pull, then the create's own cached lookup"
    );
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_create_that_joins_the_download_while_it_unpacks_shows_the_unpack_and_a_second_start_joins_too()
 {
    let rig = Rig::named_ids();
    rig.runtime.script_pull(vec![
        PullProgress {
            phase: PullPhase::Downloading,
            done: mib(100),
            total: Some(mib(100)),
        },
        PullProgress {
            phase: PullPhase::Unpacking,
            done: 0,
            total: None,
        },
    ]);
    let mut held = rig.runtime.hold_next_call(Op::PullImage);
    let host = rig.start().await;
    let api = api(&host);
    let mut events = api.events().await;
    api.post("/api/image-download", "").await;
    held.wait_reached().await;
    events
        .until(
            |e| e["type"] == "image_download_changed" && e["download"]["state"] == "unpacking",
            Duration::from_secs(20),
        )
        .await;

    let again = api.post("/api/image-download", "").await;
    assert_eq!(again.status, 200, "{}", again.body);
    assert_eq!(
        download_of(&again).0,
        "unpacking",
        "a second start joins the first"
    );

    let made = api.post("/api/workspaces", &new_workspace("acme")).await;
    assert_eq!(made.status, 202, "{}", made.body);
    events
        .until(
            |e| e["type"] == "workspace_progress" && e["step"] == "unpacking_image",
            Duration::from_secs(20),
        )
        .await;
    drop(held);
    let end = events.until(ended("acme"), Duration::from_secs(20)).await;
    assert_eq!(end["step"], "done", "{end}");
    let pulls = rig
        .runtime
        .calls()
        .iter()
        .filter(|c| c.op == Op::PullImage)
        .count();
    assert_eq!(
        pulls, 2,
        "one download for both starts, then the create's own cached lookup"
    );
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_download_goes_idle_and_a_new_start_runs_it_again() {
    let rig = Rig::named_ids();
    scripted_download(&rig);
    let mut held = rig.runtime.hold_next_call(Op::PullImage);
    let host = rig.start().await;
    let api = api(&host);
    let mut events = api.events().await;
    api.post("/api/image-download", "").await;
    held.wait_reached().await;
    assert_eq!(
        download_of(&api.get("/api/image-download").await),
        ("downloading".to_owned(), Some(mib(60)), Some(mib(100)))
    );
    let cancelled = api.delete("/api/image-download", None).await;
    assert_eq!(cancelled.status, 200, "{}", cancelled.body);
    events
        .until(
            |e| e["type"] == "image_download_changed" && e["download"]["state"] == "idle",
            Duration::from_secs(20),
        )
        .await;
    assert_eq!(download_of(&api.get("/api/image-download").await).0, "idle");

    api.post("/api/image-download", "").await;
    events
        .until(
            |e| e["type"] == "image_download_changed" && e["download"]["state"] == "ready",
            Duration::from_secs(20),
        )
        .await;
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_download_says_why_and_a_new_start_tries_again() {
    let rig = Rig::named_ids();
    rig.runtime.inject(
        Op::PullImage,
        Fault::once(puddle_compute::ComputeError::ImagePull {
            image: puddle_services::workspaces::DEFAULT_IMAGE.into(),
            reason: "offline".into(),
        }),
    );
    let host = rig.start().await;
    let api = api(&host);
    let mut events = api.events().await;
    api.post("/api/image-download", "").await;
    let failed = events
        .until(
            |e| e["type"] == "image_download_changed" && e["download"]["state"] == "failed",
            Duration::from_secs(20),
        )
        .await;
    assert!(
        failed["download"]["reason"]
            .as_str()
            .unwrap()
            .contains("offline")
    );
    api.post("/api/image-download", "").await;
    events
        .until(
            |e| e["type"] == "image_download_changed" && e["download"]["state"] == "ready",
            Duration::from_secs(20),
        )
        .await;
    host.shutdown().await;
}
