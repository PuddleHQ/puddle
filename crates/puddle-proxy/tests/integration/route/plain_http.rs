// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

/// A plain-HTTP request goes upstream rebuilt: `Host` is the checked target, hop-by-hop headers
/// and the guest's proxy credential are gone, and the body is exactly its framed length. A request
/// pipelined behind it (for another host) is not part of it: it is decided on its own, here
/// refused, and its bytes never reach the first server.
#[tokio::test]
async fn a_plain_http_request_is_forwarded_with_the_checked_host() {
    let response = "HTTP/1.1 200 OK\r\ncontent-length: 5\r\n\r\nhello";
    let (server, received) = http_server(response, 4).await;
    let rig = Rig::with_resolver(
        &ProxyConfig::default(),
        StaticResolver::new().with("web.test", &[LOCAL]),
    );
    rig.policy.allow(&host("web.test"));
    let mut guest = rig.guest().await;
    let mut stream = guest.stream().await;
    let port = server.port();
    let first = format!(
        "POST http://Web.Test:{port}/up?x=1 HTTP/1.1\r\nHost: evil.test\r\nConnection: keep-alive, X-Hop\r\nX-Hop: 1\r\nProxy-Authorization: Basic Zm9v\r\nContent-Length: 4\r\nAccept: */*\r\n\r\nbody"
    );
    let second = "GET http://evil.test/ HTTP/1.1\r\n\r\n";
    stream
        .write_all(format!("{first}{second}").as_bytes())
        .await
        .unwrap();
    let mut reader = BufReader::new(stream);
    let (code, headers) = response_head(&mut reader).await.unwrap();
    assert_eq!(code, 200);
    assert_eq!(
        header_value(&headers, "content-length").as_deref(),
        Some("5")
    );
    let mut hello = [0u8; 5];
    reader.read_exact(&mut hello).await.unwrap();
    assert_eq!(&hello, b"hello");
    let (code, headers) = response_head(&mut reader).await.unwrap();
    assert_eq!(code, 403, "the pipelined request is decided on its own");
    assert_eq!(
        header_value(&headers, "x-puddle-decision").as_deref(),
        Some("pending")
    );
    let (head, rest) = received.await.unwrap();
    let lines: Vec<&str> = head.trim_end().split("\r\n").collect();
    assert_eq!(lines[0], "POST /up?x=1 HTTP/1.1");
    let mut fields: Vec<String> = lines[1..].iter().map(|l| l.to_ascii_lowercase()).collect();
    fields.sort();
    assert_eq!(
        fields,
        [
            "accept: */*".to_owned(),
            "content-length: 4".to_owned(),
            format!("host: web.test:{port}"),
        ]
    );
    assert_eq!(
        rest, b"body",
        "the pipelined request must not reach this server"
    );
    let events = rig.events(2).await;
    let http = events[0].http.as_ref().unwrap();
    assert_eq!((http.method(), http.path()), ("POST", "/up"));
    assert_eq!(
        (
            events[0].decision,
            events[0].resolved_ip,
            events[0].bytes_down
        ),
        (
            ConnectionDecision::Allow,
            Some(LOCAL),
            response.len() as u64
        )
    );
    assert!(events[0].bytes_up >= first.len() as u64);
    assert_eq!(
        (events[1].host.to_string(), events[1].decision),
        ("evil.test".to_owned(), ConnectionDecision::Pending)
    );
    assert_eq!(
        events[0].bytes_up + events[1].bytes_up,
        (first.len() + second.len()) as u64,
        "every byte the guest sent is on one of the two records"
    );
}

