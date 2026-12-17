// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

#[tokio::test]
async fn hostile_hg15_a_request_for_another_host_is_421_and_the_injector_never_hears_of_it() {
    let pki = Pki::new();
    let server = upstream(&pki, ok_handler()).await;
    let injector = TestInjector::always();
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .injector(injector.clone())
        .build();
    for request in [
        "GET /x HTTP/1.1\r\nHost: evil.example\r\n\r\n",
        "GET /x HTTP/1.1\r\nHost: 140.82.112.3\r\n\r\n",
        "GET /x HTTP/1.1\r\nHost: bound.test:8443\r\n\r\n",
        "GET https://evil.example/x HTTP/1.1\r\nHost: bound.test\r\n\r\n",
        "GET https://bound.test.evil.example/x HTTP/1.1\r\nHost: bound.test\r\n\r\n",
    ] {
        let mut guest = rig.guest();
        let mut client = guest.tls("bound.test:443", None).await.unwrap();
        client.send(request.as_bytes()).await;
        let r = client.response("GET").await;
        assert_eq!(r.status, 421, "{request}");
        assert!(client.closed().await, "{request}");
    }
    assert_eq!(injector.calls(), 0);
    assert!(server.recorded().is_empty());
    assert!(!captured_logs().contains(CANARY));
}

