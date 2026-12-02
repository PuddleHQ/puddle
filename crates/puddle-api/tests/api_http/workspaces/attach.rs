// SPDX-License-Identifier: AGPL-3.0-or-later
//! Attach in the browser and the desktop, and the trust switch.

use super::*;

#[tokio::test]
async fn attach_needs_a_running_workspace() {
    let api = start().await;
    created(&api, "web").await;
    for mode in ["desktop", "browser"] {
        let reply = api
            .send(
                "POST",
                "/api/workspaces/web/attach",
                Some(&json!({"mode": mode})),
            )
            .await;
        assert_eq!(reply.status, 409, "{mode}");
        assert!(
            reply.json()["message"]
                .as_str()
                .unwrap()
                .contains("start it first")
        );
    }
    assert_eq!(api.launcher.opened().len(), 0);
    api.running.shutdown().await;
}

#[tokio::test]
async fn browser_attach_opens_the_window_through_the_launcher_and_answers_opened() {
    let api = start().await;
    running(&api, "web").await;
    let reply = api
        .send(
            "POST",
            "/api/workspaces/web/attach",
            Some(&json!({"mode": "browser"})),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(
        reply.json(),
        json!({"opened": true, "message": null, "open_uri": null})
    );
    assert_eq!(
        api.launcher.browsers_opened(),
        [WorkspaceId::new("web").unwrap()]
    );
    assert_eq!(api.launcher.opened().len(), 0);
    // A browser attach needs no SSH: it works while direct SSH is off.
    assert_eq!(
        api.get("/api/workspaces/web").await.json()["direct_ssh"],
        false
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn desktop_attach_opens_the_editor_when_direct_ssh_is_on() {
    let api = start().await;
    running(&api, "web").await;
    allow_direct_ssh(&api, "web").await;
    let reply = api
        .send(
            "POST",
            "/api/workspaces/web/attach",
            Some(&json!({"mode": "desktop"})),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    // The link follows the workspace's ssh host and start folder, so a client on another machine
    // can open the editor itself.
    assert_eq!(
        reply.json(),
        json!({
            "opened": true,
            "message": null,
            "open_uri": "vscode://vscode-remote/ssh-remote+puddle-web/workspace"
        })
    );
    assert_eq!(api.launcher.opened(), [WorkspaceId::new("web").unwrap()]);
    api.running.shutdown().await;
}

/// A browser signed in from another computer asks to open a workspace in an editor. Whatever
/// the host would open (VS Code through its `code` command, or an editor window) would open on the
/// host's own screen, connected to the workspace, and not on the asker's; and the ssh link only
/// works on the host. So the host opens nothing and sends no link, for either mode.
#[tokio::test]
async fn an_attach_from_a_signed_in_browser_opens_nothing_on_the_host() {
    use crate::sign_in::{HOST, Req, access_token, head, password};
    let mut config = puddle_api::ApiConfig::default();
    config.remote = Some(puddle_api::Remote::new(
        puddle_api::RemoteServing::new(vec![puddle_api::PublicHost::parse(HOST).unwrap()], None)
            .unwrap(),
    ));
    let api = crate::common::start_with(config).await;
    running(&api, "web").await;
    allow_direct_ssh(&api, "web").await;
    let addr = api.addr;
    let send = |method: &str, path: &str, req: &Req<'_>, body: &Value| {
        let request = head(method, path, req, Some(body));
        async move { crate::common::raw(addr, request.as_bytes()).await }
    };
    let setup = send(
        "POST",
        "/api/auth/setup",
        &Req::page(),
        &json!({"name": "Tijs", "password": password()}),
    )
    .await;
    assert_eq!(setup.status, 201, "{setup:?}");
    let browser = access_token(&setup);

    for mode in ["desktop", "browser"] {
        let reply = send(
            "POST",
            "/api/workspaces/web/attach",
            &Req::bearer(&browser),
            &json!({"mode": mode}),
        )
        .await;
        assert_eq!(reply.status, 200, "{mode}: {reply:?}");
        let answer = reply.json();
        assert_eq!(answer["opened"], false, "{mode}: {answer}");
        assert_eq!(answer["open_uri"], Value::Null, "{mode}: {answer}");
        assert!(
            answer["message"]
                .as_str()
                .is_some_and(|m| m.contains("computer Puddle runs on")),
            "{mode}: {answer}"
        );
    }
    assert_eq!(
        api.launcher.opened().len(),
        0,
        "no VS Code started on the host"
    );
    assert_eq!(
        api.launcher.browsers_opened().len(),
        0,
        "no window opened on the host"
    );

    // Control: the same attach from the host itself (the install token) does open.
    let local = api
        .send(
            "POST",
            "/api/workspaces/web/attach",
            Some(&json!({"mode": "desktop"})),
        )
        .await;
    assert_eq!(local.status, 200, "{}", local.body);
    assert_eq!(local.json()["opened"], true);
    assert_eq!(api.launcher.opened(), [WorkspaceId::new("web").unwrap()]);
    api.running.shutdown().await;
}

async fn allow_direct_ssh(api: &Api, workspace: &str) {
    let reply = api
        .send(
            "PUT",
            &format!("/api/settings/workspaces/{workspace}"),
            Some(&json!({"overrides": {"direct_ssh": true}})),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
}

#[tokio::test]
async fn desktop_attach_is_refused_while_direct_ssh_is_off() {
    let api = start().await;
    running(&api, "web").await;
    let reply = api
        .send(
            "POST",
            "/api/workspaces/web/attach",
            Some(&json!({"mode": "desktop"})),
        )
        .await;
    assert_eq!(reply.status, 409, "{}", reply.body);
    assert!(
        reply.json()["message"]
            .as_str()
            .unwrap()
            .contains("direct SSH is off"),
        "{}",
        reply.body
    );
    assert_eq!(api.launcher.opened().len(), 0, "nothing was launched");
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_workspace_is_trusted_by_its_own_switch_or_the_global_default() {
    let api = start().await;
    running(&api, "web").await;
    running(&api, "db").await;
    let direct = |name: &'static str| {
        let api = &api;
        async move { api.get(&format!("/api/workspaces/{name}")).await.json()["direct_ssh"].clone() }
    };
    assert_eq!(
        (direct("web").await, direct("db").await),
        (json!(false), json!(false))
    );

    allow_direct_ssh(&api, "web").await;
    assert_eq!(
        (direct("web").await, direct("db").await),
        (json!(true), json!(false))
    );

    let reply = api
        .send(
            "PUT",
            "/api/settings",
            Some(&json!({"workspace_defaults": {"direct_ssh": true}})),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(
        (direct("web").await, direct("db").await),
        (json!(true), json!(true))
    );

    // An override of off beats the global default.
    let reply = api
        .send(
            "PUT",
            "/api/settings/workspaces/db",
            Some(&json!({"overrides": {"direct_ssh": false}})),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(direct("db").await, json!(false));
    let list = api.get("/api/workspaces").await.json();
    let flags: Vec<_> = list["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["direct_ssh"].clone())
        .collect();
    assert!(
        flags.contains(&json!(true)) && flags.contains(&json!(false)),
        "{flags:?}"
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn changing_settings_tells_the_workspaces_service() {
    let api = start().await;
    api.own("web");
    assert_eq!(api.workspaces.settings_changes(), 0);
    allow_direct_ssh(&api, "web").await;
    assert_eq!(api.workspaces.settings_changes(), 1);
    let reply = api
        .send(
            "PUT",
            "/api/settings",
            Some(&json!({"workspace_defaults": {"direct_ssh": true}})),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(api.workspaces.settings_changes(), 2);
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_desktop_that_cannot_open_says_why() {
    let api = start().await;
    running(&api, "web").await;
    allow_direct_ssh(&api, "web").await;
    api.launcher.fail_next("VS Code is not installed");
    let reply = api
        .send(
            "POST",
            "/api/workspaces/web/attach",
            Some(&json!({"mode": "desktop"})),
        )
        .await;
    assert_eq!(reply.status, 200);
    assert_eq!(
        reply.json(),
        json!({
            "opened": false,
            "message": "VS Code is not installed",
            "open_uri": "vscode://vscode-remote/ssh-remote+puddle-web/workspace"
        })
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_browser_window_that_cannot_open_says_why() {
    let api = start().await;
    running(&api, "web").await;
    api.launcher.fail_next("the editor gave no session");
    let reply = api
        .send(
            "POST",
            "/api/workspaces/web/attach",
            Some(&json!({"mode": "browser"})),
        )
        .await;
    assert_eq!(reply.status, 200);
    assert_eq!(
        reply.json(),
        json!({"opened": false, "message": "the editor gave no session", "open_uri": null})
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn attach_refuses_unknown_modes_and_fields() {
    let api = start().await;
    running(&api, "web").await;
    for body in [
        json!({"mode": "emacs"}),
        json!({}),
        json!({"mode": "desktop", "x": 1}),
    ] {
        let reply = api
            .send("POST", "/api/workspaces/web/attach", Some(&body))
            .await;
        assert_eq!(reply.status, 422, "{body}");
    }
    api.running.shutdown().await;
}
