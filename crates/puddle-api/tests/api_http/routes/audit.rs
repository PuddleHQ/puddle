// SPDX-License-Identifier: AGPL-3.0-or-later
//! The audit log: paging, filters, search, typed records and the destination categories.

use super::*;

#[tokio::test]
async fn audit_pages_back_newest_first_and_follow_the_tail_oldest_first() {
    let api = start().await;
    for host in ["a.example.com", "b.example.com", "c.example.com"] {
        let id = api.request("box", host);
        let reply = api
            .send(
                "POST",
                &format!("/api/pending/{id}/approve"),
                Some(&json!({})),
            )
            .await;
        assert_eq!(reply.status, 200);
    }
    // Newest first, `before` pages back, and the last page says there is no older one.
    let first = api.get("/api/audit?limit=2").await.json();
    let entries = first["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    let (newest, second) = (
        entries[0]["id"].as_i64().unwrap(),
        entries[1]["id"].as_i64().unwrap(),
    );
    assert!(newest > second);
    assert!(entries[0]["record"]["type"].is_string(), "{first}");
    assert!(entries[0]["record"]["ts"].is_u64(), "{first}");
    assert_eq!(first["next_after"], newest);
    assert_eq!(first["next_before"], second);
    let mut seen = vec![newest, second];
    let mut before = second;
    loop {
        let page = api
            .get(&format!("/api/audit?before={before}&limit=2"))
            .await
            .json();
        let ids: Vec<i64> = page["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["id"].as_i64().unwrap())
            .collect();
        seen.extend(&ids);
        match page["next_before"].as_i64() {
            Some(next) => before = next,
            None => break,
        }
    }
    let mut oldest_first = seen.clone();
    oldest_first.sort_unstable();
    oldest_first.dedup();
    assert_eq!(oldest_first.len(), seen.len(), "no record twice: {seen:?}");
    assert_eq!(
        oldest_first.len(),
        10,
        "System managed at start, then 3 x (created, rule, decided)"
    );
    // `after` reads oldest first.
    let tail = api
        .get(&format!("/api/audit?after={}&limit=100", oldest_first[2]))
        .await
        .json();
    let tail_ids: Vec<i64> = tail["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].as_i64().unwrap())
        .collect();
    assert_eq!(tail_ids, oldest_first[3..]);
    assert_eq!(tail["next_before"], json!(null));
    let end = tail["next_after"].as_i64().unwrap();
    let empty = api.get(&format!("/api/audit?after={end}")).await.json();
    assert_eq!(empty["entries"], json!([]));
    assert_eq!(empty["next_after"], end);
    for bad in [
        "/api/audit?limit=0",
        "/api/audit?limit=501",
        "/api/audit?after=1&before=9",
        "/api/audit?workspace=Not%20A%20Name",
        "/api/audit?from=10&to=10",
        "/api/audit?type=nope",
        "/api/audit?outcome=nope",
    ] {
        let status = api.get(bad).await.status;
        assert!(status == 422 || status == 400, "{bad}: {status}");
    }
    assert_eq!(api.get("/api/audit?limit=0").await.status, 422);
    assert_eq!(api.get("/api/audit?after=x").await.status, 400);
    assert_eq!(api.get("/api/audit?workspace=a%20b").await.status, 422);
    assert_eq!(api.get("/api/audit?unknown=1").await.status, 400);
    api.running.shutdown().await;
}

#[tokio::test]
async fn audit_filters_run_on_the_server() {
    let api = start().await;
    let a = api.request("alpha", "api.github.com");
    api.request("beta", "registry.npmjs.org");
    api.clock.advance(60_000);
    api.send("POST", &format!("/api/pending/{a}/deny"), Some(&json!({})))
        .await;
    let t = api.clock.now_ms();
    let types = |reply: crate::common::Reply| -> Vec<String> {
        reply.json()["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["record"]["type"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        types(api.get("/api/audit?workspace=beta").await),
        ["pending_created"]
    );
    assert_eq!(
        types(api.get("/api/audit?type=rule_created").await),
        ["rule_created"]
    );
    assert_eq!(
        types(api.get("/api/audit?outcome=deny").await),
        ["pending_decided"]
    );
    assert_eq!(
        types(
            api.get("/api/audit?host_contains=GITHUB&type=pending_created")
                .await
        ),
        ["pending_created"]
    );
    assert_eq!(
        types(api.get("/api/audit?host_contains=nothing").await),
        Vec::<String>::new()
    );
    // An empty filter value is no filter (a form that sends `host_contains=`). The fifth record is
    // System managed's, written when the API started.
    assert_eq!(
        types(api.get("/api/audit?host_contains=&workspace=").await).len(),
        5
    );
    assert_eq!(
        types(api.get(&format!("/api/audit?from={t}")).await),
        ["pending_decided", "rule_created"]
    );
    assert_eq!(
        types(api.get(&format!("/api/audit?to={t}&workspace=alpha")).await),
        ["pending_created"]
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn the_audit_search_box_matches_text_columns_and_combines_with_the_filters() {
    use puddle_types::{
        ConnectionDecision, ConnectionEvent, ConnectionLog, ConnectionReason, HttpRequestLine,
    };
    let api = start().await;
    api.own("box");
    let request = EgressRequest::new(
        WorkspaceId::new("box").unwrap(),
        Host::parse_normalised("example.com").unwrap(),
        443,
    );
    let mut event = ConnectionEvent::new(
        &request,
        ConnectionDecision::Deny,
        ConnectionReason::RequestRule,
    );
    event.http = Some(HttpRequestLine::new("DELETE", "/Admin/Users"));
    api.store.record(&event);
    api.request("other", "api.github.com");
    let hits = |reply: crate::common::Reply| reply.json()["entries"].as_array().unwrap().len();
    for found in ["example.com", "delete", "admin/users", "REQUEST_RULE"] {
        assert_eq!(
            hits(api.get(&format!("/api/audit?q={found}")).await),
            1,
            "{found}"
        );
    }
    assert_eq!(hits(api.get("/api/audit?q=github").await), 1);
    assert_eq!(hits(api.get("/api/audit?q=nothing-like-it").await), 0);
    // It narrows the other filters and is narrowed by them.
    assert_eq!(hits(api.get("/api/audit?q=example&workspace=box").await), 1);
    assert_eq!(
        hits(api.get("/api/audit?q=example&workspace=other").await),
        0
    );
    assert_eq!(hits(api.get("/api/audit?q=example&outcome=allow").await), 0);
    assert_eq!(
        hits(api.get("/api/audit?q=example&type=connection").await),
        1
    );
    // An empty `q` is no filter, as with the other text filters.
    assert_eq!(
        hits(api.get("/api/audit?q=").await),
        hits(api.get("/api/audit").await)
    );
    // Too long, or holding a control character (a line break would match across two fields).
    let long = "a".repeat(201);
    assert_eq!(api.get(&format!("/api/audit?q={long}")).await.status, 422);
    assert_eq!(api.get("/api/audit?q=a%0Ab").await.status, 422);
    api.running.shutdown().await;
}

#[tokio::test]
async fn audit_records_are_typed_including_the_upstream_hop() {
    use puddle_types::{ConnectionDecision, ConnectionEvent, ConnectionLog, ConnectionReason};
    let api = start().await;
    api.own("box");
    let request = EgressRequest::new(
        WorkspaceId::new("box").unwrap(),
        Host::parse_normalised("example.com").unwrap(),
        443,
    );
    let mut event =
        ConnectionEvent::new(&request, ConnectionDecision::Allow, ConnectionReason::Rule);
    event.upstream = Some("PROXY corp.example:3128".into());
    api.store.record(&event);
    let page = api
        .get("/api/audit?type=connection&outcome=allow")
        .await
        .json();
    let record = &page["entries"][0]["record"];
    assert_eq!(record["upstream"], "PROXY corp.example:3128");
    assert_eq!(record["decision"], "allow");
    assert_eq!(record["host"], "example.com");
    assert_eq!(record["rule_id"], json!(null));
    api.running.shutdown().await;
}

#[tokio::test]
async fn puddles_own_connections_have_an_origin_and_the_origin_filter_finds_them() {
    use puddle_types::{ConnectionDecision, ConnectionEvent, ConnectionLog, ConnectionReason};
    let api = start().await;
    api.own("box");
    let host = || Host::parse_normalised("registry-1.docker.io").unwrap();
    let mut pull = ConnectionEvent::puddle(
        host(),
        443,
        ConnectionDecision::Allow,
        ConnectionReason::PuddleRequest,
    );
    pull.bytes_down = 1024;
    api.store.record(&pull);
    api.store.record(&ConnectionEvent::new(
        &EgressRequest::new(WorkspaceId::new("box").unwrap(), host(), 443),
        ConnectionDecision::Allow,
        ConnectionReason::Rule,
    ));
    api.request("box", "other.example.com");

    let page = api.get("/api/audit?origin=puddle").await.json();
    let entries = page["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{page}");
    let record = &entries[0]["record"];
    assert_eq!(record["origin"], "puddle");
    assert_eq!(record["workspace_id"], json!(null));
    assert_eq!(record["reason"], "puddle_request");
    assert_eq!(record["bytes_down"], 1024);

    let page = api.get("/api/audit?origin=workspace").await.json();
    let entries = page["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{page}");
    assert_eq!(entries[0]["record"]["origin"], "workspace");
    assert_eq!(entries[0]["record"]["workspace_id"], "box");
    // Only connection records have an origin; a workspace filter excludes Puddle's own.
    let both = api
        .get("/api/audit?origin=puddle&workspace=box")
        .await
        .json();
    assert!(both["entries"].as_array().unwrap().is_empty(), "{both}");
    assert_eq!(api.get("/api/audit?origin=elsewhere").await.status, 400);
    api.running.shutdown().await;
}

#[tokio::test]
async fn local_destinations_name_the_toggle_that_blocks_their_approval() {
    let api = start().await;
    let private = api.request("box", "10.0.0.5");
    let loopback = api.request("box", "localhost");
    let public = api.request("box", "www.example.com");
    let blocked = |list: &Value| -> Vec<(i64, Value)> {
        let mut rows: Vec<_> = list["requests"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| (r["id"].as_i64().unwrap(), r["blocked_by"].clone()))
            .collect();
        rows.sort_by_key(|(id, _)| *id);
        rows
    };
    let list = api.get("/api/pending").await.json();
    assert_eq!(
        blocked(&list),
        [
            (private, json!("private")),
            (loopback, json!("loopback")),
            (public, json!(null))
        ]
    );
    let one = api.get(&format!("/api/pending/{private}")).await.json();
    assert_eq!(one["blocked_by"], "private");
    let inbox = api.get("/api/inbox").await.json();
    let in_inbox: usize = inbox["groups"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|g| g["requests"].as_array().unwrap())
        .filter(|r| !r["blocked_by"].is_null())
        .count();
    assert_eq!(in_inbox, 2);

    // Switching the toggle on (here for every workspace) frees only that category.
    let put = api
        .send(
            "PUT",
            "/api/settings",
            Some(&json!({"workspace_defaults": {"local_toggles": {"private": true}}})),
        )
        .await;
    assert_eq!(put.status, 200, "{}", put.body);
    let list = api.get("/api/pending").await.json();
    assert_eq!(
        blocked(&list),
        [
            (private, json!(null)),
            (loopback, json!("loopback")),
            (public, json!(null))
        ]
    );
    // A decided request is never blocked.
    let denied = api
        .send(
            "POST",
            &format!("/api/pending/{loopback}/deny"),
            Some(&json!({})),
        )
        .await;
    assert_eq!(denied.json()["request"]["blocked_by"], json!(null));
    api.running.shutdown().await;
}

/// The UI used to guess the toggle from the address and disagreed with the proxy on these three
/// (it said "special" for 0.0.0.0 and 100.64/10 and nothing for multicast). It now shows what the
/// service says, so the service has to say the proxy class for each.
#[tokio::test]
async fn the_blocking_toggle_is_the_proxy_class_for_addresses_a_browser_copy_got_wrong() {
    let api = start().await;
    let unspecified = api.request("box", "0.0.0.0");
    let cgnat = api.request("box", "100.64.0.1");
    let multicast = api.request("box", "224.0.0.1");
    let one = |id: i64| {
        let path = format!("/api/pending/{id}");
        let api = &api;
        async move { api.get(&path).await.json()["blocked_by"].clone() }
    };
    assert_eq!(one(unspecified).await, "loopback");
    assert_eq!(one(cgnat).await, "private");
    assert_eq!(one(multicast).await, "special");
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_company_network_destination_names_its_toggle_and_only_while_it_is_off() {
    let signals = puddle_netpolicy::StaticSignals::new().with_private_access_client();
    let api = start_with_company_signals(Arc::new(signals)).await;
    api.own("box");
    let company = api.request("box", "100.64.3.7");
    let private = api.request("box", "10.0.0.5");
    let one = |id: i64| {
        let path = format!("/api/pending/{id}");
        let api = &api;
        async move { api.get(&path).await.json()["blocked_by"].clone() }
    };
    assert_eq!(one(company).await, "company_network");
    let signal = |id: i64| {
        let path = format!("/api/pending/{id}");
        let api = &api;
        async move { api.get(&path).await.json()["company_signal"].clone() }
    };
    assert_eq!(signal(company).await, "private_access_cgnat");
    assert_eq!(signal(private).await, json!(null));
    // The category comes from the host's signals alone: other private addresses stay private.
    assert_eq!(one(private).await, "private");
    // The private toggle does not free it.
    let put = api
        .send(
            "PUT",
            "/api/settings",
            Some(&json!({"workspace_defaults": {"local_toggles": {"private": true}}})),
        )
        .await;
    assert_eq!(put.status, 200, "{}", put.body);
    assert_eq!(one(company).await, "company_network");
    assert_eq!(one(private).await, json!(null));
    // Its own toggle does, for one workspace.
    let put = api
        .send(
            "PUT",
            "/api/settings/workspaces/box",
            Some(&json!({"overrides": {"local_toggles": {"company_network": true}}})),
        )
        .await;
    assert_eq!(put.status, 200, "{}", put.body);
    assert_eq!(one(company).await, json!(null));
    // The signal stays, so a client that reads address ranges still knows it is the company's.
    assert_eq!(signal(company).await, "private_access_cgnat");
    api.running.shutdown().await;
}

#[tokio::test]
async fn the_audit_log_filters_on_the_company_network_category() {
    use puddle_types::{
        CompanySignal, ConnectionDecision, ConnectionEvent, ConnectionLog, ConnectionReason,
    };
    let api = start().await;
    api.own("box");
    let ask = |host: &str| {
        EgressRequest::new(
            WorkspaceId::new("box").unwrap(),
            Host::parse_normalised(host).unwrap(),
            443,
        )
    };
    let mut company = ConnectionEvent::new(
        &ask("100.64.3.7"),
        ConnectionDecision::Allow,
        ConnectionReason::Rule,
    );
    company.company_network = Some(CompanySignal::VpnRoute);
    api.store.record(&company);
    api.store.record(&ConnectionEvent::new(
        &ask("example.com"),
        ConnectionDecision::Allow,
        ConnectionReason::Rule,
    ));
    let hosts = |reply: crate::common::Reply| -> Vec<String> {
        reply.json()["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e["record"]["host"].as_str().map(str::to_owned))
            .collect()
    };
    assert_eq!(
        hosts(api.get("/api/audit?category=company_network").await),
        ["100.64.3.7"]
    );
    // An empty category is no filter; an unknown one is refused.
    assert_eq!(
        hosts(api.get("/api/audit?category=").await),
        ["example.com", "100.64.3.7"]
    );
    assert_eq!(api.get("/api/audit?category=other").await.status, 422);
    api.running.shutdown().await;
}

#[tokio::test]
async fn without_host_signals_a_cgnat_address_is_plain_private() {
    let api = start().await;
    let id = api.request("box", "100.64.3.7");
    let one = api.get(&format!("/api/pending/{id}")).await.json();
    assert_eq!(one["blocked_by"], "private");
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_search_text_and_a_host_needle_may_be_as_long_as_the_limit_and_no_longer() {
    let api = start().await;
    for (name, most) in [("q", 200), ("host_contains", 253)] {
        let at_limit = api
            .get(&format!("/api/audit?{name}={}", "a".repeat(most)))
            .await;
        assert_eq!(at_limit.status, 200, "{name}: {}", at_limit.body);
        let over = api
            .get(&format!("/api/audit?{name}={}", "a".repeat(most + 1)))
            .await;
        assert_eq!(over.status, 422, "{name}: {}", over.body);
    }
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_page_that_is_not_full_has_no_older_page_and_a_full_one_has() {
    let api = start().await;
    let id = api.request("box", "a.example.com");
    api.send(
        "POST",
        &format!("/api/pending/{id}/approve"),
        Some(&json!({})),
    )
    .await;
    let all = api.get("/api/audit?limit=500").await.json();
    let count = all["entries"].as_array().unwrap().len();
    assert!(count >= 3, "{all}");
    // Fewer records than the limit: this is the oldest page.
    assert_eq!(all["next_before"], json!(null), "{all}");
    // Exactly as many as the limit fills the page, so an older one may exist.
    let full = api.get(&format!("/api/audit?limit={count}")).await.json();
    let oldest = full["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].as_i64().unwrap())
        .min();
    assert_eq!(full["next_before"].as_i64(), oldest, "{full}");
    api.running.shutdown().await;
}

#[tokio::test]
async fn unreadable_global_settings_leave_every_pending_request_unblocked() {
    use puddle_api::SettingsRepo as _;

    let (logs, _guard) = puddle_test_kit::capture_logs();
    let api = start().await;
    api.settings
        .save_global(json!({"schema_version": 99}))
        .unwrap();
    let private = api.request("box", "10.0.0.5");
    let list = api.get("/api/pending").await;
    assert_eq!(list.status, 200, "{}", list.body);
    let rows = list.json()["requests"].as_array().unwrap().clone();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["id"], private);
    assert_eq!(rows[0]["blocked_by"], json!(null));
    assert!(
        logs.text().contains("global settings unreadable"),
        "{}",
        logs.text()
    );
    api.running.shutdown().await;
}
