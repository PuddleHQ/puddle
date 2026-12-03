// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

#[tokio::test]
async fn requests_on_a_kept_connection_share_one_upstream_connection_and_are_each_recorded() {
    let (web, seen) = keep_alive_server().await;
    let rig = rig(&ProxyConfig::default());
    let mut guest = rig.guest().await;
    let mut reader = BufReader::new(guest.stream().await);
    let mut down = 0;
    let mut request_len = 0;
    for path in ["/1", "/2", "/3"] {
        let request = get("web.test", web, path);
        request_len = request.len() as u64;
        reader
            .get_mut()
            .write_all(request.as_bytes())
            .await
            .unwrap();
        let got = answer(&mut reader, "GET").await;
        assert_eq!((got.code, got.body.as_slice()), (200, path.as_bytes()));
        assert!(!got.closes(), "the connection stays open");
    }
    assert_eq!(seen.accepts(), 1, "one upstream connection for all three");
    let events = rig.events(3).await;
    let paths: Vec<_> = events
        .iter()
        .map(|e| e.http.as_ref().unwrap().path().to_owned())
        .collect();
    assert_eq!(paths, ["/1", "/2", "/3"]);
    for event in &events {
        assert_eq!(event.decision, ConnectionDecision::Allow);
        assert_eq!(event.resolved_ip, Some(LOCAL));
        // each record counts its own request's bytes, not the connection's running total
        assert_eq!(event.bytes_up, request_len, "{event:?}");
        assert!(event.bytes_down > 0, "{event:?}");
        down += event.bytes_down;
    }
    // the three responses have the same size, so a running total in any record would show here
    let first_down = events[0].bytes_down;
    assert!(
        events.iter().all(|e| e.bytes_down == first_down),
        "{events:?}"
    );
    assert_eq!(down, 3 * first_down);
    drop(reader);
}

#[tokio::test]
async fn responses_of_every_framing_leave_the_connection_usable() {
    let (web, seen) = keep_alive_server().await;
    let rig = rig(&ProxyConfig::default());
    let mut guest = rig.guest().await;
    let mut reader = BufReader::new(guest.stream().await);
    let port = web.port();
    for (method, path, code, body) in [
        ("HEAD", "/head", 200, &b""[..]),
        ("GET", "/204", 204, b""),
        ("GET", "/304", 304, b""),
        ("GET", "/chunked", 200, b"abc"),
        ("GET", "/close", 200, b"until-close"),
        ("GET", "/after", 200, b"/after"),
    ] {
        let request =
            format!("{method} http://web.test:{port}{path} HTTP/1.1\r\nHost: web.test\r\n\r\n");
        reader
            .get_mut()
            .write_all(request.as_bytes())
            .await
            .unwrap();
        let got = answer(&mut reader, method).await;
        assert_eq!(
            (got.code, got.body.as_slice()),
            (code, body),
            "{method} {path}"
        );
        assert!(
            !got.closes(),
            "{method} {path} ended the guest's connection"
        );
        if method == "HEAD" {
            assert_eq!(
                header_value(&got.headers, "content-length").as_deref(),
                Some("4"),
                "a HEAD answer keeps the length it describes"
            );
        }
    }
    assert_eq!(
        seen.accepts(),
        2,
        "the server closed after /close, so /after went on a new upstream connection"
    );
    assert_eq!(rig.events(6).await.len(), 6);
}

