// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

/// A server may answer before it has read the whole upload (an early `413`, say): the guest gets
/// the answer and a clean end.
#[tokio::test]
async fn a_server_answering_before_the_upload_ends_reaches_the_guest() {
    let listener = TcpListener::bind((LOCAL, 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut conn, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 1024];
        let _ = conn.read(&mut buf).await;
        conn.write_all(b"HTTP/1.1 413 Payload Too Large\r\ncontent-length: 0\r\n\r\n")
            .await
            .unwrap();
        conn.shutdown().await.unwrap();
        // Keep reading so the upload doesn't fail on our side first.
        let _ = tokio::io::copy(&mut conn, &mut tokio::io::sink()).await;
    });
    let rig = Rig::new(&ProxyConfig::default());
    rig.policy.allow(&host("127.0.0.1"));
    let mut guest = rig.guest().await;
    let mut stream = guest.stream().await;
    stream
        .write_all(
            format!("POST http://127.0.0.1:{port}/ HTTP/1.1\r\nContent-Length: 1000000\r\n\r\n")
                .as_bytes(),
        )
        .await
        .unwrap();
    let mut reader = BufReader::new(stream);
    let code = tokio::time::timeout(Duration::from_secs(5), status(&mut reader))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(code, 413);
}

/// Plain HTTP: a server that resets mid-request makes the guest stream fail, not end
/// cleanly as if the response were complete. The server resets only once the guest has the
/// head and part of the body: a reset that overtakes unread data (Windows discards it) is
/// before any response, and a 502 is the right answer to that.
#[tokio::test]
async fn a_server_reset_during_a_plain_http_request_reaches_the_guest_as_an_error() {
    let (seen_tx, seen_rx) = tokio::sync::oneshot::channel::<()>();
    let listener = TcpListener::bind((LOCAL, 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut conn, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 1024];
        let _ = conn.read(&mut buf).await;
        conn.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 100\r\n\r\npart")
            .await
            .unwrap();
        let _ = seen_rx.await;
        conn.set_zero_linger().unwrap();
        drop(conn);
    });
    let rig = Rig::new(&ProxyConfig::default());
    rig.policy.allow(&host("127.0.0.1"));
    let mut guest = rig.guest().await;
    let mut stream = guest.stream().await;
    stream
        .write_all(format!("GET http://127.0.0.1:{port}/ HTTP/1.1\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut seen = Vec::new();
    let mut chunk = [0u8; 256];
    while !seen.ends_with(b"part") {
        let n = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut chunk))
            .await
            .unwrap()
            .unwrap();
        assert_ne!(
            n, 0,
            "the guest's answer ended before the body began: {seen:?}"
        );
        seen.extend_from_slice(&chunk[..n]);
    }
    seen_tx.send(()).unwrap();
    let got = tokio::time::timeout(Duration::from_secs(5), read_all(&mut stream))
        .await
        .unwrap();
    assert!(got.is_err(), "the guest saw a clean end: {got:?}");
}

/// R-24: a connection that ends is reported once, with its rule, the address connected to and
/// the bytes each way as the guest saw them.
#[tokio::test]
async fn an_allowed_connect_is_reported_with_address_and_bytes() {
    let echo = echo_server().await;
    let rig = Rig::with_resolver(
        &ProxyConfig::default(),
        StaticResolver::new().with("echo.test", &[LOCAL]),
    );
    let rule = rig.policy.allow(&host("echo.test"));
    let mut guest = rig.guest().await;
    let head = format!(
        "CONNECT echo.test:{0} HTTP/1.1\r\nHost: echo.test:{0}\r\n\r\n",
        echo.port()
    );
    let mut stream = guest.stream().await;
    stream.write_all(head.as_bytes()).await.unwrap();
    let mut reader = BufReader::new(stream);
    assert_eq!(status(&mut reader).await.unwrap(), 200);
    reader.get_mut().write_all(b"ping").await.unwrap();
    let mut back = [0u8; 4];
    reader.read_exact(&mut back).await.unwrap();
    assert!(
        rig.log.events().is_empty(),
        "recorded before the connection ended"
    );
    reader.get_mut().shutdown().await.unwrap();
    read_all(&mut reader).await.unwrap();

    let events = rig.events(1).await;
    let event = &events[0];
    assert_eq!(
        (
            event.workspace.as_ref().map(WorkspaceId::as_str),
            event.host.to_string(),
            event.port
        ),
        (Some("box"), "echo.test".to_owned(), echo.port())
    );
    assert_eq!(
        (
            event.decision,
            event.reason,
            event.rule_id,
            event.pending_id
        ),
        (
            ConnectionDecision::Allow,
            ConnectionReason::Rule,
            Some(rule),
            None
        )
    );
    assert_eq!(event.resolved_ip, Some(LOCAL));
    assert_eq!(event.http, None, "a tunnel has no request line");
    let established = "HTTP/1.1 200 Connection Established\r\n\r\n".len() as u64;
    assert_eq!(
        (event.bytes_up, event.bytes_down),
        (head.len() as u64 + 4, established + 4)
    );
}

