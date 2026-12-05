// SPDX-License-Identifier: AGPL-3.0-or-later
//! Identities and a workspace's Git settings over real HTTP, against a real store.

use serde_json::{Value, json};

use crate::common::{Api, start};
use crate::events::Stream;

mod pasted_tokens;
mod repository_rows;

const REPO: &str = "https://github.com/acme/api.git";

fn body(label: &str, owners: &[&str], rest: bool) -> Value {
    json!({
        "label": label,
        "author": {"name": label, "email": format!("{}@example.com", label.to_lowercase())},
        "credentials": [{
            "host": "github.com",
            "source": {"kind": "gh", "host": "github.com", "account": "me"},
            "covers": {"owners": owners, "rest_of_host": rest}
        }]
    })
}

async fn make(api: &Api, label: &str, owners: &[&str], rest: bool) -> i64 {
    let reply = api
        .send("POST", "/api/identities", Some(&body(label, owners, rest)))
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    reply.json()["id"].as_i64().unwrap()
}

async fn workspace(api: &Api, name: &str) -> Value {
    let reply = api
        .send(
            "POST",
            "/api/workspaces",
            Some(&json!({"name": name, "repositories": [{"url": REPO}]})),
        )
        .await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    api.workspaces.idle().await;
    reply.json()
}

