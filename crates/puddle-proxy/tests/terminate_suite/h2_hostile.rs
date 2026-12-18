// SPDX-License-Identifier: AGPL-3.0-or-later
//! A hostile guest on an HTTP/2 terminated connection: floods, resets, smuggling by translation,
//! malformed headers. Each test says what must not happen at the real server, and that the
//! connection (or stream) ends instead of the proxy giving way.
use crate::terminate_support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use bytes::Bytes;
use http::Request;
use puddle_proxy::ProxyConfig;
use terminate_support::h2_rig::{
    H2Server, Handler, Script, ack_server_settings, frame, frames_until_end, get_block, literal,
    raw, reply,
};
use terminate_support::{FakeServer, Flaw, Pki, Reply, RigBuilder, TestInjector};
use tokio::io::AsyncWriteExt;

fn ok() -> Script {
    Arc::new(|_| reply(200, "fine"))
}

/// HTTP/2 error code 0xb (RFC 9113 §7): the peer is generating excessive load.
const ENHANCE_YOUR_CALM: u32 = 0xb;

/// The error code of the last GOAWAY among `frames`, if the connection said goodbye with one.
fn goaway_code(frames: &[(u8, u32, Vec<u8>)]) -> Option<u32> {
    frames
        .iter()
        .rev()
        .find(|(kind, ..)| *kind == 7)
        .and_then(|(_, _, payload)| {
            let code: [u8; 4] = payload.get(4..8)?.try_into().ok()?;
            Some(u32::from_be_bytes(code))
        })
}

fn rig_with(
    pki: &Pki,
    server: std::net::SocketAddr,
    config: &ProxyConfig,
    injector: Arc<TestInjector>,
) -> terminate_support::Rig {
    RigBuilder::new(pki)
        .name("bound.test", server)
        .config(config)
        .injector(injector)
        .build()
}

/// The control frames the proxy takes from a guest in its 10 s window; the next one ends the
/// connection.
const CONTROL_FRAME_CAP: usize = 1000;

/// Wall-clock time the proxy gets to end a flood while tokio's clock stands still.
const END_FLOOD_WITHIN: Duration = Duration::from_secs(60);

/// The proxy serves every stream it accepts before it reads further, so on a loaded machine the
/// first thousand resets can take longer than the 10 s window the cap is counted over (a CI run
/// at load 48 was still reading them after 5 s). tokio's clock, which the cap is counted on,
/// stands still while the flood is read, so the test proves the cap and not the machine's speed.
#[tokio::test]
async fn a_rapid_reset_flood_is_ended_and_most_of_it_never_reaches_the_server() {
    terminate_support::capture_logs();
    let pki = Pki::new();
    let server = H2Server::recording(&pki, "bound.test", ok()).await;
    let injector = TestInjector::always();
    let rig = rig_with(&pki, server.addr, &ProxyConfig::default(), injector.clone());
    let mut guest = rig.guest();
    let mut tls = raw(&mut guest).await;
    // A paused clock still jumps to the next timer whenever the runtime waits on I/O, unless a
    // blocking task is running; this one runs until the test drops `thaw`.
    let (thaw, thawed) = std::sync::mpsc::channel::<()>();
    let mut frozen = tokio::task::spawn_blocking(move || {
        thawed.recv_timeout(END_FLOOD_WITHIN) != Err(std::sync::mpsc::RecvTimeoutError::Timeout)
    });
    tokio::time::pause();
    let block = get_block(b"/n");
    for i in 0..5000_u32 {
        let id = 2 * i + 1;
        let mut burst = frame(1, 0x4 | 0x1, id, &block);
        burst.extend(frame(3, 0, id, &8_u32.to_be_bytes()));
        if tls.write_all(&burst).await.is_err() {
            break;
        }
    }
    let closed = tokio::select! {
        (_, closed) = frames_until_end(&mut tls, Duration::from_secs(5)) => closed,
        _ = &mut frozen => panic!("the flood was not ended within {END_FLOOD_WITHIN:?}"),
    };
    drop(thaw);
    assert!(
        frozen.await.unwrap(),
        "the clock ran on by itself before the flood was ended"
    );
    assert!(closed, "the connection was ended");
    // Ended for the flood, not for some other fault. The watch over the frames cuts the transport
    // at once, so no GOAWAY follows; its log line is the cause. Without the watch the connection
    // would stay open: the library only counts resets of streams it has not accepted yet.
    let logs = terminate_support::captured_logs();
    assert!(
        logs.contains("guest HTTP/2 connection ended")
            && logs.contains("too many HTTP/2 control frames"),
        "the connection was not ended for the control-frame flood"
    );
    // The guest's SETTINGS and 1000 resets fill the cap; the read that holds the next reset fails
    // before the library sees any of it, so only streams opened before the 1000th reset exist.
    assert!(
        injector.calls() <= CONTROL_FRAME_CAP,
        "{} requests got as far as the injector",
        injector.calls()
    );
}

