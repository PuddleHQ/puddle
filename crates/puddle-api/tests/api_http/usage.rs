// SPDX-License-Identifier: AGPL-3.0-or-later
//! A workspace's usage over real HTTP: figures while it runs, none once it stops.

use puddle_services::wire::{UsageFigure, WorkspaceUsage};
use puddle_types::WorkspaceId;
use serde_json::json;

use crate::common::{Api, start};

const REPO: &str = "https://github.com/acme/api.git";

async fn workspace(api: &Api, name: &str) {
    let reply = api
        .send(
            "POST",
            "/api/workspaces",
            Some(&json!({"name": name, "repositories": [{"url": REPO}]})),
        )
        .await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    api.workspaces.idle().await;
}

#[tokio::test]
async fn a_running_workspace_reports_its_figures_and_a_stopped_one_none() {
    let api = start().await;
    workspace(&api, "shop").await;
    api.workspaces.set_usage(
        &WorkspaceId::new("shop").unwrap(),
        WorkspaceUsage {
            running: true,
            cpus: 4,
            cpu_percent: Some(150.0),
            memory: Some(UsageFigure {
                used_mib: 1200,
                total_mib: 4096,
            }),
            root_disk: None,
        },
    );

    let up = api.get("/api/workspaces/shop/usage").await;
    assert_eq!(up.status, 200, "{}", up.body);
    assert_eq!(
        up.json(),
        json!({
            "running": true,
            "cpus": 4,
            "cpu_percent": 150.0,
            "memory": {"used_mib": 1200, "total_mib": 4096},
            "root_disk": null,
        })
    );

    let stop = api
        .send("POST", "/api/workspaces/shop/stop", Some(&json!({})))
        .await;
    assert_eq!(stop.status, 202, "{}", stop.body);
    api.workspaces.idle().await;
    let down = api.get("/api/workspaces/shop/usage").await;
    assert_eq!(down.status, 200, "{}", down.body);
    assert_eq!(
        down.json(),
        json!({"running": false, "cpus": 2, "cpu_percent": null, "memory": null, "root_disk": null})
    );
}

#[tokio::test]
async fn an_unknown_workspace_is_not_found() {
    let api = start().await;
    let reply = api.get("/api/workspaces/nothing/usage").await;
    assert_eq!(reply.status, 404, "{}", reply.body);
}