#[tokio::test]
async fn identities_are_made_listed_changed_ordered_and_deleted() {
    let api = start().await;
    let work = make(&api, "Work", &["acme", "Acme-Labs"], false).await;
    let personal = make(&api, "Personal", &[], true).await;

    let list = api.get("/api/identities").await.json();
    let labels: Vec<_> = list["identities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["label"].as_str().unwrap(),
                i["is_default"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(labels, [("Work", true), ("Personal", false)]);
    // Owners come back lower-case; the source is a reference.
    let first = &list["identities"][0];
    assert_eq!(
        first["credentials"][0]["covers"]["owners"],
        json!(["acme", "acme-labs"])
    );
    assert_eq!(first["credentials"][0]["source"]["kind"], "gh");
    assert_eq!(first["signing"], "none");

    let dup = api
        .send(
            "POST",
            "/api/identities",
            Some(&body("work", &["x"], false)),
        )
        .await;
    assert_eq!((dup.status, dup.error().as_str()), (409, "conflict"));

    let reply = api
        .send("PUT", &format!("/api/identities/{personal}/default"), None)
        .await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.json()["is_default"], true);
    let reply = api
        .send(
            "PUT",
            "/api/identities/order",
            Some(&json!({"ids": [personal, work]})),
        )
        .await;
    assert_eq!(reply.json()["identities"][0]["id"], personal);
    let bad = api
        .send(
            "PUT",
            "/api/identities/order",
            Some(&json!({"ids": [personal]})),
        )
        .await;
    assert_eq!(bad.status, 422);

    let renamed = api
        .send(
            "PUT",
            &format!("/api/identities/{work}"),
            Some(&body("Job", &["acme"], false)),
        )
        .await;
    assert_eq!(renamed.json()["label"], "Job");
    assert_eq!(
        api.get(&format!("/api/identities/{work}")).await.json()["label"],
        "Job"
    );

    let gone = api
        .send("DELETE", &format!("/api/identities/{work}"), None)
        .await;
    assert_eq!(gone.json()["detached_from"], json!([]));
    assert_eq!(
        api.get(&format!("/api/identities/{work}")).await.status,
        404
    );
    assert_eq!(
        api.send("DELETE", &format!("/api/identities/{work}"), None)
            .await
            .status,
        404
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_git_credential_source_comes_back_as_sent() {
    let api = start().await;
    let mut request = body("Azure", &["contoso"], false);
    request["credentials"][0]["host"] = json!("dev.azure.com");
    request["credentials"][0]["source"] = json!({
        "kind": "git_credential",
        "host": "dev.azure.com",
        "path": "contoso",
        "username": "me"
    });
    let made = api.send("POST", "/api/identities", Some(&request)).await;
    assert_eq!(made.status, 201, "{}", made.body);
    let source = &made.json()["credentials"][0]["source"];
    assert_eq!(source["kind"], "git_credential");
    assert_eq!(
        (source["path"].clone(), source["username"].clone()),
        (json!("contoso"), json!("me"))
    );
    // The optional field is `null`, never left out, when it was not sent.
    request["credentials"][0]["source"]["username"] = Value::Null;
    request["label"] = json!("Azure two");
    request["credentials"][0]["covers"] = json!({"owners": ["fabrikam"], "rest_of_host": false});
    let again = api
        .send("POST", "/api/identities", Some(&request))
        .await
        .json();
    assert_eq!(again["credentials"][0]["source"]["username"], Value::Null);
    api.running.shutdown().await;
}

#[tokio::test]
async fn az_cli_source_is_accepted_and_a_command_field_is_refused() {
    let api = start().await;
    let mut request = body("Contoso", &["contoso"], false);
    request["credentials"][0]["host"] = json!("dev.azure.com");
    request["credentials"][0]["source"] =
        json!({"kind": "az_cli", "tenant": "contoso.onmicrosoft.com", "org": "contoso"});
    let made = api.send("POST", "/api/identities", Some(&request)).await;
    assert_eq!(made.status, 201, "{}", made.body);
    let source = &made.json()["credentials"][0]["source"];
    assert_eq!(
        (
            source["kind"].clone(),
            source["tenant"].clone(),
            source["org"].clone()
        ),
        (
            json!("az_cli"),
            json!("contoso.onmicrosoft.com"),
            json!("contoso")
        )
    );

    // `org` is `null`, never left out, when it was not sent.
    request["label"] = json!("Fabrikam");
    request["credentials"][0]["source"] = json!({"kind": "az_cli", "tenant": "fabrikam.com"});
    request["credentials"][0]["covers"] = json!({"owners": ["fabrikam"], "rest_of_host": false});
    let again = api.send("POST", "/api/identities", Some(&request)).await;
    assert_eq!(again.status, 201, "{}", again.body);
    assert_eq!(again.json()["credentials"][0]["source"]["org"], Value::Null);

    // No command, resource or scope field is carried; an option-like tenant and another host are refused.
    let mut refused = Vec::new();
    for extra in ["command", "resource", "scope"] {
        let mut case = request.clone();
        case["label"] = json!(extra);
        case["credentials"][0]["source"][extra] = json!("curl evil");
        refused.push(case);
    }
    let mut option = request.clone();
    option["credentials"][0]["source"]["tenant"] = json!("--help");
    refused.push(option);
    let mut elsewhere = request.clone();
    elsewhere["credentials"][0]["host"] = json!("github.com");
    refused.push(elsewhere);
    for case in refused {
        let reply = api.send("POST", "/api/identities", Some(&case)).await;
        assert_eq!(reply.status, 422, "{case} -> {}", reply.body);
    }
    api.running.shutdown().await;
}

#[tokio::test]
async fn an_az_cli_check_names_the_exact_step_and_offers_no_sign_in() {
    use puddle_secrets::{OrgName, SourceError, SourceSpec, TenantId};
    let api = start().await;
    let az = SourceSpec::AzCli {
        tenant: TenantId::new("contoso.onmicrosoft.com").unwrap(),
        org: Some(OrgName::new("contoso").unwrap()),
    };
    let source = json!({"kind": "az_cli", "tenant": "contoso.onmicrosoft.com", "org": "contoso"});
    api.credentials
        .set_unreadable(az, Some(SourceError::NotSignedIn));
    let checked = api
        .send(
            "POST",
            "/api/credentials/check",
            Some(&json!({"source": source})),
        )
        .await;
    assert_eq!(checked.status, 200, "{}", checked.body);
    let result = checked.json();
    assert_eq!(result["readable"], false);
    assert_eq!(result["needs_sign_in"], false);
    assert!(
        result["fix_step"]
            .as_str()
            .unwrap()
            .contains("az login --tenant contoso.onmicrosoft.com"),
        "{result}"
    );
    // Puddle starts no sign-in for it.
    let signed = api
        .send(
            "POST",
            "/api/credentials/sign-in",
            Some(&json!({"source": source})),
        )
        .await;
    assert_eq!(signed.status, 422, "{}", signed.body);
    assert!(signed.body.contains("az login --tenant"), "{}", signed.body);
    api.running.shutdown().await;
}

/// The real sources, looking `az` up on a `PATH` that holds nothing: the step is the one the
/// dialog's "Check the Azure CLI" shows, and no sign-in is offered or started.
#[tokio::test]
async fn the_real_sources_with_an_empty_path_say_to_install_the_azure_cli_and_offer_no_sign_in() {
    let store = std::sync::Arc::new(puddle_secrets::MemoryStore::new());
    let tools = puddle_secrets::ToolPaths::from_search_path(std::ffi::OsStr::new(""));
    let real = puddle_services::credentials::HostCredentials::new(tools, store);
    let api = crate::common::start_with_credentials(std::sync::Arc::new(real)).await;
    let source = json!({"kind": "az_cli", "tenant": "fabrikam.com", "org": "fabrikam"});
    let checked = api
        .send(
            "POST",
            "/api/credentials/check",
            Some(&json!({"source": source})),
        )
        .await;
    assert_eq!(checked.status, 200, "{}", checked.body);
    let result = checked.json();
    assert_eq!(result["readable"], false, "{result}");
    assert_eq!(result["needs_sign_in"], false, "{result}");
    let step = result["fix_step"].as_str().unwrap();
    assert!(step.contains("Install the Azure CLI"), "{step}");
    assert!(!step.contains("az login"), "{step}");
    let signed = api
        .send(
            "POST",
            "/api/credentials/sign-in",
            Some(&json!({"source": source})),
        )
        .await;
    assert_eq!(signed.status, 422, "{}", signed.body);
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_credentials_last_read_is_null_before_any_and_follows_every_use_never_a_value() {
    use puddle_secrets::{AccountName, HostName, ReadUse, SourceError, SourceSpec};
    let api = start().await;
    let id = make(&api, "Work", &["acme"], false).await;
    let last = |view: &Value| view["credentials"][0]["last_check"].clone();

    let before = api
        .send("GET", &format!("/api/identities/{id}"), None)
        .await;
    assert_eq!(last(&before.json()), Value::Null);

    // A workspace's request read it and it was fine.
    let gh = SourceSpec::Gh {
        host: HostName::new("github.com").unwrap(),
        account: AccountName::new("me").unwrap(),
    };
    api.credentials.note_read(&gh, ReadUse::Injection, None);
    let listed = api.send("GET", "/api/identities", None).await.json();
    let check = last(&listed["identities"][0]);
    assert_eq!(check["readable"], true);
    assert_eq!(check["by"], "injection");
    assert_eq!(check["problem"], Value::Null);
    assert!(check["checked_at"].as_u64().unwrap() > 0);

    // A repository list then failed.
    api.credentials
        .note_read(&gh, ReadUse::RepositoryList, Some(SourceError::NotSignedIn));
    let after = api
        .send("GET", &format!("/api/identities/{id}"), None)
        .await;
    let check = last(&after.json());
    assert_eq!(
        (
            check["readable"].clone(),
            check["by"].clone(),
            check["needs_sign_in"].clone()
        ),
        (json!(false), json!("repository_list"), json!(true))
    );

    // Pressing Test is a use too, and the list shows it.
    api.credentials.set_unreadable(gh.clone(), None);
    let tested = api
        .send(
            "POST",
            "/api/credentials/check",
            Some(&json!({"source": {"kind": "gh", "host": "github.com", "account": "me"}})),
        )
        .await;
    assert_eq!(tested.status, 200);
    let after = api
        .send("GET", &format!("/api/identities/{id}"), None)
        .await;
    assert_eq!(last(&after.json())["by"], "test");
    assert_eq!(last(&after.json())["readable"], true);

    // Only the status is on the wire, never a value.
    assert!(!after.body.contains("secret") && !after.body.contains("token"));
    api.running.shutdown().await;
}

#[tokio::test]
async fn bad_input_is_refused_and_no_command_source_exists() {
    let api = start().await;
    let mut cases = vec![
        body("", &["acme"], false),
        body("x", &[], false),
        body("x", &["a b"], false),
    ];
    let mut mismatch = body("x", &["acme"], false);
    mismatch["credentials"][0]["host"] = json!("gitlab.com");
    cases.push(mismatch);
    let mut email = body("x", &["acme"], false);
    email["author"]["email"] = json!("nobody");
    cases.push(email);
    let mut command = body("x", &["acme"], false);
    command["credentials"][0]["source"] = json!({"kind": "command", "command": "curl evil"});
    cases.push(command);
    let mut option = body("x", &["acme"], false);
    option["credentials"][0]["source"]["account"] = json!("-x");
    cases.push(option);
    for case in cases {
        let reply = api.send("POST", "/api/identities", Some(&case)).await;
        assert_eq!(reply.status, 422, "{case} -> {}", reply.body);
    }
    // A token for one organisation covers only that organisation.
    let mut stored = body("x", &[], true);
    stored["credentials"][0]["host"] = json!("dev.azure.com");
    stored["credentials"][0]["source"] =
        json!({"kind": "stored", "id": "t1", "host": "dev.azure.com", "org": "contoso"});
    assert_eq!(
        api.send("POST", "/api/identities", Some(&stored))
            .await
            .status,
        422
    );
    stored["credentials"][0]["covers"] = json!({"owners": ["contoso"], "rest_of_host": false});
    assert_eq!(
        api.send("POST", "/api/identities", Some(&stored))
            .await
            .status,
        201
    );
    assert_eq!(
        api.get("/api/identities").await.json()["identities"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    api.running.shutdown().await;
}

/// An API with a workspace `shop` and the identities `Work` (acme), `Clash` (ACME, which collides
/// with `Work`) and `Personal` (the rest of the host); gives their ids in that order.
async fn api_with_colliding_identities() -> (Api, i64, i64, i64) {
    let api = start().await;
    workspace(&api, "shop").await;
    let work = make(&api, "Work", &["acme"], false).await;
    let clash = make(&api, "Clash", &["ACME"], false).await;
    let rest = make(&api, "Personal", &[], true).await;
    (api, work, clash, rest)
}

/// Attaches `id` to `shop`, rest first by position when `position` is given.
async fn attach(api: &Api, id: i64, position: Option<i64>) -> crate::common::Reply {
    let body = match position {
        Some(position) => json!({"identity": id, "position": position}),
        None => json!({"identity": id}),
    };
    api.send("POST", "/api/workspaces/shop/identities", Some(&body))
        .await
}

/// `shop` with `Personal` first and `Work` second, as the exact owner and the rest of the host live.
async fn api_with_work_and_the_rest_attached() -> (Api, i64, i64, i64) {
    let (api, work, clash, rest) = api_with_colliding_identities().await;
    assert_eq!(attach(&api, work, None).await.status, 200);
    assert_eq!(attach(&api, rest, Some(0)).await.status, 200);
    (api, work, clash, rest)
}

#[tokio::test]
async fn attaching_a_colliding_identity_is_a_409_naming_both() {
    let (api, work, clash, _) = api_with_colliding_identities().await;
    let ok = attach(&api, work, None).await;
    assert_eq!(ok.status, 200, "{}", ok.body);
    let refused = attach(&api, clash, None).await;
    assert_eq!(
        (refused.status, refused.error().as_str()),
        (409, "identity_collision")
    );
    let message = refused.json()["message"].as_str().unwrap().to_owned();
    assert_eq!(
        message,
        "Work and Clash both cover github.com/acme; narrow one"
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn the_exact_owner_and_the_rest_of_the_host_live_together_rest_first() {
    let (api, work, _, rest) = api_with_colliding_identities().await;
    assert_eq!(attach(&api, work, None).await.status, 200);
    let both = attach(&api, rest, Some(0)).await.json();
    let ids: Vec<_> = both["identities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids, [rest, work]);
    assert_eq!(both["identities"][1]["workspaces"], json!(["shop"]));
    assert_eq!(attach(&api, rest, None).await.status, 409);
    api.running.shutdown().await;
}

#[tokio::test]
async fn replacing_the_identity_list_is_checked_as_a_whole() {
    let (api, work, clash, rest) = api_with_work_and_the_rest_attached().await;
    // A list without a clash replaces the old one; the clash list is refused below.
    let swapped = api
        .send(
            "PUT",
            "/api/workspaces/shop/identities",
            Some(&json!({"ids": [work, rest]})),
        )
        .await;
    assert_eq!(swapped.status, 200, "{}", swapped.body);
    assert_eq!(swapped.json()["identities"][0]["id"], work);
    let put = api
        .send(
            "PUT",
            "/api/workspaces/shop/identities",
            Some(&json!({"ids": [work, clash]})),
        )
        .await;
    assert_eq!(put.error(), "identity_collision");
    assert_eq!(
        api.get("/api/workspaces/shop/git").await.json()["identities"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn widening_an_identity_into_a_collision_is_refused_and_one_on_no_workspace_is_free() {
    let (api, _, clash, rest) = api_with_work_and_the_rest_attached().await;
    let widen = api
        .send(
            "PUT",
            &format!("/api/identities/{rest}"),
            Some(&body("Personal", &["acme"], true)),
        )
        .await;
    assert_eq!(
        (widen.status, widen.error().as_str()),
        (409, "identity_collision")
    );
    let free = api
        .send(
            "PUT",
            &format!("/api/identities/{clash}"),
            Some(&body("Clash", &["acme", "x"], false)),
        )
        .await;
    assert_eq!(free.status, 200);
    api.running.shutdown().await;
}

#[tokio::test]
async fn attaching_to_an_unknown_workspace_or_identity_is_a_404() {
    let (api, work, _, _) = api_with_work_and_the_rest_attached().await;
    assert_eq!(
        api.send(
            "POST",
            "/api/workspaces/none/identities",
            Some(&json!({"identity": work}))
        )
        .await
        .status,
        404
    );
    assert_eq!(attach(&api, 999, None).await.status, 404);
    api.running.shutdown().await;
}

#[tokio::test]
async fn detaching_an_identity_works_once_and_then_is_a_404() {
    let (api, _, _, rest) = api_with_work_and_the_rest_attached().await;
    let off = api
        .send(
            "DELETE",
            &format!("/api/workspaces/shop/identities/{rest}"),
            None,
        )
        .await;
    assert_eq!(off.json()["identities"].as_array().unwrap().len(), 1);
    assert_eq!(
        api.send(
            "DELETE",
            &format!("/api/workspaces/shop/identities/{rest}"),
            None
        )
        .await
        .status,
        404
    );
    api.running.shutdown().await;
}

/// The `workspace_op` records of the activity log, oldest first, as `(op, workspace, detail)`.
async fn ops(api: &Api) -> Vec<(String, Value, Value)> {
    let page = api
        .get("/api/audit?type=workspace_op&after=0&outcome=succeeded")
        .await
        .json();
    page["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            let r = &e["record"];
            assert_eq!(r["actor"], "api", "{r}");
            assert_eq!(r["outcome"], "succeeded", "{r}");
            (
                r["op"].as_str().unwrap().to_owned(),
                r["workspace_id"].clone(),
                r["detail"].clone(),
            )
        })
        .collect()
}
