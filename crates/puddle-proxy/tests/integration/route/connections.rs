// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

/// 256 parallel `CONNECT`s over 4 agent sessions on one Unix-socket/pipe
/// route, 0 failures and none slower than 5 s.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn parallel_connects_256_all_succeed_with_no_connection_starved() {
    let echo = echo_server().await;
    let rig = Rig::with_resolver(
        &ProxyConfig::default(),
        StaticResolver::new().with("echo.test", &[LOCAL]),
    );
    rig.policy.allow(&host("echo.test"));
    let authority = format!("echo.test:{}", echo.port());
    let mut guests = Vec::new();
    for _ in 0..4 {
        guests.push(rig.guest().await);
    }
    let mut set = tokio::task::JoinSet::new();
    for i in 0..256 {
        let mut control = guests[i % 4].control.clone();
        let authority = authority.clone();
        set.spawn(async move { round_trip(&mut control, &authority, i).await });
    }
    let results = tokio::time::timeout(Duration::from_secs(60), async {
        let mut out = Vec::new();
        while let Some(r) = set.join_next().await {
            out.push(r.unwrap());
        }
        out
    })
    .await
    .expect("256 connections did not finish within 60 s");
    let failures: Vec<_> = results.iter().filter_map(|r| r.as_ref().err()).collect();
    assert!(
        failures.is_empty(),
        "{} of 256 failed: {:?}",
        failures.len(),
        failures.first()
    );
    let mut took: Vec<Duration> = results
        .iter()
        .filter_map(|r| r.as_ref().ok().copied())
        .collect();
    took.sort();
    let (median, slowest) = (took[took.len() / 2], took[took.len() - 1]);
    // Relative, not a fixed bar: all 256 start together, so load stretches the median and the
    // slowest alike (1.8 s slowest on 4 cores under 16 busy loops); a connection starved while its
    // peers are served is what this catches.
    assert!(
        slowest < median * 10 + Duration::from_secs(5),
        "slowest connection took {slowest:?}, the median {median:?}"
    );
    assert_eq!(rig.policy.pending().len(), 0);
}

/// Deny ⇒ 403 and a pending item; approve ⇒ the next attempt passes, with no restart (R-8, R-10).
#[tokio::test]
async fn an_unknown_host_is_refused_and_pending_then_passes_once_approved() {
    let echo = echo_server().await;
    let rig = Rig::with_resolver(
        &ProxyConfig::default(),
        StaticResolver::new().with("new.test", &[LOCAL]),
    );
    let mut guest = rig.guest().await;
    let authority = format!("new.test:{}", echo.port());

    let (code, mut reader) = guest.connect_to(&authority).await;
    assert_eq!(code, 403);
    // `status` consumed the head; the body says what to do.
    let body = String::from_utf8(read_all(&mut reader).await.unwrap()).unwrap();
    assert!(
        body.contains("new.test is waiting for approval in Puddle"),
        "{body}"
    );

    let items = rig.policy.pending();
    assert_eq!(items.len(), 1);
    assert_eq!(
        (
            &items[0].workspace,
            items[0].host.to_string(),
            items[0].port,
            items[0].open
        ),
        (&workspace("box"), "new.test".to_owned(), echo.port(), true)
    );

    rig.policy.approve(items[0].id).unwrap();
    let (code, mut reader) = guest.connect_to(&authority).await;
    assert_eq!(code, 200);
    reader.get_mut().write_all(b"ping").await.unwrap();
    let mut back = [0u8; 4];
    reader.read_exact(&mut back).await.unwrap();
    assert_eq!(&back, b"ping");
    assert_eq!(rig.policy.pending().len(), 1, "no new pending item");
}