#[tokio::test]
async fn hostile_hg15_ssh_to_a_bound_host_on_port_22_is_refused_and_the_injector_never_hears_of_it()
{
    // A bound host on port 22 (or 443, announced) is SSH, not a request to decrypt: nothing is
    // asked of the injector, nothing reaches the server, and the canary stays put.
    let pki = Pki::new();
    let server = FakeServer::plain(Arc::new(|_| Reply::ok("never"))).await;
    let injector = TestInjector::always();
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .injector(injector.clone())
        .build();
    let mut guest = rig.guest();
    for authority in ["bound.test:22", "bound.test:443"] {
        let mut stream = guest.open_stream().await;
        stream
            .write_all(
                format!(
                    "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\nx-puddle-protocol: ssh\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).await.unwrap();
        let answer = String::from_utf8_lossy(&answer).into_owned();
        assert!(answer.starts_with("HTTP/1.1 403"), "{authority}: {answer}");
        assert!(
            answer.contains("x-puddle-blocked: ssh_unsupported"),
            "{authority}: {answer}"
        );
    }
    // Not announced: the tunnel to port 22 opens (an ordinary destination) and ends at the
    // client's identification line.
    let (code, mut tunnel) = guest.connect_to("bound.test:22").await;
    assert_eq!(code, 200);
    tunnel
        .write_all(b"SSH-2.0-OpenSSH_10.0p2\r\n")
        .await
        .unwrap();
    let mut answer = Vec::new();
    tunnel.read_to_end(&mut answer).await.unwrap();
    assert_eq!(
        answer,
        b"puddle: SSH is not supported yet; no rule or setting allows it\r\n"
    );
    assert_eq!(injector.calls(), 0);
    assert!(server.recorded().is_empty());
    assert!(!captured_logs().contains(CANARY));
}

#[tokio::test]
async fn hostile_hg15_the_connect_name_is_what_counts_not_what_the_guest_says_next() {
    // CONNECT to a host that is not bound, then TLS for the bound name: spliced, so the workspace
    // CA never gets to vouch for it and the bound upstream never sees a connection.
    let pki = Pki::new();
    let bound = upstream(&pki, ok_handler()).await;
    let other = FakeServer::tls(pki.server_config("unbound.test", Flaw::None), ok_handler()).await;
    let rig = RigBuilder::new(&pki)
        .name("bound.test", bound.addr)
        .name("unbound.test", other.addr)
        .allow(vec!["bound.test", "unbound.test"])
        .build();
    let mut guest = rig.guest();
    let (code, reader) = guest.connect_to("unbound.test:443").await;
    assert_eq!(code, 200);
    let config = Guest::client_config(&[rig.ca.certificate().der().clone()], &[]);
    let result = tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(ServerName::try_from("bound.test").unwrap(), reader)
        .await;
    // The tunnel was spliced to the unbound server, whose real certificate the workspace CA's
    // client does not trust: that, not some other fault, is why the handshake failed.
    let err = result.unwrap_err().to_string();
    assert!(
        err.to_ascii_lowercase().contains("certificate") || err.contains("UnknownIssuer"),
        "the handshake failed for another reason: {err}"
    );
    assert_eq!(
        other.accepted(),
        1,
        "the tunnel reached the server the CONNECT named"
    );
    assert_eq!(bound.accepted(), 0);
}

#[tokio::test]
async fn early_bytes_after_the_connect_are_not_lost() {
    // A client that sends its ClientHello in the same write as the CONNECT head.
    let pki = Pki::new();
    let server = upstream(&pki, ok_handler()).await;
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .build();
    let guest = rig.guest();
    let mut stream = guest.open_stream().await;
    let roots = [rig.ca.certificate().der().clone()];
    let config = Guest::client_config(&roots, &[b"http/1.1"]);
    let mut conn = rustls::ClientConnection::new(
        Arc::new(config),
        ServerName::try_from("bound.test").unwrap(),
    )
    .unwrap();
    let mut first = b"CONNECT bound.test:443 HTTP/1.1\r\nHost: bound.test:443\r\n\r\n".to_vec();
    conn.write_tls(&mut first).unwrap();
    stream.write_all(&first).await.unwrap();
    let mut incoming = Vec::new();
    let mut buf = vec![0_u8; 16 * 1024];
    let mut head_done = false;
    while conn.is_handshaking() {
        let n = stream.read(&mut buf).await.unwrap();
        assert_ne!(n, 0, "closed during the handshake");
        incoming.extend_from_slice(&buf[..n]);
        if !head_done {
            let Some(end) = incoming.windows(4).position(|w| w == b"\r\n\r\n") else {
                continue;
            };
            assert!(incoming.starts_with(b"HTTP/1.1 200"));
            incoming.drain(..end + 4);
            head_done = true;
        }
        let mut cursor = std::io::Cursor::new(std::mem::take(&mut incoming));
        conn.read_tls(&mut cursor).unwrap();
        conn.process_new_packets().unwrap();
        let mut out = Vec::new();
        conn.write_tls(&mut out).unwrap();
        if !out.is_empty() {
            stream.write_all(&out).await.unwrap();
        }
    }
    assert_eq!(conn.alpn_protocol(), Some(&b"http/1.1"[..]));
}

// Smuggling ------------------------------------------------------------------------------

#[tokio::test]
async fn hostile_hg16_ambiguous_framing_is_refused_before_anything_goes_upstream() {
    let pki = Pki::new();
    let server = upstream(&pki, ok_handler()).await;
    let injector = TestInjector::always();
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .injector(injector.clone())
        .build();
    let cases = [
        // Content-Length with Transfer-Encoding.
        (
            "POST /x HTTP/1.1\r\nHost: bound.test\r\nContent-Length: 4\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
            "both Content-Length and Transfer-Encoding",
        ),
        // Transfer-Encoding that does not end in chunked.
        (
            "POST /x HTTP/1.1\r\nHost: bound.test\r\nTransfer-Encoding: chunked, gzip\r\n\r\n",
            "Transfer-Encoding other than one chunked",
        ),
        (
            "POST /x HTTP/1.1\r\nHost: bound.test\r\nTransfer-Encoding: gzip\r\n\r\n",
            "Transfer-Encoding other than one chunked",
        ),
        // A coding before chunked would reach the origin as a coded body with no label.
        (
            "POST /x HTTP/1.1\r\nHost: bound.test\r\nTransfer-Encoding: gzip, chunked\r\n\r\n0\r\n\r\n",
            "Transfer-Encoding other than one chunked",
        ),
        // Conflicting or malformed lengths.
        (
            "POST /x HTTP/1.1\r\nHost: bound.test\r\nContent-Length: 4\r\nContent-Length: 5\r\n\r\nabcd",
            "conflicting Content-Length",
        ),
        (
            "POST /x HTTP/1.1\r\nHost: bound.test\r\nContent-Length: -1\r\n\r\n",
            "bad Content-Length",
        ),
        (
            "POST /x HTTP/1.1\r\nHost: bound.test\r\nContent-Length: 0x10\r\n\r\n",
            "bad Content-Length",
        ),
        // Obsolete line folding hides a header.
        (
            "GET /x HTTP/1.1\r\nHost: bound.test\r\nX-A: b\r\n Transfer-Encoding: chunked\r\n\r\n",
            "malformed header line",
        ),
        // A space before the colon, and a header with no colon.
        (
            "GET /x HTTP/1.1\r\nHost: bound.test\r\nTransfer-Encoding : chunked\r\n\r\n",
            "malformed header line",
        ),
        (
            "GET /x HTTP/1.1\r\nHost: bound.test\r\nnonsense\r\n\r\n",
            "malformed header line",
        ),
        // Two Host headers.
        (
            "GET /x HTTP/1.1\r\nHost: bound.test\r\nHost: evil.example\r\n\r\n",
            "more than one Host header",
        ),
        (
            "GET /x HTTP/1.1\r\nHost: evil.example\r\nHost: bound.test\r\n\r\n",
            "more than one Host header",
        ),
        // NUL and other control characters.
        (
            "GET /x HTTP/1.1\r\nHost: bound.test\r\nX-A: a\u{0}b\r\n\r\n",
            "control character in head",
        ),
        (
            "GET /x\u{1}y HTTP/1.1\r\nHost: bound.test\r\n\r\n",
            "control character in head",
        ),
        // CONNECT inside the tunnel, and an unsupported version.
        (
            "CONNECT evil.example:443 HTTP/1.1\r\nHost: evil.example:443\r\n\r\n",
            "CONNECT inside a tunnel is not supported",
        ),
        (
            "GET /x HTTP/2.0\r\nHost: bound.test\r\n\r\n",
            "unsupported HTTP version",
        ),
        // Bad chunk framing.
        (
            "POST /x HTTP/1.1\r\nHost: bound.test\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\nabc\r\n0\r\n\r\n",
            "the request body could not be read",
        ),
    ];
    for (request, reason) in cases {
        let mut guest = rig.guest();
        let mut client = guest.tls("bound.test:443", None).await.unwrap();
        client.send(request.as_bytes()).await;
        // A 400 that says why: a dropped connection would also keep the upstream clean, but it
        // would not show the shape was refused for what makes it ambiguous. (Bad chunk framing is
        // only found while the body is read, so the injector may be asked first; the upstream
        // still never gets a complete request.)
        let r = client
            .try_response("POST")
            .await
            .unwrap_or_else(|| panic!("{request:?}: the connection ended with no answer"));
        assert_eq!(r.status, 400, "{request:?}");
        assert!(
            r.text().contains(reason),
            "{request:?}: wanted {reason:?}, got {:?}",
            r.text()
        );
        assert!(client.closed().await, "{request:?}");
    }
    // The bad-chunk case is only found while the body is read, so the injector may be asked first
    // and the request may have been sent with its head; no other shape reaches the server.
    assert!(server.recorded().len() <= 1, "{:?}", server.recorded());
    assert!(!captured_logs().contains(CANARY));
}

#[tokio::test]
async fn hostile_hg16_a_body_is_never_parsed_as_a_second_request() {
    let pki = Pki::new();
    let server = upstream(&pki, ok_handler()).await;
    let injector = TestInjector::always();
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .injector(injector.clone())
        .build();
    let mut guest = rig.guest();
    let mut client = guest.tls("bound.test:443", None).await.unwrap();
    let smuggled = "GET /forbidden HTTP/1.1\r\nHost: bound.test\r\n\r\n";
    client
        .send(
            format!(
                "POST /ok HTTP/1.1\r\nHost: bound.test\r\nContent-Length: {}\r\n\r\n{smuggled}",
                smuggled.len()
            )
            .as_bytes(),
        )
        .await;
    assert_eq!(client.response("POST").await.status, 200);
    // The same through a chunked body whose data looks like a request.
    client
        .send(format!("POST /ok HTTP/1.1\r\nHost: bound.test\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{smuggled}\r\n0\r\n\r\n", smuggled.len()).as_bytes())
        .await;
    assert_eq!(client.response("POST").await.status, 200);
    assert_eq!(injector.paths(), ["/ok", "/ok"]);
    let seen = server.recorded();
    assert_eq!(seen.len(), 2);
    assert!(
        seen.iter()
            .all(|r| r.target == "/ok" && r.body == smuggled.as_bytes())
    );
}

#[tokio::test]
async fn hostile_hg16_pipelined_requests_are_each_decided_on_their_own() {
    let pki = Pki::new();
    let server = upstream(&pki, ok_handler()).await;
    let injector = TestInjector::new(|view| {
        if view.path() == "/forbidden" {
            refuse(403, ReasonCode::PushDenied)
        } else {
            inject(CANARY)
        }
    });
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .injector(injector.clone())
        .build();
    let mut guest = rig.guest();
    let mut client = guest.tls("bound.test:443", None).await.unwrap();
    // One write, three requests; the middle one is forbidden, and a chunked body ends right
    // before the last.
    client
        .send(b"GET /ok HTTP/1.1\r\nHost: bound.test\r\n\r\nGET /forbidden HTTP/1.1\r\nHost: bound.test\r\n\r\nPOST /after HTTP/1.1\r\nHost: bound.test\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n")
        .await;
    assert_eq!(client.response("GET").await.status, 200);
    let denied = client.response("GET").await;
    assert_eq!(denied.status, 403);
    assert_eq!(denied.header("x-puddle-blocked"), Some("push_denied"));
    // A refusal ends the connection, so the request after it is never read.
    assert!(client.try_response("POST").await.is_none());
    assert_eq!(injector.paths(), ["/ok", "/forbidden"]);
    let seen = server.recorded();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].target, "/ok");
    // After a chunked body the next request on the wire is its own request.
    let mut guest = rig.guest();
    let mut client = guest.tls("bound.test:443", None).await.unwrap();
    client
        .send(b"POST /a HTTP/1.1\r\nHost: bound.test\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\nGET /forbidden HTTP/1.1\r\nHost: bound.test\r\n\r\n")
        .await;
    assert_eq!(client.response("POST").await.status, 200);
    assert_eq!(client.response("GET").await.status, 403);
    assert_eq!(server.recorded().len(), 2);
}