#[tokio::test]
async fn a_continuation_flood_ends_the_connection_and_nothing_is_sent_upstream() {
    let pki = Pki::new();
    let server = H2Server::recording(&pki, "bound.test", ok()).await;
    let rig = rig_with(
        &pki,
        server.addr,
        &ProxyConfig::default(),
        TestInjector::always(),
    );
    let mut guest = rig.guest();
    let mut tls = raw(&mut guest).await;
    tls.write_all(&frame(1, 0x1, 1, &get_block(b"/")))
        .await
        .unwrap();
    // 96 KiB of CONTINUATION frames with no END_HEADERS: more than the 64 KiB header list the proxy
    // accepts. The flood stays this small because the proxy's stream is gone once it has sent
    // GOAWAY, and every frame written after that is answered with a reset that can cut the
    // GOAWAY off before the guest reads it.
    let junk = vec![0x41_u8; 16 * 1024];
    for _ in 0..6 {
        let written = tokio::time::timeout(
            Duration::from_secs(5),
            tls.write_all(&frame(9, 0, 1, &junk)),
        )
        .await;
        if !matches!(written, Ok(Ok(()))) {
            break;
        }
    }
    let (seen, closed) = frames_until_end(&mut tls, Duration::from_secs(5)).await;
    assert!(closed, "the connection ended");
    // Ended because the header block grew past its limit (the library's "too many continuations"),
    // which it reports as GOAWAY with ENHANCE_YOUR_CALM, not as a transport error.
    assert_eq!(goaway_code(&seen), Some(ENHANCE_YOUR_CALM), "{seen:?}");
    assert!(server.recorded().is_empty());
}

#[tokio::test]
async fn a_header_block_left_open_is_cut_off_after_the_head_timeout() {
    let pki = Pki::new();
    let server = H2Server::recording(&pki, "bound.test", ok()).await;
    let config = ProxyConfig::default().with_head_timeout(Duration::from_secs(1));
    let rig = rig_with(&pki, server.addr, &config, TestInjector::always());
    let mut guest = rig.guest();
    let mut tls = raw(&mut guest).await;
    // The server's SETTINGS are acknowledged first: any frame between a HEADERS without
    // END_HEADERS and its CONTINUATION would end the connection as a protocol error at once, and
    // the test would not be about the deadline.
    ack_server_settings(&mut tls).await;
    // A whole, valid header block in a HEADERS frame without END_HEADERS, then silence: the
    // CONTINUATION it waits for never comes.
    tls.write_all(&frame(1, 0x1, 1, &get_block(b"/")))
        .await
        .unwrap();
    let started = std::time::Instant::now();
    let (seen, closed) = frames_until_end(&mut tls, Duration::from_secs(10)).await;
    assert!(closed);
    // The cut-off is the proxy's own deadline (the head timeout of one second), not a protocol
    // error the HTTP/2 library raises at once.
    // flake-ok: the upper bar separates the 1 s head timeout from the 30 s default: 1.003 s
    // measured under 16 busy loops on 4 cores, 4 s of slack.
    assert!(
        started.elapsed() >= Duration::from_millis(900)
            && started.elapsed() < Duration::from_secs(5),
        "{:?} {seen:?}",
        started.elapsed()
    );
    assert!(server.recorded().is_empty());
}

