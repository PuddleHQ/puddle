// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

/// A first request whose head is refused (a header name no server would take) is answered `400`
/// and recorded against the host its target named.
#[tokio::test]
async fn a_refused_first_head_is_recorded() {
    let (web, seen) = keep_alive_server().await;
    let rig = rig(&ProxyConfig::default());
    let mut guest = rig.guest().await;
    let mut reader = BufReader::new(guest.stream().await);
    let first = format!(
        "GET http://web.test:{}/x HTTP/1.1\r\nHost: web.test\r\nBad\"Name: x\r\n\r\n",
        web.port()
    );
    reader.get_mut().write_all(first.as_bytes()).await.unwrap();
    let (code, _) = response_head(&mut reader).await.unwrap();
    assert_eq!(code, 400);
    ended(&mut reader).await;
    let events = rig.events(1).await;
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0].host, host("web.test"));
    assert_eq!(events[0].port, web.port());
    assert_eq!(events[0].decision, ConnectionDecision::Blocked);
    assert_eq!(
        events[0].reason,
        ConnectionReason::Refused(ReasonCode::BadRequest)
    );
    assert_eq!(seen.accepts(), 0, "nothing connected");
}

/// What the guest sends wrong on a kept connection is refused and ends it: a body whose chunk
/// framing breaks halfway (`400`, and the server never sees a complete request), an expectation
/// other than `100-continue` (`417`), a `CONNECT` (`400`) and a header name no server would take
/// (`400`).
#[tokio::test]
async fn a_broken_second_request_is_refused_and_ends_the_connection() {
    let (web, seen) = keep_alive_server().await;
    let rig = rig(&ProxyConfig::default());
    let port = web.port();
    for (second, code) in [
        (
            format!(
                "POST http://web.test:{port}/broken HTTP/1.1\r\nHost: web.test\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\nzz\r\n"
            ),
            400,
        ),
        (
            format!(
                "POST http://web.test:{port}/x HTTP/1.1\r\nHost: web.test\r\nExpect: magic\r\nContent-Length: 1\r\n\r\nx"
            ),
            417,
        ),
        (format!("CONNECT web.test:{port} HTTP/1.1\r\n\r\n"), 400),
        (
            format!(
                "GET http://web.test:{port}/x HTTP/1.1\r\nHost: web.test\r\nBad\"Name: x\r\n\r\n"
            ),
            400,
        ),
    ] {
        let mut guest = rig.guest().await;
        let mut reader = BufReader::new(guest.stream().await);
        reader
            .get_mut()
            .write_all(get("web.test", web, "/ok").as_bytes())
            .await
            .unwrap();
        assert_eq!(answer(&mut reader, "GET").await.code, 200);
        reader.get_mut().write_all(second.as_bytes()).await.unwrap();
        let (got, _) = response_head(&mut reader).await.unwrap();
        assert_eq!(got, code, "{second}");
        ended(&mut reader).await;
    }
    assert!(
        seen.requests().iter().all(|(line, _)| line == "GET /ok"),
        "{:?}",
        seen.lines()
    );
    // Five allowed requests (four first ones and the broken chunked body), and a record for each refusal made before the request was
    // decided: the expectation, the CONNECT and the head with the bad header name.
    let events = rig.events(8).await;
    let refused: Vec<_> = events
        .iter()
        .filter(|e| e.decision == ConnectionDecision::Blocked)
        .map(|e| (e.host.clone(), e.port, e.reason))
        .collect();
    let web = (host("web.test"), web.port());
    assert_eq!(
        refused,
        [
            (
                web.0.clone(),
                web.1,
                ConnectionReason::Refused(ReasonCode::ExpectationUnsupported)
            ),
            (
                web.0.clone(),
                web.1,
                ConnectionReason::Refused(ReasonCode::BadRequest)
            ),
            (
                web.0,
                web.1,
                ConnectionReason::Refused(ReasonCode::BadRequest)
            ),
        ],
        "{events:?}"
    );
}

/// The same mistakes as the first request on a connection are refused before anything connects.
#[tokio::test]
async fn a_broken_first_request_is_refused_before_anything_connects() {
    let (web, seen) = keep_alive_server().await;
    let rig = rig(&ProxyConfig::default());
    let port = web.port();
    for (first, code) in [
        (
            format!(
                "POST http://web.test:{port}/x HTTP/1.1\r\nHost: web.test\r\nExpect: magic\r\nContent-Length: 1\r\n\r\nx"
            ),
            417,
        ),
        (
            format!(
                "POST http://web.test:{port}/x HTTP/1.1\r\nHost: web.test\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n"
            ),
            400,
        ),
        // A path the upstream request cannot carry is refused at the head, not after the
        // connect.
        (
            format!("GET http://web.test:{port}/a<b HTTP/1.1\r\nHost: web.test\r\n\r\n"),
            400,
        ),
        (
            format!("GET http://web.test:{port}/a>b HTTP/1.1\r\nHost: web.test\r\n\r\n"),
            400,
        ),
        (
            format!("GET http://web.test:{port}/a`b HTTP/1.1\r\nHost: web.test\r\n\r\n"),
            400,
        ),
    ] {
        let mut guest = rig.guest().await;
        let mut reader = BufReader::new(guest.stream().await);
        reader.get_mut().write_all(first.as_bytes()).await.unwrap();
        let (got, _) = response_head(&mut reader).await.unwrap();
        assert_eq!(got, code, "{first}");
        ended(&mut reader).await;
    }
    assert_eq!(seen.accepts(), 0, "nothing connected");
    assert_eq!(rig.policy.decisions(), 0, "no rule was asked");
    // Each refusal is a blocked record with its code, as on a decrypted connection.
    let events = rig.events(5).await;
    let reasons: Vec<_> = events
        .iter()
        .map(|e| (e.decision, e.reason.to_string(), e.host.to_string()))
        .collect();
    let blocked = |reason: &str| {
        (
            ConnectionDecision::Blocked,
            reason.to_owned(),
            "web.test".to_owned(),
        )
    };
    let mut want = vec![blocked("expectation_unsupported")];
    want.extend(std::iter::repeat_n(blocked("bad_request"), 4));
    assert_eq!(reasons, want);
}

