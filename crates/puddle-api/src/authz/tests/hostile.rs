// SPDX-License-Identifier: AGPL-3.0-or-later
//! Ann calling the owner's ids, lists and settings: every answer is the one for an id nobody has.

use super::*;

/// From Ann's session, every route that names a resource answers for the owner's
/// workspace, request and rules exactly as for ids nobody has, and never with the resource.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hostile_every_declared_route_naming_a_resource_answers_as_for_an_unknown_one() {
    let (pair, things) = pair_with_owners_things().await;
    let (ann, token) = (pair.ann.0, pair.token.as_str());
    let OwnersThings {
        workspace: box_id,
        pending,
        rule: rule_id,
        request_rule: request_rule_id,
        ..
    } = things;

    let mut checked = 0;
    for (method, path) in operations() {
        let declared = declaration(&method, &path).unwrap();
        let (foreign, unknown) = match declared.target {
            Target::Workspace(_) => (box_id.clone(), "nobody00".to_owned()),
            Target::Pending => (pending.to_string(), "999999".to_owned()),
            Target::Rule => (rule_id.to_string(), "999999".to_owned()),
            Target::RequestRule => (request_rule_id.to_string(), "999999".to_owned()),
            Target::Ticket | Target::Service | Target::Own | Target::Install => continue,
        };
        let body = matches!(method, Method::POST | Method::PUT | Method::PATCH).then(|| json!({}));
        let m = method.as_str();
        let theirs = send(ann, token, m, &fill(&path, &foreign), body.as_ref()).await;
        let nobodys = send(ann, token, m, &fill(&path, &unknown), body.as_ref()).await;
        assert_eq!(
            (theirs.0, theirs.1.replace(&foreign, "ID")),
            (nobodys.0, nobodys.1.replace(&unknown, "ID")),
            "{m} {path}"
        );
        let want = if declared.action.owner_only() {
            403
        } else {
            404
        };
        assert_eq!(theirs.0, want, "{m} {path}: {}", theirs.1);
        checked += 1;
    }
    assert_eq!(checked, 66, "routes that name a resource");
    shut_down(pair).await;
}

type ByIdRoute = (&'static str, String, String, Option<Value>);

/// Each route, called by Ann with the owner's id and with one nobody has, answers alike and 404.
async fn assert_owners_id_answers_as_an_unknown_one(pair: &Pair, routes: Vec<ByIdRoute>) {
    let (ann, token) = (pair.ann.0, pair.token.as_str());
    for (method, theirs_path, nobodys_path, body) in routes {
        let theirs = send(ann, token, method, &theirs_path, body.as_ref()).await;
        let nobodys = send(ann, token, method, &nobodys_path, body.as_ref()).await;
        let id_of = |path: &str| {
            path.rsplit('/')
                .find(|p| {
                    p.chars().any(|c| c.is_ascii_digit())
                        || p.contains("ONLY")
                        || p.contains("NOBODY")
                })
                .unwrap_or_default()
                .to_owned()
        };
        assert_eq!(
            (theirs.0, theirs.1.replace(&id_of(&theirs_path), "ID")),
            (nobodys.0, nobodys.1.replace(&id_of(&nobodys_path), "ID")),
            "{method} {theirs_path}"
        );
        assert_eq!(theirs.0, 404, "{method} {theirs_path}: {}", theirs.1);
    }
}

/// The routes of a user's own identities name the resource by an id the store looks up for
/// the principal: the owner's answer exactly as ids nobody has.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hostile_identity_routes_answer_the_owners_id_as_an_unknown_one() {
    let (pair, things) = pair_with_owners_things().await;
    let identity = things.identity;
    let routes: Vec<ByIdRoute> = vec![
        (
            "GET",
            format!("/api/identities/{identity}"),
            "/api/identities/999999".into(),
            None,
        ),
        (
            "PUT",
            format!("/api/identities/{identity}"),
            "/api/identities/999999".into(),
            Some(identity_body(
                "Mine",
                &json!({"kind": "stored", "id": "u2-tok-x", "host": "github.com"}),
            )),
        ),
        (
            "DELETE",
            format!("/api/identities/{identity}"),
            "/api/identities/999999".into(),
            None,
        ),
        (
            "PUT",
            format!("/api/identities/{identity}/default"),
            "/api/identities/999999/default".into(),
            None,
        ),
    ];
    assert_owners_id_answers_as_an_unknown_one(&pair, routes).await;
    shut_down(pair).await;
}

