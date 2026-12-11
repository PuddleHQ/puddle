// SPDX-License-Identifier: AGPL-3.0-or-later
//! Pending requests, rules and the audit log through the API, against a real store.

use serde_json::{Value, json};

use puddle_api::ApiConfig;
use puddle_store::Clock;
use puddle_types::{EgressRequest, Host, WorkspaceId};

use std::sync::Arc;

use crate::common::{START_MS, start, start_with, start_with_company_signals};

mod audit;

#[tokio::test]
async fn health_names_the_versions() {
    // No app is served: with the embedded one the build id depends on whether `ui/build` exists
    // when the test runs, which the host check's `ui` step decides while the tests are running.
    let mut config = ApiConfig::default();
    config.ui = None;
    let api = start_with(config).await;
    let reply = api.get("/api/health").await;
    assert_eq!(reply.status, 200);
    assert_eq!(
        reply.json(),
        json!({
            "version": puddle_types::VERSION,
            "commit": puddle_types::COMMIT,
            "api_version": puddle_api::API_VERSION,
            "ui_build_id": null
        })
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn the_requests_behind_a_pending_row_are_grouped_and_leave_out_query_strings() {
    use puddle_types::{
        ConnectionDecision, ConnectionEvent, ConnectionLog, ConnectionReason, HttpRequestLine,
        PendingId,
    };
    let api = start().await;
    let id = api.request("box", "api.example.com");
    let record = |http: Option<HttpRequestLine>| {
        let mut event = ConnectionEvent::new(
            &EgressRequest::new(
                WorkspaceId::new("box").unwrap(),
                Host::parse_normalised("api.example.com").unwrap(),
                443,
            ),
            ConnectionDecision::Pending,
            ConnectionReason::NoRule,
        );
        event.pending_id = Some(PendingId::from_stored(id));
        event.http = http;
        api.store.record(&event);
    };
    record(Some(HttpRequestLine::new("GET", "/v1/models?token=secret")));
    record(Some(HttpRequestLine::new("GET", "/v1/models")));
    record(None);

    let reply = api.get(&format!("/api/pending/{id}/requests")).await;
    assert_eq!(reply.status, 200);
    let body = reply.json();
    assert_eq!(body["more"], 0);
    let groups = body["groups"].as_array().unwrap();
    let seen: Vec<(Value, Value, Value)> = groups
        .iter()
        .map(|g| (g["method"].clone(), g["path"].clone(), g["count"].clone()))
        .collect();
    assert_eq!(
        seen,
        [
            (Value::Null, Value::Null, json!(1)),
            (json!("GET"), json!("/v1/models"), json!(2)),
        ]
    );
    assert!(!reply.body.contains("secret"), "{}", reply.body);
    assert_eq!(api.get("/api/pending/999/requests").await.status, 404);
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_pending_request_is_listed_approved_and_then_allowed() {
    let api = start().await;
    api.own("box");
    let id = api.request("box", "api.example.com");
    let other = api.request("other", "example.org");

    let all = api.get("/api/pending").await.json();
    assert_eq!(all["requests"].as_array().unwrap().len(), 2);
    let mine = api.get("/api/pending?workspace=box").await.json();
    let rows = mine["requests"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row["id"], id);
    assert_eq!(row["workspace"], "box");
    assert_eq!(row["host"], "api.example.com");
    assert_eq!(row["port"], 443);
    assert_eq!(row["attempts"], 1);
    assert_eq!(row["state"], "requested");
    assert_eq!(row["first_seen"], START_MS);
    for key in ["decided_at", "decided_by", "rule_id"] {
        assert_eq!(row[key], Value::Null, "{key} is present and null");
    }

    let inbox = api.get("/api/inbox").await.json();
    let domains: Vec<&str> = inbox["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["registrable_domain"].as_str().unwrap())
        .collect();
    assert_eq!(domains.len(), 2);
    assert!(domains.contains(&"example.com") && domains.contains(&"example.org"));
    // The most open requests listed per workspace, so the inbox can say when a list is full.
    assert_eq!(inbox["open_limit"], 1000);
    // Nothing was allowed by a rule yet, and the count says which day it is for.
    assert_eq!(inbox["allowed_today"], 0);
    assert!(inbox["since"].is_u64());

    let reply = api
        .send(
            "POST",
            &format!("/api/pending/{id}/approve"),
            Some(&json!({})),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let outcome = reply.json();
    assert_eq!(outcome["request"]["state"], "allowed");
    assert_eq!(outcome["request"]["decided_by"], "api");
    assert_eq!(outcome["rule"]["effect"], "allow");
    assert_eq!(outcome["rule"]["pattern"], "api.example.com");
    assert_eq!(outcome["rule"]["pattern_kind"], "exact");
    assert_eq!(
        outcome["rule"]["scope"],
        json!({"type": "workspace", "workspace": "box"})
    );
    assert_eq!(outcome["rule"]["expires_at"], Value::Null);
    assert_eq!(outcome["rule"]["source_pending_id"], id);
    assert_eq!(outcome["also_closed"], json!([]));

    // The proxy's next attempt is allowed by the rule the API created.
    let decision = api
        .store
        .decide(
            &EgressRequest::new(
                WorkspaceId::new("box").unwrap(),
                Host::parse_normalised("api.example.com").unwrap(),
                443,
            ),
            puddle_types::SuffixAllows::Count,
        )
        .unwrap();
    assert!(
        matches!(decision, puddle_types::Decision::Allow { .. }),
        "{decision:?}"
    );

    // Deciding again is a conflict, an unknown id is 404, and the other row is still open.
    let again = api
        .send("POST", &format!("/api/pending/{id}/deny"), Some(&json!({})))
        .await;
    assert_eq!(again.status, 409);
    assert_eq!(again.error(), "conflict");
    let unknown = api
        .send("POST", "/api/pending/999/approve", Some(&json!({})))
        .await;
    assert_eq!(unknown.status, 404);
    assert_eq!(unknown.error(), "not_found");
    let still = api.get(&format!("/api/pending/{other}")).await.json();
    assert_eq!(still["state"], "requested");
    assert_eq!(api.get("/api/pending/999").await.status, 404);
    api.running.shutdown().await;
}

#[tokio::test]
async fn undoing_a_decision_deletes_its_rule_and_lists_the_request_again() {
    let api = start().await;
    api.own("box");
    let id = api.request("box", "api.example.com");
    let decided = api
        .send("POST", &format!("/api/pending/{id}/deny"), Some(&json!({})))
        .await
        .json();
    let rule_id = decided["rule"]["id"].as_i64().unwrap();
    assert_eq!(api.get("/api/pending").await.json()["requests"], json!([]));

    let undone = api
        .send("POST", &format!("/api/rules/{rule_id}/undo"), None)
        .await;
    assert_eq!(undone.status, 200, "{}", undone.body);
    let outcome = undone.json();
    assert_eq!(outcome["rule"]["id"], rule_id);
    let reopened = outcome["reopened"].as_array().unwrap();
    assert_eq!(reopened.len(), 1);
    assert_eq!(reopened[0]["host"], "api.example.com");
    assert_eq!(reopened[0]["state"], "requested");
    assert_eq!(reopened[0]["first_seen"], START_MS);
    assert_ne!(reopened[0]["id"], id);
    assert_eq!(api.get("/api/rules").await.json()["rules"], json!([]));
    let open = api.get("/api/pending").await.json();
    assert_eq!(open["requests"][0]["id"], reopened[0]["id"]);

    // The same request can be decided again, and an unknown rule is 404.
    let new_id = reopened[0]["id"].as_i64().unwrap();
    let again = api
        .send(
            "POST",
            &format!("/api/pending/{new_id}/approve"),
            Some(&json!({})),
        )
        .await;
    assert_eq!(again.status, 200, "{}", again.body);
    let gone = api.send("POST", "/api/rules/999/undo", None).await;
    assert_eq!(gone.status, 404);
    api.running.shutdown().await;
}

#[tokio::test]
async fn deny_with_wider_choices_covers_the_suffix_everywhere() {
    let api = start().await;
    let a = api.request("box", "cdn.tracker.example");
    let b = api.request("other", "img.tracker.example");
    let reply = api
        .send(
            "POST",
            &format!("/api/pending/{a}/deny"),
            Some(
                &json!({"scope": "global", "suffix": "*.tracker.example", "expires_in_secs": 3600}),
            ),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let outcome = reply.json();
    assert_eq!(outcome["rule"]["effect"], "deny");
    assert_eq!(outcome["rule"]["scope"], json!({"type": "global"}));
    assert_eq!(outcome["rule"]["pattern"], "*.tracker.example");
    assert_eq!(outcome["rule"]["pattern_kind"], "suffix");
    assert_eq!(outcome["rule"]["expires_at"], START_MS + 3_600_000);
    assert_eq!(outcome["also_closed"], json!([b]));
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_pending_row_says_whether_its_suffix_offer_is_accepted() {
    let api = start().await;
    let bucket = api.request("box", "bucket.s3.amazonaws.com");
    let plain = api.request("box", "api.example.com");
    let address = api.request("box", "10.0.0.5");
    for (id, accepted) in [(bucket, true), (plain, true), (address, false)] {
        let row = api.get(&format!("/api/pending/{id}")).await.json();
        let flag = row["suffix_offer_accepted"].as_bool();
        assert_eq!(
            flag,
            Some(accepted),
            "suffix_offer_accepted differs for one pending row"
        );
    }
    let wide = api.request("box", "www.amazonaws.com");
    let row = api.get(&format!("/api/pending/{wide}")).await.json();
    assert_eq!(row["suffix_offer_accepted"], false, "{row}");
    let inbox = api.get("/api/inbox").await.json();
    let listed: Vec<&Value> = inbox["groups"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|g| g["requests"].as_array().unwrap())
        .filter(|r| r["id"] == wide)
        .collect();
    assert_eq!(listed[0]["suffix_offer_accepted"], false);

    // What the flag stands for: the server refuses the broad suffix and says what is accepted.
    let reply = api
        .send(
            "POST",
            &format!("/api/pending/{wide}/approve"),
            Some(&json!({"suffix": "*.amazonaws.com"})),
        )
        .await;
    assert_eq!(reply.status, 422, "{}", reply.body);
    assert_eq!(reply.error(), "invalid");
    let message = reply.json()["message"].as_str().unwrap().to_owned();
    assert!(
        message.contains("covers names anyone can register under it")
            && message.contains("use an exact host name, or a longer suffix"),
        "{message}"
    );
    let row = api.get(&format!("/api/pending/{wide}")).await.json();
    assert_eq!(row["state"], "requested");
    api.running.shutdown().await;
}

#[tokio::test]
async fn bad_decisions_are_refused_without_changing_anything() {
    let api = start().await;
    let id = api.request("box", "api.example.com");
    let path = format!("/api/pending/{id}/approve");
    for (body, status, code) in [
        (json!({"suffix": "com"}), 422, "invalid"),
        (json!({"suffix": "other.example"}), 422, "invalid"),
        (json!({"expires_in_secs": 0}), 422, "invalid"),
        (json!({"scope": "everywhere"}), 422, "invalid"),
        (json!({"surprise": true}), 422, "invalid"),
        (json!([]), 422, "invalid"),
    ] {
        let reply = api.send("POST", &path, Some(&body)).await;
        assert_eq!(reply.status, status, "{body}: {}", reply.body);
        assert_eq!(reply.error(), code, "{body}");
    }
    // Malformed JSON and a non-numeric id are bad requests.
    let host = api.host();
    let text = format!(
        "POST {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: 1\r\nConnection: close\r\n\r\n{{",
        api.token
    );
    let reply = crate::common::raw(api.addr, text.as_bytes()).await;
    assert_eq!(reply.status, 400, "{reply:?}");
    assert_eq!(reply.error(), "bad_request");
    let reply = api
        .send("POST", "/api/pending/abc/approve", Some(&json!({})))
        .await;
    assert_eq!(reply.status, 400);
    assert_eq!(
        api.get("/api/pending?workspace=Not_Valid").await.status,
        400
    );
    assert_eq!(api.get("/api/pending?unknown=1").await.status, 400);
    let row = api.get(&format!("/api/pending/{id}")).await.json();
    assert_eq!(row["state"], "requested");
    assert_eq!(api.get("/api/rules").await.json()["rules"], json!([]));
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_rule_carries_a_precedence_that_beats_specificity_and_refuses_anything_but_one_to_nine() {
    let api = start().await;
    api.own("box");
    let rule = |pattern: &str, effect: &str, precedence: Option<u64>| {
        let mut body = json!({"scope": {"type": "global"}, "pattern": pattern, "effect": effect});
        if let Some(precedence) = precedence {
            body["precedence"] = json!(precedence);
        }
        body
    };
    let plain = api
        .send(
            "POST",
            "/api/rules",
            Some(&rule("api.example.com", "allow", None)),
        )
        .await;
    assert_eq!(plain.status, 201, "{}", plain.body);
    assert_eq!(plain.json()["precedence"], 5);
    let high = api
        .send(
            "POST",
            "/api/rules",
            Some(&rule("*.example.com", "deny", Some(7))),
        )
        .await;
    assert_eq!(high.json()["precedence"], 7);
    // The wide deny at 7 beats the exact allow at 5.
    let decision = api
        .store
        .decide(
            &EgressRequest::new(
                WorkspaceId::new("box").unwrap(),
                Host::parse_normalised("api.example.com").unwrap(),
                443,
            ),
            puddle_types::SuffixAllows::Count,
        )
        .unwrap();
    assert!(
        matches!(decision, puddle_types::Decision::Deny { .. }),
        "{decision:?}"
    );
    let listed = api.get("/api/rules").await.json();
    assert_eq!(listed["rules"][0]["precedence"], 5);
    assert_eq!(listed["rules"][1]["precedence"], 7);
    for bad in [0u64, 10, 300] {
        let refused = api
            .send(
                "POST",
                "/api/rules",
                Some(&rule("x.example.org", "allow", Some(bad))),
            )
            .await;
        assert_eq!(refused.status, 422, "{bad}: {}", refused.body);
    }
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_rule_is_switched_off_and_on_and_a_switched_off_rule_decides_nothing() {
    let api = start().await;
    api.own("box");
    let made = api
        .send(
            "POST",
            "/api/rules",
            Some(
                &json!({"scope": {"type": "global"}, "pattern": "example.com", "effect": "allow"}),
            ),
        )
        .await;
    let id = made.json()["id"].as_i64().unwrap();
    assert_eq!(made.json()["enabled"], true);
    let off = api
        .send(
            "PUT",
            &format!("/api/rules/{id}/enabled"),
            Some(&json!({"enabled": false})),
        )
        .await;
    assert_eq!(off.status, 200, "{}", off.body);
    assert_eq!(off.json()["enabled"], false);
    assert_eq!(
        api.get("/api/rules").await.json()["rules"][0]["enabled"],
        false
    );
    // The rule is kept, but the next request waits for an answer.
    let waiting = api.request("box", "example.com");
    assert_eq!(
        api.get(&format!("/api/pending/{waiting}")).await.json()["state"],
        "requested"
    );
    // Switching it on answers the request it now decides.
    let on = api
        .send(
            "PUT",
            &format!("/api/rules/{id}/enabled"),
            Some(&json!({"enabled": true})),
        )
        .await;
    assert_eq!(on.json()["enabled"], true);
    assert_eq!(
        api.get(&format!("/api/pending/{waiting}")).await.json()["state"],
        "allowed"
    );
    for (path, body, status) in [
        ("/api/rules/999/enabled", json!({"enabled": false}), 404),
        (&format!("/api/rules/{id}/enabled"), json!({}), 422),
        (
            &format!("/api/rules/{id}/enabled"),
            json!({"enabled": null}),
            422,
        ),
        (
            &format!("/api/rules/{id}/enabled"),
            json!({"enabled": true, "x": 1}),
            422,
        ),
    ] {
        let reply = api.send("PUT", path, Some(&body)).await;
        assert_eq!(reply.status, status, "{path}: {}", reply.body);
    }
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_rule_is_edited_in_place_and_closes_the_requests_it_now_decides() {
    let api = start().await;
    api.own("box");
    api.own("other");
    let made = api
        .send(
            "POST",
            "/api/rules",
            Some(&json!({"scope": {"type": "workspace", "workspace": "box"}, "pattern": "old.example.com", "effect": "allow"})),
        )
        .await;
    let id = made.json()["id"].as_i64().unwrap();
    let off = api
        .send(
            "PUT",
            &format!("/api/rules/{id}/enabled"),
            Some(&json!({"enabled": false})),
        )
        .await;
    assert_eq!(off.status, 200);
    let waiting = api.request("box", "www.example.org");
    let elsewhere = api.request("other", "www.example.org");
    let untouched = api.request("box", "unrelated.example.net");
    let path = format!("/api/rules/{id}");
    let edited = api
        .send(
            "PUT",
            &path,
            Some(&json!({"scope": {"type": "workspace", "workspace": "box"}, "pattern": "*.example.org", "effect": "deny", "expires_at": START_MS + 60_000})),
        )
        .await;
    assert_eq!(edited.status, 200, "{}", edited.body);
    let rule = edited.json();
    assert_eq!(rule["id"], id);
    assert_eq!(rule["pattern"], "*.example.org");
    assert_eq!(rule["pattern_kind"], "suffix");
    assert_eq!(rule["effect"], "deny");
    assert_eq!(rule["expires_at"], START_MS + 60_000);
    assert_eq!(rule["created_by"], "api");
    assert_eq!(rule["created_at"], START_MS);
    assert_eq!(rule["enabled"], false, "an edit leaves the switch alone");
    assert_eq!(rule["precedence"], 5, "left out keeps the precedence");
    assert_eq!(api.get("/api/rules").await.json()["rules"][0], rule);
    // The rule is off, so the edit decided nothing yet.
    let state = |pending: i64| {
        let api = &api;
        async move { api.get(&format!("/api/pending/{pending}")).await.json()["state"].clone() }
    };
    assert_eq!(state(waiting).await, "requested");
    api.send(
        "PUT",
        &format!("/api/rules/{id}/enabled"),
        Some(&json!({"enabled": true})),
    )
    .await;
    assert_eq!(state(waiting).await, "denied");
    assert_eq!(state(elsewhere).await, "requested", "another workspace");
    // An edit of a rule that is on closes at once: widen it to every workspace and allow.
    let widened = api
        .send(
            "PUT",
            &path,
            Some(&json!({"scope": {"type": "global"}, "pattern": "www.example.org", "effect": "allow", "expires_at": null, "precedence": 7})),
        )
        .await;
    assert_eq!(widened.status, 200, "{}", widened.body);
    assert_eq!(widened.json()["scope"], json!({"type": "global"}));
    assert_eq!(widened.json()["precedence"], 7);
    assert_eq!(widened.json()["expires_at"], Value::Null);
    assert_eq!(state(elsewhere).await, "allowed");
    assert_eq!(state(untouched).await, "requested");
    let records = api.get("/api/audit").await.json().to_string();
    assert!(records.contains("rule_updated"), "{records}");
    api.running.shutdown().await;
}

#[tokio::test]
async fn an_edit_that_is_not_valid_is_refused_and_changes_nothing() {
    let api = start().await;
    api.own("box");
    let made = api
        .send(
            "POST",
            "/api/rules",
            Some(&json!({"scope": {"type": "workspace", "workspace": "box"}, "pattern": "example.com", "effect": "allow"})),
        )
        .await;
    let id = made.json()["id"].as_i64().unwrap();
    let path = format!("/api/rules/{id}");
    let good = json!({"scope": {"type": "global"}, "pattern": "example.net", "effect": "deny", "expires_at": null});
    let with = |key: &str, value: Value| {
        let mut body = good.clone();
        body[key] = value;
        body
    };
    for (path, body, status) in [
        ("/api/rules/999", good.clone(), 404),
        (&path, with("pattern", json!("*.com")), 422),
        (&path, with("pattern", json!("https://example.net/x")), 422),
        (&path, with("pattern", json!("")), 422),
        (&path, with("expires_at", json!(1)), 422),
        (&path, with("precedence", json!(0)), 422),
        (&path, with("precedence", json!(10)), 422),
        (&path, with("effect", json!("maybe")), 422),
        (
            &path,
            with(
                "scope",
                json!({"type": "workspace", "workspace": "nobody0"}),
            ),
            404,
        ),
        (
            &path,
            with("scope", json!({"type": "set", "set": 404})),
            404,
        ),
        (&path, with("extra", json!(1)), 422),
        (
            &path,
            json!({"scope": {"type": "global"}, "pattern": "example.net", "effect": "deny"}),
            422,
        ),
        (&path, json!({"pattern": "example.net"}), 422),
        (&path, json!({}), 422),
    ] {
        let reply = api.send("PUT", path, Some(&body)).await;
        assert_eq!(reply.status, status, "{path} {body}: {}", reply.body);
    }
    let rule = &api.get("/api/rules").await.json()["rules"][0];
    assert_eq!(rule["pattern"], "example.com");
    assert_eq!(rule["effect"], "allow");
    assert_eq!(rule["scope"]["type"], "workspace");
    api.running.shutdown().await;
}

/// A field the contract marks required is required: a body that leaves it out is refused and
/// changes nothing, where reading it as `null` would make a rule permanent, reset a set's switch
/// or make a request rule for every workspace.
#[tokio::test]
async fn a_body_without_a_required_nullable_field_is_refused() {
    let api = start().await;
    api.own("box");
    let made = api
        .send(
            "POST",
            "/api/rules",
            Some(&json!({"scope": {"type": "workspace", "workspace": "box"}, "pattern": "example.com", "effect": "allow", "expires_at": START_MS + 60_000})),
        )
        .await;
    assert_eq!(made.status, 201, "{}", made.body);
    let id = made.json()["id"].as_i64().unwrap();
    let on = json!({"enabled": true});
    let switch = "/api/rule-sets/builtin:github/switch";
    assert_eq!(api.send("PUT", switch, Some(&on)).await.status, 200);
    for (method, path, body) in [
        ("PUT", format!("/api/rules/{id}/expiry"), json!({})),
        ("PUT", switch.to_owned(), json!({})),
        ("PUT", switch.to_owned(), json!({"workspace": null})),
        (
            "POST",
            "/api/request-rules".to_owned(),
            json!({"host": "api.example.com", "path": "/x"}),
        ),
    ] {
        let reply = api.send(method, &path, Some(&body)).await;
        assert_eq!(reply.status, 422, "{method} {path} {body}: {}", reply.body);
    }
    assert_eq!(
        api.get("/api/rules").await.json()["rules"][0]["expires_at"],
        START_MS + 60_000
    );
    let sets = api.get("/api/rule-sets").await.json();
    let github = sets["sets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|set| set["id"] == "builtin:github")
        .unwrap()
        .clone();
    assert_eq!(github["global"], true, "{github}");
    assert_eq!(
        api.get("/api/request-rules").await.json(),
        json!({"rules": []})
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn rules_are_created_listed_changed_and_deleted() {
    let api = start().await;
    api.own("box");
    let open = api.request("box", "registry.npmjs.org");
    let reply = api
        .send(
            "POST",
            "/api/rules",
            Some(&json!({"scope": {"type": "workspace", "workspace": "box"}, "pattern": "*.npmjs.org", "effect": "allow"})),
        )
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    let rule = reply.json();
    let id = rule["id"].as_i64().unwrap();
    assert_eq!(rule["created_by"], "api");
    assert_eq!(rule["pattern_kind"], "suffix");
    assert_eq!(rule["created_at"], START_MS);
    // A direct rule closes the open request it now decides.
    assert_eq!(
        api.get(&format!("/api/pending/{open}")).await.json()["state"],
        "allowed"
    );

    let list = api.get("/api/rules").await.json();
    assert_eq!(list["rules"].as_array().unwrap().len(), 1);

    let later = START_MS + 60_000;
    let reply = api
        .send(
            "PUT",
            &format!("/api/rules/{id}/expiry"),
            Some(&json!({"expires_at": later})),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(reply.json()["expires_at"], later);
    let reply = api
        .send(
            "PUT",
            &format!("/api/rules/{id}/expiry"),
            Some(&json!({"expires_at": null})),
        )
        .await;
    assert_eq!(reply.json()["expires_at"], Value::Null);
    let past = api
        .send(
            "PUT",
            &format!("/api/rules/{id}/expiry"),
            Some(&json!({"expires_at": 1})),
        )
        .await;
    assert_eq!(past.status, 422);

    let deleted = api.send("DELETE", &format!("/api/rules/{id}"), None).await;
    assert_eq!(deleted.status, 200);
    assert_eq!(deleted.json()["id"], id);
    assert_eq!(
        api.send("DELETE", &format!("/api/rules/{id}"), None)
            .await
            .status,
        404
    );
    assert_eq!(
        api.send(
            "PUT",
            "/api/rules/999/expiry",
            Some(&json!({"expires_at": null}))
        )
        .await
        .status,
        404
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn invalid_rules_are_refused() {
    let api = start().await;
    for body in [
        json!({"scope": {"type": "global"}, "pattern": "*.com", "effect": "allow"}),
        json!({"scope": {"type": "global"}, "pattern": "example.com", "effect": "maybe"}),
        json!({"scope": {"type": "everyone"}, "pattern": "example.com", "effect": "allow"}),
        json!({"scope": {"type": "workspace", "workspace": "tauri"}, "pattern": "example.com", "effect": "allow"}),
        json!({"scope": {"type": "global"}, "pattern": "example.com", "effect": "allow", "expires_at": 1}),
        json!({"scope": {"type": "global"}, "pattern": "example.com", "effect": "allow", "id": 1}),
    ] {
        let reply = api.send("POST", "/api/rules", Some(&body)).await;
        assert_eq!(reply.status, 422, "{body}: {}", reply.body);
    }
    assert_eq!(api.get("/api/rules").await.json()["rules"], json!([]));
    api.running.shutdown().await;
}

#[tokio::test]
async fn rule_input_is_normalised_not_refused() {
    let api = start().await;
    let reply = api
        .send(
            "POST",
            "/api/rules",
            Some(&json!({"scope": {"type": "global"}, "pattern": " *.Bücher.EXAMPLE.org. ", "effect": "allow"})),
        )
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    let rule = reply.json();
    assert_eq!(rule["pattern"], "*.xn--bcher-kva.example.org");
    assert_eq!(rule["pattern_kind"], "suffix");
    for (pattern, field) in [
        ("https://example.com/", "pattern: "),
        ("example.com:8443", "pattern: "),
        ("a b", "pattern: "),
    ] {
        let reply = api
            .send(
                "POST",
                "/api/rules",
                Some(&json!({"scope": {"type": "global"}, "pattern": pattern, "effect": "allow"})),
            )
            .await;
        assert_eq!(reply.status, 422, "{pattern}");
        assert!(
            reply.json()["message"].as_str().unwrap().starts_with(field),
            "{pattern}: {}",
            reply.body
        );
    }
    let public = api
        .send(
            "POST",
            "/api/rules",
            Some(&json!({"scope": {"type": "global"}, "pattern": "*.CO.UK", "effect": "allow"})),
        )
        .await;
    assert_eq!(public.status, 422);
    // The same normaliser serves an approval's suffix.
    let id = api.request("box", "www.github.com");
    let approved = api
        .send(
            "POST",
            &format!("/api/pending/{id}/approve"),
            Some(&json!({"suffix": "*.GitHub.com"})),
        )
        .await;
    assert_eq!(approved.status, 200, "{}", approved.body);
    assert_eq!(approved.json()["rule"]["pattern"], "*.github.com");
    let bad = api
        .send(
            "POST",
            &format!(
                "/api/pending/{}/approve",
                api.request("box", "x.example.org")
            ),
            Some(&json!({"suffix": "example.org:80"})),
        )
        .await;
    assert_eq!(bad.status, 422);
    assert!(
        bad.json()["message"]
            .as_str()
            .unwrap()
            .starts_with("suffix: "),
        "{}",
        bad.body
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_method_a_route_does_not_serve_answers_405_with_an_allow_header_never_500() {
    let api = start().await;
    let spec: Value = serde_json::from_str(&puddle_api::openapi_json()).unwrap();
    let mut checked = 0;
    for (path, item) in spec["paths"].as_object().unwrap() {
        let served: Vec<String> = item
            .as_object()
            .unwrap()
            .keys()
            .map(|m| m.to_uppercase())
            .collect();
        let concrete = path
            .split('/')
            .map(|segment| {
                if segment.starts_with('{') {
                    "x"
                } else {
                    segment
                }
            })
            .collect::<Vec<_>>()
            .join("/");
        for method in ["GET", "POST", "PUT", "PATCH", "DELETE"] {
            if served.iter().any(|m| m == method) {
                continue;
            }
            let reply = api.send(method, &concrete, Some(&json!({}))).await;
            assert_eq!(reply.status, 405, "{method} {path}: {}", reply.body);
            let allow = reply.header("allow").unwrap_or_default().to_owned();
            assert!(
                served.iter().all(|m| allow.contains(m.as_str())),
                "{method} {path}: Allow is {allow:?}, the spec serves {served:?}"
            );
            checked += 1;
        }
    }
    assert!(checked > 100, "only {checked} wrong-method calls were made");
    api.running.shutdown().await;
}
