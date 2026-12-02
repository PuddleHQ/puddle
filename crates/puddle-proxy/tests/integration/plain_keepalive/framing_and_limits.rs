// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

/// A second request whose framing two readers would read differently is refused with a `400`
/// before anything of it goes upstream, and the connection ends there.
#[tokio::test]
async fn hostile_hg16_ambiguous_framing_on_a_kept_connection_is_refused_before_it_goes_upstream() {
    let (web, seen) = keep_alive_server().await;
    let rig = rig(&ProxyConfig::default());
    let framings = [
        "Content-Length: 4\r\nTransfer-Encoding: chunked",
        "Content-Length: 4\r\nContent-Length: 5",
        "Transfer-Encoding: chunked, gzip",
        "Transfer-Encoding: xchunked",
        "Transfer-Encoding : chunked",
    ];
    for framing in framings {
        let mut guest = rig.guest().await;
        let mut reader = BufReader::new(guest.stream().await);
        let second = format!(
            "POST http://web.test:{}/smuggled HTTP/1.1\r\nHost: web.test\r\n{framing}\r\n\r\n0\r\n\r\n{}",
            web.port(),
            get("evil.test", web, "/hidden")
        );
        let both = format!("{}{second}", get("web.test", web, "/ok"));
        reader.get_mut().write_all(both.as_bytes()).await.unwrap();
        assert_eq!(answer(&mut reader, "GET").await.code, 200, "{framing}");
        let (code, _) = response_head(&mut reader).await.unwrap();
        assert_eq!(code, 400, "{framing}");
        ended(&mut reader).await;
    }
    assert_eq!(seen.lines(), vec!["GET /ok"; framings.len()]);
    assert_eq!(rig.policy.pending().len(), 0);
}

/// `Expect: 100-continue` on a request that has no body gets no interim `100`: the first thing the
/// guest reads is the final answer, and the connection stays usable.
#[tokio::test]
async fn an_expect_continue_request_without_a_body_gets_no_interim_100() {
    let (web, seen) = keep_alive_server().await;
    let rig = rig(&ProxyConfig::default());
    let mut guest = rig.guest().await;
    let mut reader = BufReader::new(guest.stream().await);
    let request = format!(
        "GET http://web.test:{}/nobody HTTP/1.1\r\nHost: web.test\r\nExpect: 100-continue\r\nContent-Length: 0\r\n\r\n",
        web.port()
    );
    reader
        .get_mut()
        .write_all(request.as_bytes())
        .await
        .unwrap();
    let got = answer(&mut reader, "GET").await;
    assert_eq!(
        (got.code, got.body.as_slice()),
        (200, &b"/nobody"[..]),
        "no interim 100 for a request without a body"
    );
    reader
        .get_mut()
        .write_all(get("web.test", web, "/after").as_bytes())
        .await
        .unwrap();
    assert_eq!(answer(&mut reader, "GET").await.body, b"/after");
    assert_eq!(seen.lines(), ["GET /nobody", "GET /after"]);
}