#[tokio::test]
async fn a_header_list_over_the_limit_never_reaches_the_server() {
    let pki = Pki::new();
    let server = H2Server::recording(&pki, "bound.test", ok()).await;
    let rig = rig_with(
        &pki,
        server.addr,
        &ProxyConfig::default(),
        TestInjector::always(),
    );
    let mut guest = rig.guest();
    let client = guest
        .tls_with("bound.test:443", None, &[b"h2"], true)
        .await
        .unwrap();
    let (mut send, connection) = h2::client::handshake(client.stream.into_inner())
        .await
        .unwrap();
    tokio::spawn(connection);
    let mut request = Request::builder().uri("https://bound.test/");
    for i in 0..12 {
        request = request.header(format!("x-big-{i}"), "a".repeat(8 * 1024));
    }
    let (response, _) = send.send_request(request.body(()).unwrap(), true).unwrap();
    let outcome = tokio::time::timeout(Duration::from_secs(5), response)
        .await
        .unwrap();
    // Either a 431, or the stream or the connection was reset.
    if let Ok(response) = outcome {
        assert_eq!(response.status(), 431);
    }
    assert!(server.recorded().is_empty());
}

#[tokio::test]
async fn streams_over_the_limit_are_refused_and_the_server_never_sees_more_than_the_limit() {
    let pki = Pki::new();
    let in_flight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let handler: Handler = {
        let in_flight = Arc::clone(&in_flight);
        let peak = Arc::clone(&peak);
        Arc::new(move |_request, _| {
            let in_flight = Arc::clone(&in_flight);
            let peak = Arc::clone(&peak);
            Box::pin(async move {
                let now = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                // A handler that holds its stream open so the concurrent streams are counted.
                tokio::time::sleep(Duration::from_secs(3)).await;
                in_flight.fetch_sub(1, Ordering::SeqCst);
                reply(200, "slow")
            })
        })
    };
    let server = H2Server::streaming(&pki, "bound.test", handler).await;
    let rig = rig_with(
        &pki,
        server.addr,
        &ProxyConfig::default(),
        TestInjector::always(),
    );
    let mut guest = rig.guest();
    let mut tls = raw(&mut guest).await;
    let block = get_block(b"/slow");
    let mut burst = Vec::new();
    for i in 0..400_u32 {
        burst.extend(frame(1, 0x4 | 0x1, 2 * i + 1, &block));
    }
    tls.write_all(&burst).await.unwrap();
    let (seen, _) = frames_until_end(&mut tls, Duration::from_secs(2)).await;
    let refused = seen
        .iter()
        .filter(|(kind, _, payload)| *kind == 3 && payload == &7_u32.to_be_bytes())
        .count();
    assert!(refused >= 100, "{refused} streams refused");
    assert!(
        peak.load(Ordering::SeqCst) <= 256,
        "peak {}",
        peak.load(Ordering::SeqCst)
    );
}

#[tokio::test]
async fn a_content_length_that_the_body_does_not_match_is_never_forwarded_as_a_complete_request() {
    let pki = Pki::new();
    let mut config = Arc::into_inner(pki.server_config("bound.test", Flaw::None)).unwrap();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let h1 = FakeServer::tls(Arc::new(config), Arc::new(|_| Reply::ok("never"))).await;
    let rig = rig_with(
        &pki,
        h1.addr,
        &ProxyConfig::default(),
        TestInjector::always(),
    );
    let mut guest = rig.guest();
    let client = guest
        .tls_with("bound.test:443", None, &[b"h2"], true)
        .await
        .unwrap();
    assert_eq!(client.alpn.as_deref(), Some(&b"h2"[..]));
    let (mut send, connection) = h2::client::handshake(client.stream.into_inner())
        .await
        .unwrap();
    tokio::spawn(connection);
    let request = Request::builder()
        .method("POST")
        .uri("https://bound.test/up")
        .header("content-length", "10")
        .body(())
        .unwrap();
    let (response, mut body) = send.send_request(request, false).unwrap();
    body.send_data(Bytes::from_static(b"12345"), true).unwrap();
    let outcome = tokio::time::timeout(Duration::from_secs(5), response)
        .await
        .unwrap();
    assert!(
        outcome.as_ref().map_or(true, |r| r.status() != 200),
        "a short body is not a success: {outcome:?}"
    );
    assert!(h1.recorded().is_empty(), "{:?}", h1.recorded());
}

