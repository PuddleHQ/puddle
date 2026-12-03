// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a user makes and decides is theirs, recorded under their id and out of the owner's reach.

use super::*;

/// Ann may make rules for, and decide the requests of, a workspace of her own; a decision for
/// every workspace makes a global rule of hers, which decides none of the owner's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_user_decides_for_their_own_workspace_only() {
    let pair = pair().await;
    let (ann, token) = (pair.ann.0, pair.token.as_str());
    let mine = ws("annsbox1");
    pair.store.set_workspace_owner(&mine, pair.ann_id).unwrap();
    let ask = |host: &str| match pair
        .store
        .decide(
            &EgressRequest::new(mine.clone(), Host::parse_normalised(host).unwrap(), 443),
            SuffixAllows::Count,
        )
        .unwrap()
    {
        puddle_types::Decision::Pending(outcome) => outcome.pending_id().unwrap().get(),
        other => panic!("{other:?}"),
    };
    let first = ask("a.example");
    let second = ask("b.example");
    let (status, list) = send(ann, token, "GET", "/api/pending", None).await;
    assert_eq!(status, 200);
    assert!(
        list.contains("a.example") && list.contains("b.example"),
        "{list}"
    );
    let (status, inbox) = send(ann, token, "GET", "/api/inbox", None).await;
    assert_eq!(status, 200);
    assert!(inbox.contains("a.example"), "{inbox}");
    let everywhere = json!({"scope": "global"});
    let (status, body) = send(
        ann,
        token,
        "POST",
        &format!("/api/pending/{first}/approve"),
        Some(&everywhere),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let request = |workspace: &str| {
        EgressRequest::new(
            ws(workspace),
            Host::parse_normalised("a.example").unwrap(),
            443,
        )
    };
    assert!(matches!(
        pair.store
            .decide(&request("annsbox1"), SuffixAllows::Count)
            .unwrap(),
        puddle_types::Decision::Allow { .. }
    ));
    assert!(matches!(
        pair.store
            .decide(&request("ownerbox"), SuffixAllows::Count)
            .unwrap(),
        puddle_types::Decision::Pending(_)
    ));
    let (status, body) = send(
        ann,
        token,
        "POST",
        &format!("/api/pending/{second}/deny"),
        Some(&json!({})),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let own = json!({"scope": {"type": "workspace", "workspace": "annsbox1"}, "pattern": "e.example", "effect": "deny"});
    let (status, body) = send(ann, token, "POST", "/api/rules", Some(&own)).await;
    assert_eq!(status, 201, "{body}");
    let (_, rules) = send(ann, token, "GET", "/api/rules", None).await;
    assert!(
        rules.contains("e.example") && rules.contains("b.example"),
        "{rules}"
    );
    pair.owner.1.shutdown().await;
    pair.ann.1.shutdown().await;
}

/// The other way round: a workspace Ann made is out of the owner's reach on every route, answered
/// exactly as one nobody has, while Ann reaches it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hostile_the_owner_has_no_way_into_a_users_workspace() {
    let pair = pair().await;
    let (owner, ann, token) = (pair.owner.0, pair.ann.0, pair.token.as_str());
    let (status, created) = send(
        ann,
        token,
        "POST",
        "/api/workspaces",
        Some(&json!({"name": "anns"})),
    )
    .await;
    assert_eq!(status, 202, "{created}");
    let anns = serde_json::from_str::<Value>(&created).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, body) = send(ann, token, "GET", &format!("/api/workspaces/{anns}"), None).await;
    assert_eq!(status, 200, "Ann reaches her own: {body}");
    let mut checked = 0;
    for (method, path) in operations() {
        if !matches!(
            declaration(&method, &path).unwrap().target,
            Target::Workspace(_)
        ) {
            continue;
        }
        let body = matches!(method, Method::POST | Method::PUT | Method::PATCH).then(|| json!({}));
        let m = method.as_str();
        let theirs = send(owner, token, m, &fill(&path, &anns), body.as_ref()).await;
        let nobodys = send(owner, token, m, &fill(&path, "nobody00"), body.as_ref()).await;
        assert_eq!(theirs.0, 404, "{m} {path}: {}", theirs.1);
        assert_eq!(
            theirs.1.replace(&anns, "ID"),
            nobodys.1.replace("nobody00", "ID"),
            "{m} {path}"
        );
        checked += 1;
    }
    assert!(checked > 40, "{checked} routes name a workspace");
    let (_, listed) = send(owner, token, "GET", "/api/workspaces", None).await;
    assert!(!listed.contains(&anns), "{listed}");
    pair.owner.1.shutdown().await;
    pair.ann.1.shutdown().await;
}

