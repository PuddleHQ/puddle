// SPDX-License-Identifier: AGPL-3.0-or-later
//! A workspace's repository rows and switches, and the identity a new workspace gets.

use super::*;

#[tokio::test]
async fn a_new_workspace_starts_with_its_own_repository_and_the_default_switches() {
    let api = start().await;
    workspace(&api, "shop").await;
    let fresh = api.get("/api/workspaces/shop/git").await.json();
    assert_eq!(fresh["only_push_listed"], true);
    assert_eq!(fresh["only_pull_listed"], false);
    // A new workspace starts with its own repository, Pull and Push on.
    assert_eq!(fresh["repos"].as_array().unwrap().len(), 1);
    assert_eq!(fresh["repos"][0]["repo"], "api");
    assert_eq!(api.get("/api/workspaces/other/git").await.status, 404);
    api.running.shutdown().await;
}

/// The body that adds `acme/docs` to `shop`'s table, spelled in mixed case.
fn add_docs() -> Value {
    json!({"host": "GitHub.com", "owner": "Acme", "repo": "Docs.git", "pull": true, "push": true})
}

/// An API with `shop` and the row for `acme/docs` added; gives the row's id.
async fn api_with_a_docs_row() -> (Api, i64) {
    let api = start().await;
    workspace(&api, "shop").await;
    let row = api
        .send("POST", "/api/workspaces/shop/git/repos", Some(&add_docs()))
        .await;
    assert_eq!(row.status, 201, "{}", row.body);
    let id = row.json()["id"].as_i64().unwrap();
    (api, id)
}