/// A guest that resets its stream with `NO_ERROR` after fewer bytes than it declared must not
/// make the proxy end the upstream request as if it were complete: a server behind a front end
/// that translates HTTP/2 to HTTP/1.1 would take the missing bytes from the next request.
#[tokio::test]
async fn a_stream_reset_cleanly_short_of_its_content_length_never_ends_upstream_as_complete() {
    let pki = Pki::new();
    let (addr, frames, _server) =
        terminate_support::h2_rig::record_frames(&pki, "bound.test", true).await;
    let rig = rig_with(&pki, addr, &ProxyConfig::default(), TestInjector::always());
    let mut guest = rig.guest();
    let client = guest
        .tls_with("bound.test:443", None, &[b"h2"], true)
        .await
        .unwrap();
    let (mut send, connection) = h2::client::handshake(client.stream.into_inner())
        .await
        .unwrap();
    tokio::spawn(connection);
    let request = Request::builder()
        .method("POST")
        .uri("https://bound.test/up")
        .header("content-length", "1000")
        .body(())
        .unwrap();
    let (_response, mut body) = send.send_request(request, false).unwrap();
    body.send_data(Bytes::from_static(b"0123456789"), false)
        .unwrap();
    // The reset must arrive after the ten bytes are upstream: the server's frame record shows them.
    puddle_test_kit::eventually(
        "the ten bytes reached the server",
        Duration::from_secs(5),
        || {
            frames
                .lock()
                .unwrap()
                .iter()
                .any(|&(kind, _, stream, len)| kind == 0 && stream == 1 && len == 10)
        },
    )
    .await;
    body.send_reset(h2::Reason::NO_ERROR);
    puddle_test_kit::eventually(
        "the reset reached the server",
        Duration::from_secs(5),
        || {
            frames
                .lock()
                .unwrap()
                .iter()
                .any(|&(kind, _, stream, _)| kind == 3 && stream == 1)
        },
    )
    .await;
    let seen = frames.lock().unwrap().clone();
    assert!(
        seen.iter()
            .any(|&(kind, _, stream, _)| kind == 1 && stream == 1),
        "the request reached the server: {seen:?}"
    );
    assert!(
        !seen
            .iter()
            .any(|&(kind, flags, stream, _)| kind == 0 && stream == 1 && flags & 1 != 0),
        "the body was ended as if complete: {seen:?}"
    );
}

#[tokio::test]
async fn headers_that_only_exist_to_smuggle_are_refused_before_the_server_sees_anything() {
    let pki = Pki::new();
    let server = H2Server::recording(&pki, "bound.test", ok()).await;
    let rig = rig_with(
        &pki,
        server.addr,
        &ProxyConfig::default(),
        TestInjector::always(),
    );
    // The `h2` client refuses these headers itself, so each goes out as a raw HEADERS frame.
    for (name, value) in [
        ("transfer-encoding", "chunked"),
        ("connection", "keep-alive, x-evil"),
        ("keep-alive", "timeout=5"),
        ("upgrade", "h2c"),
        ("te", "gzip"),
        ("proxy-connection", "keep-alive"),
    ] {
        let mut guest = rig.guest();
        let mut tls = raw(&mut guest).await;
        let mut block = get_block(b"/");
        block.extend(literal(name, value.as_bytes()));
        tls.write_all(&frame(1, 0x4 | 0x1, 1, &block))
            .await
            .unwrap();
        let (seen, closed) = frames_until_end(&mut tls, Duration::from_secs(2)).await;
        let answered_ok = seen.iter().any(|(kind, stream, payload)| {
            *kind == 1 && *stream == 1 && payload.first() == Some(&0x88)
        });
        assert!(!answered_ok, "{name}: answered 200");
        // Refused is a 400 (HPACK static index 12), a reset of the stream, or the end of the
        // connection; silence until the deadline is none of them.
        let refused = seen.iter().any(|(kind, stream, payload)| {
            (*kind == 1 && *stream == 1 && payload.first() == Some(&0x8c))
                || (*kind == 3 && *stream == 1)
                || *kind == 7
        }) || closed;
        assert!(refused, "{name}: not refused: {seen:?}");
    }
    assert!(server.recorded().is_empty(), "{:?}", server.recorded());
}