/// The sequential variant of a keep-alive host switch: the guest asks for `web.test`, waits for
/// the answer, then asks for `evil.test` on the same stream. The second request is decided on its
/// own: `evil.test` has no rule, so it becomes a pending request and a `403`, nothing connects to
/// it, and the two requests are two records.
#[tokio::test]
async fn hostile_hg09_a_second_request_after_the_first_answer_is_decided_on_its_own() {
    let response = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok";
    let (server, received) = http_server(response, 0).await;
    let rig = Rig::with_resolver(
        &ProxyConfig::default(),
        StaticResolver::new()
            .with("web.test", &[LOCAL])
            .with("evil.test", &[LOCAL]),
    );
    rig.policy.allow(&host("web.test"));
    let mut guest = rig.guest().await;
    let stream = guest.stream().await;
    let mut reader = BufReader::new(stream);
    let first = format!(
        "GET http://web.test:{}/ HTTP/1.1\r\nHost: web.test\r\nConnection: keep-alive\r\n\r\n",
        server.port()
    );
    reader.get_mut().write_all(first.as_bytes()).await.unwrap();
    assert_eq!(status(&mut reader).await.unwrap(), 200);
    let mut ok = [0u8; 2];
    reader.read_exact(&mut ok).await.unwrap();
    assert_eq!(&ok, b"ok");
    received.await.unwrap();
    let trap = TcpListener::bind((LOCAL, 0)).await.unwrap();
    let second = format!(
        "GET http://evil.test:{}/ HTTP/1.1\r\nHost: evil.test\r\n\r\n",
        trap.local_addr().unwrap().port()
    );
    reader.get_mut().write_all(second.as_bytes()).await.unwrap();
    let (code, headers) = response_head(&mut reader).await.unwrap();
    assert_eq!(code, 403);
    assert_eq!(
        header_value(&headers, "x-puddle-decision").as_deref(),
        Some("pending")
    );
    let accepted = tokio::time::timeout(Duration::from_millis(300), trap.accept()).await;
    assert!(accepted.is_err(), "evil.test was connected to");
    let events = rig.events(2).await;
    assert_eq!(
        events
            .iter()
            .map(|e| (e.host.to_string(), e.decision))
            .collect::<Vec<_>>(),
        [
            ("web.test".to_owned(), ConnectionDecision::Allow),
            ("evil.test".to_owned(), ConnectionDecision::Pending)
        ]
    );
    assert_eq!(
        (rig.policy.decisions(), rig.policy.pending().len()),
        (2, 1),
        "each request was decided, and the second one is waiting for approval"
    );
}