/// Every refusal after the destination is known is reported with its decision and reason; one
/// refused before that (no destination) is not.
#[tokio::test]
async fn refused_connections_are_reported_with_decision_and_reason() {
    // Held without listening: refused, and no other test can start a server on it.
    let held = puddle_test_kit::ReservedPort::new();
    let closed = SocketAddr::from(([127, 0, 0, 1], held.port()));
    let rig = Rig::new(&ProxyConfig::default());
    let deny = rig.policy.deny_host(&host("bad.test"));
    let allow = rig.policy.allow(&host("127.0.0.1"));
    let mut guest = rig.guest().await;

    let (code, _) = guest
        .request("GET /not-a-proxy-request HTTP/1.1\r\n\r\n")
        .await;
    assert_eq!(code, 400);
    let (code, _) = guest.connect_to("bad.test:443").await;
    assert_eq!(code, 403);
    rig.events(1).await;
    let (code, _) = guest.connect_to("new.test:443").await;
    assert_eq!(code, 403);
    rig.events(2).await;
    let (code, _) = guest.connect_to(&closed.to_string()).await;
    assert_eq!(code, 502);
    rig.events(3).await;
    rig.policy.set_unavailable(true);
    let (code, _) = guest.connect_to("127.0.0.1:443").await;
    assert_eq!(code, 503);

    let events = rig.events(4).await;
    let got: Vec<_> = events
        .iter()
        .map(|e| {
            (
                e.host.to_string(),
                e.decision,
                e.reason,
                e.rule_id,
                e.resolved_ip,
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            (
                "bad.test".to_owned(),
                ConnectionDecision::Deny,
                ConnectionReason::Rule,
                Some(deny),
                None
            ),
            (
                "new.test".to_owned(),
                ConnectionDecision::Pending,
                ConnectionReason::NoRule,
                None,
                None
            ),
            (
                "127.0.0.1".to_owned(),
                ConnectionDecision::Allow,
                ConnectionReason::Rule,
                Some(allow),
                None
            ),
            (
                "127.0.0.1".to_owned(),
                ConnectionDecision::Blocked,
                ConnectionReason::PolicyUnavailable,
                None,
                None
            ),
        ]
    );
    assert_eq!(events[1].pending_id, Some(rig.policy.pending()[0].id));
    assert!(events.iter().all(|e| e.bytes_up > 0 && e.bytes_down > 0));
}

/// A name that resolves only to loopback under the default address check is blocked after the
/// allow; the record keeps the rule that allowed the name and names the toggle.
#[tokio::test]
async fn a_block_after_an_allow_is_reported_with_the_rule_and_the_toggle() {
    let policy = Arc::new(StaticPolicy::new());
    let rule = policy.allow(&host("web.test"));
    let log = Arc::new(CollectingConnectionLog::new());
    let proxy = Arc::new(
        Proxy::new(policy, Arc::new(NullSink))
            .with_connection_log(log.clone())
            .with_resolver(Arc::new(StaticResolver::new().with("web.test", &[LOCAL]))),
    );
    let root = IpcRoot::new().unwrap();
    let route = proxy.serve_route(root.listen().unwrap(), workspace("box"));
    let mut guest = Guest::connect(&route).await;
    let (code, _) = guest
        .request("GET http://web.test/a?token=CANARY-route-1 HTTP/1.1\r\n\r\n")
        .await;
    assert_eq!(code, 403);
    let events = log.wait_for(1, Duration::from_secs(5)).await;
    let event = &events[0];
    assert_eq!(event.decision, ConnectionDecision::Blocked);
    assert!(
        matches!(
            event.reason,
            ConnectionReason::Blocked(BlockReason::LocalToggle(_))
        ),
        "{:?}",
        event.reason
    );
    assert_eq!((event.rule_id, event.resolved_ip), (Some(rule), None));
    assert_eq!(event.http.as_ref().unwrap().path(), "/a");
    assert!(!format!("{event:?}").contains("CANARY"));
}

/// Node `fetch` and Yarn Berry send `http://` as `CONNECT host:80`. Node's exact bytes
/// (port changed to the test server's) pass through unchanged, and the audit names the method and
/// path as for an absolute-form request, without the query string.
#[tokio::test]
async fn node_fetch_connect_for_plain_http_is_relayed_unchanged_and_audited_with_method_and_path() {
    let response = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok";
    let (head_part, body_part) = node_fetch::TUNNELED.split_once("\r\n\r\n").unwrap();
    let (server, received) = http_server(response, body_part.len()).await;
    let rig = Rig::with_resolver(
        &ProxyConfig::default(),
        StaticResolver::new().with("node.fixture.test", &[LOCAL]),
    );
    let rule = rig.policy.allow(&host("node.fixture.test"));
    let mut guest = rig.guest().await;
    let connect = node_fetch::CONNECT.replace(
        "node.fixture.test:80",
        &format!("node.fixture.test:{}", server.port()),
    );
    let (code, mut reader) = guest.request(&connect).await;
    assert_eq!(code, 200);
    reader
        .get_mut()
        .write_all(node_fetch::TUNNELED.as_bytes())
        .await
        .unwrap();
    reader.get_mut().shutdown().await.unwrap();
    let back = String::from_utf8(read_all(&mut reader).await.unwrap()).unwrap();
    assert_eq!(back, response);
    let (head, body) = received.await.unwrap();
    assert_eq!(
        head,
        format!("{head_part}\r\n\r\n"),
        "head changed in the tunnel"
    );
    assert_eq!(body, body_part.as_bytes());

    let event = &rig.events(1).await[0];
    let http = event.http.as_ref().expect("method and path recorded");
    assert_eq!((http.method(), http.path()), ("POST", "/some/path"));
    assert_eq!(
        (event.decision, event.rule_id, event.resolved_ip),
        (ConnectionDecision::Allow, Some(rule), Some(LOCAL))
    );
    assert!(
        !format!("{event:?}").contains("canary"),
        "query string reached the audit: {event:?}"
    );
    let established = "HTTP/1.1 200 Connection Established\r\n\r\n".len();
    assert_eq!(
        (event.bytes_up, event.bytes_down),
        (
            (connect.len() + node_fetch::TUNNELED.len()) as u64,
            (established + response.len()) as u64
        )
    );
}

/// `CONNECT host:80` is decided exactly like `GET http://host/`: the same pending item
/// (counted twice), the same deny rule, and nothing resolved or connected before the decision.
#[tokio::test]
async fn connect_to_port_80_and_absolute_form_http_get_the_same_decision() {
    let rig = Rig::new(&ProxyConfig::default());
    let mut guest = rig.guest().await;
    let (code, _) = guest.request(node_fetch::CONNECT).await;
    assert_eq!(code, 403);
    let (code, _) = guest
        .request(
            "GET http://node.fixture.test/some/path HTTP/1.1\r\nHost: node.fixture.test\r\n\r\n",
        )
        .await;
    assert_eq!(code, 403);
    let items = rig.policy.pending();
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(
        (items[0].host.to_string(), items[0].port, items[0].attempts),
        ("node.fixture.test".to_owned(), 80, 2)
    );
    let events = rig.events(2).await;
    for event in &events {
        assert_eq!(
            (
                event.decision,
                event.port,
                event.pending_id,
                event.resolved_ip
            ),
            (ConnectionDecision::Pending, 80, Some(items[0].id), None)
        );
    }

    let rule = rig.policy.deny_host(&host("denied.test"));
    for head in [
        "CONNECT denied.test:80 HTTP/1.1\r\n\r\n",
        "GET http://denied.test/ HTTP/1.1\r\n\r\n",
    ] {
        let (code, mut reader) = guest.request(head).await;
        assert_eq!(code, 403, "{head}");
        let body = String::from_utf8(read_all(&mut reader).await.unwrap()).unwrap();
        assert!(body.contains(&format!("rule {rule}")), "{head}: {body}");
    }
}

/// Hostile guest: a tunnel to an allowed name that carries a request for another host
/// still reaches only the checked address, and is recorded under the tunnel's name. A tunnel
/// that doesn't start with an HTTP/1.x request line (here TLS) is relayed as before, with no
/// request line.
#[tokio::test]
async fn a_tunnel_only_ever_reaches_the_checked_address_whatever_it_carries() {
    let response = "HTTP/1.1 204 No Content\r\n\r\n";
    let (server, received) = http_server(response, 0).await;
    let rig = Rig::with_resolver(
        &ProxyConfig::default(),
        StaticResolver::new().with("web.test", &[LOCAL]),
    );
    rig.policy.allow(&host("web.test"));
    let mut guest = rig.guest().await;
    let (code, mut reader) = guest
        .connect_to(&format!("web.test:{}", server.port()))
        .await;
    assert_eq!(code, 200);
    let fronted = "GET http://evil.test/x HTTP/1.1\r\nHost: evil.test\r\n\r\n";
    reader
        .get_mut()
        .write_all(fronted.as_bytes())
        .await
        .unwrap();
    reader.get_mut().shutdown().await.unwrap();
    let back = String::from_utf8(read_all(&mut reader).await.unwrap()).unwrap();
    assert_eq!(back, response);
    assert_eq!(received.await.unwrap().0, fronted);
    let event = &rig.events(1).await[0];
    assert_eq!(
        (event.host.to_string(), event.resolved_ip),
        ("web.test".to_owned(), Some(LOCAL))
    );
    assert_eq!(
        event.http.as_ref().map(|h| h.path().to_owned()),
        Some("/x".to_owned())
    );
    assert!(
        rig.policy.pending().is_empty(),
        "evil.test was never asked about"
    );

    let echo = echo_server().await;
    rig.policy.allow(&host("127.0.0.1"));
    let (code, mut reader) = guest.connect_to(&echo.to_string()).await;
    assert_eq!(code, 200);
    let hello = b"\x16\x03\x01\x02\x00\x01\x00\x01\xfc\x03\x03";
    reader.get_mut().write_all(hello).await.unwrap();
    reader.get_mut().shutdown().await.unwrap();
    assert_eq!(read_all(&mut reader).await.unwrap(), hello);
    let events = rig.events(2).await;
    assert_eq!(events[1].http, None);
}

/// Keeps every agent report with the workspace the proxy gave it.
#[derive(Default)]
struct KeptReports(std::sync::Mutex<Vec<(WorkspaceId, AgentReport)>>);

impl AgentReports for KeptReports {
    fn report(&self, workspace: &WorkspaceId, report: AgentReport) {
        self.0.lock().unwrap().push((workspace.clone(), report));
    }
}

/// What a workspace's agent told the watcher.
#[derive(Default)]
struct Watched {
    link: std::sync::Mutex<Option<(WorkspaceId, puddle_agent_proto::forward::GuestLink)>>,
    ports: std::sync::Mutex<Vec<(WorkspaceId, Vec<u16>)>>,
    ended: std::sync::Mutex<Vec<(WorkspaceId, puddle_agent_proto::host::SessionId)>>,
}

impl puddle_agent_proto::host::GuestWatcher for Watched {
    fn link(&self, workspace: &WorkspaceId, link: puddle_agent_proto::forward::GuestLink) {
        *self.link.lock().unwrap() = Some((workspace.clone(), link));
    }

    fn ports(&self, workspace: &WorkspaceId, ports: Vec<u16>) {
        self.ports.lock().unwrap().push((workspace.clone(), ports));
    }

    fn session_ended(&self, workspace: &WorkspaceId, session: puddle_agent_proto::host::SessionId) {
        self.ended
            .lock()
            .unwrap()
            .push((workspace.clone(), session));
    }
}

#[tokio::test]
async fn an_agent_report_is_about_the_workspace_of_its_route_whatever_it_says() {
    let reports = Arc::new(KeptReports::default());
    let proxy = Arc::new(
        Proxy::new(Arc::new(StaticPolicy::new()), Arc::new(NullSink))
            .with_agent_reports(reports.clone()),
    );
    let root = IpcRoot::new().unwrap();
    let alpha = proxy.serve_route(root.listen().unwrap(), workspace("alpha"));
    let _beta = proxy.serve_route(root.listen().unwrap(), workspace("beta"));
    let mut guest = Guest::connect(&alpha).await;
    let mut control = guest.stream().await;
    control.write_all(PREAMBLE).await.unwrap();
    // The control stream ignores every message before its hello.
    for msg in [
        AgentMessage::hello(),
        AgentMessage::entrypoint_exited(3, "beta".to_owned()),
        AgentMessage::stub_dns(StubDnsTrouble::RecordsLeftOut, 2),
    ] {
        control.write_all(&msg.to_line().unwrap()).await.unwrap();
    }
    control.flush().await.unwrap();
    puddle_test_kit::eventually(
        "the two agent reports arrived",
        Duration::from_secs(30),
        || reports.0.lock().unwrap().len() >= 2,
    )
    .await;
    assert_eq!(
        *reports.0.lock().unwrap(),
        vec![
            (
                workspace("alpha"),
                AgentReport::EntrypointExited {
                    status: 3,
                    tail: "beta".to_owned()
                }
            ),
            (
                workspace("alpha"),
                AgentReport::StubDns {
                    kind: StubDnsTrouble::RecordsLeftOut,
                    count: 2
                }
            ),
        ]
    );
}

#[tokio::test]
async fn the_guest_watcher_gets_the_link_and_the_ports_of_the_routes_workspace() {
    use puddle_agent_proto::AgentMessage;
    use puddle_agent_proto::control::PREAMBLE;
    let watched = Arc::new(Watched::default());
    let proxy = Arc::new(
        Proxy::new(Arc::new(StaticPolicy::new()), Arc::new(NullSink))
            .with_guest_watcher(watched.clone()),
    );
    let root = IpcRoot::new().unwrap();
    let route = proxy.serve_route(root.listen().unwrap(), workspace("box"));
    let mut guest = Guest::connect(&route).await;
    let mut control = guest.stream().await;
    control.write_all(PREAMBLE).await.unwrap();
    // Whatever name the guest might claim, the workspace is the route's.
    control
        .write_all(&AgentMessage::hello().to_line().unwrap())
        .await
        .unwrap();
    control
        .write_all(&AgentMessage::ports([8080, 3000]).to_line().unwrap())
        .await
        .unwrap();
    puddle_test_kit::eventually(
        "the ports and the link of the agent arrived",
        Duration::from_secs(30),
        || !watched.ports.lock().unwrap().is_empty() && watched.link.lock().unwrap().is_some(),
    )
    .await;
    assert_eq!(
        *watched.ports.lock().unwrap(),
        [(workspace("box"), vec![3000, 8080])]
    );
    let (linked, link) = watched.link.lock().unwrap().take().unwrap();
    assert_eq!(linked, workspace("box"));

    // The session ends with the guest's connection, and the watcher hears of it.
    drop(control);
    drop(guest);
    puddle_test_kit::eventually(
        "the end of the agent session arrived",
        Duration::from_secs(30),
        || !watched.ended.lock().unwrap().is_empty(),
    )
    .await;
    // It names the session whose link the watcher was given.
    assert_eq!(
        *watched.ended.lock().unwrap(),
        [(workspace("box"), link.session())]
    );
}

#[tokio::test]
async fn the_end_of_one_of_two_sessions_names_that_session_only() {
    use puddle_agent_proto::AgentMessage;
    use puddle_agent_proto::control::PREAMBLE;
    let watched = Arc::new(Watched::default());
    let proxy = Arc::new(
        Proxy::new(Arc::new(StaticPolicy::new()), Arc::new(NullSink))
            .with_guest_watcher(watched.clone()),
    );
    let root = IpcRoot::new().unwrap();
    let route = proxy.serve_route(root.listen().unwrap(), workspace("box"));
    let mut hello = Vec::new();
    for _ in 0..2 {
        let mut guest = Guest::connect(&route).await;
        let mut control = guest.stream().await;
        control.write_all(PREAMBLE).await.unwrap();
        control
            .write_all(&AgentMessage::hello().to_line().unwrap())
            .await
            .unwrap();
        control.flush().await.unwrap();
        let (_, link) = puddle_test_kit::eventually(
            "the agent session started",
            Duration::from_secs(30),
            || watched.link.lock().unwrap().clone(),
        )
        .await;
        hello.push((guest, control, link.session()));
        *watched.link.lock().unwrap() = None;
    }
    let (first_guest, first_control, first) = hello.remove(0);
    assert_ne!(first, hello[0].2);
    drop(first_control);
    drop(first_guest);
    puddle_test_kit::eventually(
        "the end of the first session arrived",
        Duration::from_secs(30),
        || !watched.ended.lock().unwrap().is_empty(),
    )
    .await;
    assert_eq!(*watched.ended.lock().unwrap(), [(workspace("box"), first)]);
}

#[tokio::test]
async fn stopping_a_route_reports_the_end_of_each_session_it_cuts_off() {
    use puddle_agent_proto::AgentMessage;
    use puddle_agent_proto::control::PREAMBLE;
    let watched = Arc::new(Watched::default());
    let proxy = Arc::new(
        Proxy::new(Arc::new(StaticPolicy::new()), Arc::new(NullSink))
            .with_guest_watcher(watched.clone()),
    );
    let root = IpcRoot::new().unwrap();
    let route = proxy.serve_route(root.listen().unwrap(), workspace("box"));
    let mut guest = Guest::connect(&route).await;
    let mut control = guest.stream().await;
    control.write_all(PREAMBLE).await.unwrap();
    control
        .write_all(&AgentMessage::hello().to_line().unwrap())
        .await
        .unwrap();
    control.flush().await.unwrap();
    puddle_test_kit::eventually("the agent session started", Duration::from_secs(30), || {
        watched.link.lock().unwrap().is_some()
    })
    .await;
    // The guest stays connected: the route's stop is what ends the session.
    route.shutdown().await;
    let (_, link) = watched.link.lock().unwrap().take().unwrap();
    assert_eq!(
        *watched.ended.lock().unwrap(),
        [(workspace("box"), link.session())]
    );
    drop(control);
}

#[tokio::test]
async fn a_session_that_panics_is_logged_and_reported_ended_and_the_route_keeps_accepting() {
    let (logs, _guard) = puddle_test_kit::capture_logs();
    let watched = Arc::new(Watched::default());
    // A semaphore holds fewer permits than this, so a session panics as soon as it is set up.
    let mut config = ProxyConfig::default();
    config.session.max_resolves = usize::MAX;
    let proxy = Arc::new(
        Proxy::new(Arc::new(StaticPolicy::new()), Arc::new(NullSink))
            .with_guest_watcher(watched.clone())
            .with_config(config),
    );
    let root = IpcRoot::new().unwrap();
    let route = proxy.serve_route(root.listen().unwrap(), workspace("box"));
    let mut guests = Vec::new();
    for count in 1..=2 {
        let mut guest = Guest::connect(&route).await;
        // The first byte of the session is what starts it.
        let _ = guest.control.open_stream().await;
        puddle_test_kit::eventually(
            "the end of the panicked session arrived",
            Duration::from_secs(30),
            || watched.ended.lock().unwrap().len() >= count,
        )
        .await;
        guests.push(guest);
    }
    let ended = watched.ended.lock().unwrap().clone();
    assert_eq!(ended.len(), 2);
    assert_ne!(ended[0].1, ended[1].1, "two sessions, two ids");
    assert!(ended.iter().all(|(w, _)| w == &workspace("box")));
    let text = logs.text();
    assert_eq!(text.matches("agent session panicked").count(), 2, "{text}");
}

/// Whether anything still accepts on `path`.
async fn listening(path: &std::path::Path) -> bool {
    puddle_ipc::connect(path).await.is_ok()
}

#[tokio::test]
async fn shutdown_returns_only_once_nothing_accepts_on_the_route_any_more() {
    let rig = Rig::new(&ProxyConfig::default());
    let path = rig.route.endpoint().path().to_owned();
    let _guest = rig.guest().await;
    assert!(listening(&path).await);
    let Rig { route, root, .. } = rig;
    route.shutdown().await;
    // A blocking connect cannot yield, so a shutdown that only asked the task to stop would
    // still be listening here. The Windows probe has no blocking form, but shutdown closes the
    // pipe instances before it returns, so one attempt is enough.
    #[cfg(unix)]
    assert!(
        std::os::unix::net::UnixStream::connect(&path).is_err(),
        "the listener outlived shutdown"
    );
    #[cfg(not(unix))]
    assert!(!listening(&path).await, "the listener outlived shutdown");
    drop(root);
}

#[tokio::test]
async fn dropping_the_route_stops_the_accept_loop() {
    let rig = Rig::new(&ProxyConfig::default());
    let path = rig.route.endpoint().path().to_owned();
    let Rig { route, root, .. } = rig;
    drop(route);
    puddle_test_kit::eventually_async(
        "the accept loop ends after the route is dropped",
        Duration::from_secs(10),
        || async { !listening(&path).await },
    )
    .await;
    drop(root);
}

/// Through the route: an address an IP rule denies is dropped from the answer and named on the
/// audit row with its reason, whether another address is connected to or none is left.
#[tokio::test]
async fn an_ip_rule_deny_names_the_refused_address_on_the_audit_row() {
    let denied = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2));
    let response = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok";
    let (server, received) = http_server(response, 0).await;
    let rig = Rig::with_resolver(
        &ProxyConfig::default(),
        StaticResolver::new()
            .with("mixed.test", &[denied, LOCAL])
            .with("only.test", &[denied]),
    );
    rig.policy.allow(&host("mixed.test"));
    rig.policy.allow(&host("only.test"));
    rig.policy.deny_host(&host("127.0.0.2"));
    let mut guest = rig.guest().await;
    let mut stream = guest.stream().await;
    let request = format!(
        "GET http://mixed.test:{}/ HTTP/1.1\r\nConnection: close\r\n\r\n",
        server.port()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let back = String::from_utf8(read_all(&mut stream).await.unwrap()).unwrap();
    assert_eq!(
        back,
        response.replace("\r\n\r\n", "\r\nconnection: close\r\n\r\n")
    );
    received.await.unwrap();
    // A request is recorded when it ends, which can be after the guest has its answer: wait for
    // the first row so the refused CONNECT cannot be recorded ahead of it.
    rig.events(1).await;
    let (code, _) = guest.connect_to("only.test:443").await;
    assert_eq!(code, 403);
    let events = rig.events(2).await;
    let refused: Vec<_> = events
        .iter()
        .map(|e| (e.host.to_string(), e.decision, e.refused_address))
        .collect();
    assert_eq!(
        refused,
        [
            (
                "mixed.test".to_owned(),
                ConnectionDecision::Allow,
                Some((denied, RefusedReason::IpRule))
            ),
            (
                "only.test".to_owned(),
                ConnectionDecision::Deny,
                Some((denied, RefusedReason::IpRule))
            ),
        ]
    );
}