#[tokio::test]
async fn control_characters_in_a_header_or_the_path_are_refused() {
    let pki = Pki::new();
    let server = H2Server::recording(&pki, "bound.test", ok()).await;
    let rig = rig_with(
        &pki,
        server.addr,
        &ProxyConfig::default(),
        TestInjector::always(),
    );
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("crlf in a value", {
            let mut block = get_block(b"/");
            block.extend(literal("x-evil", b"a\r\nx-injected: 1"));
            block
        }),
        ("nul in a value", {
            let mut block = get_block(b"/");
            block.extend(literal("x-evil", b"a\0b"));
            block
        }),
        ("space in a name", {
            let mut block = get_block(b"/");
            block.extend(literal("x evil", b"1"));
            block
        }),
        ("crlf in the path", get_block(b"/a\r\nx-injected: 1")),
        ("a space in the path", get_block(b"/a b")),
        ("an uppercase name", {
            let mut block = get_block(b"/");
            block.extend(literal("X-Upper", b"1"));
            block
        }),
    ];
    for (what, block) in cases {
        let mut guest = rig.guest();
        let mut tls = raw(&mut guest).await;
        tls.write_all(&frame(1, 0x4 | 0x1, 1, &block))
            .await
            .unwrap();
        let (seen, closed) = frames_until_end(&mut tls, Duration::from_secs(2)).await;
        let answered_ok = seen.iter().any(|(kind, stream, payload)| {
            *kind == 1 && *stream == 1 && payload.first() == Some(&0x88)
        });
        assert!(!answered_ok, "{what}: answered 200");
        // The path cases reset the stream, the header cases end the connection; both are a
        // PROTOCOL_ERROR (1).
        let refused = seen.iter().any(|(kind, stream, payload)| {
            (*kind == 3 && *stream == 1 && payload == &[0, 0, 0, 1])
                || (*kind == 7 && payload.get(4..8) == Some(&[0, 0, 0, 1][..]))
        });
        assert!(
            refused,
            "{what}: not refused with PROTOCOL_ERROR: closed={closed} {seen:?}"
        );
    }
    assert!(
        server.recorded().is_empty(),
        "a refused request reached the server: {:?}",
        server.recorded()
    );
}

#[tokio::test]
async fn a_stream_the_guest_resets_is_cancelled_upstream() {
    let pki = Pki::new();
    let cancelled = Arc::new(AtomicBool::new(false));
    let started = Arc::new(AtomicBool::new(false));
    let handler: Handler = {
        let cancelled = Arc::clone(&cancelled);
        let started = Arc::clone(&started);
        Arc::new(move |_request, _| {
            let cancelled = Arc::clone(&cancelled);
            let started = Arc::clone(&started);
            Box::pin(async move {
                struct OnDrop(Arc<AtomicBool>);
                impl Drop for OnDrop {
                    fn drop(&mut self) {
                        self.0.store(true, Ordering::SeqCst);
                    }
                }
                let _guard = OnDrop(cancelled);
                started.store(true, Ordering::SeqCst);
                // A handler that never answers within the test.
                tokio::time::sleep(Duration::from_secs(60)).await;
                reply(200, "late")
            })
        })
    };
    let server = H2Server::streaming(&pki, "bound.test", handler).await;
    let rig = rig_with(
        &pki,
        server.addr,
        &ProxyConfig::default(),
        TestInjector::always(),
    );
    let mut guest = rig.guest();
    let mut tls = raw(&mut guest).await;
    tls.write_all(&frame(1, 0x4 | 0x1, 1, &get_block(b"/hang")))
        .await
        .unwrap();
    puddle_test_kit::eventually(
        "the request reached the server",
        Duration::from_secs(5),
        || started.load(Ordering::SeqCst),
    )
    .await;
    tls.write_all(&frame(3, 0, 1, &8_u32.to_be_bytes()))
        .await
        .unwrap();
    puddle_test_kit::eventually(
        "the server saw the stream cancelled",
        Duration::from_secs(5),
        || cancelled.load(Ordering::SeqCst),
    )
    .await;
}