/// The routes of a user's own rule sets, rules, request rules and variables name the resource by
/// an id the store looks up for the principal: the owner's answer exactly as ids nobody has.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hostile_rule_set_rule_and_variable_routes_answer_the_owners_id_as_an_unknown_one() {
    let (pair, things) = pair_with_owners_things().await;
    let OwnersThings {
        rule_set,
        global_rule,
        global_request_rule,
        ..
    } = things;
    let routes: Vec<ByIdRoute> = vec![
        (
            "PUT",
            format!("/api/rule-sets/{rule_set}"),
            "/api/rule-sets/user:999999".into(),
            Some(json!({"name": "x", "description": ""})),
        ),
        (
            "DELETE",
            format!("/api/rule-sets/{rule_set}"),
            "/api/rule-sets/user:999999".into(),
            None,
        ),
        (
            "PUT",
            format!("/api/rule-sets/{rule_set}/switch"),
            "/api/rule-sets/user:999999/switch".into(),
            Some(json!({"enabled": false})),
        ),
        (
            "DELETE",
            format!("/api/rules/{global_rule}"),
            "/api/rules/999999".into(),
            None,
        ),
        (
            "PUT",
            format!("/api/rules/{global_rule}/expiry"),
            "/api/rules/999999/expiry".into(),
            Some(json!({"expires_at": null})),
        ),
        (
            "DELETE",
            format!("/api/request-rules/{global_request_rule}"),
            "/api/request-rules/999999".into(),
            None,
        ),
        (
            "DELETE",
            "/api/env/OWNERS_ONLY".into(),
            "/api/env/NOBODYS".into(),
            None,
        ),
    ];
    assert_owners_id_answers_as_an_unknown_one(&pair, routes).await;
    shut_down(pair).await;
}

/// Rule sets: a switch for the owner's workspace is refused as an unknown workspace.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hostile_a_rule_set_switch_for_the_owners_workspace_is_an_unknown_workspace() {
    let (pair, things) = pair_with_owners_things().await;
    let (ann, token) = (pair.ann.0, pair.token.as_str());
    let (status, body) = send(
        ann,
        token,
        "PUT",
        "/api/rule-sets/builtin:github/switch",
        Some(&json!({"workspace": things.workspace, "enabled": true})),
    )
    .await;
    assert_eq!(status, 404, "{body}");
    shut_down(pair).await;
}

/// A pasted token of the owner's: refused the same as one made up, and not usable for an identity.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hostile_a_pasted_token_of_the_owners_is_refused_as_one_made_up() {
    let (pair, things) = pair_with_owners_things().await;
    let (ann, token) = (pair.ann.0, pair.token.as_str());
    let theirs_source = json!({"kind": "stored", "id": things.token, "host": "github.com"});
    let made_up = json!({"kind": "stored", "id": "tok-0000", "host": "github.com"});
    let anns_own = make(
        ann,
        token,
        "/api/credentials/stored",
        &json!({"host": "github.com", "token": made_up_token("anns")}),
    )
    .await;
    let anns_source = json!({"kind": "stored", "id": anns_own, "host": "github.com"});
    for path in ["/api/credentials/check", "/api/credentials/profile"] {
        let theirs = send(
            ann,
            token,
            "POST",
            path,
            Some(&json!({"source": theirs_source})),
        )
        .await;
        let nobodys = send(ann, token, "POST", path, Some(&json!({"source": made_up}))).await;
        assert_eq!(theirs, nobodys, "{path}");
        assert_eq!(theirs.0, 422, "{path}: {}", theirs.1);
        let own = send(
            ann,
            token,
            "POST",
            path,
            Some(&json!({"source": anns_source})),
        )
        .await;
        // Past the ownership gate: the check answers, and the profile route reaches the part of
        // the build that is not there yet (503), where the owner's token stopped at 422.
        let want = if path.ends_with("check") { 200 } else { 503 };
        assert_eq!(
            own.0, want,
            "{path}: Ann's own token is let through: {}",
            own.1
        );
    }
    let (status, body) = send(
        ann,
        token,
        "POST",
        "/api/identities",
        Some(&identity_body("Theirs", &theirs_source)),
    )
    .await;
    assert_eq!(status, 422, "{body}");
    shut_down(pair).await;
}