/// The next head may come in pieces: it is read whole across the reads and decided once.
#[tokio::test]
async fn a_head_split_across_reads_on_a_kept_connection_is_read_whole() {
    let (web, seen) = keep_alive_server().await;
    let rig = rig(&ProxyConfig::default());
    let mut guest = rig.guest().await;
    let mut reader = BufReader::new(guest.stream().await);
    reader
        .get_mut()
        .write_all(get("web.test", web, "/first").as_bytes())
        .await
        .unwrap();
    assert_eq!(answer(&mut reader, "GET").await.code, 200);
    let second = get("web.test", web, "/split");
    // flake-ok: paces the pieces so the proxy reads each one separately; nothing signals that a read happened.
    for piece in [&second[..2], &second[2..15], &second[15..40], &second[40..]] {
        reader.get_mut().write_all(piece.as_bytes()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    let got = answer(&mut reader, "GET").await;
    assert_eq!((got.code, got.body.as_slice()), (200, &b"/split"[..]));
    assert_eq!(seen.lines(), ["GET /first", "GET /split"]);
    assert_eq!(rig.policy.decisions(), 2);
}

/// A second head that stops halfway is cut off by the head timeout, as a first one is.
#[tokio::test]
async fn hostile_a_second_head_that_stalls_is_cut_off() {
    let (web, _) = keep_alive_server().await;
    let rig = rig(&ProxyConfig::default().with_head_timeout(Duration::from_millis(300)));
    let mut guest = rig.guest().await;
    let mut reader = BufReader::new(guest.stream().await);
    reader
        .get_mut()
        .write_all(get("web.test", web, "/first").as_bytes())
        .await
        .unwrap();
    assert_eq!(answer(&mut reader, "GET").await.code, 200);
    let started = Instant::now();
    reader
        .get_mut()
        .write_all(b"GET http://web.test/ HTTP/1.1\r\nX-Slow: ")
        .await
        .unwrap();
    let (code, _) = response_head(&mut reader).await.unwrap();
    assert_eq!(code, 408);
    assert!(started.elapsed() >= Duration::from_millis(300));
    ended(&mut reader).await;
    assert_eq!(rig.policy.decisions(), 1);
}

/// A kept connection the guest leaves idle is closed after the keep-alive time.
#[tokio::test]
async fn an_idle_kept_connection_is_closed_after_the_keepalive_time() {
    let (web, _) = keep_alive_server().await;
    let keepalive = Duration::from_millis(200);
    let config = ProxyConfig::default().with_terminate_timeouts(
        Duration::from_secs(10),
        keepalive,
        Duration::from_secs(300),
        Duration::from_secs(120),
    );
    let rig = rig(&config);
    let mut guest = rig.guest().await;
    let mut reader = BufReader::new(guest.stream().await);
    reader
        .get_mut()
        .write_all(get("web.test", web, "/only").as_bytes())
        .await
        .unwrap();
    assert_eq!(answer(&mut reader, "GET").await.code, 200);
    let started = Instant::now();
    assert_eq!(ended(&mut reader).await, b"");
    assert!(
        started.elapsed() >= keepalive / 2,
        "{:?}",
        started.elapsed()
    );
    assert_eq!(rig.events(1).await.len(), 1);
}

/// The last request a connection may carry gets `connection: close` on its answer, and the
/// connection ends there: a request sent after it is never read.
#[tokio::test]
async fn the_request_limit_ends_the_connection_with_the_last_answer() {
    let (web, seen) = keep_alive_server().await;
    let rig = rig(&ProxyConfig::default().with_max_requests_per_connection(2));
    let mut guest = rig.guest().await;
    let mut reader = BufReader::new(guest.stream().await);
    let three = [
        get("web.test", web, "/1"),
        get("web.test", web, "/2"),
        get("web.test", web, "/3"),
    ]
    .concat();
    reader.get_mut().write_all(three.as_bytes()).await.unwrap();
    let first = answer(&mut reader, "GET").await;
    assert!(!first.closes());
    let second = answer(&mut reader, "GET").await;
    assert_eq!(second.body, b"/2");
    assert!(
        second.closes(),
        "the last answer says the connection closes"
    );
    assert_eq!(ended(&mut reader).await, b"");
    assert_eq!(seen.lines(), ["GET /1", "GET /2"]);
    assert_eq!(rig.policy.decisions(), 2);
}

/// An HTTP/1.0 request, or one that asks to close, gets its answer and then the end of the
/// connection; `Expect: 100-continue` is answered by the proxy before the body is sent.
#[tokio::test]
async fn a_client_that_asks_to_close_or_to_continue_gets_what_it_asked_for() {
    let (web, seen) = keep_alive_server().await;
    let rig = rig(&ProxyConfig::default());
    let port = web.port();
    for request in [
        format!("GET http://web.test:{port}/old HTTP/1.0\r\n\r\n"),
        format!(
            "GET http://web.test:{port}/bye HTTP/1.1\r\nHost: web.test\r\nConnection: close\r\n\r\n"
        ),
    ] {
        let mut guest = rig.guest().await;
        let mut reader = BufReader::new(guest.stream().await);
        reader
            .get_mut()
            .write_all(request.as_bytes())
            .await
            .unwrap();
        let (code, headers) = response_head(&mut reader).await.unwrap();
        assert_eq!(code, 200, "{request}");
        assert_eq!(
            header_value(&headers, "connection").as_deref(),
            Some("close")
        );
        assert!(
            !ended(&mut reader).await.is_empty(),
            "the body came before the end"
        );
    }
    let mut guest = rig.guest().await;
    let mut reader = BufReader::new(guest.stream().await);
    let head = format!(
        "PUT http://web.test:{port}/up HTTP/1.1\r\nHost: web.test\r\nExpect: 100-continue\r\nContent-Length: 4\r\n\r\n"
    );
    reader.get_mut().write_all(head.as_bytes()).await.unwrap();
    assert_eq!(response_head(&mut reader).await.unwrap().0, 100);
    reader.get_mut().write_all(b"data").await.unwrap();
    assert_eq!(answer(&mut reader, "PUT").await.code, 200);
    assert_eq!(
        seen.requests().last().cloned(),
        Some(("PUT /up".to_owned(), b"data".to_vec()))
    );
}

/// A server that sends a second answer nobody asked for cannot have it taken for the answer to
/// the guest's next request: the upstream connection is not used again, and the next request
/// gets its own answer on a new one.
#[tokio::test]
async fn hostile_an_answer_the_server_sends_unasked_never_answers_the_next_request() {
    let (web, seen) = keep_alive_server().await;
    let rig = rig(&ProxyConfig::default());
    let mut guest = rig.guest().await;
    let mut reader = BufReader::new(guest.stream().await);
    for path in ["/extra", "/next"] {
        reader
            .get_mut()
            .write_all(get("web.test", web, path).as_bytes())
            .await
            .unwrap();
        let got = answer(&mut reader, "GET").await;
        assert_eq!((got.code, got.body.as_slice()), (200, path.as_bytes()));
    }
    assert_eq!(seen.accepts(), 2, "the poisoned connection was used again");
}

/// What the upstream does wrong reaches the guest as a refusal that says so, or as a cut-off
/// answer, and ends the connection: a server that closes without an answer is a `502`, one that
/// does not answer in time a `504`, and an answer shorter than its length ends without a clean
/// close.
#[tokio::test]
async fn an_upstream_that_fails_ends_the_connection_with_what_happened() {
    let (web, _) = keep_alive_server().await;
    let config = ProxyConfig::default().with_terminate_timeouts(
        Duration::from_secs(10),
        Duration::from_secs(60),
        Duration::from_millis(300),
        Duration::from_secs(120),
    );
    let rig = rig(&config);
    for (path, code) in [("/drop", 502), ("/silent", 504)] {
        let mut guest = rig.guest().await;
        let mut reader = BufReader::new(guest.stream().await);
        reader
            .get_mut()
            .write_all(get("web.test", web, path).as_bytes())
            .await
            .unwrap();
        let (got, _) = response_head(&mut reader).await.unwrap();
        assert_eq!(got, code, "{path}");
        ended(&mut reader).await;
    }
    let mut guest = rig.guest().await;
    let mut reader = BufReader::new(guest.stream().await);
    reader
        .get_mut()
        .write_all(get("web.test", web, "/short").as_bytes())
        .await
        .unwrap();
    let (code, headers) = response_head(&mut reader).await.unwrap();
    assert_eq!(code, 200);
    assert_eq!(
        header_value(&headers, "content-length").as_deref(),
        Some("10")
    );
    let mut body = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), reader.read_to_end(&mut body))
        .await
        .expect("the cut-off answer kept the connection open");
    assert!(body.len() < 10, "{body:?}");
    assert_eq!(rig.events(3).await.len(), 3);
}
