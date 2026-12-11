// SPDX-License-Identifier: AGPL-3.0-or-later
//! No service, unreadable settings, session user and start folder.

use super::*;

#[tokio::test]
async fn without_a_workspaces_service_every_route_says_unavailable() {
    let api = start_without_workspaces().await;
    api.own("a");
    for (method, path, body) in [
        ("GET", "/api/workspaces", None),
        (
            "POST",
            "/api/workspaces",
            Some(json!({"name": "a", "repositories": [{"url": REPO}]})),
        ),
        ("GET", "/api/workspaces/a", None),
        ("GET", "/api/workspaces/lookup?q=a", None),
        ("PATCH", "/api/workspaces/a", Some(json!({"name": "A"}))),
        ("POST", "/api/workspaces/a/start", Some(json!({}))),
        ("POST", "/api/workspaces/a/stop", Some(json!({}))),
        ("POST", "/api/workspaces/a/reclaim", Some(json!({}))),
        ("POST", "/api/workspaces/a/reset-root-disk", Some(json!({}))),
        (
            "POST",
            "/api/workspaces/a/grow-root-disk",
            Some(json!({"size_mib": 20000})),
        ),
        ("GET", "/api/workspaces/a/delete-check", None),
        (
            "DELETE",
            "/api/workspaces/a",
            Some(json!({"confirm": true})),
        ),
        (
            "POST",
            "/api/workspaces/a/attach",
            Some(json!({"mode": "browser"})),
        ),
    ] {
        let reply = api.send(method, path, body.as_ref()).await;
        assert_eq!(reply.status, 503, "{method} {path}: {}", reply.body);
        assert_eq!(reply.error(), "unavailable");
    }
    api.running.shutdown().await;
}

#[tokio::test]
async fn unreadable_global_settings_are_reported_on_every_workspace_not_shown_as_off() {
    let api = start().await;
    running(&api, "web").await;
    api.settings.save_global(json!("not an object")).unwrap();
    for body in [
        api.get("/api/workspaces/web").await.json(),
        api.get("/api/workspaces").await.json()["workspaces"][0].clone(),
    ] {
        assert_eq!(body["direct_ssh"], false);
        let reason = body["settings_error"].as_str().unwrap();
        assert!(reason.contains("must be an object"), "{reason}");
        assert!(reason.contains("direct SSH counts as off"), "{reason}");
    }
    api.running.shutdown().await;
}

