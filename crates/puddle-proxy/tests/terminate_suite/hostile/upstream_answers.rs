// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

#[tokio::test]
async fn hostile_hg19_an_upstream_certificate_that_is_not_accepted_is_a_502_and_nothing_is_sent() {
    let pki = Pki::new();
    let cases = [
        (Flaw::Expired, "expired"),
        (Flaw::NotYetValid, "notvalidyet"),
        (Flaw::UnknownRoot, "unknownissuer"),
        (Flaw::WrongName, "notvalidforname"),
        (Flaw::SelfSigned, "unknownissuer"),
    ];
    for (flaw, reason) in cases {
        let server = FakeServer::tls(
            pki.server_config("bound.test", flaw),
            Arc::new(|_| Reply::ok("never")),
        )
        .await;
        let injector = TestInjector::always();
        let rig = RigBuilder::new(&pki)
            .name("bound.test", server.addr)
            .injector(injector.clone())
            .build();
        let mut guest = rig.guest();
        let mut client = guest.tls("bound.test:443", None).await.unwrap();
        client
            .send(b"GET /x HTTP/1.1\r\nHost: bound.test\r\nAuthorization: Bearer guest-secret\r\n\r\n")
            .await;
        let r = client.response("GET").await;
        assert_eq!(r.status, 502, "{reason}");
        let text = r.text();
        assert!(
            text.contains("certificate of bound.test was not accepted"),
            "{text}"
        );
        assert!(text.contains("nothing was sent"), "{text}");
        // rustls spells a reason as its variant name or as a sentence; the platform verifier on
        // Windows gives its own wording, so the reason is only checked where WebPKI verifies.
        #[cfg(not(windows))]
        assert!(
            text.to_ascii_lowercase()
                .replace([' ', '_'], "")
                .contains(reason),
            "{reason}: {text}"
        );
        assert_eq!(r.header("x-puddle-blocked-by"), Some("upstream-tls"));
        assert_eq!(
            server.handshakes.load(std::sync::atomic::Ordering::SeqCst),
            0
        );
        assert!(server.recorded().is_empty(), "{reason}");
        assert_eq!(
            injector.calls(),
            0,
            "the injector is asked only after verification"
        );
        assert!(!text.contains(CANARY) && !text.contains("guest-secret"));
        assert!(client.closed().await);
    }
    assert!(!captured_logs().contains(CANARY));
}

#[tokio::test]
async fn hostile_hg19_a_root_the_host_does_not_trust_is_not_trusted_because_the_guest_does() {
    // The workspace CA vouches for bound.test to the guest; it must not count for the upstream.
    let pki = Pki::new();
    let server = FakeServer::tls(
        pki.server_config("bound.test", Flaw::UnknownRoot),
        Arc::new(|_| Reply::ok("never")),
    )
    .await;
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .build();
    let mut guest = rig.guest();
    let mut client = guest.tls("bound.test:443", None).await.unwrap();
    assert_eq!(client.get("bound.test", "/x").await.status, 502);
    assert!(server.recorded().is_empty());
}

// The guest's clock ---------------------------------------------------------------------------

#[tokio::test]
async fn hostile_hg28_the_upstream_check_uses_the_hosts_clock_alone() {
    let pki = Pki::new();
    let server = upstream(&pki, ok_handler()).await;
    // A verifier whose clock is the host's: accepted.
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .build();
    let mut guest = rig.guest();
    assert_eq!(
        guest
            .tls("bound.test:443", None)
            .await
            .unwrap()
            .get("bound.test", "/")
            .await
            .status,
        200
    );
    // The same server with the verification clock moved to 2040 or 2010: the certificate
    // (valid 2020 to 2090) is fine at 2040 and not yet valid at 2010. Whatever the guest's
    // clock says changes nothing, because nothing from the guest reaches this check.
    for (year_secs, ok) in [(2_200_000_000_u64, true), (1_262_304_000, false)] {
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(year_secs);
        let tls = puddle_upstream::TlsClient::with_clock([pki.root.clone()], at).unwrap();
        let rig = RigBuilder::new(&pki)
            .name("bound.test", server.addr)
            .tls(tls)
            .build();
        let mut guest = rig.guest();
        let mut client = guest.tls("bound.test:443", None).await.unwrap();
        let status = client.get("bound.test", "/").await.status;
        assert_eq!(status == 200, ok, "clock at {year_secs}");
    }
}

