// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

#[tokio::test]
async fn bytes_sent_with_the_connect_reach_the_server() {
    let echo = echo_server().await;
    let rig = Rig::new(&ProxyConfig::default());
    rig.policy.allow(&host("127.0.0.1"));
    let mut guest = rig.guest().await;
    let mut stream = guest.stream().await;
    // The TLS ClientHello often arrives in the same packet as the CONNECT.
    stream
        .write_all(format!("CONNECT {echo} HTTP/1.1\r\n\r\nearly").as_bytes())
        .await
        .unwrap();
    let mut reader = BufReader::new(stream);
    assert_eq!(status(&mut reader).await.unwrap(), 200);
    let mut back = [0u8; 5];
    reader.read_exact(&mut back).await.unwrap();
    assert_eq!(&back, b"early");
}

#[tokio::test]
async fn an_unreachable_server_is_a_502() {
    // Held without listening: refused, and no other test can start a server on it.
    let held = puddle_test_kit::ReservedPort::new();
    let closed = SocketAddr::from(([127, 0, 0, 1], held.port()));
    let rig = Rig::new(&ProxyConfig::default());
    rig.policy.allow(&host("127.0.0.1"));
    let mut guest = rig.guest().await;
    let (code, _) = guest.connect_to(&closed.to_string()).await;
    assert_eq!(code, 502);
}

#[tokio::test]
async fn a_policy_failure_is_a_503() {
    let rig = Rig::new(&ProxyConfig::default());
    rig.policy.allow(&host("127.0.0.1"));
    rig.policy.set_unavailable(true);
    let mut guest = rig.guest().await;
    let (code, _) = guest.connect_to("127.0.0.1:443").await;
    assert_eq!(code, 503);
}

#[tokio::test]
async fn the_default_address_check_blocks_loopback_even_when_allowed() {
    let policy = Arc::new(StaticPolicy::new());
    policy.allow(&host("127.0.0.1"));
    let proxy = Arc::new(Proxy::new(policy.clone(), Arc::new(NullSink)));
    let root = IpcRoot::new().unwrap();
    let route = proxy.serve_route(root.listen().unwrap(), workspace("box"));
    let mut guest = Guest::connect(&route).await;
    let mut stream = guest.stream().await;
    stream
        .write_all(b"CONNECT 127.0.0.1:22 HTTP/1.1\r\n\r\n")
        .await
        .unwrap();
    let mut reader = BufReader::new(stream);
    let (code, headers) = response_head(&mut reader).await.unwrap();
    assert_eq!(code, 403);
    assert_eq!(
        header_value(&headers, "x-puddle-blocked").as_deref(),
        Some("toggle:loopback")
    );
    // Blocked at the name stage: the rules were never asked, nothing went pending (R-14).
    assert_eq!(policy.pending().len(), 0);
    assert_eq!(policy.decisions(), 0);
}