#[tokio::test]
async fn unreadable_workspace_settings_are_reported_on_that_workspace_only() {
    let api = start().await;
    running(&api, "web").await;
    running(&api, "db").await;
    api.settings
        .save_workspace(&WorkspaceId::new("web").unwrap(), json!([1]))
        .unwrap();
    assert!(api.get("/api/workspaces/web").await.json()["settings_error"].is_string());
    assert_eq!(
        api.get("/api/workspaces/db").await.json()["settings_error"],
        Value::Null
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn desktop_attach_names_the_unreadable_settings_instead_of_saying_direct_ssh_is_off() {
    let api = start().await;
    running(&api, "web").await;
    api.settings.save_global(json!(7)).unwrap();
    let reply = api
        .send(
            "POST",
            "/api/workspaces/web/attach",
            Some(&json!({"mode": "desktop"})),
        )
        .await;
    assert_eq!(reply.status, 409, "{}", reply.body);
    let message = reply.json()["message"].as_str().unwrap().to_owned();
    assert!(message.contains("settings cannot be read"), "{message}");
    assert!(!message.contains("direct SSH is off for this workspace"));
    assert_eq!(api.launcher.opened().len(), 0);
    api.running.shutdown().await;
}

#[tokio::test]
async fn the_session_user_is_set_and_read_back_and_only_agent_or_root_is_taken() {
    let api = start().await;
    running(&api, "web").await;
    assert_eq!(
        api.get("/api/workspaces/web").await.json()["session_user"],
        "agent"
    );
    let put = |body: Value| {
        let api = &api;
        async move {
            api.send("PUT", "/api/workspaces/web/session-user", Some(&body))
                .await
        }
    };
    let set = put(json!({"session_user": "root"})).await;
    assert_eq!(set.status, 200, "{}", set.body);
    assert_eq!(set.json()["session_user"], "root");
    assert_eq!(
        api.get("/api/workspaces/web").await.json()["session_user"],
        "root"
    );
    for body in [
        json!({"session_user": "vscode"}),
        json!({}),
        json!({"session_user": "agent", "x": 1}),
    ] {
        assert_eq!(put(body.clone()).await.status, 422, "{body}");
    }
    let missing = api
        .send(
            "PUT",
            "/api/workspaces/nope/session-user",
            Some(&json!({"session_user": "agent"})),
        )
        .await;
    assert_eq!(missing.status, 404, "{}", missing.body);
    api.running.shutdown().await;
}

async fn put_start_folder(api: &Api, id: &str, body: &Value) -> Reply {
    api.send(
        "PUT",
        &format!("/api/workspaces/{id}/start-folder"),
        Some(body),
    )
    .await
}

#[tokio::test]
async fn the_start_folder_is_set_read_back_and_reset_and_a_bad_path_says_which_rule() {
    let api = start().await;
    running(&api, "web").await;
    let set = put_start_folder(&api, "web", &json!({"path": "app/src"})).await;
    assert_eq!(set.status, 200, "{}", set.body);
    assert_eq!(
        set.json(),
        json!({"start_folder": "app/src", "exists": true})
    );
    assert_eq!(
        api.get("/api/workspaces/web").await.json()["start_folder"],
        "app/src"
    );
    let reset = put_start_folder(&api, "web", &json!({"path": null})).await;
    assert_eq!(reset.json(), json!({"start_folder": null, "exists": null}));

    for (path, rule) in [
        ("", "empty"),
        ("/abs", "leading /"),
        ("a/../b", ".."),
        ("a//b", "empty"),
        (".puddle/x", ".puddle"),
        ("a\\b", "\\"),
    ] {
        let refused = put_start_folder(&api, "web", &json!({"path": path})).await;
        assert_eq!(refused.status, 422, "{path}: {}", refused.body);
        assert!(refused.body.contains(rule), "{path}: {}", refused.body);
    }
    // The body must say the path, and nothing else.
    for body in [json!({}), json!({"path": "a", "x": 1})] {
        assert_eq!(
            put_start_folder(&api, "web", &body).await.status,
            422,
            "{body}"
        );
    }
    assert_eq!(
        put_start_folder(&api, "nope", &json!({"path": null}))
            .await
            .status,
        404
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_workspace_shows_its_accent_colour_and_a_colour_outside_the_palette_is_refused() {
    let api = start().await;
    running(&api, "web").await;
    running(&api, "db").await;
    assert_eq!(
        api.get("/api/workspaces/web").await.json()["accent"],
        Value::Null
    );

    let put = api
        .send(
            "PUT",
            "/api/settings/workspaces/web",
            Some(&json!({"overrides": {"accent": "teal"}})),
        )
        .await;
    assert_eq!(put.status, 200, "{}", put.body);
    let json = put.json();
    assert_eq!(json["overrides"]["accent"], "teal");
    assert_eq!(
        json["effective"]["accent"],
        json!({"value": "teal", "source": "workspace"})
    );
    assert_eq!(
        api.get("/api/workspaces/web").await.json()["accent"],
        "teal"
    );
    let listed = api.get("/api/workspaces").await.json();
    let accents: Vec<_> = listed["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| (w["id"].as_str().unwrap().to_owned(), w["accent"].clone()))
        .collect();
    assert!(
        accents.contains(&("web".to_owned(), json!("teal"))),
        "{accents:?}"
    );
    assert!(
        accents.contains(&("db".to_owned(), Value::Null)),
        "{accents:?}"
    );

    let bad = api
        .send(
            "PUT",
            "/api/settings/workspaces/web",
            Some(&json!({"overrides": {"accent": "#ff0000"}})),
        )
        .await;
    assert!(bad.status == 400 || bad.status == 422, "{}", bad.body);
    assert_eq!(
        api.get("/api/workspaces/web").await.json()["accent"],
        "teal"
    );
    api.running.shutdown().await;
}
