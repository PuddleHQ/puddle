// SPDX-License-Identifier: AGPL-3.0-or-later
//! Rename, odd names and lookup.

use super::*;

async fn rename(api: &Api, id: &str, body: &Value) -> Reply {
    api.send("PATCH", &format!("/api/workspaces/{id}"), Some(body))
        .await
}

async fn lookup(api: &Api, q: &str) -> Reply {
    let q: String = q
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    api.get(&format!("/api/workspaces/lookup?q={q}")).await
}

#[tokio::test]
async fn a_running_workspace_is_renamed_without_touching_its_id_or_state() {
    let api = start().await;
    running(&api, "web").await;
    let reply = rename(&api, "web", &json!({"name": "  Web shop "})).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let ws = reply.json();
    assert_eq!(
        (&ws["id"], &ws["name"], &ws["status"], &ws["busy"]),
        (
            &json!("web"),
            &json!("Web shop"),
            &json!("running"),
            &Value::Null
        )
    );
    assert!(ws.get("display_name").is_none(), "{ws}");
    // Every read shows it, and the id in paths is still the old one.
    assert_eq!(
        api.get("/api/workspaces/web").await.json()["name"],
        "Web shop"
    );
    let list = api.get("/api/workspaces").await.json();
    assert_eq!(list["workspaces"][0]["name"], "Web shop");
    // Naming it the same again, in other case, is not a clash with itself.
    assert_eq!(
        rename(&api, "web", &json!({"name": "WEB SHOP"}))
            .await
            .status,
        200
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_rename_that_clashes_with_another_workspace_is_a_409_ignoring_case() {
    let api = start().await;
    created(&api, "web").await;
    created(&api, "docs").await;
    assert_eq!(
        rename(&api, "web", &json!({"name": "Handbook"}))
            .await
            .status,
        200
    );
    for taken in ["handbook", "HANDBOOK "] {
        let reply = rename(&api, "docs", &json!({"name": taken})).await;
        assert_eq!(reply.status, 409, "{taken}: {}", reply.body);
        assert_eq!(reply.error(), "conflict");
        assert!(
            reply.json()["message"]
                .as_str()
                .unwrap()
                .contains("already called Handbook")
        );
    }
    // A workspace renamed away from "web" frees that name for another to take.
    assert_eq!(
        rename(&api, "docs", &json!({"name": "web"})).await.status,
        200
    );
    // "Handbook" is not free for a new workspace while a workspace has it.
    let create = api
        .send(
            "POST",
            "/api/workspaces",
            Some(&json!({"name": "handbook", "repositories": [{"url": REPO}]})),
        )
        .await;
    assert_eq!(create.status, 409, "{}", create.body);
    let taken_by_rename = api
        .send(
            "POST",
            "/api/workspaces",
            Some(&json!({"name": "web", "repositories": [{"url": REPO}]})),
        )
        .await;
    assert_eq!(taken_by_rename.status, 409, "{}", taken_by_rename.body);
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_rename_is_refused_while_the_workspace_is_created_or_deleted() {
    let api = start().await;
    api.workspaces.hold();
    create(&api, "web").await;
    let reply = rename(&api, "web", &json!({"name": "Web"})).await;
    assert_eq!(reply.status, 409, "{}", reply.body);
    api.workspaces.release();
    api.workspaces.idle().await;
    assert_eq!(
        rename(&api, "web", &json!({"name": "Web"})).await.status,
        200
    );
    // Starting and stopping are not in the way: only the name changes. The create ended
    // running, so stop it first.
    assert_eq!(post(&api, "/api/workspaces/web/stop").await.status, 202);
    api.workspaces.idle().await;
    api.workspaces.hold();
    assert_eq!(post(&api, "/api/workspaces/web/start").await.status, 202);
    let during = rename(&api, "web", &json!({"name": "Web 2"})).await;
    assert_eq!(during.status, 200, "{}", during.body);
    assert_eq!(during.json()["busy"], "starting");
    api.workspaces.release();
    api.workspaces.idle().await;
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_rename_refuses_bad_names_and_bodies_and_unknown_workspaces() {
    let api = start().await;
    created(&api, "web").await;
    let long = "a".repeat(61);
    for body in [
        json!({"name": ""}),
        json!({"name": "   "}),
        json!({"name": long}),
        json!({"name": "two\nlines"}),
        json!({"name": null}),
        // The retired field, a missing field and an extra one are refused, never a reset.
        json!({"display_name": "x"}),
        json!({}),
        json!({"name": "x", "display_name": "y"}),
        json!({"name": 5}),
    ] {
        let reply = rename(&api, "web", &body).await;
        assert_eq!(reply.status, 422, "{body}: {}", reply.body);
    }
    assert_eq!(api.get("/api/workspaces/web").await.json()["name"], "web");
    let empty = rename(&api, "web", &json!({"name": " "})).await.json();
    assert_eq!(empty["field"], "name", "{empty}");
    assert_eq!(
        rename(&api, "ghost", &json!({"name": "x"})).await.status,
        404
    );
    // A name is never looked up: it is no id.
    assert_eq!(
        rename(&api, "Not_An_Id", &json!({"name": "x"}))
            .await
            .status,
        404
    );
    // Sixty characters, counted as characters, are accepted.
    let sixty = "\u{e9}".repeat(60);
    assert_eq!(
        rename(&api, "web", &json!({"name": sixty})).await.status,
        200
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_name_of_spaces_capitals_and_other_scripts_creates_a_workspace_known_by_its_id() {
    let api = start().await;
    let ws = create(&api, "  Shop API \u{fc}  ").await;
    assert_eq!(ws["name"], "Shop API \u{fc}");
    let id = ws["id"].as_str().unwrap().to_owned();
    assert_eq!(id, "shop-api");
    api.workspaces.idle().await;
    // Every call takes the id; the name is no path.
    assert_eq!(api.get("/api/workspaces/shop-api").await.status, 200);
    assert_eq!(
        api.get("/api/workspaces/Shop%20API%20%C3%BC").await.status,
        404
    );
    // The same name in other case is a clash.
    let reply = api
        .send(
            "POST",
            "/api/workspaces",
            Some(&json!({"name": "shop api \u{dc}", "repositories": [{"url": REPO}]})),
        )
        .await;
    assert_eq!(reply.status, 409, "{}", reply.body);
    assert_eq!(reply.error(), "conflict");
    // Another name that makes the same label is its own workspace, with an id of its own.
    let second = create(&api, "shop-api").await;
    assert_eq!(
        (second["name"].as_str(), second["id"].as_str()),
        (Some("shop-api"), Some("shop-api-2"))
    );
    api.workspaces.idle().await;
    // A name no DNS label could hold still creates, with an id of its own.
    let other = create(&api, "\u{65e5}\u{672c}\u{8a9e}").await;
    assert_eq!(other["name"], "\u{65e5}\u{672c}\u{8a9e}");
    assert!(
        other["id"].as_str().unwrap().starts_with("workspace-"),
        "{other}"
    );
    // The events of one workspace are asked for by its id.
    let _stream = Stream::open(&api, "?workspace=shop-api").await;
    api.workspaces.idle().await;
    api.running.shutdown().await;
}

#[tokio::test]
async fn create_takes_text_the_old_rules_refused_and_checks_only_the_text_rules() {
    let api = start().await;
    // Reserved shell names and a leading `m--` were names that could not be; as text they are fine.
    for name in ["tauri", "m--a", "A_b", "a.b"] {
        let ws = create(&api, name).await;
        assert_eq!(ws["name"], name);
        api.workspaces.idle().await;
    }
    // "A_b" and "a.b" make the same label: the second gets a number.
    let ids = api.get("/api/workspaces").await.json();
    let ids: Vec<&str> = ids["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&"a-b") && ids.contains(&"a-b-2"), "{ids:?}");
    let ids: Vec<String> = api.get("/api/workspaces").await.json()["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["id"].as_str().unwrap().to_owned())
        .collect();
    assert!(
        !ids.iter()
            .any(|i| ["tauri", "ipc", "asset"].contains(&i.as_str())),
        "{ids:?}"
    );
    assert!(ids.iter().all(|i| !i.starts_with("m--")), "{ids:?}");
    api.running.shutdown().await;
}

#[tokio::test]
async fn lookup_answers_one_none_or_two() {
    let api = start().await;
    created(&api, "Shop API \u{fc}").await;
    created(&api, "docs").await;
    // One: an exact id, or a name ignoring case and the spaces at the ends.
    for q in ["shop-api", "shop api \u{dc}", " SHOP API \u{fc} "] {
        let reply = lookup(&api, q).await;
        assert_eq!(reply.status, 200, "{q}: {}", reply.body);
        assert_eq!(
            reply.json(),
            json!({"id": "shop-api", "name": "Shop API \u{fc}"})
        );
    }
    assert_eq!(
        lookup(&api, "docs").await.json(),
        json!({"id": "docs", "name": "docs"})
    );
    // None.
    let none = lookup(&api, "nothing").await;
    assert_eq!(none.status, 404, "{}", none.body);
    assert_eq!(none.error(), "not_found");
    // Empty text is a mistake, not "nothing".
    assert_eq!(lookup(&api, " ").await.status, 422);
    let extra = api.get("/api/workspaces/lookup?q=a&x=1").await;
    assert_eq!(extra.status, 400, "{}", extra.body);
    // Two: a legacy id that is also another workspace's name.
    seed(&api, "legacy", WorkspaceStatus::Stopped, Unsaved::default());
    let mut other = WorkspaceRecord::new(
        WorkspaceId::new("k7m2x9qa").unwrap(),
        UserId::OWNER,
        DisplayName::parse("Another").unwrap(),
        Vec::new(),
    );
    other.status = WorkspaceStatus::Stopped;
    api.own(other.id.as_str());
    api.workspaces.seed(other, Unsaved::default());
    // The legacy workspace is renamed away from its id, then the other takes the id as its name.
    let first = rename(&api, "legacy", &json!({"name": "Legacy shop"})).await;
    assert_eq!(first.status, 200, "{}", first.body);
    let second = rename(&api, "k7m2x9qa", &json!({"name": "legacy"})).await;
    assert_eq!(second.status, 200, "{}", second.body);
    let both = lookup(&api, "legacy").await;
    assert_eq!(both.status, 409, "{}", both.body);
    let body = both.json();
    assert_eq!(body["error"], "conflict");
    assert_eq!(
        body["matches"],
        json!([
            {"id": "k7m2x9qa", "name": "legacy"},
            {"id": "legacy", "name": "Legacy shop"}
        ])
    );
    assert!(
        body["message"].as_str().unwrap().contains("use the id"),
        "{body}"
    );
    api.running.shutdown().await;
}