/// What the guest sees when it asks for a cloud metadata endpoint: the toggle named, never an
/// approval to give, and with the toggle on an ordinary pending row.
#[tokio::test]
async fn a_cloud_metadata_destination_is_refused_naming_its_toggle_and_waits_for_approval_once_it_is_on()
 {
    let targets = ["169.254.169.254:80", "metadata.google.internal:80"];
    let guard = |access: puddle_netpolicy::LocalAccess| -> Arc<dyn AddressCheck> {
        Arc::new(puddle_netpolicy::NetPolicy::new(Arc::new(access)))
    };
    let off = Rig::with_checks(
        &ProxyConfig::default(),
        StaticResolver::new(),
        guard(puddle_netpolicy::LocalAccess::NONE),
    );
    let mut guest = off.guest().await;
    for target in targets {
        let mut stream = guest.stream().await;
        stream
            .write_all(format!("CONNECT {target} HTTP/1.1\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut reader = BufReader::new(stream);
        let (code, headers) = response_head(&mut reader).await.unwrap();
        assert_eq!(code, 403, "{target}");
        assert_eq!(
            header_value(&headers, "x-puddle-blocked").as_deref(),
            Some("toggle:metadata"),
            "{target}"
        );
        assert_eq!(header_value(&headers, "x-puddle-pending"), None, "{target}");
        let body = String::from_utf8(read_all(&mut reader).await.unwrap()).unwrap();
        assert!(
            body.contains("turn on 'Cloud metadata'") && body.contains("toggle is off"),
            "{target}: {body}"
        );
    }
    assert_eq!(off.policy.pending().len(), 0, "no pending row");
    assert_eq!(off.policy.decisions(), 0, "the rules were never asked");

    // With the toggle on, the same requests are ordinary unknown hosts.
    let on = Rig::with_checks(
        &ProxyConfig::default(),
        StaticResolver::new(),
        guard(puddle_netpolicy::LocalAccess::NONE.with_toggle(LocalCategory::Metadata, true)),
    );
    let mut guest = on.guest().await;
    for target in targets {
        let mut stream = guest.stream().await;
        stream
            .write_all(format!("CONNECT {target} HTTP/1.1\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut reader = BufReader::new(stream);
        let (code, headers) = response_head(&mut reader).await.unwrap();
        assert_eq!(code, 403, "{target}");
        assert_eq!(
            header_value(&headers, "x-puddle-decision").as_deref(),
            Some("pending"),
            "{target}"
        );
        assert_eq!(header_value(&headers, "x-puddle-blocked"), None, "{target}");
    }
    assert_eq!(on.policy.pending().len(), 2);
}

/// The workspace is the route's. Two routes, the same request: each pending item names the
/// workspace of the route it came in on.
#[tokio::test]
async fn each_route_speaks_for_its_own_workspace() {
    let policy = Arc::new(StaticPolicy::new());
    let proxy = Arc::new(Proxy::new(policy.clone(), Arc::new(NullSink)));
    let root = IpcRoot::new().unwrap();
    let a = proxy.serve_route(root.listen().unwrap(), workspace("alpha"));
    let b = proxy.serve_route(root.listen().unwrap(), workspace("beta"));
    assert_eq!(a.workspace(), &workspace("alpha"));
    for route in [&a, &b] {
        let mut guest = Guest::connect(route).await;
        let (code, _) = guest.connect_to("same.test:443").await;
        assert_eq!(code, 403);
    }
    let workspaces: Vec<_> = policy.pending().into_iter().map(|p| p.workspace).collect();
    assert_eq!(workspaces, vec![workspace("alpha"), workspace("beta")]);
}

#[tokio::test]
async fn connections_over_the_workspace_limit_get_503_until_one_closes() {
    let echo = echo_server().await;
    let rig = Rig::new(&ProxyConfig::default().with_max_streams_per_workspace(2));
    rig.policy.allow(&host("127.0.0.1"));
    let mut guest = rig.guest().await;
    let target = echo.to_string();
    let (c1, first) = guest.connect_to(&target).await;
    let (c2, _second) = guest.connect_to(&target).await;
    assert_eq!((c1, c2), (200, 200));
    let (c3, _) = guest.connect_to(&target).await;
    assert_eq!(c3, 503);
    // Closing one frees its slot.
    let mut first = first.into_inner();
    first.shutdown().await.unwrap();
    let _ = read_all(&mut first).await;
    drop(first);
    let guest = tokio::sync::Mutex::new(guest);
    puddle_test_kit::eventually_async(
        "the closed connection's slot is freed",
        Duration::from_secs(5),
        || async {
            let (code, _) = guest.lock().await.connect_to(&target).await;
            code == 200
        },
    )
    .await;
}

/// The refusal says why in its body and reaches the audit with its destination, so the user can
/// see which connections the limit turned away. A connection that never says where it was going
/// has no destination and leaves no record.
#[tokio::test]
async fn a_connection_over_the_limit_is_refused_with_its_reason_and_audited() {
    let echo = echo_server().await;
    let rig = Rig::new(
        &ProxyConfig::default()
            .with_max_streams_per_workspace(1)
            .with_head_timeout(Duration::from_millis(300)),
    );
    rig.policy.allow(&host("127.0.0.1"));
    let mut guest = rig.guest().await;
    let (code, _held) = guest.connect_to(&echo.to_string()).await;
    assert_eq!(code, 200);

    let (code, mut reader) = guest.connect_to("blocked.test:443").await;
    assert_eq!(code, 503);
    let body = String::from_utf8(read_all(&mut reader).await.unwrap()).unwrap();
    assert!(
        body.contains("too many open connections from this workspace (limit 1)"),
        "{body:?}"
    );

    let mut silent = guest.stream().await;
    silent
        .write_all(b"CONNECT never.test:443 HTT")
        .await
        .unwrap();
    let mut silent = BufReader::new(silent);
    assert_eq!(status(&mut silent).await.unwrap(), 503);

    let events = rig.events(1).await;
    assert_eq!(events.len(), 1, "{events:?}");
    let event = &events[0];
    assert_eq!(
        (
            event.host.to_string(),
            event.port,
            event.decision,
            event.reason.to_string()
        ),
        (
            "blocked.test".to_owned(),
            443,
            ConnectionDecision::Blocked,
            "connection_limit".to_owned()
        )
    );
    assert_eq!(
        (rig.policy.decisions(), rig.policy.pending().len()),
        (1, 0),
        "only the held connection was decided; the refused one never reached the rules"
    );
}

#[tokio::test]
async fn agent_connections_over_the_route_limit_are_dropped() {
    let rig = Rig::new(&ProxyConfig::default().with_max_sessions_per_route(1));
    let mut first = rig.guest().await;
    // The first session is served (and counted once its first frame arrives).
    let (code, _) = first.connect_to("x.test:443").await;
    assert_eq!(code, 403);
    let mut second = rig.guest().await;
    // The host drops the connection: opening a stream fails, or the stream ends with nothing.
    if let Ok(mut stream) = second.control.open_stream().await {
        let _ = stream
            .write_all(b"CONNECT x.test:443 HTTP/1.1\r\n\r\n")
            .await;
        let got = tokio::time::timeout(Duration::from_secs(5), read_all(&mut stream))
            .await
            .expect("the refused session must end, not hang");
        assert!(
            !matches!(got, Ok(ref bytes) if !bytes.is_empty()),
            "{got:?}"
        );
    }
    assert_eq!(rig.policy.pending()[0].attempts, 1);
}

#[tokio::test]
async fn a_shut_down_route_accepts_no_one() {
    let rig = Rig::new(&ProxyConfig::default());
    let path = rig.route.endpoint().path().to_path_buf();
    let mut guest = rig.guest().await;
    let (code, _) = guest.connect_to("x.test:443").await;
    assert_eq!(code, 403);
    let Rig {
        route, root, proxy, ..
    } = rig;
    route.shutdown().await;
    // On Windows the pipe goes away once the runtime has cancelled its acceptors (puddle-ipc).
    #[cfg(unix)]
    assert!(puddle_ipc::connect(&path).await.is_err());
    let _ = path;
    // The proxy itself still serves other routes.
    let again = proxy.serve_route(root.listen().unwrap(), workspace("box"));
    let mut guest = Guest::connect(&again).await;
    let (code, _) = guest.connect_to("x.test:443").await;
    assert_eq!(code, 403);
}

/// A hostile or confused client on the route that doesn't speak yamux is dropped; the route
/// keeps serving the real agent.
#[tokio::test]
async fn a_connection_that_is_not_an_agent_is_dropped_and_the_route_keeps_serving() {
    let rig = Rig::new(&ProxyConfig::default());
    let mut intruder = puddle_ipc::connect(rig.route.endpoint().path())
        .await
        .unwrap();
    intruder
        .write_all(b"CONNECT x.test:443 HTTP/1.1\r\n\r\n")
        .await
        .unwrap();
    let got = tokio::time::timeout(Duration::from_secs(5), read_all(&mut intruder))
        .await
        .expect("the host must close the connection");
    assert!(
        !matches!(got, Ok(ref bytes) if !bytes.is_empty()),
        "{got:?}"
    );
    assert_eq!(rig.policy.decisions(), 0);
    let mut guest = rig.guest().await;
    let (code, _) = guest.connect_to("x.test:443").await;
    assert_eq!(code, 403);
}
