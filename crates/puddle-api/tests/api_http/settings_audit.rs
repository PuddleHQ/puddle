// SPDX-License-Identifier: AGPL-3.0-or-later
//! A saved settings change writes one `settings_changed` record to the activity log: each setting
//! with its new and old value, nothing for a save that changed nothing, and no value that could
//! be a secret or a path.
use serde_json::{Value, json};

use crate::common::{Api, start};

/// The `settings_changed` records of the activity log, oldest first.
async fn records(api: &Api) -> Vec<Value> {
    let page = api.get("/api/audit").await;
    assert_eq!(page.status, 200, "{}", page.body);
    let mut found: Vec<Value> = page.json()["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["record"].clone())
        .filter(|record| record["op"] == "settings_changed")
        .collect();
    found.reverse();
    found
}

async fn put(api: &Api, path: &str, body: &Value) {
    let reply = api.send("PUT", path, Some(body)).await;
    assert_eq!(reply.status, 200, "{path}: {}", reply.body);
}

#[tokio::test]
async fn a_global_save_writes_one_record_with_every_changed_setting() {
    let api = start().await;
    put(
        &api,
        "/api/settings",
        &json!({
            "workspace_defaults": {"local_toggles": {"private": true}, "direct_ssh": false},
            "ui": {"theme": "dark"}
        }),
    )
    .await;
    let found = records(&api).await;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["type"], "workspace_op");
    assert_eq!(found[0]["actor"], "api");
    assert_eq!(found[0]["outcome"], "succeeded");
    assert_eq!(found[0]["workspace_id"], Value::Null);
    assert_eq!(
        found[0]["detail"],
        "ui.theme dark (was default); All workspaces, Direct SSH off (was default); All workspaces, Private networks on (was default)"
    );

    // The same values again, and a save of nothing, change nothing and write nothing.
    put(
        &api,
        "/api/settings",
        &json!({"workspace_defaults": {"local_toggles": {"private": true}, "direct_ssh": false}, "ui": {"theme": "dark"}}),
    )
    .await;
    assert_eq!(records(&api).await.len(), 1);

    // A save replaces the whole set, so turning the guard off while leaving the rest out also
    // takes the rest back to its default, and the record says so.
    put(
        &api,
        "/api/settings",
        &json!({"workspace_defaults": {"local_toggles": {"private": false}}}),
    )
    .await;
    let found = records(&api).await;
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!(
        found[1]["detail"],
        "ui.theme default (was dark); All workspaces, Direct SSH default (was off); All workspaces, Private networks off (was on)"
    );
}

#[tokio::test]
async fn the_ssh_agent_endpoint_and_the_window_upkeep_never_reach_the_record() {
    let api = start().await;
    put(
        &api,
        "/api/settings",
        &json!({"ui": {"ssh_agent_pipe": "/home/dev/.ssh/secret-agent.sock", "last_seen_version": "9.9.9", "workspace_sort": "name"}}),
    )
    .await;
    // The window's own upkeep is not a choice: nothing was written for it.
    let found = records(&api).await;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["detail"], "SSH agent changed");
    let all = api.get("/api/audit").await.body;
    assert!(!all.contains("secret-agent"), "{all}");
    assert!(!all.contains("9.9.9"), "{all}");

    put(
        &api,
        "/api/settings",
        &json!({"ui": {"ssh_agent_pipe": "/home/dev/.ssh/secret-agent.sock", "last_seen_version": "9.9.10"}}),
    )
    .await;
    assert_eq!(records(&api).await.len(), 1);
}

#[tokio::test]
async fn a_workspace_save_is_recorded_on_that_workspace() {
    let api = start().await;
    api.own("box");
    put(
        &api,
        "/api/settings/workspaces/box",
        &json!({
            "overrides": {"memory": 4096, "local_toggles": {"company_network": true}, "editor": {"keybindings": "[{\"key\": \"ctrl+s\", \"command\": \"secret\"}]"}},
            "tools": {"mise": false},
            "ports": {"auto_forward": null}
        }),
    )
    .await;
    let found = records(&api).await;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["workspace_id"], "box");
    assert_eq!(
        found[0]["detail"],
        "editor.keybindings changed; Company network on (was default); Memory 4096 (was default); Managed tools off (was default)"
    );
    assert!(!api.get("/api/audit").await.body.contains("secret"));

    // An unchanged save writes nothing; a refused one neither.
    put(
        &api,
        "/api/settings/workspaces/box",
        &json!({"overrides": {"memory": 4096, "local_toggles": {"company_network": true}, "editor": {"keybindings": "[{\"key\": \"ctrl+s\", \"command\": \"secret\"}]"}}, "tools": {"mise": false}}),
    )
    .await;
    let refused = api
        .send(
            "PUT",
            "/api/settings/workspaces/box",
            Some(&json!({"overrides": {"memory": 1}})),
        )
        .await;
    assert_eq!(refused.status, 422, "{}", refused.body);
    assert_eq!(records(&api).await.len(), 1);
}

#[tokio::test]
async fn a_consent_answer_records_its_state_and_not_its_time() {
    let api = start().await;
    let granted = api
        .send(
            "PUT",
            "/api/consents/telemetry",
            Some(&json!({"decision": "granted", "terms_version": "v1"})),
        )
        .await;
    assert_eq!(granted.status, 200, "{}", granted.body);
    let found = records(&api).await;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        found[0]["detail"],
        "Telemetry consent granted (was default); consents.telemetry.terms_version v1 (was default)"
    );
}

#[tokio::test]
async fn the_decrypt_switch_and_its_lists_are_recorded() {
    let api = start().await;
    crate::interception::workspace(&api, "shop").await;
    put(&api, "/api/interception", &json!({"mode": "all"})).await;
    put(
        &api,
        "/api/interception",
        &json!({"mode": "all", "learn_from_rejections": false}),
    )
    .await;
    put(
        &api,
        "/api/interception/never-decrypt",
        &json!({"never_decrypt": ["b.example", "a.example"]}),
    )
    .await;
    put(
        &api,
        "/api/workspaces/shop/interception",
        &json!({"mode": "known_only", "never_decrypt": ["*.bank.example"]}),
    )
    .await;
    put(
        &api,
        "/api/interception/learned-limits",
        &json!({"ttl_secs": 120, "cap": 1024}),
    )
    .await;
    put(
        &api,
        "/api/interception/learned-limits",
        &json!({"ttl_secs": 120, "cap": 50}),
    )
    .await;
    let details: Vec<(Value, Value)> = records(&api)
        .await
        .into_iter()
        .map(|r| (r["workspace_id"].clone(), r["detail"].clone()))
        .collect();
    assert_eq!(
        details,
        vec![
            (Value::Null, json!("Decrypt hosts all (was known_only)")),
            (Value::Null, json!("Learn from rejections off (was on)")),
            (
                Value::Null,
                json!("Never decrypt added a.example, b.example")
            ),
            (
                json!("shop"),
                json!(
                    "Decrypt hosts known_only (was follow the global setting); Never decrypt added *.bank.example"
                )
            ),
            (
                Value::Null,
                json!("Pass-through time (seconds) 120 (was 43200)")
            ),
            (Value::Null, json!("Pass-through hosts kept 50 (was 1024)")),
        ]
    );
    // Saving the same values again writes nothing.
    put(&api, "/api/interception", &json!({"mode": "all"})).await;
    put(
        &api,
        "/api/interception/never-decrypt",
        &json!({"never_decrypt": ["a.example", "b.example"]}),
    )
    .await;
    assert_eq!(records(&api).await.len(), 6);
}
