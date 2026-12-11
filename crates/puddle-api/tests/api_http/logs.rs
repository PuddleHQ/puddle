// SPDX-License-Identifier: AGPL-3.0-or-later
//! `POST /api/logs/bundle` over real HTTP: the download's headers, and the notice after a crash.

use puddle_api::ApiConfig;
use serde_json::json;

use crate::common::{start, start_with};

#[tokio::test]
async fn a_log_bundle_is_one_named_download_that_is_never_cached() {
    let api = start().await;
    let reply = api.send("POST", "/api/logs/bundle", None).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(reply.header("content-type"), Some("application/gzip"));
    assert_eq!(
        reply.header("content-disposition"),
        // The test clock starts at 2023-11-14T22:13:20Z, 1_700_000_000 seconds after 1970.
        Some("attachment; filename=\"puddle-logs-1700000000.tar.gz\"")
    );
    assert_eq!(reply.header("cache-control"), Some("no-store"));
    let get = api.get("/api/logs/bundle").await;
    assert_ne!(get.status, 200, "a GET must not start a bundle");
    api.running.shutdown().await;
}

fn with_data(data: &std::path::Path) -> ApiConfig {
    let mut config = ApiConfig::default();
    config.data_folder = Some(data.to_path_buf());
    config
}

#[tokio::test]
async fn the_crash_notice_shows_once_and_a_dismiss_silences_it() {
    let data = tempfile::tempdir().unwrap();
    let api = start_with(with_data(data.path())).await;
    assert_eq!(
        api.get("/api/crash-notice").await.json(),
        json!({ "notice": null })
    );

    let folder = data.path().join("crashes");
    std::fs::create_dir_all(&folder).unwrap();
    // A process id that is not the test's own: the launch after a crash.
    let pid = std::process::id() + 1;
    std::fs::write(
        folder.join(format!("crash-{:017}-{pid}.txt", 1_700_000_000_123_u64)),
        "boom",
    )
    .unwrap();
    let shown = api.get("/api/crash-notice").await;
    assert_eq!(shown.status, 200, "{}", shown.body);
    let expected =
        json!({ "notice": { "kind": "crash", "at_ms": 1_700_000_000_123_u64, "detail": null } });
    assert_eq!(shown.json(), expected);
    assert_eq!(
        api.get("/api/crash-notice").await.json(),
        expected,
        "reading does not dismiss"
    );

    let dismissed = api
        .send(
            "POST",
            "/api/crash-notice/dismiss",
            Some(&json!({ "at_ms": 1_700_000_000_123_u64 })),
        )
        .await;
    assert_eq!(dismissed.status, 204, "{}", dismissed.body);
    assert_eq!(
        api.get("/api/crash-notice").await.json(),
        json!({ "notice": null })
    );

    std::fs::write(
        data.path().join("startup-error.txt"),
        "reason:   no disk space\nmore\n",
    )
    .unwrap();
    let again = api.get("/api/crash-notice").await.json();
    assert_eq!(again["notice"]["kind"], "startup_error");
    assert_eq!(again["notice"]["detail"], "no disk space");
    api.running.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_dismiss_that_cannot_write_its_record_says_unavailable() {
    let data = tempfile::tempdir().unwrap();
    // The crash folder's name is taken by a file, so the record has nowhere to go.
    std::fs::write(data.path().join("crashes"), "in the way").unwrap();
    let api = start_with(with_data(data.path())).await;
    let reply = api
        .send(
            "POST",
            "/api/crash-notice/dismiss",
            Some(&json!({ "at_ms": 1_700_000_000_123_u64 })),
        )
        .await;
    assert_eq!(reply.status, 503, "{}", reply.body);
    assert_eq!(
        reply.json(),
        json!({
            "error": "unavailable",
            "message": "File exists (os error 17)",
            "field": null,
            "row": null
        })
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_dismiss_without_a_data_folder_has_nothing_to_record_and_succeeds() {
    let api = start().await;
    let reply = api
        .send(
            "POST",
            "/api/crash-notice/dismiss",
            Some(&json!({ "at_ms": 1_700_000_000_123_u64 })),
        )
        .await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    api.running.shutdown().await;
}
