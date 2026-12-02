// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

#[tokio::test]
async fn a_tunnel_on_a_route_that_is_gone_is_reset_within_two_seconds_and_new_ones_take_the_new_route()
 {
    let server = echo().await;
    let proxy = FakeProxy::start(Behaviour::Open).await;
    proxy.resolve_name("site.test", server.addr);
    let (network, up) = Network::upstream(vec![via(&proxy)]);
    let rig = Rig::new(StaticResolver::new().with("site.test", &[LOCAL]), up, None);
    rig.policy.allow(&host("site.test"));
    let mut guest = rig.guest().await;
    let authority = format!("site.test:{}", server.addr.port());

    let (code, _, mut old) = guest.connect_to(&authority).await;
    assert_eq!(code, 200);
    echo_through(&mut old, b"before the change").await;

    // The machine leaves the company network: the route is DIRECT now.
    network.flip(vec![Hop::Direct]);
    assert!(
        ends_within(&mut old, Duration::from_secs(2)).await,
        "the old tunnel must be closed within 2 s of the new epoch"
    );

    let (code, _, mut fresh) = guest.connect_to(&authority).await;
    assert_eq!(code, 200);
    echo_through(&mut fresh, b"after the change").await;
    drop(fresh);
    drop(old);
    let events = rig.events(2).await;
    let hops: Vec<_> = events.iter().filter_map(|e| e.upstream.clone()).collect();
    assert!(
        hops.contains(&format!("PROXY {}", proxy.proxy_addr())),
        "{hops:?}"
    );
    assert!(hops.contains(&"DIRECT".to_owned()), "{hops:?}");
    assert_eq!(
        proxy.connections(),
        1,
        "the new tunnel did not use the proxy"
    );
}

#[tokio::test]
async fn a_tunnel_whose_hop_is_still_on_the_new_route_is_left_alone() {
    let server = echo().await;
    let proxy = FakeProxy::start(Behaviour::Open).await;
    proxy.resolve_name("site.test", server.addr);
    let (network, up) = Network::upstream(vec![via(&proxy)]);
    let rig = Rig::new(StaticResolver::new().with("site.test", &[LOCAL]), up, None);
    rig.policy.allow(&host("site.test"));
    let mut guest = rig.guest().await;
    let (code, _, mut tunnel) = guest
        .connect_to(&format!("site.test:{}", server.addr.port()))
        .await;
    assert_eq!(code, 200);
    // A network change that leaves the proxy on the route (first or as a fallback).
    network.flip(vec![Hop::Direct, via(&proxy)]);
    assert!(
        !ends_within(&mut tunnel, Duration::from_millis(500)).await,
        "the hop is still part of the route"
    );
    echo_through(&mut tunnel, b"still open").await;
}

#[tokio::test]
async fn a_pull_tunnel_is_reset_when_its_route_is_gone() {
    let server = echo().await;
    let proxy = FakeProxy::start(Behaviour::Open).await;
    proxy.resolve_name("registry.corp.test", server.addr);
    let (network, up) = Network::upstream(vec![via(&proxy)]);
    let rig = pull_rig(StaticResolver::new(), up);
    let (head, mut tunnel) =
        pull_connect(&rig, &format!("registry.corp.test:{}", server.addr.port())).await;
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    network.flip(vec![Hop::Direct]);
    let mut buf = [0_u8; 16];
    let read = tokio::time::timeout(Duration::from_secs(2), tunnel.read(&mut buf))
        .await
        .expect("the pull tunnel is closed within 2 s");
    assert!(matches!(read, Ok(0) | Err(_)), "{read:?}");
}

/// A plain-HTTP connection kept to the company proxy carries the next request while the network
/// stays the same; after a network change the next request goes out on the new route.
#[tokio::test]
async fn a_kept_plain_connection_is_not_reused_after_a_network_change() {
    let (web, direct) = keep_alive_server().await;
    let proxy = FakeProxy::start(Behaviour::Open).await;
    let (network, up) = Network::upstream(vec![via(&proxy)]);
    let rig = Rig::new(StaticResolver::new().with("plain.test", &[LOCAL]), up, None);
    rig.policy.allow(&host("plain.test"));
    let mut guest = rig.guest().await;
    let mut reader = BufReader::new(guest.control.open_stream().await.unwrap());
    let mut ask = async |path: &str| {
        let request = keepalive_get("plain.test", web, path);
        reader
            .get_mut()
            .write_all(request.as_bytes())
            .await
            .unwrap();
        let got = answer(&mut reader, "GET").await;
        assert_eq!(got.code, 200, "{path}");
        String::from_utf8(got.body).unwrap()
    };
    let port = web.port();
    assert_eq!(
        ask("/1").await,
        format!("via-proxy http://plain.test:{port}/1")
    );
    assert_eq!(
        ask("/2").await,
        format!("via-proxy http://plain.test:{port}/2")
    );

    // The machine leaves the company network: the route is DIRECT now.
    network.flip(vec![Hop::Direct]);
    assert_eq!(ask("/3").await, "/3");

    let conns: Vec<_> = proxy
        .seen()
        .into_iter()
        .filter(|s| s.method == "GET")
        .map(|s| s.conn)
        .collect();
    assert_eq!(conns, [1, 1], "the first two on one proxy connection");
    assert_eq!(direct.lines(), ["GET /3"], "the third on the new route");
    let hops: Vec<_> = rig
        .events(3)
        .await
        .into_iter()
        .map(|e| e.upstream.unwrap_or_default())
        .collect();
    let via_proxy = format!("PROXY {}", proxy.proxy_addr());
    assert_eq!(hops, [via_proxy.as_str(), via_proxy.as_str(), "DIRECT"]);
}

// ---- the pull proxy ----
