// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

/// A guard that blocks loopback like production does, but only in the name stage and per address.
fn production_check() -> Arc<dyn puddle_proxy::AddressCheck> {
    Arc::new(puddle_netpolicy::NetPolicy::new(Arc::new(
        puddle_netpolicy::LocalAccess::NONE,
    )))
}

#[tokio::test]
async fn hostile_a_name_that_resolves_to_a_local_address_never_reaches_any_hop() {
    let proxy = FakeProxy::start(Behaviour::Open).await;
    let (up, os) = upstream(vec![via(&proxy), Hop::Direct], Arc::new(NoAuth));
    let rig = Rig::new(
        StaticResolver::new().with("rebind.test", &[ip("127.0.0.1")]),
        up,
        Some(production_check()),
    );
    rig.policy.allow(&host("rebind.test"));
    let mut guest = rig.guest().await;
    let (code, headers, _) = guest.connect_to("rebind.test:443").await;
    assert_eq!(code, 403);
    assert_eq!(header(&headers, "x-puddle-decision"), Some("blocked"));
    assert_eq!(
        proxy.connections(),
        0,
        "the guard runs before the route is asked"
    );
    assert_eq!(os.pac_calls(), 0, "not even discovery ran");
    assert_eq!(rig.events(1).await[0].upstream, None);
}

#[tokio::test]
async fn hostile_a_literal_metadata_address_is_blocked_before_the_route_is_asked() {
    let proxy = FakeProxy::start(Behaviour::Open).await;
    let (up, os) = upstream(vec![via(&proxy)], Arc::new(NoAuth));
    let rig = Rig::new(StaticResolver::new(), up, Some(production_check()));
    let mut guest = rig.guest().await;
    for target in ["169.254.169.254:80", "[fd00:ec2::254]:80", "10.0.0.5:22"] {
        let (code, headers, _) = guest.connect_to(target).await;
        assert_eq!(code, 403, "{target}");
        assert!(header(&headers, "x-puddle-blocked").is_some(), "{target}");
    }
    let (code, _, _) = guest
        .request("GET http://169.254.169.254/latest/meta-data/ HTTP/1.1\r\nHost: x\r\n\r\n")
        .await;
    assert_eq!(code, 403);
    assert_eq!(proxy.connections(), 0);
    assert_eq!(os.pac_calls(), 0);
}

// macOS answers only 127.0.0.1 on its loopback; Linux and Windows answer all of 127.0.0.0/8.
#[cfg(not(target_os = "macos"))]
#[tokio::test]
async fn hostile_an_ip_deny_rule_beats_the_proxy_the_proxy_never_gets_the_name_or_the_address() {
    // `mixed.test` resolves to a denied address (127.0.0.2, R-27) and an allowed one (127.0.0.1).
    // The company proxy would resolve the name to the denied one if it were told the name.
    let secret = TcpListener::bind("127.0.0.2:0")
        .await
        .expect("127.0.0.2 is on the loopback of Linux and Windows");
    let secret_addr = secret.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&hits);
    tokio::spawn(async move {
        while secret.accept().await.is_ok() {
            count.fetch_add(1, Ordering::SeqCst);
        }
    });
    let allowed = echo().await;
    let proxy = FakeProxy::start(Behaviour::Open).await;
    proxy.resolve_name("mixed.test", secret_addr);
    let (up, _) = upstream(vec![via(&proxy)], Arc::new(NoAuth));
    let rig = Rig::new(
        StaticResolver::new().with("mixed.test", &[ip("127.0.0.2"), ip("127.0.0.1")]),
        up,
        None,
    );
    rig.policy.allow(&host("mixed.test"));
    rig.policy.deny_host(&host("127.0.0.2"));
    let mut guest = rig.guest().await;
    let (code, _, mut tunnel) = guest
        .connect_to(&format!("mixed.test:{}", allowed.addr.port()))
        .await;
    assert_eq!(code, 200);
    echo_through(&mut tunnel, b"only the allowed address").await;
    drop(tunnel);
    let target = &proxy.seen()[0].target;
    assert_eq!(
        *target,
        allowed.addr.to_string(),
        "an address, not the name"
    );
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "the denied address was never contacted"
    );
    assert_eq!(rig.events(1).await[0].resolved_ip, Some(ip("127.0.0.1")));
}

#[tokio::test]
async fn hostile_when_every_address_is_ip_denied_no_hop_is_contacted() {
    let proxy = FakeProxy::start(Behaviour::Open).await;
    let (up, os) = upstream(vec![via(&proxy), Hop::Direct], Arc::new(NoAuth));
    let rig = Rig::new(
        StaticResolver::new().with("denied.test", &[ip("127.0.0.2")]),
        up,
        None,
    );
    rig.policy.allow(&host("denied.test"));
    rig.policy.deny_host(&host("127.0.0.2"));
    let mut guest = rig.guest().await;
    let (code, headers, _) = guest.connect_to("denied.test:443").await;
    assert_eq!(code, 403);
    assert_eq!(header(&headers, "x-puddle-decision"), Some("deny"));
    assert_eq!(proxy.connections(), 0);
    assert_eq!(os.pac_calls(), 0);
}

