// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

#[tokio::test]
async fn connect_goes_through_the_company_proxy_and_the_audit_names_the_hop() {
    let server = echo().await;
    let proxy = FakeProxy::start(Behaviour::Open).await;
    proxy.resolve_name("site.test", server.addr);
    let (up, _) = upstream(vec![via(&proxy)], Arc::new(NoAuth));
    let rig = Rig::new(StaticResolver::new().with("site.test", &[LOCAL]), up, None);
    rig.policy.allow(&host("site.test"));
    let mut guest = rig.guest().await;
    let (code, _, mut tunnel) = guest
        .connect_to(&format!("site.test:{}", server.addr.port()))
        .await;
    assert_eq!(code, 200);
    echo_through(&mut tunnel, b"through the company proxy").await;
    drop(tunnel);
    assert_eq!(
        proxy.seen()[0].target,
        format!("site.test:{}", server.addr.port()),
        "a proxy is told the name when every address passed"
    );
    let events = rig.events(1).await;
    assert_eq!(
        events[0].upstream.as_deref(),
        Some(format!("PROXY {}", proxy.proxy_addr()).as_str())
    );
    assert_eq!(events[0].resolved_ip, None);
    assert_eq!(events[0].outcome, Some(ConnectionOutcome::Connected));
}

#[tokio::test]
async fn absolute_form_goes_through_the_company_proxy() {
    let proxy = FakeProxy::start(Behaviour::Open).await;
    let (up, _) = upstream(vec![via(&proxy)], Arc::new(NoAuth));
    let rig = Rig::new(StaticResolver::new().with("plain.test", &[LOCAL]), up, None);
    rig.policy.allow(&host("plain.test"));
    let mut guest = rig.guest().await;
    let (code, _, mut body) = guest
        .request("GET http://plain.test:8080/a/b?q=1 HTTP/1.1\r\nHost: plain.test:8080\r\nConnection: close\r\n\r\n")
        .await;
    assert_eq!(code, 200);
    assert_eq!(
        read_to_end(&mut body).await,
        "via-proxy http://plain.test:8080/a/b?q=1"
    );
    let get = proxy
        .seen()
        .into_iter()
        .find(|s| s.method == "GET")
        .unwrap();
    assert_eq!(get.target, "http://plain.test:8080/a/b?q=1");
    let events = rig.events(1).await;
    assert!(events[0].upstream.as_deref().unwrap().starts_with("PROXY "));
}

#[tokio::test]
async fn a_407_from_the_company_proxy_is_answered_with_the_configured_credentials() {
    let secret = fixture::canary("proxy");
    let server = echo().await;
    let proxy = FakeProxy::start(Behaviour::Basic {
        user: "alice".into(),
        password: secret.clone(),
    })
    .await;
    proxy.resolve_name("site.test", server.addr);
    let (up, _) = upstream(vec![via(&proxy)], basic("alice", &secret));
    let rig = Rig::new(StaticResolver::new().with("site.test", &[LOCAL]), up, None);
    rig.policy.allow(&host("site.test"));
    let mut guest = rig.guest().await;

    let (code, headers, mut tunnel) = guest
        .connect_to(&format!("site.test:{}", server.addr.port()))
        .await;
    assert_eq!(code, 200);
    echo_through(&mut tunnel, b"signed in").await;
    let leaked = headers.join("\n");
    assert!(
        !leaked.contains("authorization") && !leaked.contains("CANARY"),
        "{leaked}"
    );
    drop(tunnel);

    // Plain HTTP on the same proxy: probe, credential, request carrying Basic.
    let (code, _, body) = guest
        .request(
            "GET http://plain.test:80/x HTTP/1.1\r\nHost: plain.test\r\nConnection: close\r\n\r\n",
        )
        .await;
    assert_eq!(
        code, 403,
        "plain.test is not allowed yet: the rules said no first"
    );
    drop(body);
    rig.policy.allow(&host("plain.test"));
    let (code, _, mut body) = guest
        .request(
            "GET http://plain.test:80/x HTTP/1.1\r\nHost: plain.test\r\nConnection: close\r\n\r\n",
        )
        .await;
    assert_eq!(code, 200);
    assert!(
        read_to_end(&mut body)
            .await
            .ends_with("via-proxy http://plain.test:80/x")
    );
    let get = proxy
        .seen()
        .into_iter()
        .find(|s| s.method == "GET")
        .unwrap();
    assert!(
        get.proxy_authorization
            .as_deref()
            .unwrap()
            .starts_with("Basic ")
    );
}

