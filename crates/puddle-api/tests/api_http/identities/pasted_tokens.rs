// SPDX-License-Identifier: AGPL-3.0-or-later
//! Pasted tokens of identities and the activity log of identity changes.

use super::*;

fn pasted(label: &str, id: &str, owners: &[&str], rest: bool) -> Value {
    let mut body = body(label, owners, rest);
    body["credentials"][0]["source"] =
        json!({"kind": "stored", "id": id, "host": "github.com", "org": null});
    body
}

async fn paste(api: &Api) -> String {
    let reply = api
        .send(
            "POST",
            "/api/credentials/stored",
            Some(&json!({"host": "github.com", "token": "CANARY-token-1"})),
        )
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    reply.json()["source"]["id"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn deleting_an_identity_removes_its_pasted_token_unless_another_identity_reads_it() {
    let api = start().await;
    let (alone, shared) = (paste(&api).await, paste(&api).await);
    let one = api
        .send(
            "POST",
            "/api/identities",
            Some(&pasted("One", &alone, &["a"], false)),
        )
        .await;
    let two = api
        .send(
            "POST",
            "/api/identities",
            Some(&pasted("Two", &shared, &["b"], false)),
        )
        .await;
    let three = api
        .send(
            "POST",
            "/api/identities",
            Some(&pasted("Three", &shared, &["c"], false)),
        )
        .await;
    let ids: Vec<i64> = [&one, &two, &three]
        .iter()
        .map(|r| r.json()["id"].as_i64().unwrap())
        .collect();
    let gh = make(&api, "Gh", &["d"], false).await;
    assert_eq!(api.credentials.tokens().len(), 2);

    // A `gh` identity holds no token; deleting it touches none.
    assert_eq!(
        api.send("DELETE", &format!("/api/identities/{gh}"), None)
            .await
            .status,
        200
    );
    assert_eq!(api.credentials.tokens().len(), 2);

    assert_eq!(
        api.send("DELETE", &format!("/api/identities/{}", ids[0]), None)
            .await
            .status,
        200
    );
    assert_eq!(api.credentials.tokens(), std::slice::from_ref(&shared));
    // The other identity still reads the shared one.
    let second = api
        .send("DELETE", &format!("/api/identities/{}", ids[1]), None)
        .await;
    assert_eq!(second.status, 200);
    assert_eq!(second.json()["tokens_left"], json!([]));
    assert_eq!(api.credentials.tokens(), std::slice::from_ref(&shared));
    assert_eq!(
        api.send("DELETE", &format!("/api/identities/{}", ids[2]), None)
            .await
            .status,
        200
    );
    assert_eq!(api.credentials.tokens().len(), 0);
    // An identity that is not there removes nothing and says so.
    assert_eq!(
        api.send("DELETE", &format!("/api/identities/{}", ids[2]), None)
            .await
            .status,
        404
    );
}

#[tokio::test]
async fn an_identity_is_deleted_even_when_the_credential_store_will_not_give_up_its_token() {
    let vault = std::sync::Arc::new(puddle_secrets::MemoryStore::new());
    let real = puddle_services::credentials::HostCredentials::new(
        puddle_secrets::ToolPaths::new(None, None),
        vault.clone(),
    );
    let api = crate::common::start_with_credentials(std::sync::Arc::new(real)).await;
    let token = paste(&api).await;
    let made = api
        .send(
            "POST",
            "/api/identities",
            Some(&pasted("One", &token, &["a"], false)),
        )
        .await;
    let id = made.json()["id"].as_i64().unwrap();

    vault.break_it();
    let gone = api
        .send("DELETE", &format!("/api/identities/{id}"), None)
        .await;
    assert_eq!(gone.status, 200, "{}", gone.body);
    // The answer says which token stayed, by the id and what it is for, never its value.
    assert_eq!(
        gone.json()["tokens_left"],
        json!([{"id": token, "host": "github.com", "org": null}])
    );
    assert!(!gone.body.contains("CANARY"));
    assert_eq!(api.get(&format!("/api/identities/{id}")).await.status, 404);
    vault.heal();
    // The token is still there: nothing but the sweep at the next start will find it.
    assert_eq!(vault.ids(), std::slice::from_ref(&token));

    // Removing it through the credentials route works once the store answers.
    let forget = api
        .send("DELETE", &format!("/api/credentials/stored/{token}"), None)
        .await;
    assert_eq!(forget.status, 204);
    assert_eq!(vault.ids().len(), 0);
}

/// The body of a `PUT` that keeps `old`'s label and gives it a `gh` credential instead.
fn without_token(label: &str, owners: &[&str]) -> Value {
    body(label, owners, false)
}

#[tokio::test]
async fn changing_an_identity_removes_a_pasted_token_it_stops_reading_unless_another_reads_it() {
    let api = start().await;
    let (alone, shared, kept) = (paste(&api).await, paste(&api).await, paste(&api).await);
    let one = api
        .send(
            "POST",
            "/api/identities",
            Some(&pasted("One", &alone, &["a"], false)),
        )
        .await
        .json()["id"]
        .as_i64()
        .unwrap();
    let two = api
        .send(
            "POST",
            "/api/identities",
            Some(&pasted("Two", &shared, &["b"], false)),
        )
        .await
        .json()["id"]
        .as_i64()
        .unwrap();
    let three = api
        .send(
            "POST",
            "/api/identities",
            Some(&pasted("Three", &shared, &["c"], false)),
        )
        .await
        .json()["id"]
        .as_i64()
        .unwrap();
    let four = api
        .send(
            "POST",
            "/api/identities",
            Some(&pasted("Four", &kept, &["d"], false)),
        )
        .await
        .json()["id"]
        .as_i64()
        .unwrap();
    assert_eq!(api.credentials.tokens().len(), 3);

    // Renaming an identity that keeps its token removes nothing.
    let renamed = api
        .send(
            "PUT",
            &format!("/api/identities/{four}"),
            Some(&pasted("Fourth", &kept, &["d"], false)),
        )
        .await;
    assert_eq!(renamed.status, 200, "{}", renamed.body);
    assert_eq!(api.credentials.tokens().len(), 3);

    // A change the store refuses (a label that is taken) removes nothing either.
    let refused = api
        .send(
            "PUT",
            &format!("/api/identities/{one}"),
            Some(&without_token("Two", &["a"])),
        )
        .await;
    assert_eq!(refused.status, 409, "{}", refused.body);
    assert_eq!(api.credentials.tokens().len(), 3);

    // Dropping the token that only this identity read removes it, in the same call.
    let dropped = api
        .send(
            "PUT",
            &format!("/api/identities/{one}"),
            Some(&without_token("One", &["a"])),
        )
        .await;
    assert_eq!(dropped.status, 200, "{}", dropped.body);
    let mut left = api.credentials.tokens();
    left.sort();
    let mut want = vec![shared.clone(), kept.clone()];
    want.sort();
    assert_eq!(left, want);

    // A token another identity still reads stays; the last reader's change removes it.
    for (id, label, owner) in [(two, "Two", "b"), (three, "Three", "c")] {
        let reply = api
            .send(
                "PUT",
                &format!("/api/identities/{id}"),
                Some(&without_token(label, &[owner])),
            )
            .await;
        assert_eq!(reply.status, 200, "{}", reply.body);
        let expected = if id == two { 2 } else { 1 };
        assert_eq!(api.credentials.tokens().len(), expected);
    }
    assert_eq!(api.credentials.tokens(), std::slice::from_ref(&kept));
}

#[tokio::test]
async fn changing_an_identity_succeeds_when_the_credential_store_will_not_give_up_the_token() {
    let vault = std::sync::Arc::new(puddle_secrets::MemoryStore::new());
    let real = puddle_services::credentials::HostCredentials::new(
        puddle_secrets::ToolPaths::new(None, None),
        vault.clone(),
    );
    let api = crate::common::start_with_credentials(std::sync::Arc::new(real)).await;
    let token = paste(&api).await;
    let id = api
        .send(
            "POST",
            "/api/identities",
            Some(&pasted("One", &token, &["a"], false)),
        )
        .await
        .json()["id"]
        .as_i64()
        .unwrap();

    vault.break_it();
    let changed = api
        .send(
            "PUT",
            &format!("/api/identities/{id}"),
            Some(&without_token("One", &["a"])),
        )
        .await;
    vault.heal();
    assert_eq!(changed.status, 200, "{}", changed.body);
    // The row changed; the token waits for the sweep at the next start.
    assert_eq!(vault.ids(), std::slice::from_ref(&token));
}

#[tokio::test]
async fn identity_changes_are_in_the_activity_log_and_a_refused_one_is_not() {
    let api = start().await;
    let work = make(&api, "Work", &["acme"], false).await;
    let personal = make(&api, "Personal", &[], true).await;
    // A refused change leaves nothing behind.
    let dup = api
        .send(
            "POST",
            "/api/identities",
            Some(&body("work", &["x"], false)),
        )
        .await;
    assert_eq!(dup.status, 409);
    api.send("PUT", &format!("/api/identities/{personal}/default"), None)
        .await;
    api.send(
        "PUT",
        &format!("/api/identities/{work}"),
        Some(&body("Job", &["acme"], false)),
    )
    .await;
    api.send("DELETE", &format!("/api/identities/{work}"), None)
        .await;
    assert_eq!(
        api.send("DELETE", &format!("/api/identities/{work}"), None)
            .await
            .status,
        404
    );

    let seen = ops(&api).await;
    let labels = |op: &str| -> Vec<Value> {
        seen.iter()
            .filter(|(o, ..)| o == op)
            .map(|(_, ws, detail)| {
                assert!(ws.is_null(), "an identity belongs to no workspace");
                detail.clone()
            })
            .collect()
    };
    assert_eq!(
        labels("identity_created"),
        [json!("Work"), json!("Personal")]
    );
    assert_eq!(labels("identity_default_set"), [json!("Personal")]);
    assert_eq!(labels("identity_updated"), [json!("Job")]);
    assert_eq!(labels("identity_deleted"), [json!("Job")]);
    assert_eq!(seen.len(), 5, "{seen:?}");
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_reorder_of_the_identities_is_in_the_activity_log_and_a_refused_one_is_not() {
    let api = start().await;
    let work = make(&api, "Work", &["acme"], false).await;
    let personal = make(&api, "Personal", &[], true).await;
    let bad = api
        .send(
            "PUT",
            "/api/identities/order",
            Some(&json!({"ids": [personal]})),
        )
        .await;
    assert_eq!(bad.status, 422);
    let before = ops(&api).await;
    assert!(
        before.iter().all(|(op, ..)| op != "identities_reordered"),
        "a refused reorder writes nothing: {before:?}"
    );

    let reply = api
        .send(
            "PUT",
            "/api/identities/order",
            Some(&json!({"ids": [personal, work]})),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let reordered: Vec<_> = ops(&api)
        .await
        .into_iter()
        .filter(|(op, ..)| op == "identities_reordered")
        .collect();
    assert_eq!(
        reordered,
        [(
            "identities_reordered".to_owned(),
            Value::Null,
            json!("Personal, Work")
        )]
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_workspaces_identity_and_repository_changes_are_in_the_activity_log() {
    let api = start().await;
    workspace(&api, "shop").await;
    let id = make(&api, "Work", &["acme"], false).await;
    let attached = api
        .send(
            "POST",
            "/api/workspaces/shop/identities",
            Some(&json!({"identity": id})),
        )
        .await;
    assert_eq!(attached.status, 200, "{}", attached.body);
    api.send(
        "DELETE",
        &format!("/api/workspaces/shop/identities/{id}"),
        None,
    )
    .await;
    api.send(
        "PUT",
        "/api/workspaces/shop/identities",
        Some(&json!({"ids": [id]})),
    )
    .await;
    let add =
        json!({"host": "github.com", "owner": "acme", "repo": "docs", "pull": true, "push": true});
    let row = api
        .send("POST", "/api/workspaces/shop/git/repos", Some(&add))
        .await
        .json()["id"]
        .as_i64()
        .unwrap();
    // A second add of the same row is refused and leaves no record.
    assert_eq!(
        api.send("POST", "/api/workspaces/shop/git/repos", Some(&add))
            .await
            .status,
        409
    );
    api.send(
        "PUT",
        &format!("/api/workspaces/shop/git/repos/{row}"),
        Some(&json!({"pull": false, "push": true})),
    )
    .await;
    api.send(
        "DELETE",
        &format!("/api/workspaces/shop/git/repos/{row}"),
        None,
    )
    .await;

    let seen: Vec<_> = ops(&api)
        .await
        .into_iter()
        .filter(|(op, ..)| op != "identity_created")
        .collect();
    let shop = json!("shop");
    assert_eq!(
        seen,
        [
            (
                "identities_changed".to_owned(),
                shop.clone(),
                json!(format!("attached identity {id}"))
            ),
            (
                "identities_changed".to_owned(),
                shop.clone(),
                json!(format!("took identity {id} off"))
            ),
            (
                "identities_changed".to_owned(),
                shop.clone(),
                json!("the list now has 1 identities")
            ),
            (
                "repo_added".to_owned(),
                shop.clone(),
                json!("github.com/acme/docs in the Git settings")
            ),
            (
                "repo_switched".to_owned(),
                shop.clone(),
                json!(format!("row {row}: pull off, push on"))
            ),
            (
                "repo_removed".to_owned(),
                shop,
                json!(format!("row {row} of the Git settings"))
            ),
        ]
    );
    // The filter by workspace finds the workspace's records and not the identity's.
    let page = api
        .get("/api/audit?type=workspace_op&workspace=shop&after=0")
        .await
        .json();
    assert_eq!(page["entries"].as_array().unwrap().len(), 6);
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_token_two_credentials_read_is_left_once_and_every_other_pasted_token_is_left_too() {
    let vault = std::sync::Arc::new(puddle_secrets::MemoryStore::new());
    let real = puddle_services::credentials::HostCredentials::new(
        puddle_secrets::ToolPaths::new(None, None),
        vault.clone(),
    );
    let api = crate::common::start_with_credentials(std::sync::Arc::new(real)).await;
    let (first, second) = (paste(&api).await, paste(&api).await);
    let stored = |id: &str, owners: &[&str]| {
        json!({
            "host": "github.com",
            "source": {"kind": "stored", "id": id, "host": "github.com", "org": null},
            "covers": {"owners": owners, "rest_of_host": false}
        })
    };
    let mut draft = body("One", &["a"], false);
    draft["credentials"] = json!([
        stored(&first, &["a"]),
        stored(&first, &["b"]),
        stored(&second, &["c"]),
    ]);
    let made = api.send("POST", "/api/identities", Some(&draft)).await;
    assert_eq!(made.status, 201, "{}", made.body);
    let id = made.json()["id"].as_i64().unwrap();

    vault.break_it();
    let gone = api
        .send("DELETE", &format!("/api/identities/{id}"), None)
        .await;
    assert_eq!(gone.status, 200, "{}", gone.body);
    assert_eq!(
        gone.json()["tokens_left"],
        json!([
            {"id": first, "host": "github.com", "org": null},
            {"id": second, "host": "github.com", "org": null},
        ])
    );
    api.running.shutdown().await;
}