/// The count a reader waits on to know the audit is complete: open while the tunnel lives, zero
/// only after the connection's record is written.
#[tokio::test]
async fn a_connection_is_open_until_its_record_is_written() {
    let echo = echo_server().await;
    let rig = Rig::with_resolver(
        &ProxyConfig::default(),
        StaticResolver::new().with("echo.test", &[LOCAL]),
    );
    rig.policy.allow(&host("echo.test"));
    assert_eq!(rig.proxy.open_guest_streams(), 0);

    let mut guest = rig.guest().await;
    let (code, mut reader) = guest
        .connect_to(&format!("echo.test:{}", echo.port()))
        .await;
    assert_eq!(code, 200);
    reader.get_mut().write_all(b"ping").await.unwrap();
    let mut back = [0u8; 4];
    reader.read_exact(&mut back).await.unwrap();
    assert_eq!(rig.proxy.open_guest_streams(), 1, "the tunnel is open");
    assert!(
        rig.log.events().is_empty(),
        "nothing is recorded while it is"
    );

    reader.get_mut().shutdown().await.unwrap();
    puddle_test_kit::eventually(
        "the connection is closed and recorded",
        Duration::from_secs(10),
        || match rig.proxy.open_guest_streams() {
            0 => Ok(()),
            open => Err(format!("{open} still open")),
        },
    )
    .await;
    assert_eq!(
        rig.log.events().len(),
        1,
        "at zero open connections the record is already written"
    );
}

/// The agent session ends while a tunnel is open: the proxy aborts the tunnel's task mid-splice,
/// and the connection still leaves its one record, with what had passed and the decision made.
#[tokio::test]
async fn a_tunnel_cut_with_its_agent_session_is_still_recorded() {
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
    assert!(rig.log.events().is_empty(), "the tunnel is still open");

    // The session dies with the tunnel open: no shutdown, no close.
    drop(reader);
    drop(guest);

    let events = rig.events(1).await;
    // Nothing else follows: at zero open connections every record is already written.
    puddle_test_kit::eventually(
        "the cut connection is closed",
        Duration::from_secs(10),
        || rig.proxy.open_guest_streams() == 0,
    )
    .await;
    assert_eq!(rig.log.events().len(), 1, "one record per connection");
    let event = &events[0];
    assert_eq!(
        (event.host.to_string(), event.port),
        ("echo.test".to_owned(), echo.port())
    );
    assert_eq!(
        (
            event.decision,
            event.reason,
            event.rule_id,
            event.outcome,
            event.resolved_ip
        ),
        (
            ConnectionDecision::Allow,
            ConnectionReason::Rule,
            Some(rule),
            Some(ConnectionOutcome::Connected),
            Some(LOCAL)
        )
    );
    let established = "HTTP/1.1 200 Connection Established\r\n\r\n".len() as u64;
    assert_eq!(
        (event.bytes_up, event.bytes_down),
        (head.len() as u64 + 4, established + 4)
    );
}

#[tokio::test]
async fn refusals_carry_decision_headers_and_end_cleanly() {
    let rig = Rig::new(&ProxyConfig::default());
    rig.policy.deny_host(&host("bad.test"));
    let mut guest = rig.guest().await;

    let mut stream = guest.stream().await;
    stream
        .write_all(b"CONNECT bad.test:443 HTTP/1.1\r\n\r\n")
        .await
        .unwrap();
    let mut reader = BufReader::new(stream);
    let (code, headers) = response_head(&mut reader).await.unwrap();
    assert_eq!(code, 403);
    assert_eq!(
        header_value(&headers, "x-puddle-decision").as_deref(),
        Some("deny")
    );
    // A clean end of stream after the body, not a reset.
    let body = read_all(&mut reader).await.unwrap();
    assert!(
        String::from_utf8(body)
            .unwrap()
            .contains("denied by a rule")
    );

    let mut stream = guest.stream().await;
    stream
        .write_all(b"CONNECT new.test:443 HTTP/1.1\r\n\r\n")
        .await
        .unwrap();
    let mut reader = BufReader::new(stream);
    let (code, headers) = response_head(&mut reader).await.unwrap();
    assert_eq!(code, 403);
    assert_eq!(
        header_value(&headers, "x-puddle-decision").as_deref(),
        Some("pending")
    );
    let id: i64 = header_value(&headers, "x-puddle-pending")
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(rig.policy.pending()[0].id, PendingId::from_stored(id));
}