/// An empty line after an answer (some clients end a body with an extra CRLF, RFC 9112 §2.2) and
/// then the end of the stream close the connection quietly: no answer, no second record.
#[tokio::test]
async fn a_stray_empty_line_and_then_the_end_close_the_connection_quietly() {
    let (web, _) = keep_alive_server().await;
    let rig = rig(&ProxyConfig::default());
    let mut guest = rig.guest().await;
    let mut reader = BufReader::new(guest.stream().await);
    reader
        .get_mut()
        .write_all(get("web.test", web, "/ok").as_bytes())
        .await
        .unwrap();
    assert_eq!(answer(&mut reader, "GET").await.code, 200);
    reader.get_mut().write_all(b"\r\n").await.unwrap();
    reader.get_mut().shutdown().await.unwrap();
    assert_eq!(ended(&mut reader).await, b"", "nothing is answered");
    // The connection ended, so its loop is done and every record it makes is written.
    assert_eq!(rig.events(1).await.len(), 1, "no record for the empty line");
}

/// Lets every address through until `refuse` is set, then refuses `addr` as loopback: the guard
/// changing its mind between two requests (a local-network toggle switched off).
struct RefuseLater {
    addr: IpAddr,
    refuse: AtomicBool,
}

impl AddressCheck for RefuseLater {
    fn check(&self, _workspace: &WorkspaceId, addr: SocketAddr) -> AddressVerdict {
        if self.refuse.load(Ordering::SeqCst) && addr.ip() == self.addr {
            AddressVerdict::Block(BlockReason::LocalToggle(LocalCategory::Loopback))
        } else {
            AddressVerdict::Allow
        }
    }
}

/// A kept upstream connection whose address the checks no longer let through is not used for the
/// next request, even for the same host: that request connects anew, to an address it was
/// admitted for (here one nobody listens on, so it gets a `502` and a record that says so).
#[tokio::test]
async fn hostile_a_kept_connection_to_an_address_now_refused_is_not_reused() {
    let (web, seen) = keep_alive_server().await;
    let elsewhere = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2));
    let check = Arc::new(RefuseLater {
        addr: LOCAL,
        refuse: AtomicBool::new(false),
    });
    let rig = Rig::with_checks(
        // Windows reports a refused loopback connect only after its own retries (about 2 s), so
        // the connect timeout must be well above that or the outcome is Timeout, not ConnectFailed.
        &ProxyConfig::default()
            .with_network_timeouts(Duration::from_secs(5), Duration::from_secs(15)),
        StaticResolver::new().with("web.test", &[LOCAL, elsewhere]),
        check.clone(),
    );
    rig.policy.allow(&host("web.test"));
    let mut guest = rig.guest().await;
    let mut reader = BufReader::new(guest.stream().await);
    reader
        .get_mut()
        .write_all(get("web.test", web, "/1").as_bytes())
        .await
        .unwrap();
    assert_eq!(answer(&mut reader, "GET").await.code, 200);

    check.refuse.store(true, Ordering::SeqCst);
    reader
        .get_mut()
        .write_all(get("web.test", web, "/2").as_bytes())
        .await
        .unwrap();
    let (code, _) = response_head(&mut reader).await.unwrap();
    assert_eq!(code, 502);
    ended(&mut reader).await;
    assert_eq!(
        seen.lines(),
        ["GET /1"],
        "the second never reached the old address"
    );
    let events = rig.events(2).await;
    assert_eq!(events[0].resolved_ip, Some(LOCAL));
    assert_eq!(events[1].outcome, Some(ConnectionOutcome::ConnectFailed));
}

/// The agent session ends while a request waits on a server that never answers: the proxy aborts
/// the connection's task mid-request, and the request still leaves its one record, with the
/// decision made and only the bytes of that request (not the first request's).
#[tokio::test]
async fn a_plain_request_cut_with_its_agent_session_is_still_recorded() {
    let (web, _) = keep_alive_server().await;
    let rig = rig(&ProxyConfig::default());
    let mut guest = rig.guest().await;
    let mut reader = BufReader::new(guest.stream().await);
    reader
        .get_mut()
        .write_all(get("web.test", web, "/1").as_bytes())
        .await
        .unwrap();
    answer(&mut reader, "GET").await;
    let hung = get("web.test", web, "/silent");
    reader.get_mut().write_all(hung.as_bytes()).await.unwrap();
    rig.events(1).await;
    // absence window: nothing may be written while the second request is still open
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        rig.log.events().len(),
        1,
        "the second request is still open"
    );

    // The session dies with the request open: no shutdown, no close.
    drop(reader);
    drop(guest);

    let events = rig.events(2).await;
    puddle_test_kit::eventually(
        "the cut connection is closed",
        Duration::from_secs(10),
        || rig.proxy.open_guest_streams() == 0,
    )
    .await;
    assert_eq!(rig.log.events().len(), 2, "one record per request");
    let cut = &events[1];
    assert_eq!(cut.http.as_ref().unwrap().path(), "/silent");
    assert_eq!(
        (cut.decision, cut.outcome, cut.resolved_ip),
        (
            ConnectionDecision::Allow,
            Some(ConnectionOutcome::Connected),
            Some(LOCAL)
        )
    );
    assert_eq!(cut.bytes_up, hung.len() as u64, "{cut:?}");
}