// A hostile bound upstream -------------------------------------------------------------------------

#[tokio::test]
async fn hostile_hg29_a_huge_response_head_is_a_502_and_other_connections_are_fine() {
    let pki = Pki::new();
    let server = upstream(
        &pki,
        Arc::new(|r| match r.target.as_str() {
            "/medium" => Reply::raw(format!(
                "HTTP/1.1 200 OK\r\nX-Big: {}\r\nContent-Length: 4\r\n\r\nfine",
                "a".repeat(20 * 1024)
            )),
            "/huge" => Reply::raw(format!(
                "HTTP/1.1 200 OK\r\nX-Big: {}\r\nContent-Length: 0\r\n\r\n",
                "a".repeat(70 * 1024)
            )),
            "/many" => {
                let mut head = String::from("HTTP/1.1 200 OK\r\n");
                for i in 0..400 {
                    let _ = write!(head, "X-{i}: v\r\n");
                }
                head.push_str("Content-Length: 0\r\n\r\n");
                Reply::raw(head)
            }
            _ => Reply::ok("fine"),
        }),
    )
    .await;
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .build();
    let mut guest = rig.guest();
    let mut healthy = guest.tls("bound.test:443", None).await.unwrap();
    let mut medium = guest.tls("bound.test:443", None).await.unwrap();
    assert_eq!(medium.get("bound.test", "/medium").await.text(), "fine");
    for path in ["/huge", "/many"] {
        let mut hostile = guest.tls("bound.test:443", None).await.unwrap();
        assert_eq!(hostile.get("bound.test", path).await.status, 502, "{path}");
        assert_eq!(healthy.get("bound.test", "/ok").await.text(), "fine");
    }
}

#[tokio::test]
async fn hostile_hg29_a_slow_upstream_hits_its_limits_without_slowing_anyone_else() {
    let pki = Pki::new();
    let server = upstream(
        &pki,
        Arc::new(|r| match r.target.as_str() {
            "/silent" => Reply::ok("late").after(Duration::from_secs(30)),
            "/drip" => Reply::ok("dripping").trickling(Duration::from_millis(300)),
            "/stall" => Reply::raw("HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\nabc")
                .after(Duration::ZERO),
            _ => Reply::ok("fine"),
        }),
    )
    .await;
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .config(&quick())
        .build();
    let mut guest = rig.guest();
    let mut silent = guest.tls("bound.test:443", None).await.unwrap();
    let mut stalled = guest.tls("bound.test:443", None).await.unwrap();
    silent
        .send(b"GET /silent HTTP/1.1\r\nHost: bound.test\r\n\r\n")
        .await;
    stalled
        .send(b"GET /stall HTTP/1.1\r\nHost: bound.test\r\n\r\n")
        .await;
    // While they wait, an ordinary connection is served at once.
    let started = std::time::Instant::now();
    let mut healthy = guest.tls("bound.test:443", None).await.unwrap();
    assert_eq!(healthy.get("bound.test", "/ok").await.text(), "fine");
    // flake-ok: the bar is pinned to the 600 ms limits of `quick()`: a connection queued behind the
    // silent one would be served only after its 504 at 600 ms. 25 ms measured under 16 busy loops
    // on 4 cores (20x under the bar).
    assert!(started.elapsed() < Duration::from_millis(500));
    // The silent upstream: 504 once the head limit passes.
    assert_eq!(silent.response("GET").await.status, 504);
    // The stalled one: the body is cut off, not completed, and the connection is dropped.
    let r = stalled.try_response("GET").await;
    assert!(
        r.is_none(),
        "a truncated Content-Length response is not delivered as complete"
    );
    // A dripping head hits the head limit too.
    let mut drip = guest.tls("bound.test:443", None).await.unwrap();
    drip.send(b"GET /drip HTTP/1.1\r\nHost: bound.test\r\n\r\n")
        .await;
    assert_eq!(drip.response("GET").await.status, 504);
}