/// Every workspace's never-decrypt list is the install's: a user may put a learned host of her
/// workspace on its own list, not on the one for every workspace.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_user_makes_a_learned_host_permanent_for_her_workspace_only() {
    let pair = pair().await;
    let (owner, ann, token) = (pair.owner.0, pair.ann.0, pair.token.as_str());
    let (status, created) = send(
        ann,
        token,
        "POST",
        "/api/workspaces",
        Some(&json!({"name": "anns"})),
    )
    .await;
    assert_eq!(status, 202, "{created}");
    let anns = ws(serde_json::from_str::<Value>(&created).unwrap()["id"]
        .as_str()
        .unwrap());
    for host in ["one.example", "two.example"] {
        pair.learned.learn(&anns, host, 600);
    }
    let permanent = |host: &str, scope: &str| {
        let path = format!("/api/workspaces/{anns}/interception/learned/{host}/permanent");
        let body = json!({"scope": scope});
        async move { send(ann, token, "POST", &path, Some(&body)).await }
    };
    let (status, body) = permanent("one.example", "global").await;
    assert_eq!(status, 403, "{body}");
    assert!(
        pair.store.global_never_decrypt().unwrap().is_empty(),
        "nothing changed"
    );
    let still = pair
        .learned
        .list(&puddle_services::owned::OwnedWorkspace::for_test(
            pair.ann_id,
            &anns,
        ))
        .unwrap();
    assert_eq!(still.len(), 2, "still learned: {still:?}");
    let (status, body) = permanent("one.example", "workspace").await;
    assert_eq!(status, 204, "{body}");
    assert_eq!(
        pair.store
            .workspace_interception(&anns)
            .unwrap()
            .never_decrypt,
        [host_pattern("one.example")]
    );
    // The owner may, for a workspace of their own.
    let (status, created) = send(
        owner,
        token,
        "POST",
        "/api/workspaces",
        Some(&json!({"name": "box"})),
    )
    .await;
    assert_eq!(status, 202, "{created}");
    let boxed = ws(serde_json::from_str::<Value>(&created).unwrap()["id"]
        .as_str()
        .unwrap());
    pair.learned.learn(&boxed, "three.example", 600);
    let (status, body) = send(
        owner,
        token,
        "POST",
        &format!("/api/workspaces/{boxed}/interception/learned/three.example/permanent"),
        Some(&json!({"scope": "global"})),
    )
    .await;
    assert_eq!(status, 204, "{body}");
    assert_eq!(
        pair.store.global_never_decrypt().unwrap(),
        [host_pattern("three.example")]
    );
    pair.owner.1.shutdown().await;
    pair.ann.1.shutdown().await;
}