/// A pasted token of the owner's is never removed by Ann, even when she deletes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hostile_deleting_the_owners_pasted_token_removes_nothing() {
    let (pair, things) = pair_with_owners_things().await;
    let (owner, ann, token) = (pair.owner.0, pair.ann.0, pair.token.as_str());
    let stored_token = things.token;
    let (status, _) = send(
        ann,
        token,
        "DELETE",
        &format!("/api/credentials/stored/{stored_token}"),
        None,
    )
    .await;
    assert_eq!(status, 204);
    let (_, owners_view) = send(
        owner,
        token,
        "GET",
        &format!("/api/identities/{}", things.identity),
        None,
    )
    .await;
    assert!(owners_view.contains(&stored_token), "{owners_view}");
    shut_down(pair).await;
}

/// The accounts signed in on the computer are the owner's: every kind of source that reads one
/// (the GitHub CLI, Git's credential helper, the Azure CLI) is refused on every route that takes
/// a source, and listing them and signing in are refused too. The owner is the control.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hostile_the_accounts_signed_in_on_the_computer_are_the_owners_alone() {
    let pair = pair().await;
    let (owner, ann, token) = (pair.owner.0, pair.ann.0, pair.token.as_str());
    let sources = [
        json!({"kind": "gh", "host": "github.com", "account": "me"}),
        json!({"kind": "git_credential", "host": "github.com", "path": "acme", "username": null}),
        json!({"kind": "az_cli", "tenant": "contoso.onmicrosoft.com", "org": "contoso"}),
    ];
    let (status, answer) = send(ann, token, "GET", "/api/credentials/found", None).await;
    assert_eq!(status, 403, "GET found: {answer}");
    for source in &sources {
        for (method, path, body) in [
            (
                "POST",
                "/api/credentials/sign-in",
                json!({ "source": source }),
            ),
            (
                "POST",
                "/api/credentials/check",
                json!({ "source": source }),
            ),
            (
                "POST",
                "/api/credentials/profile",
                json!({ "source": source }),
            ),
            ("POST", "/api/identities", {
                let mut body = identity_body("Own", source);
                if source["kind"] == "az_cli" {
                    body["credentials"][0]["host"] = json!("dev.azure.com");
                    body["credentials"][0]["covers"]["owners"] = json!(["contoso"]);
                }
                body
            }),
        ] {
            let (status, answer) = send(ann, token, method, path, Some(&body)).await;
            assert_eq!(status, 403, "{method} {path} {source}: {answer}");
            let (status, _) = send(owner, token, method, path, Some(&body)).await;
            assert_ne!(status, 403, "the owner is refused {method} {path} {source}");
        }
    }
    shut_down(pair).await;
}