/// The keep-alive host switch: a kept connection asks for `web.test`, then `other.test`, then
/// `web.test` again, then `evil.test`. Each request is decided for its own host and goes out on a
/// connection to that host; `evil.test` has no rule, so it becomes a pending request and a `403`,
/// nothing connects to it, and the connection ends.
#[tokio::test]
async fn hostile_hg09_a_host_switch_on_a_kept_connection_is_decided_and_connected_anew() {
    let (web, web_seen) = keep_alive_server().await;
    let (other, other_seen) = keep_alive_server().await;
    let trap = TcpListener::bind((LOCAL, 0)).await.unwrap();
    let evil = trap.local_addr().unwrap();
    let rig = rig(&ProxyConfig::default());
    let mut guest = rig.guest().await;
    let mut reader = BufReader::new(guest.stream().await);
    for (host, server, path) in [
        ("web.test", web, "/1"),
        ("other.test", other, "/2"),
        ("web.test", web, "/3"),
    ] {
        reader
            .get_mut()
            .write_all(get(host, server, path).as_bytes())
            .await
            .unwrap();
        let got = answer(&mut reader, "GET").await;
        assert_eq!(
            (got.code, got.body.as_slice()),
            (200, path.as_bytes()),
            "{host}"
        );
    }
    reader
        .get_mut()
        .write_all(get("evil.test", evil, "/4").as_bytes())
        .await
        .unwrap();
    let (code, headers) = response_head(&mut reader).await.unwrap();
    assert_eq!(code, 403);
    assert_eq!(
        header_value(&headers, "x-puddle-decision").as_deref(),
        Some("pending")
    );
    ended(&mut reader).await;
    assert!(
        tokio::time::timeout(Duration::from_millis(300), trap.accept())
            .await
            .is_err(),
        "evil.test was connected to"
    );
    assert_eq!(web_seen.lines(), ["GET /1", "GET /3"]);
    assert_eq!(other_seen.lines(), ["GET /2"]);
    assert_eq!(
        (web_seen.accepts(), other_seen.accepts()),
        (2, 1),
        "a switch of host never reuses the other host's connection"
    );
    let hosts: Vec<_> = rig
        .events(4)
        .await
        .iter()
        .map(|e| (e.host.to_string(), e.decision))
        .collect();
    assert_eq!(
        hosts,
        [
            ("web.test".to_owned(), ConnectionDecision::Allow),
            ("other.test".to_owned(), ConnectionDecision::Allow),
            ("web.test".to_owned(), ConnectionDecision::Allow),
            ("evil.test".to_owned(), ConnectionDecision::Pending),
        ]
    );
    assert_eq!(rig.policy.decisions(), 4);
}

/// A rule that changes between two requests of a kept connection applies to the second one: the
/// upstream connection that is already open is not a way past it.
#[tokio::test]
async fn hostile_a_rule_changed_between_two_requests_decides_the_second() {
    let (web, seen) = keep_alive_server().await;
    let rig = rig(&ProxyConfig::default());
    let mut guest = rig.guest().await;
    let mut reader = BufReader::new(guest.stream().await);
    reader
        .get_mut()
        .write_all(get("web.test", web, "/1").as_bytes())
        .await
        .unwrap();
    assert_eq!(answer(&mut reader, "GET").await.code, 200);
    rig.policy.deny_host(&host("web.test"));
    reader
        .get_mut()
        .write_all(get("web.test", web, "/2").as_bytes())
        .await
        .unwrap();
    let (code, headers) = response_head(&mut reader).await.unwrap();
    assert_eq!(code, 403);
    assert_eq!(
        header_value(&headers, "x-puddle-decision").as_deref(),
        Some("deny")
    );
    ended(&mut reader).await;
    assert_eq!(
        seen.lines(),
        ["GET /1"],
        "the denied request never went upstream"
    );
    let events = rig.events(2).await;
    assert_eq!(events[1].decision, ConnectionDecision::Deny);
}

/// Requests sent in one go are read one at a time, each after the answer to the one before:
/// each is decided on its own, and once one is refused the rest are never read.
#[tokio::test]
async fn hostile_pipelined_requests_are_each_decided_in_order() {
    let (web, seen) = keep_alive_server().await;
    let rig = rig(&ProxyConfig::default());
    let mut guest = rig.guest().await;
    let mut reader = BufReader::new(guest.stream().await);
    let pipelined = [
        get("web.test", web, "/a"),
        get("web.test", web, "/b"),
        get("evil.test", web, "/c"),
        get("web.test", web, "/d"),
    ]
    .concat();
    reader
        .get_mut()
        .write_all(pipelined.as_bytes())
        .await
        .unwrap();
    for path in ["/a", "/b"] {
        let got = answer(&mut reader, "GET").await;
        assert_eq!((got.code, got.body.as_slice()), (200, path.as_bytes()));
    }
    let (code, _) = response_head(&mut reader).await.unwrap();
    assert_eq!(code, 403);
    ended(&mut reader).await;
    assert_eq!(seen.lines(), ["GET /a", "GET /b"]);
    assert_eq!(seen.accepts(), 1);
    assert_eq!(
        rig.policy.decisions(),
        3,
        "the request after the refused one was never read"
    );
    assert_eq!(rig.events(3).await.len(), 3);
}