/// A guard that refuses `refused` and lets a local address through only after an exact allow of
/// the name, which it also puts in the company network.
struct CompanyLocal {
    refused: IpAddr,
}

impl AddressCheck for CompanyLocal {
    fn check(&self, _workspace: &WorkspaceId, addr: SocketAddr) -> AddressVerdict {
        if addr.ip() == self.refused {
            AddressVerdict::Block(BlockReason::LocalToggle(LocalCategory::Loopback))
        } else {
            AddressVerdict::ExactOnly(LocalCategory::Loopback)
        }
    }

    fn company_signal(&self, _host: &Host, addr: SocketAddr) -> Option<CompanySignal> {
        (addr.ip() != self.refused).then_some(CompanySignal::DnsSuffix)
    }
}

/// A wildcard allow whose address needs an exact allow asks the rules again; the record that comes
/// out keeps what the address walk saw: the company-network category and the refused address.
#[tokio::test]
async fn a_wildcard_allow_that_falls_back_to_the_exact_rule_keeps_the_address_findings_on_the_row()
{
    let refused = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2));
    let rig = Rig::with_checks(
        &ProxyConfig::default(),
        StaticResolver::new().with("wild.test", &[refused, LOCAL]),
        Arc::new(CompanyLocal { refused }),
    );
    rig.policy.allow_as_suffix(&host("wild.test"));
    let mut guest = rig.guest().await;
    let mut stream = guest.stream().await;
    stream
        .write_all(b"GET http://wild.test:9/ HTTP/1.1\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let _ = read_all(&mut stream).await;
    let event = &rig.events(1).await[0];
    assert_eq!(event.decision, ConnectionDecision::Pending, "{event:?}");
    assert_eq!(event.company_network, Some(CompanySignal::DnsSuffix));
    assert_eq!(
        event.refused_address.as_ref().map(|(ip, _)| *ip),
        Some(refused)
    );
}