/// A checkout on the server's disk is the operator's: Ann can't start a workspace from one, and
/// the refusal is the same whatever the path names (a checkout, a folder with no `.git`, nothing),
/// so the route tells her nothing about the disk. The owner can (the control).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hostile_a_checkout_on_the_server_is_the_owners_alone_and_the_refusal_names_no_path() {
    let pair = pair().await;
    let (owner, ann, token) = (pair.owner.0, pair.ann.0, pair.token.as_str());
    let disk = tempfile::tempdir().unwrap();
    let checkout = disk.path().join("private");
    std::fs::create_dir_all(checkout.join(".git")).unwrap();
    std::fs::write(checkout.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(
        checkout.join(".git/config"),
        "[remote \"origin\"]\n\turl = https://github.com/acme/private\n",
    )
    .unwrap();
    let plain = disk.path().join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let paths = [
        checkout.display().to_string(),
        checkout.join(".git").display().to_string(),
        plain.display().to_string(),
        disk.path().join("missing").display().to_string(),
    ];
    let create = |path: &str| json!({"name": "grab", "repositories": [{"local_path": path}]});
    let mut answers = Vec::new();
    for path in &paths {
        let (status, answer) =
            send(ann, token, "POST", "/api/workspaces", Some(&create(path))).await;
        assert_eq!(status, 403, "{path}: {answer}");
        for named in &paths {
            assert!(!answer.contains(named.as_str()), "{path}: {answer}");
        }
        answers.push(answer);
    }
    answers.dedup();
    assert_eq!(answers.len(), 1, "the refusal differs by path: {answers:?}");
    let (status, list) = send(ann, token, "GET", "/api/workspaces", None).await;
    assert_eq!(status, 200, "{list}");
    assert!(!list.contains("grab"), "{list}");

    let (status, made) = send(
        owner,
        token,
        "POST",
        "/api/workspaces",
        Some(&create(&paths[0])),
    )
    .await;
    assert_eq!(status, 202, "{made}");
    assert!(made.contains("https://github.com/acme/private"), "{made}");
    shut_down(pair).await;
}

/// A workspace-override body with every required security key present and unset, then `change`
/// laid over it, so the save reaches the authorisation check instead of failing on a missing key.
fn security_overrides(change: &Value) -> Value {
    let mut all = json!({
        "memory": null,
        "cpus": null,
        "reconnection_grace": null,
        "zoom_hotkeys": null,
        "editor": {},
        "wildcards_reach_local": null,
        "clipboard_read": null,
        "direct_ssh": null,
        "capture_logins": null,
        "accent": null,
        "warn_foreign_credentials": null,
        "local_toggles": {
            "loopback": null, "private": null, "link_local": null,
            "metadata": null, "special": null, "company_network": null,
        },
    });
    for (key, value) in change.as_object().expect("an object") {
        match (key.as_str(), value) {
            ("local_toggles", Value::Object(toggles)) => {
                for (toggle, on) in toggles {
                    all["local_toggles"][toggle] = on.clone();
                }
            }
            _ => all[key] = value.clone(),
        }
    }
    all
}

/// Ann owns her workspace but not the server's computer: she can't open it to her VM with the
/// local-destination toggles, wildcards reaching local names or direct SSH, and an unrelated
/// change that leaves those alone still works. The owner can set them (the control).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hostile_a_plain_user_cannot_open_the_servers_network_to_her_workspace() {
    let pair = pair().await;
    let token = pair.token.as_str();
    let anns = ann_makes_a_workspace(&pair).await;
    let path = format!("/api/settings/workspaces/{anns}");
    for overrides in [
        json!({"local_toggles": {"loopback": true}}),
        json!({"local_toggles": {"private": true}}),
        json!({"local_toggles": {"link_local": true}}),
        json!({"wildcards_reach_local": true}),
        json!({"direct_ssh": true}),
    ] {
        let (status, answer) = send(
            pair.ann.0,
            token,
            "PUT",
            &path,
            Some(&json!({"overrides": security_overrides(&overrides)})),
        )
        .await;
        assert_eq!(status, 403, "{overrides}: {answer}");
    }
    let (status, read) = send(pair.ann.0, token, "GET", &path, None).await;
    assert_eq!(status, 200, "{read}");
    let read: Value = serde_json::from_str(&read).unwrap();
    assert_eq!(read["overrides"]["wildcards_reach_local"], Value::Null);
    assert_eq!(read["overrides"]["direct_ssh"], Value::Null);
    assert_eq!(read["overrides"]["local_toggles"]["loopback"], Value::Null);

    let (status, answer) = send(
        pair.ann.0,
        token,
        "PUT",
        &path,
        Some(&json!({"overrides": security_overrides(&json!({"zoom_hotkeys": false}))})),
    )
    .await;
    assert_eq!(status, 200, "{answer}");
    shut_down(pair).await;
}