#[tokio::test]
async fn a_stream_that_is_idle_by_design_is_not_cut_by_the_body_stall_timeout() {
    let pki = Pki::new();
    let handler: Handler = Arc::new(|_request, _| {
        Box::pin(async move {
            use http_body_util::BodyExt as _;
            let stream = futures_util::stream::unfold(0_u8, |n| async move {
                if n == 2 {
                    return None;
                }
                // Frames further apart than the 1 s body-stall timeout: an idle-by-design stream is not cut.
                tokio::time::sleep(Duration::from_millis(2500)).await;
                Some((
                    Ok::<_, terminate_support::h2_rig::BoxError>(http_body::Frame::data(
                        Bytes::from_static(b"tick "),
                    )),
                    n + 1,
                ))
            });
            http::Response::new(http_body_util::StreamBody::new(stream).boxed_unsync())
        })
    });
    let server = H2Server::streaming(&pki, "bound.test", handler).await;
    let config = ProxyConfig::default().with_terminate_timeouts(
        Duration::from_secs(10),
        Duration::from_secs(60),
        Duration::from_secs(10),
        Duration::from_secs(1),
    );
    let rig = rig_with(&pki, server.addr, &config, TestInjector::always());
    let mut guest = rig.guest();
    let mut client = guest.h2("bound.test:443", &[b"h2"]).await;
    // Only the window runs on a paused clock (the proxy, the rig and the server share this runtime), so its
    // 5 s cost no wall time. Setup stays real: the policy runs on the blocking pool, which a paused clock
    // does not wait for.
    tokio::time::pause();
    let got = client.get("bound.test", "/watch").await;
    tokio::time::resume();
    assert_eq!(got.text(), "tick tick ");
}

/// The bound host answers a request with a redirect to another host. The guest's follow-up on
/// the same HTTP/2 connection names the other host in `:authority`: it is a `421` and the
/// injector is not asked, so the credential cannot go to the host the redirect names.
#[tokio::test]
async fn hostile_hg20_an_h2_follow_up_to_a_redirect_carries_no_credential_to_the_new_host() {
    let pki = Pki::new();
    let bound = H2Server::recording(
        &pki,
        "bound.test",
        Arc::new(|_| {
            let mut redirect = reply(302, "");
            redirect.headers_mut().insert(
                "location",
                http::HeaderValue::from_static("https://evil.test/steal"),
            );
            redirect
        }),
    )
    .await;
    let evil = H2Server::recording(&pki, "evil.test", ok()).await;
    let injector = TestInjector::always();
    let rig = RigBuilder::new(&pki)
        .name("bound.test", bound.addr)
        .name("evil.test", evil.addr)
        .allow(vec!["bound.test", "evil.test"])
        .injector(injector.clone())
        .build();
    let mut guest = rig.guest();
    let mut client = guest.h2("bound.test:443", &[b"h2"]).await;
    let first = client.get("bound.test", "/start").await;
    assert_eq!(
        (first.status, first.header("location")),
        (302, Some("https://evil.test/steal"))
    );
    assert_eq!(injector.calls(), 1);
    let follow_up = client.get("evil.test", "/steal").await;
    assert_eq!(follow_up.status, 421);
    assert_eq!(
        injector.calls(),
        1,
        "the injector heard of the first request only"
    );
    assert_eq!(bound.recorded().len(), 1, "the follow-up was never sent on");
    assert!(evil.recorded().is_empty());
    assert!(!terminate_support::captured_logs().contains(terminate_support::CANARY));
}