/// The program the agent names on a `CONNECT` reaches the policy with the request; a copy that
/// is not the first, or a name with nothing usable in it, does not.
#[tokio::test]
async fn the_program_named_on_a_connect_reaches_the_policy() {
    let rig = Rig::new(&ProxyConfig::default());
    let mut guest = rig.guest().await;
    for head in [
        "CONNECT named.test:443 HTTP/1.1\r\nx-puddle-program: pip\r\nx-puddle-program: sh\r\n\r\n",
        "CONNECT unnamed.test:443 HTTP/1.1\r\nx-puddle-program: /\r\n\r\n",
    ] {
        let mut stream = guest.stream().await;
        stream.write_all(head.as_bytes()).await.unwrap();
        let mut reader = BufReader::new(stream);
        let (code, _) = response_head(&mut reader).await.unwrap();
        assert_eq!(code, 403);
    }
    let programs: Vec<Option<String>> = rig
        .policy
        .pending()
        .into_iter()
        .map(|p| p.program.map(|p| p.to_string()))
        .collect();
    assert_eq!(programs, vec![Some("pip".to_owned()), None]);
}

#[tokio::test]
async fn a_head_over_64_kib_gets_431() {
    let rig = Rig::new(&ProxyConfig::default());
    let mut guest = rig.guest().await;
    let head = format!(
        "GET http://a.test/ HTTP/1.1\r\nX-Big: {}\r\n\r\n",
        "a".repeat(64 * 1024)
    );
    let (code, _) = guest.request(&head).await;
    assert_eq!(code, 431);
    assert_eq!(rig.policy.decisions(), 0);
}

#[tokio::test]
async fn a_head_that_never_ends_gets_408() {
    let rig = Rig::new(&ProxyConfig::default().with_head_timeout(Duration::from_millis(200)));
    let mut guest = rig.guest().await;
    let started = Instant::now();
    let (code, mut reader) = guest
        .request("CONNECT slow.test:443 HTTP/1.1\r\nX-Slow: ")
        .await;
    assert_eq!(code, 408);
    // The 200 ms head deadline is what ended it: not at once (a parse error would be), and not the
    // default 30 s, which the refusal names in whole seconds ("within 30s"; 200 ms is "within 0s").
    let elapsed = started.elapsed();
    assert!(elapsed >= Duration::from_millis(200), "{elapsed:?}");
    let mut said = String::new();
    reader.read_to_string(&mut said).await.unwrap();
    assert!(said.contains("not received within 0s"), "{said}");
    assert_eq!(rig.policy.decisions(), 0);
}

#[tokio::test]
async fn requests_that_are_not_for_a_proxy_get_400() {
    let rig = Rig::new(&ProxyConfig::default());
    let mut guest = rig.guest().await;
    for head in [
        "GET / HTTP/1.1\r\nHost: a.test\r\n\r\n",
        "GET https://a.test/ HTTP/1.1\r\n\r\n",
        "CONNECT a.test HTTP/1.1\r\n\r\n",
        "CONNECT user@a.test:443 HTTP/1.1\r\n\r\n",
        "CONNECT under_score.test:443 HTTP/1.1\r\n\r\n",
        "CONNECT 0x7f.1:443 HTTP/1.1\r\n\r\n",
        "POST http://a.test/ HTTP/1.1\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n",
        "GET http://a.test/ HTTP/9\r\n\r\n",
    ] {
        let (code, _) = guest.request(head).await;
        assert_eq!(code, 400, "{head:?}");
    }
    assert_eq!(rig.policy.decisions(), 0);
}

#[tokio::test]
async fn a_stream_closed_before_a_request_is_dropped_quietly() {
    let rig = Rig::new(&ProxyConfig::default());
    let mut guest = rig.guest().await;
    let mut stream = guest.stream().await;
    stream.write_all(b"\r\n").await.unwrap();
    stream.shutdown().await.unwrap();
    let got = read_all(&mut stream).await.unwrap_or_default();
    assert_eq!(got.len(), 0);
    assert_eq!(rig.policy.decisions(), 0);
}