/// A remote user's forward would open a port on the server's own loopback: refused, whatever
/// the port. Her own workspace, so the refusal is the role's and not a missing workspace.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hostile_a_remote_user_cannot_forward_a_port_to_the_servers_loopback() {
    let pair = pair().await;
    let anns = ann_makes_a_workspace(&pair).await;
    let (status, answer) = send(
        pair.ann.0,
        pair.token.as_str(),
        "PUT",
        &format!("/api/workspaces/{anns}/ports/3000"),
        Some(&json!({"host_port": 8080, "pinned": true})),
    )
    .await;
    assert_eq!(status, 403, "{answer}");
    shut_down(pair).await;
}

/// Ann's lists hold nothing of the owner's: every list there is, read from the route table so
/// a new one is checked too (the event stream has its own test; the lookup is below). The
/// owner's lists do hold them (the control).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hostile_lists_hold_only_their_callers_things() {
    let (pair, things) = pair_with_owners_things().await;
    let (owner, ann, token) = (pair.owner.0, pair.ann.0, pair.token.as_str());
    let box_id = things.workspace;
    let stored_token = things.token;
    pair.problems
        .raise(puddle_types::Problem::new("ws", "t", "d").about(ws(&box_id)));
    pair.problems
        .raise(puddle_types::Problem::new("puddle", "own", "d"));
    let lists: Vec<String> = operations()
        .into_iter()
        .filter(|(method, path)| {
            *method == Method::GET
                && !path.contains('{')
                && !matches!(path.as_str(), "/api/events" | "/api/workspaces/lookup")
                && declaration(method, path).unwrap().target == Target::Own
        })
        .map(|(_, path)| path)
        .collect();
    assert_eq!(lists.len(), 17, "{lists:?}");
    for path in &lists {
        let (status, body) = send(ann, token, "GET", path, None).await;
        // The devices list answers 503 here: this server has no sign-in.
        assert!(matches!(status, 200 | 503), "{path}: {status} {body}");
        for owners in [
            box_id.as_str(),
            "Owners",
            "owners.example",
            "OWNERS_ONLY",
            &stored_token,
        ] {
            assert!(!body.contains(owners), "{path} holds {owners}: {body}");
        }
    }
    let (status, _) = send(ann, token, "GET", "/api/workspaces/lookup?q=box", None).await;
    assert_eq!(status, 404);
    for path in [
        "/api/workspaces",
        "/api/pending",
        "/api/ssh-agent-asks",
        "/api/rules",
        "/api/request-rules",
        "/api/audit",
        "/api/problems",
    ] {
        let (_, body) = send(owner, token, "GET", path, None).await;
        assert!(body.contains(&box_id), "{path}: {body}");
    }
    shut_down(pair).await;
}

/// An edit that moves Ann's own rule into the owner's workspace or the owner's rule set is
/// refused as one that names a workspace or set nobody has, and the rule stays as it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hostile_an_edit_cannot_move_a_rule_into_the_owners_workspace_or_set() {
    let (pair, things) = pair_with_owners_things().await;
    let (ann, token) = (pair.ann.0, pair.token.as_str());
    let rule = ann_makes_a_global_rule(&pair).await.as_i64().unwrap();
    let set = things
        .rule_set
        .trim_start_matches("user:")
        .parse::<i64>()
        .unwrap();
    let path = format!("/api/rules/{rule}");
    for (theirs, nobodys) in [
        (
            json!({"type": "workspace", "workspace": things.workspace}),
            json!({"type": "workspace", "workspace": "nobody00"}),
        ),
        (
            json!({"type": "set", "set": set}),
            json!({"type": "set", "set": 999_999}),
        ),
    ] {
        let edit = |scope: &Value| json!({"scope": scope, "pattern": "anns.example", "effect": "deny", "expires_at": null});
        let theirs = send(ann, token, "PUT", &path, Some(&edit(&theirs))).await;
        let nobodys = send(ann, token, "PUT", &path, Some(&edit(&nobodys))).await;
        assert_eq!(theirs.0, 404, "{}", theirs.1);
        assert_eq!(theirs.0, nobodys.0);
    }
    let (_, rules) = send(ann, token, "GET", "/api/rules", None).await;
    assert!(
        rules.contains(r#""effect":"allow""#) && !rules.contains("deny"),
        "{rules}"
    );
    shut_down(pair).await;
}