/// Puddle's own problems are the owner's, the install's routes stay the owner's, an id that does
/// not parse is unknown, and a `HEAD` is checked as its `GET`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn odd_requests_meet_the_same_checks() {
    let pair = pair().await;
    let (owner, ann, token) = (pair.owner.0, pair.ann.0, pair.token.as_str());
    pair.problems
        .raise(puddle_types::Problem::new("puddle", "own", "d"));
    let (_, problems) = send(ann, token, "GET", "/api/problems", None).await;
    assert_eq!(problems, r#"{"problems":[]}"#);
    let (_, problems) = send(owner, token, "GET", "/api/problems", None).await;
    assert!(problems.contains("puddle"), "{problems}");
    let (status, _) = send(ann, token, "GET", "/api/orphan-volumes", None).await;
    assert_eq!(status, 403);
    // An id that does not parse names nothing: the same answer as an unknown one.
    let (status, _) = send(ann, token, "GET", "/api/workspaces/NOT%20AN%20ID/git", None).await;
    assert_eq!(status, 404);
    assert_eq!(
        send(owner, token, "HEAD", "/api/workspaces", None).await.0,
        200
    );
    pair.owner.1.shutdown().await;
    pair.ann.1.shutdown().await;
}

/// A user's own workspace is recorded as theirs before it is listed, and the owner's list lacks it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_user_makes_a_workspace_recorded_as_theirs_and_unlisted_for_the_owner() {
    let pair = pair().await;
    let anns = ann_makes_a_workspace(&pair).await;
    assert_eq!(
        pair.store.workspace_owner(&anns).unwrap(),
        Some(pair.ann_id)
    );
    let (_, listed) = send(
        pair.owner.0,
        pair.token.as_str(),
        "GET",
        "/api/workspaces",
        None,
    )
    .await;
    assert!(!listed.contains(anns.as_str()), "{listed}");
    shut_down(pair).await;
}

/// A user's global rule decides their workspace and not the owner's, and the owner cannot see or
/// remove it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_users_global_rule_decides_their_workspace_and_is_out_of_the_owners_reach() {
    let pair = pair().await;
    let (owner, token) = (pair.owner.0, pair.token.as_str());
    let anns = ann_makes_a_workspace(&pair).await;
    let rule = ann_makes_a_global_rule(&pair).await;
    let request = |workspace: &WorkspaceId| {
        EgressRequest::new(
            workspace.clone(),
            Host::parse_normalised("anns.example").unwrap(),
            443,
        )
    };
    assert!(matches!(
        pair.store
            .decide(&request(&anns), SuffixAllows::Count)
            .unwrap(),
        puddle_types::Decision::Allow { .. }
    ));
    assert!(matches!(
        pair.store
            .decide(&request(&ws("ownerbox")), SuffixAllows::Count)
            .unwrap(),
        puddle_types::Decision::Pending(_)
    ));
    let (_, body) = send(owner, token, "GET", "/api/rules", None).await;
    assert!(
        !body.contains("anns.example"),
        "/api/rules holds it: {body}"
    );
    owner_cannot_delete(&pair, &[format!("/api/rules/{rule}")]).await;
    shut_down(pair).await;
}

/// A user's rule set is theirs: the owner's list lacks it and the owner cannot remove it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_users_rule_set_is_out_of_the_owners_reach() {
    let pair = pair().await;
    let set = make(
        pair.ann.0,
        pair.token.as_str(),
        "/api/rule-sets",
        &json!({"name": "Mine", "description": ""}),
    )
    .await;
    let (_, body) = send(
        pair.owner.0,
        pair.token.as_str(),
        "GET",
        "/api/rule-sets",
        None,
    )
    .await;
    assert!(!body.contains("Mine"), "/api/rule-sets holds it: {body}");
    owner_cannot_delete(
        &pair,
        &[format!("/api/rule-sets/{}", set.as_str().unwrap())],
    )
    .await;
    shut_down(pair).await;
}