#[tokio::test]
async fn a_repository_row_is_added_normalised_and_a_duplicate_or_odd_one_is_refused() {
    let api = start().await;
    workspace(&api, "shop").await;
    let row = api
        .send("POST", "/api/workspaces/shop/git/repos", Some(&add_docs()))
        .await;
    assert_eq!(row.status, 201, "{}", row.body);
    let row = row.json();
    assert_eq!(
        (
            row["host"].as_str(),
            row["owner"].as_str(),
            row["repo"].as_str()
        ),
        (Some("github.com"), Some("acme"), Some("docs"))
    );
    assert_eq!(
        api.send("POST", "/api/workspaces/shop/git/repos", Some(&add_docs()))
            .await
            .status,
        409
    );
    let odd =
        json!({"host": "github.com", "owner": "acme", "repo": "../x", "pull": true, "push": true});
    assert_eq!(
        api.send("POST", "/api/workspaces/shop/git/repos", Some(&odd))
            .await
            .status,
        422
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_repository_row_keeps_why_a_push_to_it_cannot_succeed() {
    let api = start().await;
    workspace(&api, "shop").await;
    let archived = json!({
        "host": "github.com", "owner": "acme", "repo": "old",
        "pull": true, "push": false, "push_block": "archived"
    });
    let row = api
        .send("POST", "/api/workspaces/shop/git/repos", Some(&archived))
        .await;
    assert_eq!(row.status, 201, "{}", row.body);
    assert_eq!(row.json()["push_block"], "archived");
    let id = row.json()["id"].as_i64().unwrap();
    let plain = api
        .send("POST", "/api/workspaces/shop/git/repos", Some(&add_docs()))
        .await;
    assert_eq!(plain.json()["push_block"], Value::Null);
    // The table read shows it on the row, and a toggle change keeps it.
    api.send(
        "PUT",
        &format!("/api/workspaces/shop/git/repos/{id}"),
        Some(&json!({"pull": false, "push": false})),
    )
    .await;
    let git = api.get("/api/workspaces/shop/git").await.json();
    let blocks: Vec<(&str, &Value)> = git["repos"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["repo"].as_str().unwrap(), &r["push_block"]))
        .collect();
    assert!(blocks.contains(&("old", &json!("archived"))), "{blocks:?}");
    assert!(blocks.contains(&("docs", &Value::Null)), "{blocks:?}");
    let odd = json!({
        "host": "github.com", "owner": "acme", "repo": "x",
        "pull": true, "push": false, "push_block": "locked"
    });
    assert_eq!(
        api.send("POST", "/api/workspaces/shop/git/repos", Some(&odd))
            .await
            .status,
        422
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_repository_rows_pull_and_push_toggle() {
    let (api, id) = api_with_a_docs_row().await;
    let toggled = api
        .send(
            "PUT",
            &format!("/api/workspaces/shop/git/repos/{id}"),
            Some(&json!({"pull": false, "push": true})),
        )
        .await;
    assert_eq!(
        (
            toggled.json()["pull"].clone(),
            toggled.json()["push"].clone()
        ),
        (json!(false), json!(true))
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn the_only_listed_switches_change_one_at_a_time() {
    let api = start().await;
    workspace(&api, "shop").await;
    let switched = api
        .send(
            "PUT",
            "/api/workspaces/shop/git/switches",
            Some(&json!({"only_pull_listed": true})),
        )
        .await
        .json();
    assert_eq!(
        (
            switched["only_push_listed"].clone(),
            switched["only_pull_listed"].clone()
        ),
        (json!(true), json!(true))
    );
    let off = api
        .send(
            "PUT",
            "/api/workspaces/shop/git/switches",
            Some(&json!({"only_push_listed": false})),
        )
        .await
        .json();
    assert_eq!(
        (
            off["only_push_listed"].clone(),
            off["only_pull_listed"].clone()
        ),
        (json!(false), json!(true))
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn changing_the_only_listed_switches_is_in_the_activity_log() {
    let api = start().await;
    workspace(&api, "shop").await;
    for body in [
        json!({"only_pull_listed": true}),
        json!({"only_push_listed": false, "use_default_pull": true}),
    ] {
        let reply = api
            .send("PUT", "/api/workspaces/shop/git/switches", Some(&body))
            .await;
        assert_eq!(reply.status, 200, "{}", reply.body);
    }
    let seen: Vec<_> = ops(&api)
        .await
        .into_iter()
        .filter(|(op, ..)| op != "identity_created")
        .collect();
    assert_eq!(
        seen,
        [
            (
                "git_switches_changed".to_owned(),
                json!("shop"),
                json!("pull: only listed repositories")
            ),
            (
                "git_switches_changed".to_owned(),
                json!("shop"),
                json!("push: not only listed repositories, pull: back to the default")
            ),
        ]
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_repository_row_is_deleted_once_and_then_is_a_404() {
    let (api, id) = api_with_a_docs_row().await;
    assert_eq!(
        api.send(
            "DELETE",
            &format!("/api/workspaces/shop/git/repos/{id}"),
            None
        )
        .await
        .status,
        204
    );
    assert_eq!(
        api.send(
            "DELETE",
            &format!("/api/workspaces/shop/git/repos/{id}"),
            None
        )
        .await
        .status,
        404
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn changes_reach_the_event_stream_and_no_secret_is_on_the_wire() {
    let api = start().await;
    workspace(&api, "shop").await;
    let mut stream = Stream::open(&api, "").await;
    let work = make(&api, "Work", &["acme"], false).await;
    api.send(
        "POST",
        "/api/workspaces/shop/identities",
        Some(&json!({"identity": work})),
    )
    .await;
    stream
        .read_until(|b| b.contains("workspace_git_changed"))
        .await;
    let kinds: Vec<_> = stream
        .data()
        .iter()
        .map(|d| d["type"].as_str().unwrap().to_owned())
        .collect();
    assert!(kinds.iter().any(|k| k == "identities_changed"), "{kinds:?}");
    let git = stream
        .data()
        .into_iter()
        .find(|d| d["type"] == "workspace_git_changed")
        .unwrap();
    assert_eq!(git["workspace"], "shop");

    let all = api.get("/api/identities").await.body;
    let spec = format!(
        "{}{}",
        api.get("/api/identities").await.body,
        api.get("/api/workspaces/shop/git").await.body
    );
    for text in [&all, &spec] {
        for word in ["token", "password", "secret"] {
            assert!(!text.to_lowercase().contains(word), "{word} in {text}");
        }
    }
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_new_workspace_gets_the_identity_that_covers_its_repository_and_lists_it() {
    let api = start().await;
    let _personal = make(&api, "Personal", &[], true).await;
    let work = make(&api, "Work", &["acme"], false).await;
    workspace(&api, "shop").await;

    let git = api.get("/api/workspaces/shop/git").await.json();
    let attached: Vec<_> = git["identities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_i64().unwrap())
        .collect();
    assert_eq!(attached, [work]);
    assert_eq!(git["repos"].as_array().unwrap().len(), 1);
    let row = &git["repos"][0];
    assert_eq!(
        (&row["host"], &row["owner"], &row["repo"]),
        (&json!("github.com"), &json!("acme"), &json!("api"))
    );
    assert_eq!((&row["pull"], &row["push"]), (&json!(true), &json!(true)));
    assert_eq!(git["only_push_listed"], true);
    assert_eq!(git["only_pull_listed"], false);
}

#[tokio::test]
async fn a_repository_address_puddle_cannot_read_still_makes_the_workspace_with_empty_git_settings()
{
    let api = start().await;
    let _work = make(&api, "Work", &["acme"], false).await;
    let reply = api
        .send(
            "POST",
            "/api/workspaces",
            Some(&json!({"name": "odd", "repositories": [{"url": "https://github.com/a/b/c"}]})),
        )
        .await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    let answer = reply.json()["identities"][0].clone();
    assert_eq!(answer["basis"], "none");
    assert!(
        answer["warning"]
            .as_str()
            .unwrap()
            .contains("cannot tell which repository https://github.com/a/b/c is"),
        "{answer}"
    );
    api.workspaces.idle().await;
    let git = api.get("/api/workspaces/odd/git").await.json();
    assert_eq!(git["identities"], json!([]));
    assert_eq!(git["repos"], json!([]));
}

#[tokio::test]
async fn creating_a_workspace_says_which_identity_it_got_and_warns_only_when_none_covers_it() {
    let api = start().await;
    // Nobody: no identity, and the answer says so.
    let none = workspace(&api, "alone").await;
    assert_eq!(none["identities"][0]["basis"], "none");
    assert_eq!(none["identities"][0]["identity"], Value::Null);
    assert!(
        none["identities"][0]["warning"]
            .as_str()
            .unwrap()
            .contains("no default identity")
    );

    // The default covers a different owner: it is attached, with a warning naming it and the place.
    let _gitlab = make(&api, "Personal", &["me"], false).await;
    let default = workspace(&api, "fallback").await;
    assert_eq!(default["identities"][0]["basis"], "default");
    assert_eq!(default["identities"][0]["identity"], "Personal");
    let warning = default["identities"][0]["warning"].as_str().unwrap();
    assert!(
        warning.contains("Personal") && warning.contains("github.com/acme"),
        "{warning}"
    );
    let git = api.get("/api/workspaces/fallback/git").await.json();
    assert_eq!(git["identities"][0]["label"], "Personal");

    // One that covers acme wins and there is nothing to warn about; a plain read has no field.
    let _work = make(&api, "Work", &["acme"], false).await;
    let covered = workspace(&api, "covered").await;
    assert_eq!(covered["identities"][0]["basis"], "covers");
    assert_eq!(covered["identities"][0]["identity"], "Work");
    assert_eq!(covered["identities"][0]["warning"], Value::Null);
    let read = api.get("/api/workspaces/covered").await.json();
    assert_eq!(
        read["identities"],
        json!([]),
        "only creating answers with them"
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn the_default_switches_are_read_changed_inherited_and_overridden_per_workspace() {
    let api = start().await;
    let defaults = api.get("/api/identities/git-defaults").await.json();
    assert_eq!(
        defaults,
        json!({"only_push_listed": true, "only_pull_listed": false})
    );

    workspace(&api, "before").await;
    let changed = api
        .send(
            "PUT",
            "/api/identities/git-defaults",
            Some(&json!({"only_pull_listed": true})),
        )
        .await;
    assert_eq!(changed.status, 200, "{}", changed.body);
    assert_eq!(
        changed.json(),
        json!({"only_push_listed": true, "only_pull_listed": true})
    );

    // An existing workspace that set nothing follows; a new one starts on it.
    workspace(&api, "after").await;
    for name in ["before", "after"] {
        let git = api.get(&format!("/api/workspaces/{name}/git")).await.json();
        assert_eq!(git["only_pull_listed"], true, "{name}");
        assert_eq!(git["only_push_listed"], true, "{name}");
    }

    // The workspace's own switch wins over later changes of the default.
    let own = api
        .send(
            "PUT",
            "/api/workspaces/after/git/switches",
            Some(&json!({"only_pull_listed": false})),
        )
        .await;
    assert_eq!(own.status, 200, "{}", own.body);
    api.send(
        "PUT",
        "/api/identities/git-defaults",
        Some(&json!({"only_push_listed": false, "only_pull_listed": true})),
    )
    .await;
    let after = api.get("/api/workspaces/after/git").await.json();
    assert_eq!(
        (&after["only_push_listed"], &after["only_pull_listed"]),
        (&json!(false), &json!(false)),
        "push follows the default, pull is the workspace's own"
    );
    let before = api.get("/api/workspaces/before/git").await.json();
    assert_eq!(before["only_pull_listed"], true);

    // A body that is not the two booleans is refused.
    let bad = api
        .send(
            "PUT",
            "/api/identities/git-defaults",
            Some(&json!({"only_push_listed": "yes"})),
        )
        .await;
    assert_eq!(bad.status, 422, "{}", bad.body);
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_switch_goes_back_to_following_the_default_and_the_view_says_which_ones_follow() {
    let api = start().await;
    workspace(&api, "w").await;
    let put = |body: Value| {
        let api = &api;
        async move {
            api.send("PUT", "/api/workspaces/w/git/switches", Some(&body))
                .await
        }
    };
    let git = api.get("/api/workspaces/w/git").await.json();
    assert_eq!(
        (&git["push_from"], &git["pull_from"]),
        (&json!("default"), &json!("default"))
    );

    let own = put(json!({"only_push_listed": false, "only_pull_listed": true}))
        .await
        .json();
    assert_eq!(
        (&own["push_from"], &own["pull_from"]),
        (&json!("own"), &json!("own"))
    );

    // Pull goes back to the default (off); push stays the workspace's own.
    let back = put(json!({"use_default_pull": true})).await;
    assert_eq!(back.status, 200, "{}", back.body);
    let back = back.json();
    assert_eq!(
        (&back["only_push_listed"], &back["push_from"]),
        (&json!(false), &json!("own"))
    );
    assert_eq!(
        (&back["only_pull_listed"], &back["pull_from"]),
        (&json!(false), &json!("default"))
    );
    api.send(
        "PUT",
        "/api/identities/git-defaults",
        Some(&json!({"only_pull_listed": true})),
    )
    .await;
    let after = api.get("/api/workspaces/w/git").await.json();
    assert_eq!(
        after["only_pull_listed"], true,
        "it follows the default now"
    );

    // Setting and dropping the same switch in one request says which one is contradictory.
    let both = put(json!({"only_push_listed": true, "use_default_push": true})).await;
    assert_eq!(both.status, 422, "{}", both.body);
    assert!(both.body.contains("push"), "{}", both.body);
    let unchanged = api.get("/api/workspaces/w/git").await.json();
    assert_eq!(
        unchanged["only_push_listed"], false,
        "a refusal changes nothing"
    );
    api.running.shutdown().await;
}
