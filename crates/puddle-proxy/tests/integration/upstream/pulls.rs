// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

#[tokio::test]
async fn pulls_go_through_the_company_proxy_with_basic_auth_and_unknown_names_resolve_there() {
    let secret = fixture::canary("proxy");
    let server = echo().await;
    let proxy = FakeProxy::start(Behaviour::Basic {
        user: "alice".into(),
        password: secret.clone(),
    })
    .await;
    proxy.resolve_name("registry.corp.test", server.addr);
    let (up, _) = upstream(vec![via(&proxy)], basic("alice", &secret));
    // The registry name is unknown to this host's resolver: only the company proxy has it.
    let rig = pull_rig(StaticResolver::new(), up);
    let target = format!("registry.corp.test:{}", server.addr.port());
    let (head, mut stream) = pull_connect(&rig, &target).await;
    assert!(head.starts_with("HTTP/1.1 200 "), "{head}");
    stream.write_all(b"layer bytes").await.unwrap();
    let mut back = [0_u8; 11];
    stream.read_exact(&mut back).await.unwrap();
    assert_eq!(&back, b"layer bytes");
    // The audit names the hop that carried the pull, never its credential.
    drop(stream);
    let events = rig.log.wait_for(1, Duration::from_secs(5)).await;
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0].origin, puddle_types::ConnectionOrigin::Puddle);
    assert_eq!(
        events[0].upstream,
        Some(format!("PROXY {}", proxy.proxy_addr()))
    );
    fixture::assert_absent("the connection events", &format!("{events:?}"), &secret);
    let seen = proxy.seen();
    assert_eq!(seen.len(), 2, "one 407, then the credential");
    assert_eq!(seen[1].target, target);
    // The pull token is the pull proxy's own and never goes upstream.
    assert!(!format!("{seen:?}").contains(&rig.credentials));
}

#[tokio::test]
async fn pulls_still_need_the_token_and_the_guard_before_any_hop() {
    let proxy = FakeProxy::start(Behaviour::Open).await;
    let (up, os) = upstream(vec![via(&proxy)], Arc::new(NoAuth));
    let rig = pull_rig(
        StaticResolver::new().with("meta.test", &[ip("169.254.169.254")]),
        up,
    );
    let (head, _) = pull::send(
        rig.route.local_addr(),
        &pull::connect("registry.test:443", None),
    )
    .await;
    assert!(head.starts_with("HTTP/1.1 407 "), "{head}");
    let (head, _) = pull_connect(&rig, "meta.test:80").await;
    assert!(head.starts_with("HTTP/1.1 403 "), "{head}");
    let (head, _) = pull_connect(&rig, "169.254.169.254:80").await;
    assert!(head.starts_with("HTTP/1.1 403 "), "{head}");
    assert_eq!(proxy.connections(), 0);
    assert_eq!(os.pac_calls(), 0);
}

#[tokio::test]
async fn pulls_fall_back_from_a_dead_proxy_to_direct_with_a_checked_address() {
    let server = echo().await;
    let (dead, _held) = dead_proxy();
    let (up, _) = upstream(vec![Hop::Proxy(dead), Hop::Direct], Arc::new(NoAuth));
    let rig = pull_rig(StaticResolver::new().with("registry.test", &[LOCAL]), up);
    let (head, mut stream) =
        pull_connect(&rig, &format!("registry.test:{}", server.addr.port())).await;
    assert!(head.starts_with("HTTP/1.1 200 "), "{head}");
    stream.write_all(b"x").await.unwrap();
    let mut back = [0_u8; 1];
    stream.read_exact(&mut back).await.unwrap();
}

#[tokio::test]
async fn plain_http_pulls_carry_the_proxy_credential_not_the_pull_token() {
    let secret = fixture::canary("proxy");
    let proxy = FakeProxy::start(Behaviour::Basic {
        user: "alice".into(),
        password: secret.clone(),
    })
    .await;
    let (up, _) = upstream(vec![via(&proxy)], basic("alice", &secret));
    let rig = pull_rig(StaticResolver::new().with("mirror.test", &[LOCAL]), up);
    let (head, mut stream) = pull::send(
        rig.route.local_addr(),
        &format!(
            "GET http://mirror.test:8081/v2/ HTTP/1.1\r\nHost: mirror.test\r\nProxy-Authorization: Basic {}\r\n\r\n",
            rig.credentials
        ),
    )
    .await;
    assert!(head.starts_with("HTTP/1.1 200 "), "{head}");
    let mut body = String::new();
    stream.read_to_string(&mut body).await.unwrap();
    assert!(
        body.ends_with("via-proxy http://mirror.test:8081/v2/"),
        "{body}"
    );
    let get = proxy
        .seen()
        .into_iter()
        .find(|s| s.method == "GET")
        .unwrap();
    let sent = get.proxy_authorization.unwrap();
    assert_ne!(sent, format!("Basic {}", rig.credentials));
    assert_eq!(
        sent,
        format!("Basic {}", BASE64.encode(format!("alice:{secret}")))
    );
}