/// A user's global variable keeps its secret under their name in the credential store, and the
/// owner cannot see or remove it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_users_variable_keeps_its_secret_under_their_name_and_is_out_of_the_owners_reach() {
    let pair = pair().await;
    make(
        pair.ann.0,
        pair.token.as_str(),
        "/api/env/ANNS",
        &json!({"kind": "secret", "value": "anns-secret", "hosts": ["anns.example"]}),
    )
    .await;
    // Her variable's secret is under her name in the credential store.
    let secret = pair
        .store
        .env_entries(pair.ann_id, &puddle_store::EnvScope::Global)
        .unwrap();
    let marked = secret[0]
        .value
        .as_secret()
        .unwrap()
        .id
        .as_str()
        .starts_with(&format!("u{}-env-", pair.ann_id));
    assert!(marked, "the secret's entry name carries Ann's id");
    let (_, body) = send(pair.owner.0, pair.token.as_str(), "GET", "/api/env", None).await;
    for anns_own in ["anns.example", "ANNS"] {
        assert!(
            !body.contains(anns_own),
            "/api/env holds {anns_own}: {body}"
        );
    }
    owner_cannot_delete(&pair, &["/api/env/ANNS".to_owned()]).await;
    shut_down(pair).await;
}

/// A user's pasted token is stored under their id, and the owner's identity list does not show it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_users_pasted_token_is_stored_under_their_id_and_unseen_by_the_owner() {
    let pair = pair().await;
    let source = ann_pastes_a_token(&pair).await;
    assert!(
        source.starts_with(&format!("u{}-tok-", pair.ann_id)),
        "{source}"
    );
    let (_, body) = send(
        pair.owner.0,
        pair.token.as_str(),
        "GET",
        "/api/identities",
        None,
    )
    .await;
    assert!(
        !body.contains(source.as_str()),
        "/api/identities holds {source}: {body}"
    );
    shut_down(pair).await;
}

/// A user's identity on a pasted token of theirs attaches to their workspace and sets their git
/// defaults; the owner sees none of it and cannot remove it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_users_identity_attaches_to_their_workspace_and_is_out_of_the_owners_reach() {
    let pair = pair().await;
    let (owner, ann, token) = (pair.owner.0, pair.ann.0, pair.token.as_str());
    let anns = ann_makes_a_workspace(&pair).await;
    let source = ann_pastes_a_token(&pair).await;
    let identity = make(
        ann,
        token,
        "/api/identities",
        &identity_body(
            "Anns",
            &json!({"kind": "stored", "id": source, "host": "github.com"}),
        ),
    )
    .await;
    let (status, body) = send(
        ann,
        token,
        "PUT",
        &format!("/api/workspaces/{anns}/identities"),
        Some(&json!({"ids": [identity]})),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let (status, body) = send(
        ann,
        token,
        "PUT",
        "/api/identities/git-defaults",
        Some(&json!({"only_push_listed": false})),
    )
    .await;
    assert_eq!(status, 200, "{body}");

    let (_, body) = send(owner, token, "GET", "/api/identities", None).await;
    for anns_own in ["Anns", source.as_str()] {
        assert!(
            !body.contains(anns_own),
            "/api/identities holds {anns_own}: {body}"
        );
    }
    let (_, defaults) = send(owner, token, "GET", "/api/identities/git-defaults", None).await;
    assert!(
        defaults.contains(r#""only_push_listed":true"#),
        "{defaults}"
    );
    owner_cannot_delete(&pair, &[format!("/api/identities/{identity}")]).await;
    shut_down(pair).await;
}

/// A user's audit holds their records and not the owner's, and the owner's audit lacks theirs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_users_audit_holds_their_records_and_the_owners_does_not() {
    let pair = pair().await;
    let (owner, ann, token) = (pair.owner.0, pair.ann.0, pair.token.as_str());
    let anns = ann_makes_a_workspace(&pair).await;
    ann_makes_a_global_rule(&pair).await;
    let (_, audit) = send(ann, token, "GET", "/api/audit", None).await;
    assert!(audit.contains("anns.example"), "{audit}");
    let (_, audit) = send(owner, token, "GET", "/api/audit", None).await;
    assert!(!audit.contains(r#""pattern":"anns.example""#), "{audit}");
    assert!(
        !audit.contains(&format!(r#""workspace_id":"{anns}""#)),
        "{audit}"
    );
    shut_down(pair).await;
}