/// The server answers before it has the body (a `413` on the head alone). The body was not read
/// to its end, so the rest of it is still on the guest connection: the proxy closes the connection
/// after the answer instead of reading on, and a request hidden in that rest is never read.
#[tokio::test]
async fn hostile_a_body_left_unread_ends_the_connection_and_is_never_read_as_a_request() {
    let (web, seen) = keep_alive_server().await;
    let trap = TcpListener::bind((LOCAL, 0)).await.unwrap();
    let hidden = get("evil.test", trap.local_addr().unwrap(), "/hidden");
    let rest = format!("{}{hidden}", "x".repeat(16));
    let rig = rig(&ProxyConfig::default());
    let mut guest = rig.guest().await;
    let mut reader = BufReader::new(guest.stream().await);
    let head = format!(
        "POST http://web.test:{}/early HTTP/1.1\r\nHost: web.test\r\nContent-Length: {}\r\n\r\n{}",
        web.port(),
        16 + rest.len(),
        "y".repeat(16),
    );
    reader.get_mut().write_all(head.as_bytes()).await.unwrap();
    let got = answer(&mut reader, "POST").await;
    assert_eq!(got.code, 413);
    // The rest of the body arrives now, with a whole request at its end.
    let _ = reader.get_mut().write_all(rest.as_bytes()).await;
    let after = ended(&mut reader).await;
    assert_eq!(after, b"", "nothing was answered after the 413");
    assert!(
        tokio::time::timeout(Duration::from_millis(300), trap.accept())
            .await
            .is_err(),
        "the hidden request was forwarded"
    );
    assert_eq!(seen.lines(), ["POST /early"]);
    assert_eq!(
        (rig.policy.decisions(), rig.policy.pending().len()),
        (1, 0),
        "the hidden request was never decided"
    );
}

/// A body that holds the text of a request is a body: it goes upstream as one, by its
/// `Content-Length`, and the request that follows it on the connection is the next one.
#[tokio::test]
async fn hostile_hg16_a_body_is_never_read_as_a_second_request() {
    let (web, seen) = keep_alive_server().await;
    let rig = rig(&ProxyConfig::default());
    let mut guest = rig.guest().await;
    let mut reader = BufReader::new(guest.stream().await);
    let fake = "GET http://evil.test/ HTTP/1.1\r\nHost: evil.test\r\n\r\n";
    let chunked = format!("{:x}\r\n{fake}\r\n0\r\n\r\n", fake.len());
    let requests = [
        format!(
            "POST http://web.test:{}/len HTTP/1.1\r\nHost: web.test\r\nContent-Length: {}\r\n\r\n{fake}",
            web.port(),
            fake.len()
        ),
        format!(
            "POST http://web.test:{}/chunks HTTP/1.1\r\nHost: web.test\r\nTransfer-Encoding: chunked\r\n\r\n{chunked}",
            web.port()
        ),
        get("web.test", web, "/next"),
    ]
    .concat();
    reader
        .get_mut()
        .write_all(requests.as_bytes())
        .await
        .unwrap();
    for (method, body) in [
        ("POST", &b"/len"[..]),
        ("POST", b"/chunks"),
        ("GET", b"/next"),
    ] {
        let got = answer(&mut reader, method).await;
        assert_eq!((got.code, got.body.as_slice()), (200, body));
    }
    let requests = seen.requests();
    assert_eq!(
        requests,
        [
            ("POST /len".to_owned(), fake.as_bytes().to_vec()),
            ("POST /chunks".to_owned(), fake.as_bytes().to_vec()),
            ("GET /next".to_owned(), Vec::new()),
        ]
    );
    assert_eq!(rig.policy.pending().len(), 0, "evil.test was never decided");
}