#[tokio::test]
async fn a_request_puddle_refuses_on_its_own_is_recorded_blocked_with_a_reason() {
    let pki = Pki::new();
    let server = upstream(&pki, ok_handler()).await;
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .config(&quick())
        .build();
    let big = format!(
        "GET /x HTTP/1.1\r\nHost: bound.test\r\nX-Big: {}\r\n\r\n",
        "a".repeat(70 * 1024)
    );
    let cases: [(&str, u16, ReasonCode); 5] = [
        (
            "GET /x HTTP/1.1\r\nHost: evil.example\r\n\r\n",
            421,
            ReasonCode::MisdirectedHost,
        ),
        (
            "GET /x HTTP/1.1\r\nHost: bound.test\r\nExpect: 200-ok\r\n\r\n",
            417,
            ReasonCode::ExpectationUnsupported,
        ),
        ("GET /x HTTP/1.1\r\n\r\n", 400, ReasonCode::BadRequest),
        (&big, 431, ReasonCode::HeadTooLarge),
        (
            "GET /x HTTP/1.1\r\nHost: bound.test\r\nX-Slow: a",
            408,
            ReasonCode::RequestTimeout,
        ),
    ];
    for (round, (request, status, code)) in cases.iter().enumerate() {
        let mut guest = rig.guest();
        let mut client = guest.tls("bound.test:443", None).await.unwrap();
        client.send(request.as_bytes()).await;
        let answer = client.response("GET").await;
        assert_eq!(answer.status, *status, "{code}");
        assert_eq!(answer.header("x-puddle-blocked"), Some(code.as_str()));
        // The proxy records the refusal once the guest has closed: it reads out what the guest
        // still sends after a refusal.
        client.close().await;
        let events = rig.events(round + 1).await;
        let event = &events[round];
        assert_eq!(event.decision, ConnectionDecision::Blocked, "{code}");
        assert_eq!(event.reason, ConnectionReason::Refused(*code), "{code}");
    }
    assert!(server.recorded().is_empty());
}