#[tokio::test]
async fn hostile_a_guest_cannot_supply_proxy_credentials_or_smuggle_a_second_request() {
    let proxy = FakeProxy::start(Behaviour::Open).await;
    let (up, _) = upstream(vec![via(&proxy)], Arc::new(NoAuth));
    let rig = Rig::new(StaticResolver::new().with("plain.test", &[LOCAL]), up, None);
    rig.policy.allow(&host("plain.test"));
    let mut guest = rig.guest().await;
    let (code, _, mut body) = guest
        .request(concat!(
            "GET http://plain.test/one HTTP/1.1\r\n",
            "Host: elsewhere.test\r\n",
            "Proxy-Authorization: Basic Z3Vlc3Q6Z3Vlc3Q=\r\n",
            "Proxy-Connection: keep-alive\r\n",
            "X-Puddle-Workspace: other\r\n",
            "\r\n",
            "GET http://plain.test/two HTTP/1.1\r\nHost: plain.test\r\n",
            "Proxy-Authorization: Basic c2Vjb25kOnNlY29uZA==\r\nConnection: close\r\n\r\n",
        ))
        .await;
    assert_eq!(code, 200);
    let _ = read_to_end(&mut body).await;
    let gets: Vec<_> = proxy
        .seen()
        .into_iter()
        .filter(|s| s.method == "GET")
        .collect();
    assert_eq!(
        gets.iter().map(|g| g.target.as_str()).collect::<Vec<_>>(),
        ["http://plain.test:80/one", "http://plain.test:80/two"],
        "the pipelined request goes as its own request, decided on its own"
    );
    assert_eq!(rig.events(2).await.len(), 2, "one record per request");
    for get in &gets {
        assert_eq!(
            get.proxy_authorization, None,
            "the guest's credential is not forwarded"
        );
        let host_header = get.headers.iter().find(|(n, _)| n == "host").unwrap();
        assert_eq!(host_header.1, "plain.test", "Host is the checked target");
        assert!(
            get.headers.iter().all(|(n, _)| !n.starts_with("x-puddle-")),
            "Puddle's own header names never travel: {:?}",
            get.headers
        );
    }
}

/// With Puddle's own credential for the company proxy configured, a guest's `Proxy-Authorization`
/// (on the `CONNECT` and on a plain request, in any case, twice) does not reach the proxy beside
/// it or over it: the proxy sees Puddle's value only.
#[tokio::test]
async fn hostile_hg17_the_guests_proxy_authorization_never_reaches_the_company_proxy() {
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
    let own = format!("Basic {}", BASE64.encode(format!("alice:{secret}")));
    let theirs = ["Basic Z3Vlc3Q6cHc=", "Bearer second-guest-value"];
    let (code, _, mut tunnel) = guest
        .request(&format!(
            "CONNECT site.test:{port} HTTP/1.1\r\nHost: site.test:{port}\r\nProxy-Authorization: {}\r\nproxy-authorization: {}\r\n\r\n",
            theirs[0],
            theirs[1],
            port = server.addr.port()
        ))
        .await;
    assert_eq!(code, 200);
    echo_through(&mut tunnel, b"signed in").await;
    drop(tunnel);
    let (code, _, mut body) = guest
        .request(&format!(
            "GET http://site.test:{port}/x HTTP/1.1\r\nHost: site.test\r\nProxy-Authorization: {}\r\nPROXY-AUTHORIZATION: {}\r\nConnection: close\r\n\r\n",
            theirs[0],
            theirs[1],
            port = server.addr.port()
        ))
        .await;
    assert_eq!(code, 200);
    let _ = read_to_end(&mut body).await;
    let seen = proxy.seen();
    let methods: Vec<_> = seen.iter().map(|s| s.method.as_str()).collect();
    assert!(
        methods.contains(&"CONNECT") && methods.contains(&"GET"),
        "{methods:?}"
    );
    let mut answered = 0;
    for request in &seen {
        let values: Vec<_> = request
            .headers
            .iter()
            .filter(|(name, _)| name == "proxy-authorization")
            .map(|(_, value)| value.as_str())
            .collect();
        assert!(
            values.iter().all(|value| *value == own),
            "{} {}: {values:?}",
            request.method,
            request.target
        );
        answered += values.len();
    }
    assert!(
        answered >= 2,
        "both requests were signed in with Puddle's own value"
    );
}

#[tokio::test]
async fn hostile_a_hostile_company_proxy_cannot_hang_or_loop_the_workspace_proxy() {
    for behaviour in [Behaviour::Garbage, Behaviour::Silent, Behaviour::Always407] {
        let proxy = FakeProxy::start(behaviour).await;
        let (up, _) = upstream(vec![via(&proxy)], basic("u", &fixture::password("unused")));
        let rig = Rig::new(StaticResolver::new().with("site.test", &[LOCAL]), up, None);
        rig.policy.allow(&host("site.test"));
        let mut guest = rig.guest().await;
        let (code, _, _) =
            tokio::time::timeout(Duration::from_secs(10), guest.connect_to("site.test:443"))
                .await
                .expect("the proxy must answer in bounded time");
        assert_eq!(code, 502);
        // And it still serves the next request.
        let (code, _, _) = guest.connect_to("site.test:443").await;
        assert_eq!(code, 502);
    }
}

// ---- the outcome of reaching the destination ----