/// A request whose framing two readers would read differently is refused with a `400` before
/// anything connects: the second request hidden in its body never reaches a server and is never
/// judged, so no rule needs to know about `evil.test`.
#[tokio::test]
async fn hostile_hg09_a_request_hidden_in_an_ambiguous_plain_body_is_refused_before_anything_connects()
 {
    let web = TcpListener::bind((LOCAL, 0)).await.unwrap();
    let port = web.local_addr().unwrap().port();
    let rig = Rig::with_resolver(
        &ProxyConfig::default(),
        StaticResolver::new()
            .with("web.test", &[LOCAL])
            .with("evil.test", &[LOCAL]),
    );
    rig.policy.allow(&host("web.test"));
    let hidden = format!("GET http://evil.test:{port}/ HTTP/1.1\r\nHost: evil.test\r\n\r\n");
    for framing in [
        "Content-Length: 4\r\nTransfer-Encoding: chunked",
        "Content-Length: 4\r\nContent-Length: 5",
        "Transfer-Encoding: chunked, gzip",
        "Transfer-Encoding: gzip",
    ] {
        let mut guest = rig.guest().await;
        let mut stream = guest.stream().await;
        let request = format!(
            "POST http://web.test:{port}/ HTTP/1.1\r\nHost: web.test\r\n{framing}\r\n\r\n0\r\n\r\n{hidden}"
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let back = tokio::time::timeout(Duration::from_secs(5), read_all(&mut stream))
            .await
            .unwrap_or_else(|_| panic!("{framing}: no answer, the request was forwarded"))
            .unwrap_or_default();
        let back = String::from_utf8_lossy(&back).into_owned();
        assert!(back.starts_with("HTTP/1.1 400"), "{framing}: {back}");
    }
    let accepted = tokio::time::timeout(Duration::from_millis(300), web.accept()).await;
    assert!(accepted.is_err(), "a server was connected to");
    assert_eq!(rig.policy.pending().len(), 0);
}

/// A guest's `Proxy-Authorization` is addressed to Puddle's proxy: the server behind it never sees
/// it, and the guest's own `Authorization` goes through once, as sent.
#[tokio::test]
async fn hostile_hg17_the_guests_proxy_authorization_never_reaches_a_plain_http_server() {
    let response = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok";
    let (server, received) = http_server(response, 0).await;
    let rig = Rig::with_resolver(
        &ProxyConfig::default(),
        StaticResolver::new().with("web.test", &[LOCAL]),
    );
    rig.policy.allow(&host("web.test"));
    let mut guest = rig.guest().await;
    let mut stream = guest.stream().await;
    let request = format!(
        "GET http://web.test:{}/ HTTP/1.1\r\nHost: web.test\r\nProxy-Authorization: Basic Z3Vlc3Q6cHc=\r\nproxy-authorization: Bearer second\r\nProxy-Connection: keep-alive\r\nAuthorization: Bearer mine\r\nConnection: close\r\n\r\n",
        server.port()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let back = String::from_utf8(read_all(&mut stream).await.unwrap()).unwrap();
    assert_eq!(
        back,
        response.replace("\r\n\r\n", "\r\nconnection: close\r\n\r\n")
    );
    let (head, _) = received.await.unwrap();
    let lower = head.to_ascii_lowercase();
    assert!(
        !lower.contains("proxy-authorization")
            && !lower.contains("z3vlc3q6cha=")
            && !lower.contains("second"),
        "{head}"
    );
    assert_eq!(
        lower.matches("authorization: bearer mine\r\n").count(),
        1,
        "{head}"
    );
}

/// Through the route: a name that resolves to a refused address and an allowed one is
/// connected to the allowed one only, and the audit row names that address, not the refused one.
#[tokio::test]
async fn hostile_hg08_a_mixed_answer_is_connected_at_the_allowed_address_and_audited_as_such() {
    let refused = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2));
    let response = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok";
    let (server, received) = http_server(response, 0).await;
    let rig = Rig::with_checks(
        &ProxyConfig::default(),
        StaticResolver::new().with("mixed.test", &[refused, LOCAL]),
        Arc::new(RefuseOneAddress(refused)),
    );
    rig.policy.allow(&host("mixed.test"));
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
    let event = &rig.events(1).await[0];
    assert_eq!(
        (event.host.to_string(), event.decision, event.resolved_ip),
        (
            "mixed.test".to_owned(),
            ConnectionDecision::Allow,
            Some(LOCAL)
        ),
        "the row names the address connected to, never the refused one"
    );
    assert_eq!(
        event.refused_address.as_ref().map(|(ip, _)| *ip),
        Some(refused),
        "the row also names the refused address"
    );
}

#[tokio::test]
async fn a_chunked_upload_is_forwarded_with_its_framing() {
    let response = "HTTP/1.1 201 Created\r\ncontent-length: 0\r\n\r\n";
    let chunked = "4\r\nabcd\r\n0\r\n\r\n";
    let (server, received) = http_server(response, chunked.len()).await;
    let rig = Rig::with_resolver(
        &ProxyConfig::default(),
        StaticResolver::new().with("web.test", &[LOCAL]),
    );
    rig.policy.allow(&host("web.test"));
    let mut guest = rig.guest().await;
    let mut stream = guest.stream().await;
    let request = format!(
        "PUT http://web.test:{}/f HTTP/1.1\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{chunked}",
        server.port()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let back = String::from_utf8(read_all(&mut stream).await.unwrap()).unwrap();
    assert!(back.starts_with("HTTP/1.1 201"), "{back}");
    let (head, body) = received.await.unwrap();
    assert!(
        head.to_ascii_lowercase()
            .contains("transfer-encoding: chunked\r\n"),
        "{head}"
    );
    assert_eq!(body, chunked.as_bytes());
}
