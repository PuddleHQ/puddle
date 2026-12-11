// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Would this be allowed?" on the Rules page: what the rules say now, and what decided, over
//! real HTTP. The check makes no request and records nothing.

use serde_json::{Value, json};

use std::sync::Arc;

use puddle_services::FakeBlockCheck;
use puddle_types::{BlockReason, LocalCategory};

use crate::common::{Api, start, start_with_block_check};

async fn check(api: &Api, target: &str, workspace: &str) -> Value {
    api.own(workspace);
    let reply = api
        .send(
            "POST",
            "/api/rules/check",
            Some(&json!({"target": target, "workspace": workspace})),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    reply.json()
}

async fn add_rule(api: &Api, scope: Value, pattern: &str, effect: &str) -> i64 {
    let reply = api
        .send(
            "POST",
            "/api/rules",
            Some(&json!({"scope": scope, "pattern": pattern, "effect": effect})),
        )
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    reply.json()["id"].as_i64().unwrap()
}

#[tokio::test]
async fn a_host_no_rule_covers_asks_and_names_nothing_and_the_check_records_nothing() {
    let api = start().await;
    let answer = check(&api, "https://example.com/x", "box").await;
    assert_eq!(
        answer,
        json!({"host": "example.com", "port": null, "verdict": "asks", "decided_by": null, "blocked_by": null})
    );
    let pending = api.get("/api/pending").await.json();
    assert_eq!(pending["requests"], json!([]), "asking opens no row");
    api.running.shutdown().await;
}

#[tokio::test]
async fn an_allow_rule_is_named_by_its_id_and_pattern() {
    let api = start().await;
    let id = add_rule(&api, json!({"type": "global"}), "example.com", "allow").await;
    let answer = check(&api, "example.com:8443", "box").await;
    assert_eq!(
        answer,
        json!({
            "host": "example.com",
            "port": 8443,
            "verdict": "allowed",
            "decided_by": {"rule_id": id, "pattern": "example.com", "pattern_kind": "exact", "set": null},
            "blocked_by": null
        })
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_deny_rule_for_one_workspace_denies_there_and_not_in_another() {
    let api = start().await;
    api.own("box");
    let id = add_rule(
        &api,
        json!({"type": "workspace", "workspace": "box"}),
        "*.example.com",
        "deny",
    )
    .await;
    let denied = check(&api, "https://api.example.com", "box").await;
    assert_eq!(denied["verdict"], "denied");
    assert_eq!(
        denied["decided_by"],
        json!({"rule_id": id, "pattern": "*.example.com", "pattern_kind": "suffix", "set": null})
    );
    let other = check(&api, "api.example.com", "other").await;
    assert_eq!(other["verdict"], "asks");
    assert_eq!(other["decided_by"], Value::Null);
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_built_in_set_that_is_on_for_the_workspace_decides_and_is_named() {
    let api = start().await;
    let before = check(&api, "github.com", "box").await;
    assert_eq!(before["verdict"], "asks", "built-in sets ship off");
    let reply = api
        .send(
            "PUT",
            "/api/rule-sets/builtin:github/switch",
            Some(&json!({"workspace": "box", "enabled": true})),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let name = reply.json()["set"]["name"].as_str().unwrap().to_owned();
    let answer = check(&api, "github.com", "box").await;
    assert_eq!(answer["verdict"], "allowed");
    let by = &answer["decided_by"];
    assert_eq!(by["set"], name);
    assert_eq!(by["rule_id"], Value::Null);
    assert_eq!(by["pattern"], Value::Null);
    assert_eq!(by["pattern_kind"], "exact");
    let elsewhere = check(&api, "github.com", "other").await;
    assert_eq!(elsewhere["verdict"], "asks");
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_deny_entry_of_a_set_made_by_the_user_names_the_set_and_the_rule() {
    let api = start().await;
    let made = api
        .send(
            "POST",
            "/api/rule-sets",
            Some(&json!({"name": "Blocked sites"})),
        )
        .await;
    assert_eq!(made.status, 201, "{}", made.body);
    let id = made.json()["id"].as_str().unwrap().to_owned();
    let number: i64 = id.strip_prefix("user:").unwrap().parse().unwrap();
    let rule = add_rule(
        &api,
        json!({"type": "set", "set": number}),
        "*.tracker.example",
        "deny",
    )
    .await;
    let answer = check(&api, "https://a.tracker.example:443/pixel", "box").await;
    assert_eq!(
        answer,
        json!({
            "host": "a.tracker.example",
            "port": 443,
            "verdict": "denied",
            "decided_by": {"rule_id": rule, "pattern": "*.tracker.example", "pattern_kind": "suffix", "set": "Blocked sites"},
            "blocked_by": null
        })
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_bad_address_is_422_and_an_unknown_workspace_is_404() {
    let api = start().await;
    api.own("box");
    for (target, workspace, status) in [
        ("", "box", 422),
        ("example.com:99999", "box", 422),
        ("example.com", "nobody00", 404),
        ("example.com", "x", 404),
    ] {
        let reply = api
            .send(
                "POST",
                "/api/rules/check",
                Some(&json!({"target": target, "workspace": workspace})),
            )
            .await;
        assert_eq!(reply.status, status, "{target} {workspace}: {}", reply.body);
    }
    let extra = api
        .send(
            "POST",
            "/api/rules/check",
            Some(&json!({"target": "a.com", "workspace": "box", "x": 1})),
        )
        .await;
    assert_eq!(extra.status, 422, "{}", extra.body);
    api.running.shutdown().await;
}

#[tokio::test]
async fn an_address_the_proxy_refuses_before_the_rules_says_why_next_to_the_rules_answer() {
    let blocks = FakeBlockCheck::default()
        .with(
            "localhost",
            BlockReason::LocalToggle(LocalCategory::Loopback),
        )
        .with("127.0.0.1", BlockReason::PuddleEndpoint);
    let api = start_with_block_check(Arc::new(blocks)).await;
    add_rule(&api, json!({"type": "global"}), "localhost", "allow").await;
    let toggle = check(&api, "http://localhost:3000", "box").await;
    assert_eq!(toggle["verdict"], "allowed", "the rules still answer");
    assert_eq!(toggle["blocked_by"]["reason"], "toggle:loopback");
    let message = toggle["blocked_by"]["message"].as_str().unwrap();
    assert!(
        message.contains("localhost") && message.contains("toggle is off"),
        "{message}"
    );
    let endpoint = check(&api, "127.0.0.1:4433", "box").await;
    assert_eq!(endpoint["verdict"], "asks");
    assert_eq!(endpoint["blocked_by"]["reason"], "puddle_endpoint");
    assert!(
        endpoint["blocked_by"]["message"]
            .as_str()
            .unwrap()
            .contains("Puddle's own endpoints")
    );
    let open = check(&api, "example.com", "box").await;
    assert_eq!(open["blocked_by"], Value::Null);
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_name_the_rules_allow_that_resolves_to_a_local_address_is_blocked_by_it() {
    let blocks = FakeBlockCheck::default()
        .resolving_to(
            "lo.example",
            BlockReason::LocalToggle(LocalCategory::Loopback),
        )
        .resolving_to(
            "ten.example",
            BlockReason::LocalToggle(LocalCategory::Private),
        );
    let api = start_with_block_check(Arc::new(blocks)).await;
    add_rule(&api, json!({"type": "global"}), "lo.example", "allow").await;
    add_rule(&api, json!({"type": "global"}), "ten.example", "allow").await;
    add_rule(&api, json!({"type": "global"}), "public.example", "allow").await;
    let lo = check(&api, "lo.example", "box").await;
    assert_eq!(lo["verdict"], "allowed");
    assert_eq!(lo["blocked_by"]["reason"], "toggle:loopback");
    let ten = check(&api, "ten.example:8080", "box").await;
    assert_eq!(ten["blocked_by"]["reason"], "toggle:private");
    let public = check(&api, "public.example", "box").await;
    assert_eq!(public["blocked_by"], Value::Null);
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_name_the_rules_do_not_allow_is_not_resolved() {
    let blocks = FakeBlockCheck::default().resolving_to(
        "lo.example",
        BlockReason::LocalToggle(LocalCategory::Loopback),
    );
    let api = start_with_block_check(Arc::new(blocks)).await;
    let asks = check(&api, "lo.example", "box").await;
    assert_eq!(asks["verdict"], "asks");
    assert_eq!(asks["blocked_by"], Value::Null);
    add_rule(&api, json!({"type": "global"}), "lo.example", "deny").await;
    let denied = check(&api, "lo.example", "box").await;
    assert_eq!(denied["verdict"], "denied");
    assert_eq!(denied["blocked_by"], Value::Null);
    api.running.shutdown().await;
}
