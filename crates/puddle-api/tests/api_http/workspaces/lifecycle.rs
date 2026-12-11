// SPDX-License-Identifier: AGPL-3.0-or-later
//! Start, stop, reclaim, root disk, delete.

use super::*;

#[tokio::test]
async fn start_and_stop_walk_the_states_and_report_them() {
    let api = start().await;
    created(&api, "web").await;
    let mut stream = Stream::open(&api, "?workspace=web").await;

    api.workspaces.hold();
    let started = post(&api, "/api/workspaces/web/start").await;
    assert_eq!(started.status, 202, "{}", started.body);
    assert_eq!(started.json()["status"], "starting");
    assert_eq!(started.json()["busy"], "starting");
    // Busy: a second request is refused, whatever it is.
    for path in ["start", "stop", "reclaim", "reset-root-disk"] {
        let busy = post(&api, &format!("/api/workspaces/web/{path}")).await;
        assert_eq!(busy.status, 409, "{path}");
        assert!(busy.json()["message"].as_str().unwrap().contains("busy"));
    }
    let busy = api
        .send(
            "POST",
            "/api/workspaces/web/grow-root-disk",
            Some(&json!({"size_mib": 99999})),
        )
        .await;
    assert_eq!(busy.status, 409, "{}", busy.body);
    api.workspaces.release();
    api.workspaces.idle().await;
    assert_eq!(
        api.get("/api/workspaces/web").await.json()["status"],
        "running"
    );
    assert_eq!(post(&api, "/api/workspaces/web/start").await.status, 409);

    let stopped = post(&api, "/api/workspaces/web/stop").await;
    assert_eq!(stopped.status, 202);
    assert_eq!(stopped.json()["status"], "draining");
    api.workspaces.idle().await;
    assert_eq!(
        api.get("/api/workspaces/web").await.json()["status"],
        "stopped"
    );
    assert_eq!(post(&api, "/api/workspaces/web/stop").await.status, 409);

    stream
        .read_until(|b| b.matches("\"step\":\"done\"").count() >= 2)
        .await;
    let statuses: Vec<String> = stream
        .data()
        .iter()
        .filter(|e| e["type"] == "status_changed")
        .map(|e| e["status"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(statuses, ["starting", "running", "draining", "stopped"]);
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_failed_start_ends_crashed_and_can_be_started_again() {
    let api = start().await;
    created(&api, "web").await;
    api.workspaces
        .fail_next(Operation::Starting, "the VM did not boot");
    post(&api, "/api/workspaces/web/start").await;
    api.workspaces.idle().await;
    assert_eq!(
        api.get("/api/workspaces/web").await.json()["status"],
        "crashed"
    );
    assert_eq!(post(&api, "/api/workspaces/web/start").await.status, 202);
    api.workspaces.idle().await;
    assert_eq!(
        api.get("/api/workspaces/web").await.json()["status"],
        "running"
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn reclaim_shrinks_what_the_disk_holds() {
    let api = start().await;
    let mut record = WorkspaceRecord::new(
        WorkspaceId::new("web").unwrap(),
        UserId::OWNER,
        DisplayName::parse("web").unwrap(),
        Vec::new(),
    );
    record.status = WorkspaceStatus::Stopped;
    record.disk_used_mib = Some(1000);
    api.own(record.id.as_str());
    api.workspaces.seed(record, Unsaved::default());
    let reply = post(&api, "/api/workspaces/web/reclaim").await;
    assert_eq!(reply.status, 202);
    assert_eq!(reply.json()["busy"], "reclaiming");
    api.workspaces.idle().await;
    let ws = api.get("/api/workspaces/web").await.json();
    assert_eq!(ws["disk_used_mib"], 500);
    assert_eq!(ws["busy"], Value::Null);
    api.running.shutdown().await;
}

#[tokio::test]
async fn the_root_disk_figures_and_warnings_follow_the_threshold_and_a_reset_empties_it() {
    let api = start().await;
    let mut record = WorkspaceRecord::new(
        WorkspaceId::new("web").unwrap(),
        UserId::OWNER,
        DisplayName::parse("web").unwrap(),
        Vec::new(),
    );
    record.status = WorkspaceStatus::Running;
    record.root_disk_size_mib = Some(4096);
    record.root_disk_used_mib = Some(4000);
    record.root_disk_read_at = Some(1_700_000_000_000);
    api.own(record.id.as_str());
    api.workspaces.seed(record, Unsaved::default());
    let ws = api.get("/api/workspaces/web").await.json();
    assert_eq!(ws["root_disk_size_mib"], 4096);
    assert_eq!(ws["root_disk_used_mib"], 4000);
    assert_eq!(ws["root_disk_read_at"], 1_700_000_000_000_u64);
    assert_eq!(ws["disk_warnings"], json!(["root"]));

    // The threshold is the global setting; the list and the single answer both follow it.
    let put = api
        .send(
            "PUT",
            "/api/settings",
            Some(&json!({"ui": {"disk_warning_percent": 99}})),
        )
        .await;
    assert_eq!(put.status, 200, "{}", put.body);
    let list = api.get("/api/workspaces").await.json();
    assert_eq!(list["workspaces"][0]["disk_warnings"], json!([]));

    // A running workspace is not reset; a stopped one empties its root disk.
    let refused = post(&api, "/api/workspaces/web/reset-root-disk").await;
    assert_eq!(refused.status, 409, "{}", refused.body);
    post(&api, "/api/workspaces/web/stop").await;
    api.workspaces.idle().await;
    let reply = post(&api, "/api/workspaces/web/reset-root-disk").await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    assert_eq!(reply.json()["busy"], "resetting_root_disk");
    api.workspaces.idle().await;
    let ws = api.get("/api/workspaces/web").await.json();
    assert_eq!(ws["root_disk_used_mib"], 0);
    assert_eq!(ws["busy"], Value::Null);
    api.running.shutdown().await;
}

async fn grow(api: &Api, size: u64) -> Reply {
    api.send(
        "POST",
        "/api/workspaces/web/grow-root-disk",
        Some(&json!({"size_mib": size})),
    )
    .await
}

#[tokio::test]
async fn growing_the_root_disk_answers_202_and_a_size_that_is_not_bigger_is_422() {
    let api = start().await;
    let mut record = WorkspaceRecord::new(
        WorkspaceId::new("web").unwrap(),
        UserId::OWNER,
        DisplayName::parse("web").unwrap(),
        Vec::new(),
    );
    record.status = WorkspaceStatus::Running;
    record.root_disk_size_mib = Some(4096);
    api.own(record.id.as_str());
    api.workspaces.seed(record, Unsaved::default());
    let reply = grow(&api, 30000).await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    assert_eq!(reply.json()["busy"], "growing_root_disk");
    api.workspaces.idle().await;
    let ws = api.get("/api/workspaces/web").await.json();
    assert_eq!(ws["root_disk_size_mib"], 30000, "{ws}");
    assert_eq!(ws["busy"], Value::Null);
    for size in [30000, 100] {
        let refused = grow(&api, size).await;
        assert_eq!(refused.status, 422, "{}", refused.body);
        assert!(refused.body.contains("only grows"), "{}", refused.body);
    }
    let unknown = api
        .send(
            "POST",
            "/api/workspaces/web/grow-root-disk",
            Some(&json!({"size_mib": 40000, "extra": 1})),
        )
        .await;
    assert_eq!(unknown.status, 422, "{}", unknown.body);
    api.running.shutdown().await;
}

#[tokio::test]
async fn unknown_workspaces_are_404_on_every_route() {
    let api = start().await;
    for id in ["nope", "Not_An_Id"] {
        let base = format!("/api/workspaces/{id}");
        for (method, path, body) in [
            ("GET", base.clone(), None),
            ("POST", format!("{base}/start"), Some(json!({}))),
            ("POST", format!("{base}/stop"), Some(json!({}))),
            ("POST", format!("{base}/reclaim"), Some(json!({}))),
            ("POST", format!("{base}/reset-root-disk"), Some(json!({}))),
            (
                "POST",
                format!("{base}/grow-root-disk"),
                Some(json!({"size_mib": 20000})),
            ),
            ("GET", format!("{base}/delete-check"), None),
            ("DELETE", base.clone(), Some(json!({"confirm": true}))),
            (
                "POST",
                format!("{base}/attach"),
                Some(json!({"mode": "browser"})),
            ),
        ] {
            let reply = api.send(method, &path, body.as_ref()).await;
            assert_eq!(reply.status, 404, "{method} {path}: {}", reply.body);
            assert_eq!(reply.error(), "not_found");
        }
    }
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_workspace_with_no_volume_has_its_own_state_and_can_be_deleted() {
    let api = start().await;
    // Unsaved work the fake would list is ignored: with no volume there is nothing to look at.
    seed(&api, "web", WorkspaceStatus::VolumeMissing, dirty());
    assert_eq!(
        api.get("/api/workspaces/web").await.json()["status"],
        "volume_missing"
    );
    let check = api.get("/api/workspaces/web/delete-check").await.json();
    assert_eq!(check["volume_missing"], true);
    assert_eq!(check["clean"], true);
    assert_eq!(check["repos"], json!([]));

    let seen = json!({"confirm": true, "fingerprint": check["fingerprint"]});
    let accepted = api.send("DELETE", "/api/workspaces/web", Some(&seen)).await;
    assert_eq!(accepted.status, 202, "{}", accepted.body);
    api.workspaces.idle().await;
    assert_eq!(api.get("/api/workspaces/web").await.status, 404);
    api.running.shutdown().await;
}

#[tokio::test]
async fn the_delete_check_lists_what_would_be_lost() {
    let api = start().await;
    seed(&api, "web", WorkspaceStatus::Stopped, dirty());
    seed(&api, "tidy", WorkspaceStatus::Running, Unsaved::default());
    let check = api.get("/api/workspaces/web/delete-check").await;
    assert_eq!(check.status, 200);
    let c = check.json();
    assert_eq!(c["workspace"], "web");
    assert_eq!(c["clean"], false);
    assert_eq!(c["removes_sandbox"], "web");
    assert_eq!(c["errors"], json!([]));
    assert_eq!(c["volume_missing"], false);
    assert_eq!(c["other"], json!({"items": ["scratch"], "more": 0}));
    let repo = &c["repos"][0];
    assert_eq!(repo["dir"], "api");
    assert_eq!(repo["clean"], false);
    assert_eq!(repo["uncommitted"]["items"].as_array().unwrap().len(), 2);
    assert_eq!(repo["uncommitted"]["more"], 3);
    assert_eq!(repo["unpushed"]["items"][0], "abc1234 wip");
    assert_eq!(repo["stashes"], json!({"items": [], "more": 0}));
    assert_eq!(c["fingerprint"].as_str().unwrap().len(), 64);
    // The same state gives the same fingerprint.
    assert_eq!(api.get("/api/workspaces/web/delete-check").await.json(), c);

    let tidy = api.get("/api/workspaces/tidy/delete-check").await.json();
    assert_eq!(tidy["clean"], true);
    assert_eq!(
        tidy["removes_sandbox"],
        Value::Null,
        "a running one is stopped first"
    );
    assert_ne!(tidy["fingerprint"], c["fingerprint"]);
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_delete_check_that_boots_slowly_may_outlast_the_usual_request_limit() {
    let mut config = puddle_api::ApiConfig::default();
    config.request_timeout = std::time::Duration::from_millis(100);
    let api = start_with(config).await;
    seed(&api, "web", WorkspaceStatus::Stopped, dirty());
    // The host's check boots a maintenance sandbox, so the check before the delete does too.
    api.workspaces
        .set_check_delay(std::time::Duration::from_millis(600));

    let check = api.get("/api/workspaces/web/delete-check").await;
    assert_eq!(check.status, 200, "{}", check.body);
    let seen = json!({"confirm": true, "fingerprint": check.json()["fingerprint"]});
    let accepted = api.send("DELETE", "/api/workspaces/web", Some(&seen)).await;
    assert_eq!(accepted.status, 202, "{}", accepted.body);
    api.workspaces.idle().await;
    assert_eq!(api.get("/api/workspaces/web").await.status, 404);
    api.running.shutdown().await;
}

#[tokio::test]
async fn delete_needs_an_explicit_confirmation() {
    let api = start().await;
    seed(&api, "web", WorkspaceStatus::Stopped, Unsaved::default());
    for body in [json!({"confirm": false}), json!({})] {
        let reply = api.send("DELETE", "/api/workspaces/web", Some(&body)).await;
        assert_eq!(reply.status, 422, "{body}: {}", reply.body);
    }
    let no_body = api.send("DELETE", "/api/workspaces/web", None).await;
    assert!(
        no_body.status == 415 || no_body.status == 422,
        "{}",
        no_body.status
    );
    assert_eq!(api.get("/api/workspaces/web").await.status, 200);
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_clean_workspace_is_deleted_without_a_fingerprint() {
    let api = start().await;
    seed(&api, "web", WorkspaceStatus::Stopped, Unsaved::default());
    let mut stream = Stream::open(&api, "?workspace=web").await;
    let reply = api
        .send(
            "DELETE",
            "/api/workspaces/web",
            Some(&json!({"confirm": true})),
        )
        .await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    assert_eq!(reply.json()["busy"], "deleting");
    api.workspaces.idle().await;
    assert_eq!(api.get("/api/workspaces/web").await.status, 404);
    assert_eq!(
        api.get("/api/workspaces").await.json(),
        json!({"workspaces": []})
    );
    stream.read_until(|b| b.contains("\"step\":\"done\"")).await;
    assert!(stream.buf.contains("\"step\":\"removing\""));
    api.running.shutdown().await;
}

#[tokio::test]
async fn unsaved_work_is_never_deleted_unseen() {
    let api = start().await;
    seed(&api, "web", WorkspaceStatus::Stopped, dirty());
    let delete = |fingerprint: Value| {
        let api = &api;
        async move {
            api.send(
                "DELETE",
                "/api/workspaces/web",
                Some(&json!({"confirm": true, "fingerprint": fingerprint})),
            )
            .await
        }
    };
    // Without the report's fingerprint: refused, nothing deleted.
    let blind = api
        .send(
            "DELETE",
            "/api/workspaces/web",
            Some(&json!({"confirm": true})),
        )
        .await;
    assert_eq!(blind.status, 409);
    assert!(
        blind.json()["message"]
            .as_str()
            .unwrap()
            .contains("not saved")
    );
    // A fingerprint of something else.
    assert_eq!(delete(json!("0".repeat(64))).await.status, 409);
    assert_eq!(api.get("/api/workspaces/web").await.status, 200);

    // The report the user saw, then the workspace changes before they confirm.
    let seen = api.get("/api/workspaces/web/delete-check").await.json();
    let mut more = dirty();
    more.repos[0].stashes.items.push("stash@{0}: wip".into());
    assert!(
        api.workspaces
            .set_unsaved(&WorkspaceId::new("web").unwrap(), more)
    );
    let changed = delete(seen["fingerprint"].clone()).await;
    assert_eq!(changed.status, 409);
    assert!(
        changed.json()["message"]
            .as_str()
            .unwrap()
            .contains("changed")
    );
    assert_eq!(api.get("/api/workspaces/web").await.status, 200);

    // Confirming exactly the report the user saw goes through.
    let seen = api.get("/api/workspaces/web/delete-check").await.json();
    let ok = delete(seen["fingerprint"].clone()).await;
    assert_eq!(ok.status, 202, "{}", ok.body);
    api.workspaces.idle().await;
    assert_eq!(api.get("/api/workspaces/web").await.status, 404);
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_running_or_busy_workspace_cannot_be_deleted() {
    let api = start().await;
    running(&api, "web").await;
    let reply = api
        .send(
            "DELETE",
            "/api/workspaces/web",
            Some(&json!({"confirm": true})),
        )
        .await;
    assert_eq!(reply.status, 409);
    assert!(
        reply.json()["message"]
            .as_str()
            .unwrap()
            .contains("stop it")
    );
    api.running.shutdown().await;
}
