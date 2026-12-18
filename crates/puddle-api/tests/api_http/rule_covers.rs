// SPDX-License-Identifier: AGPL-3.0-or-later
//! A rule's covered rules, and removing the redundant ones, over real HTTP (R-72).

use serde_json::{Value, json};

use crate::common::{Api, start};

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

fn covered(answer: &Value) -> Vec<(i64, String)> {
    answer["covers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["rule"]["id"].as_i64().unwrap(),
                c["cover"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

#[tokio::test]
async fn a_wildcard_names_the_rules_it_covers_and_removes_only_the_redundant_ones() {
    let api = start().await;
    api.own("box");
    let global = json!({"type": "global"});
    let a = add_rule(&api, global.clone(), "a.example.com", "allow").await;
    let nested = add_rule(&api, global.clone(), "*.b.example.com", "allow").await;
    let denied = add_rule(&api, global.clone(), "c.example.com", "deny").await;
    add_rule(
        &api,
        json!({"type": "workspace", "workspace": "box"}),
        "d.example.com",
        "allow",
    )
    .await;
    let wide = add_rule(&api, global, "*.example.com", "allow").await;

    let reply = api.get(&format!("/api/rules/{wide}/covers")).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let answer = reply.json();
    assert_eq!(
        covered(&answer),
        vec![
            (a, "redundant".to_owned()),
            (nested, "redundant".to_owned()),
            (denied, "stays".to_owned())
        ]
    );
    assert_eq!(answer["covers"][1]["rule"]["pattern"], "*.b.example.com");

    let refused = api
        .send(
            "POST",
            &format!("/api/rules/{wide}/absorb"),
            Some(&json!({"ids": [a, denied]})),
        )
        .await;
    assert_eq!(refused.status, 409, "{}", refused.body);

    let reply = api
        .send(
            "POST",
            &format!("/api/rules/{wide}/absorb"),
            Some(&json!({"ids": [a, nested]})),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let removed: Vec<i64> = reply.json()["removed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_i64().unwrap())
        .collect();
    assert_eq!(removed, vec![a, nested]);
    let left = api.get(&format!("/api/rules/{wide}/covers")).await.json();
    assert_eq!(covered(&left), vec![(denied, "stays".to_owned())]);
    let audit = api.get("/api/audit?type=rules_absorbed").await;
    assert_eq!(audit.status, 200, "{}", audit.body);
    assert_eq!(audit.json()["entries"].as_array().map(Vec::len), Some(1));
    api.running.shutdown().await;
}

#[tokio::test]
async fn covers_and_absorb_of_a_rule_nobody_has_are_not_found() {
    let api = start().await;
    assert_eq!(api.get("/api/rules/999999/covers").await.status, 404);
    let reply = api
        .send(
            "POST",
            "/api/rules/999999/absorb",
            Some(&json!({"ids": []})),
        )
        .await;
    assert_eq!(reply.status, 404, "{}", reply.body);
    api.running.shutdown().await;
}