#[tokio::test]
async fn hostile_hg16_an_oversized_head_and_a_stalled_one_are_cut_off() {
    let pki = Pki::new();
    let server = upstream(&pki, ok_handler()).await;
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .config(&quick())
        .build();
    let mut guest = rig.guest();
    let mut client = guest.tls("bound.test:443", None).await.unwrap();
    let big = format!(
        "GET /x HTTP/1.1\r\nHost: bound.test\r\nX-Big: {}\r\n\r\n",
        "a".repeat(70 * 1024)
    );
    client.send(big.as_bytes()).await;
    assert_eq!(client.response("GET").await.status, 431);
    // A head that never ends: 408, then closed.
    let mut client = guest.tls("bound.test:443", None).await.unwrap();
    client
        .send(b"GET /x HTTP/1.1\r\nHost: bound.test\r\nX-Slow: a")
        .await;
    assert_eq!(client.response("GET").await.status, 408);
    // An idle keep-alive connection is closed quietly.
    let mut client = guest.tls("bound.test:443", None).await.unwrap();
    assert_eq!(client.get("bound.test", "/x").await.status, 200);
    assert!(client.closed().await);
    assert_eq!(server.recorded().len(), 1);
}

#[tokio::test]
async fn hostile_hg16_a_guest_that_stops_sending_a_body_does_not_hold_the_upstream() {
    let pki = Pki::new();
    let server = upstream(&pki, ok_handler()).await;
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .config(&quick())
        .build();
    let mut guest = rig.guest();
    let mut client = guest.tls("bound.test:443", None).await.unwrap();
    client
        .send(
            b"POST /x HTTP/1.1\r\nHost: bound.test\r\nContent-Length: 100\r\n\r\nonly a few bytes",
        )
        .await;
    let r = client.try_response("POST").await;
    assert!(
        r.is_none_or(|r| r.status == 400),
        "the request is failed, not completed"
    );
    assert!(client.closed().await);
    // The upstream connection ended with the request, and the server saw no complete request.
    rig.upstream_ended(1).await;
    assert!(server.recorded().is_empty(), "{:?}", server.recorded());
    let events = rig.events_exactly(1).await;
    assert_eq!(events.len(), 1, "{events:?}");
}

// What the guest sends in `Authorization` and `Proxy-Authorization`. The injector of the
// Git hosts adds nothing when the guest sent its own `Authorization` (`terminate_git_inject.rs`);
// what the proxy itself guarantees, whatever an injector says, is below.

#[tokio::test]
async fn an_injected_authorization_replaces_the_guests_and_proxy_authorization_never_travels() {
    let pki = Pki::new();
    let server = upstream(&pki, ok_handler()).await;
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .build();
    let mut guest = rig.guest();
    let mut client = guest.tls("bound.test:443", None).await.unwrap();
    client
        .send(b"GET /x HTTP/1.1\r\nHost: bound.test\r\nauthorization: Bearer one\r\nAuthorization: Bearer two\r\nProxy-Authorization: Basic three\r\n\r\n")
        .await;
    assert_eq!(client.response("GET").await.status, 200);
    let seen = &server.recorded()[0];
    assert_eq!(
        seen.headers_named("authorization"),
        [format!("Basic {CANARY}")]
    );
    assert_eq!(seen.headers_named("proxy-authorization").len(), 0);
}

// Where a bound host resolves to -----------------------------------------------------------