/// A rule or a request rule for the owner's workspace is refused as an unknown workspace.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hostile_a_rule_for_the_owners_workspace_is_refused_as_an_unknown_workspace() {
    let (pair, things) = pair_with_owners_things().await;
    let (ann, token) = (pair.ann.0, pair.token.as_str());
    let box_id = things.workspace;
    let theirs = json!({"scope": {"type": "workspace", "workspace": box_id}, "pattern": "d.example", "effect": "allow"});
    assert_eq!(
        send(ann, token, "POST", "/api/rules", Some(&theirs))
            .await
            .0,
        404
    );
    let theirs = json!({"workspace": box_id, "host": "c.example", "methods": [], "path": "/y"});
    assert_eq!(
        send(ann, token, "POST", "/api/request-rules", Some(&theirs))
            .await
            .0,
        404
    );
    shut_down(pair).await;
}

/// The Rules page's check names its workspace in the body: the owner's workspace answers as one
/// nobody has, and a verdict is never given for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hostile_a_rule_check_for_the_owners_workspace_is_an_unknown_workspace() {
    let (pair, things) = pair_with_owners_things().await;
    let (ann, token) = (pair.ann.0, pair.token.as_str());
    let ask = |workspace: String| json!({"target": "example.com", "workspace": workspace});
    let theirs = send(
        ann,
        token,
        "POST",
        "/api/rules/check",
        Some(&ask(things.workspace.clone())),
    )
    .await;
    let nobodys = send(
        ann,
        token,
        "POST",
        "/api/rules/check",
        Some(&ask("nobody00".to_owned())),
    )
    .await;
    assert_eq!(theirs.0, 404, "{}", theirs.1);
    assert_eq!(
        theirs.1.replace(&things.workspace, "ID"),
        nobodys.1.replace("nobody00", "ID")
    );
    shut_down(pair).await;
}

/// The warning on Ann's global request rule names only the never-decrypt names of her own
/// workspaces: the rule never applies to the owner's, so their names are no business of hers.
/// The owner's own global rule on the same host names the owner's workspace (the control).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hostile_a_request_rule_warning_names_only_the_callers_never_decrypt_names() {
    let (pair, things) = pair_with_owners_things().await;
    let (owner, ann, token) = (pair.owner.0, pair.ann.0, pair.token.as_str());
    let box_id = things.workspace;
    let secret = "owners-secret.host.example";
    pair.store
        .set_never_decrypt(&ws(&box_id), &[host_pattern(secret)])
        .unwrap();
    let mine = ws("annsbox1");
    pair.store.set_workspace_owner(&mine, pair.ann_id).unwrap();
    pair.store
        .set_never_decrypt(&mine, &[host_pattern("anns.host.example")])
        .unwrap();
    let global = json!({"workspace": null, "host": "*.host.example", "methods": [], "path": "/y"});
    let (status, created) = send(ann, token, "POST", "/api/request-rules", Some(&global)).await;
    assert_eq!(status, 201, "{created}");
    let id = serde_json::from_str::<Value>(&created).unwrap()["id"].clone();
    let (_, listed) = send(ann, token, "GET", "/api/request-rules", None).await;
    let off = json!({"enabled": false});
    let switched_path = format!("/api/request-rules/{id}/enabled");
    let (_, switched) = send(ann, token, "PUT", &switched_path, Some(&off)).await;
    let delete_path = format!("/api/request-rules/{id}");
    let (_, deleted) = send(ann, token, "DELETE", &delete_path, None).await;
    for body in [&created, &listed, &switched, &deleted] {
        assert!(
            body.contains("anns.host.example (workspace annsbox1)"),
            "her own name is named: {body}"
        );
        for owners in [format!("workspace {box_id})"), "owners-secret".to_owned()] {
            assert!(!body.contains(&owners), "holds {owners}: {body}");
        }
    }
    let (status, owners_rule) =
        send(owner, token, "POST", "/api/request-rules", Some(&global)).await;
    assert_eq!(status, 201, "{owners_rule}");
    assert!(
        owners_rule.contains(&format!("{secret} (workspace {box_id})")),
        "{owners_rule}"
    );
    assert!(!owners_rule.contains("annsbox1"), "{owners_rule}");
    shut_down(pair).await;
}