#[tokio::test]
async fn no_configured_credentials_is_a_502_that_says_so_and_does_not_name_the_proxy() {
    let proxy = FakeProxy::start(Behaviour::Basic {
        user: "u".into(),
        password: "p".into(),
    })
    .await;
    let (up, _) = upstream(vec![via(&proxy)], Arc::new(BasicAuth::new()));
    let rig = Rig::new(StaticResolver::new().with("site.test", &[LOCAL]), up, None);
    rig.policy.allow(&host("site.test"));
    let mut guest = rig.guest().await;
    let (code, headers, mut body) = guest.connect_to("site.test:443").await;
    assert_eq!(code, 502);
    assert_eq!(
        header(&headers, "x-puddle-blocked-by"),
        Some("upstream-auth")
    );
    let text = read_to_end(&mut body).await;
    assert!(text.contains("Basic"), "{text}");
    assert!(!text.contains(&proxy.addr().port().to_string()), "{text}");
}

#[tokio::test]
async fn a_refusal_from_the_company_proxy_is_passed_on_and_never_retried_direct() {
    let direct = echo().await;
    let proxy = FakeProxy::start(Behaviour::Refuse(403)).await;
    let (up, _) = upstream(vec![via(&proxy), Hop::Direct], Arc::new(NoAuth));
    let rig = Rig::new(
        StaticResolver::new().with("blocked.test", &[LOCAL]),
        up,
        None,
    );
    rig.policy.allow(&host("blocked.test"));
    let mut guest = rig.guest().await;
    let (code, headers, _) = guest
        .connect_to(&format!("blocked.test:{}", direct.addr.port()))
        .await;
    assert_eq!(code, 403);
    assert_eq!(header(&headers, "x-puddle-blocked-by"), Some("upstream"));
    assert_eq!(
        direct.accepted.load(Ordering::SeqCst),
        0,
        "no silent DIRECT after a refusal"
    );
}

#[tokio::test]
async fn a_dead_proxy_falls_through_to_direct_which_uses_only_the_checked_address() {
    let server = echo().await;
    let (dead, _held) = dead_proxy();
    let (up, _) = upstream(vec![Hop::Proxy(dead), Hop::Direct], Arc::new(NoAuth));
    let rig = Rig::new(StaticResolver::new().with("site.test", &[LOCAL]), up, None);
    rig.policy.allow(&host("site.test"));
    let mut guest = rig.guest().await;
    let (code, headers, mut tunnel) = guest
        .connect_to(&format!("site.test:{}", server.addr.port()))
        .await;
    assert_eq!(code, 200, "{headers:?} {}", read_to_end(&mut tunnel).await);
    echo_through(&mut tunnel, b"direct after a dead hop").await;
    drop(tunnel);
    let events = rig.events(1).await;
    assert_eq!(events[0].upstream.as_deref(), Some("DIRECT"));
    assert_eq!(events[0].resolved_ip, Some(LOCAL));
}

#[tokio::test]
async fn a_name_only_the_company_proxy_can_resolve_goes_by_name_after_the_rules_say_yes() {
    let server = echo().await;
    let proxy = FakeProxy::start(Behaviour::Open).await;
    proxy.resolve_name("wiki.corp.test", server.addr);
    let (up, _) = upstream(vec![via(&proxy)], Arc::new(NoAuth));
    let rig = Rig::new(StaticResolver::new(), up, None);
    let authority = format!("wiki.corp.test:{}", server.addr.port());

    // Not allowed: refused by the rules before the proxy is involved.
    let mut guest = rig.guest().await;
    let (code, headers, _) = guest.connect_to(&authority).await;
    assert_eq!(code, 403);
    assert_eq!(header(&headers, "x-puddle-decision"), Some("pending"));
    assert_eq!(proxy.connections(), 0);
    rig.events(1).await;

    rig.policy.allow(&host("wiki.corp.test"));
    let (code, _, mut tunnel) = guest.connect_to(&authority).await;
    assert_eq!(code, 200);
    echo_through(&mut tunnel, b"split dns").await;
    drop(tunnel);
    let events = rig.events(2).await;
    let last = events.last().unwrap();
    assert_eq!(
        last.resolved_ip, None,
        "nothing was resolved here to record"
    );
    assert!(last.upstream.as_deref().unwrap().starts_with("PROXY "));
}

#[tokio::test]
async fn unresolvable_names_stay_a_502_when_resolving_via_the_upstream_is_off() {
    let proxy = FakeProxy::start(Behaviour::Open).await;
    let (up, _) = upstream(vec![via(&proxy)], Arc::new(NoAuth));
    let rig = Rig::new(
        StaticResolver::new(),
        up.with_resolve_via_upstream(false),
        None,
    );
    rig.policy.allow(&host("wiki.corp.test"));
    let mut guest = rig.guest().await;
    let (code, _, _) = guest.connect_to("wiki.corp.test:443").await;
    assert_eq!(code, 502);
    assert_eq!(proxy.connections(), 0);
}

// ---- hostile guest ----