#[tokio::test]
async fn hostile_hg29_extra_bytes_from_the_upstream_are_never_taken_for_the_next_response() {
    let pki = Pki::new();
    let server = upstream(
        &pki,
        Arc::new(|r| match r.target.as_str() {
            "/split" => Reply::raw(
                "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nfirstHTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nforged",
            ),
            _ => Reply::ok("genuine"),
        }),
    )
    .await;
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .build();
    let mut guest = rig.guest();
    let mut client = guest.tls("bound.test:443", None).await.unwrap();
    assert_eq!(client.get("bound.test", "/split").await.text(), "first");
    assert_eq!(client.get("bound.test", "/next").await.text(), "genuine");
}

#[tokio::test]
async fn hostile_hg29_responses_with_broken_framing_are_a_502() {
    let pki = Pki::new();
    let server = upstream(
        &pki,
        Arc::new(|r| match r.target.as_str() {
            "/fold" => {
                Reply::raw("HTTP/1.1 200 OK\r\nX-A: b\r\n c: d\r\nContent-Length: 0\r\n\r\n")
                    .closing()
            }
            "/garbage" => Reply::raw("not http at all\r\n\r\n").closing(),
            _ => Reply::ok("fine"),
        }),
    )
    .await;
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .build();
    for path in ["/fold", "/garbage"] {
        let mut guest = rig.guest();
        let mut client = guest.tls("bound.test:443", None).await.unwrap();
        let status = client.get("bound.test", path).await.status;
        assert_eq!(status, 502, "{path}");
    }
}

#[tokio::test]
async fn a_response_that_is_not_http_is_a_502_that_says_what_the_upstream_got_wrong() {
    let pki = Pki::new();
    let server = upstream(
        &pki,
        Arc::new(|_| Reply::raw("not http at all\r\n\r\n").closing()),
    )
    .await;
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .build();
    let mut guest = rig.guest();
    let mut client = guest.tls("bound.test:443", None).await.unwrap();
    let got = client.get("bound.test", "/garbage").await;
    assert_eq!(got.status, 502);
    assert_eq!(
        got.text(),
        "puddle: the request to bound.test failed: invalid HTTP version parsed\n"
    );
}

// No secret in any log ----------------------------------------------------------------------------------

#[tokio::test]
async fn no_secret_reaches_a_log_or_the_guest() {
    let pki = Pki::new();
    let server = upstream(&pki, ok_handler()).await;
    let bad = FakeServer::tls(
        pki.server_config("bound.test", Flaw::WrongName),
        ok_handler(),
    )
    .await;
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .build();
    let mut guest = rig.guest();
    let mut client = guest.tls("bound.test:443", None).await.unwrap();
    client
        .send(b"GET /x?token=query-secret HTTP/1.1\r\nHost: bound.test\r\nAuthorization: Bearer header-secret\r\n\r\n")
        .await;
    let r = client.response("GET").await;
    assert_eq!(r.status, 200);
    let guest_saw = format!("{r:?}");
    assert!(!guest_saw.contains(CANARY));
    client.close().await;
    // And on failures.
    let failing = RigBuilder::new(&pki).name("bound.test", bad.addr).build();
    let mut guest = failing.guest();
    let mut client = guest.tls("bound.test:443", None).await.unwrap();
    client
        .send(b"GET /x HTTP/1.1\r\nHost: bound.test\r\nAuthorization: Bearer header-secret\r\n\r\n")
        .await;
    assert_eq!(client.response("GET").await.status, 502);
    // The audit records hold no secret either.
    let audit = format!("{:?}", failing.events(1).await);
    assert!(!audit.contains(CANARY) && !audit.contains("header-secret"));
    let logs = captured_logs();
    assert!(!logs.is_empty(), "the capture works");
    for (which, secret) in [CANARY, "header-secret", "query-secret", "guest-secret"]
        .into_iter()
        .enumerate()
    {
        fixture::assert_absent(
            &format!("the captured logs (secret {which})"),
            &logs,
            secret,
        );
    }
}
