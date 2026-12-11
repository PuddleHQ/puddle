// SPDX-License-Identifier: AGPL-3.0-or-later
//! Stream-level protocol tests: control and kind handling, rate limits and timeouts.

use super::lookups::{bytes_before_stall, lookup};
use super::*;

#[tokio::test]
async fn a_second_control_stream_on_a_session_is_refused_while_the_first_is_open() {
    let mut h = start();
    let mut first = h.control_stream().await;
    send(&mut first, &AgentMessage::hello()).await;
    // Let the host register the first stream before the second arrives.
    send(&mut first, &AgentMessage::oom_kill(Some(1), None)).await;
    assert_eq!(h.next_event().await, Event::oom_kill(name(), 1, "unknown"));

    let mut second = h.control_stream().await;
    send(&mut second, &AgentMessage::oom_kill(Some(2), None)).await;
    let mut buf = [0u8; 1];
    // The host dropped the second stream without a shutdown: a reset, not data.
    assert!(second.read(&mut buf).await.is_err());

    send(&mut first, &AgentMessage::oom_kill(Some(3), None)).await;
    assert_eq!(h.next_event().await, Event::oom_kill(name(), 3, "unknown"));

    // After the first one closes, a new control stream is accepted (agent reconnect).
    first.shutdown().await.unwrap();
    drop(first);
    let mut third = h.control_stream().await;
    let mut accepted = false;
    for pid in 4..200 {
        if third
            .write_all(&AgentMessage::oom_kill(Some(pid), None).to_line().unwrap())
            .await
            .is_err()
        {
            third = h.control_stream().await;
            continue;
        }
        if let Ok(Some(Event::OomKill { pid: got, .. })) =
            tokio::time::timeout(Duration::from_millis(50), h.events.recv()).await
        {
            assert!(got >= 4);
            accepted = true;
            break;
        }
    }
    assert!(
        accepted,
        "a control stream after the first closed was refused"
    );
    h.close().await.unwrap();
}

#[tokio::test]
async fn a_control_stream_with_a_bad_preamble_is_dropped() {
    let mut h = start();
    let mut s = h.control.open_stream().await.unwrap();
    s.write_all(b"\0puddle-kontrol/1\n").await.unwrap();
    send(&mut s, &AgentMessage::oom_kill(Some(1), None)).await;
    let mut buf = [0u8; 1];
    assert!(s.read(&mut buf).await.is_err());
    // Closing joins the session, which drops its end of the channel: the channel then reads as closed, and an
    // event sent before shows first.
    let mut events = std::mem::replace(&mut h.events, mpsc::unbounded_channel().1);
    h.close().await.unwrap();
    closes_without_event(
        "an event for a stream with a bad preamble",
        Duration::from_millis(200),
        &mut events,
    )
    .await;
}

#[tokio::test]
async fn reserved_and_malformed_stream_kinds_are_closed() {
    let mut h = start();
    for preamble in [
        StreamKind::Connect.preamble(),
        b"\0puddle-ssh-agent/2\n",
        b"\0puddle-control/2\n",
        b"\0no newline in sixty-four bytes .................................................",
    ] {
        let mut s = h.control.open_stream().await.unwrap();
        s.write_all(preamble).await.unwrap();
        let mut buf = [0u8; 1];
        assert!(s.read(&mut buf).await.is_err(), "{preamble:?}");
    }
    h.close().await.unwrap();
}

#[tokio::test]
async fn an_over_long_control_line_ends_the_control_stream() {
    let mut h = start();
    let mut c = h.control_stream().await;
    c.write_all(&vec![b'x'; MAX_LINE + 1]).await.unwrap();
    let mut buf = [0u8; 1];
    assert!(c.read(&mut buf).await.is_err());
    h.close().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn control_messages_over_the_rate_limit_are_dropped() {
    let mut h = start_with(HostConfig {
        control_burst: 6,
        control_per_second: 1,
        ..HostConfig::default()
    });
    let mut c = h.control_stream().await;
    for pid in 0..50 {
        send(&mut c, &AgentMessage::oom_kill(Some(pid), None)).await;
    }
    c.shutdown().await.unwrap();
    let mut got = 0;
    while let Ok(Some(_)) = tokio::time::timeout(Duration::from_millis(300), h.events.recv()).await
    {
        got += 1;
    }
    assert_eq!(
        got, 5,
        "the burst less the hello, and nothing at the same instant"
    );
    h.close().await.unwrap();
}

#[tokio::test]
async fn reopening_the_control_stream_does_not_refill_the_rate_limit() {
    let mut h = start_with(HostConfig {
        control_burst: 6,
        control_per_second: 0,
        ..HostConfig::default()
    });
    let mut got = 0;
    for round in 0..3 {
        let mut c = h.control_stream().await;
        for pid in 0..10 {
            send(
                &mut c,
                &AgentMessage::oom_kill(Some(round * 10 + pid), None),
            )
            .await;
        }
        c.shutdown().await.unwrap();
        while let Ok(Some(_)) =
            tokio::time::timeout(Duration::from_millis(300), h.events.recv()).await
        {
            got += 1;
        }
    }
    assert_eq!(
        got, 5,
        "one burst per session, however often the stream reopens"
    );
    h.close().await.unwrap();
}

#[tokio::test]
async fn bad_streams_log_one_line_per_interval() {
    Logs::capture();
    let mut h = start_with(HostConfig {
        bad_stream_log_interval: Duration::from_secs(3600),
        ..HostConfig::default()
    });
    for _ in 0..20 {
        let mut s = h.control.open_stream().await.unwrap();
        s.write_all(b"\0garbage\n").await.unwrap();
        s.shutdown().await.unwrap();
    }
    // absence window: nothing signals that the host has handled every refused stream
    tokio::time::sleep(Duration::from_millis(500)).await;
    h.close().await.unwrap();
    let text = Logs::text();
    assert_eq!(
        text.matches("unreadable preamble").count() + text.matches("stream closed").count(),
        1,
        "{text}"
    );
}

#[tokio::test]
async fn drops_still_pending_when_the_control_stream_closes_are_logged() {
    Logs::capture();
    // No refill, so nothing gets through after the burst and no later message reports the count.
    let mut h = start_with(HostConfig {
        control_burst: 6,
        control_per_second: 0,
        ..HostConfig::default()
    });
    let mut c = h.control_stream().await;
    for pid in 0..50 {
        send(&mut c, &AgentMessage::oom_kill(Some(pid), None)).await;
    }
    c.shutdown().await.unwrap();
    while let Ok(Some(_)) = tokio::time::timeout(Duration::from_millis(300), h.events.recv()).await
    {
    }
    h.close().await.unwrap();
    let text = Logs::text();
    assert!(text.contains("dropped=45"), "{text}");
}

#[tokio::test]
async fn a_connection_that_is_not_yamux_is_refused() {
    let (mut guest, host) = tokio::io::duplex(64);
    let server = tokio::spawn(serve_session(
        host,
        name(),
        SessionId::next(),
        Arc::new(puddle_types::NullSink),
        Arc::new(Echo),
        HostConfig::default(),
    ));
    guest.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
    let err = server.await.unwrap().unwrap_err();
    assert!(matches!(err, SessionError::NotYamux(b'G')), "{err}");
    assert!(err.to_string().contains("0x47"));
}

#[tokio::test(start_paused = true)]
async fn a_silent_connection_times_out() {
    let serve = |host| {
        serve_session(
            host,
            name(),
            SessionId::next(),
            Arc::new(puddle_types::NullSink),
            Arc::new(Echo),
            HostConfig {
                first_byte_timeout: Duration::from_secs(1),
                ..HostConfig::default()
            },
        )
    };
    let (guest, host) = tokio::io::duplex(64);
    let result = serve(host).await;
    drop(guest);
    assert!(matches!(result, Err(SessionError::Timeout(_))));
    // A connection closed before any byte is a clean end.
    let (guest, host) = tokio::io::duplex(64);
    drop(guest);
    assert!(serve(host).await.is_ok());
}

#[tokio::test]
async fn a_failing_connection_is_an_io_error() {
    struct Broken;
    impl AsyncRead for Broken {
        fn poll_read(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            _buf: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()))
        }
    }
    impl AsyncWrite for Broken {
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            _buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()))
        }
        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }
    let result = serve_session(
        Broken,
        name(),
        SessionId::next(),
        Arc::new(puddle_types::NullSink),
        Arc::new(Echo),
        HostConfig::default(),
    )
    .await;
    assert!(matches!(result, Err(SessionError::Io(_))));
}

#[test]
fn rate_limit_refills_at_its_rate_up_to_the_burst() {
    let t0 = Instant::now();
    let mut limit = RateLimit::new(2, 4, t0);
    assert!(limit.allow(t0));
    assert!(limit.allow(t0));
    assert!(!limit.allow(t0));
    assert_eq!(limit.suppressed, 1);
    // A quarter second buys one message at 4/s.
    assert!(limit.allow(t0 + Duration::from_millis(250)));
    assert!(!limit.allow(t0 + Duration::from_millis(250)));
    // A long pause refills to the burst, not beyond.
    let later = t0 + Duration::from_secs(60);
    assert!(limit.allow(later));
    assert!(limit.allow(later));
    assert!(!limit.allow(later));
}

#[test]
fn guest_text_for_logs_is_cut_and_cleaned() {
    assert_eq!(clean("a\u{7}b", 10), "a?b");
    assert_eq!(clean(&"v".repeat(100), MAX_VERSION_CHARS).len(), 64);
}

/// Reads one byte from `stream` and reports whether the host ended it (end of stream or a reset)
/// within `within` of virtual time; a stream the host left open fails the test.
async fn ended_within(stream: &mut StreamHandle, within: Duration) {
    let mut buf = [0u8; 1];
    match tokio::time::timeout(within, stream.read(&mut buf)).await {
        Err(elapsed) => panic!("the host kept the stream open for {within:?}: {elapsed}"),
        Ok(Ok(0) | Err(_)) => {}
        Ok(Ok(_)) => panic!("the host sent data on a stream it should have closed"),
    }
}

fn quick_waits() -> HostConfig {
    HostConfig {
        first_byte_timeout: Duration::from_secs(2),
        ..HostConfig::default()
    }
}

#[tokio::test(start_paused = true)]
async fn a_stream_that_stays_silent_after_opening_is_closed_at_the_first_byte_limit() {
    let mut h = start_with(quick_waits());
    let mut silent = h.control.open_stream().await.unwrap();
    // Nothing goes out on it, not even the byte that tells the host what kind it is.
    ended_within(&mut silent, Duration::from_secs(5)).await;
    // The session carries on: a control stream still reports.
    let mut c = h.control_stream().await;
    send(&mut c, &AgentMessage::oom_kill(Some(1), None)).await;
    assert_eq!(h.next_event().await, Event::oom_kill(name(), 1, "unknown"));
    h.close().await.unwrap();
}

#[tokio::test]
async fn a_stream_that_ends_before_its_first_byte_is_dropped_and_the_session_carries_on() {
    let mut h = start();
    let mut empty = h.control.open_stream().await.unwrap();
    empty.shutdown().await.unwrap();
    let mut back = Vec::new();
    // The host drops the stream without a shutdown, so the guest sees a reset or an end, never data.
    assert!(empty.read_to_end(&mut back).await.is_err() || back.is_empty());
    // A proxied stream after it is still served.
    let mut s = h.control.open_stream().await.unwrap();
    s.write_all(b"hello").await.unwrap();
    s.shutdown().await.unwrap();
    let mut echoed = Vec::new();
    s.read_to_end(&mut echoed).await.unwrap();
    assert_eq!(echoed, b"hello");
    h.close().await.unwrap();
}

/// A handler whose serving task panics on the first stream.
struct Panicking;

impl StreamHandler for Panicking {
    async fn handle(&self, _stream: GuestStream) {
        panic!("the handler broke on purpose");
    }
}

#[tokio::test]
async fn a_handler_that_panics_loses_its_stream_and_not_the_session() {
    let mut h = start_handler(Arc::new(Panicking), HostConfig::default());
    let mut broken = h.control.open_stream().await.unwrap();
    broken.write_all(b"hello").await.unwrap();
    // The task died with the stream: the guest sees it end, not hang.
    ended_within(&mut broken, Duration::from_secs(5)).await;
    // The session carries on: a control stream still reports.
    let mut c = h.control_stream().await;
    send(&mut c, &AgentMessage::oom_kill(Some(1), None)).await;
    assert_eq!(h.next_event().await, Event::oom_kill(name(), 1, "unknown"));
    h.close().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn half_a_preamble_is_closed_at_the_limit_and_does_not_hold_the_control_slot() {
    let mut h = start_with(quick_waits());
    let mut half = h.control.open_stream().await.unwrap();
    half.write_all(&PREAMBLE[..PREAMBLE.len() - 3])
        .await
        .unwrap();
    ended_within(&mut half, Duration::from_secs(5)).await;
    // The cut preamble never claimed the single control slot.
    let mut c = h.control_stream().await;
    send(&mut c, &AgentMessage::oom_kill(Some(2), None)).await;
    assert_eq!(h.next_event().await, Event::oom_kill(name(), 2, "unknown"));
    h.close().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_resolve_stream_that_never_sends_its_query_is_closed_at_the_limit() {
    let mut h = start_with(quick_waits());
    let mut s = h.control.open_stream().await.unwrap();
    s.write_all(StreamKind::Resolve.preamble()).await.unwrap();
    ended_within(&mut s, Duration::from_secs(5)).await;
    // It held no lookup slot: a real query is still answered.
    assert!(matches!(
        lookup(&mut h, "example.com").await,
        ResolveAnswer::NoSuchName { .. }
    ));
    h.close().await.unwrap();
}

#[tokio::test]
async fn a_guest_cannot_open_the_kinds_only_the_host_opens() {
    let mut h = start();
    for kind in [
        StreamKind::Forward,
        StreamKind::Connect,
        StreamKind::HostControl,
        StreamKind::Editor,
        StreamKind::Upload,
    ] {
        let mut s = h.control.open_stream().await.unwrap();
        s.write_all(kind.preamble()).await.unwrap();
        s.write_all(b"payload\n").await.unwrap();
        let mut buf = [0u8; 1];
        assert!(
            !matches!(s.read(&mut buf).await, Ok(n) if n > 0),
            "{kind:?} got an answer"
        );
    }
    // None of them reached the handler as a proxied connection, and the session still serves.
    let mut c = h.control_stream().await;
    send(&mut c, &AgentMessage::oom_kill(Some(3), None)).await;
    assert_eq!(h.next_event().await, Event::oom_kill(name(), 3, "unknown"));
    h.close().await.unwrap();
}

/// Holds every proxied stream open and says when a stream task is dropped.
struct Hold {
    started: Arc<AtomicBool>,
    dropped: Arc<AtomicBool>,
}

impl StreamHandler for Hold {
    async fn handle(&self, _stream: GuestStream) {
        struct Dropped(Arc<AtomicBool>);
        impl Drop for Dropped {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let _dropped = Dropped(Arc::clone(&self.dropped));
        self.started.store(true, Ordering::SeqCst);
        std::future::pending::<()>().await;
    }
}

#[tokio::test]
async fn a_stream_task_is_gone_when_its_session_has_returned() {
    let dropped = Arc::new(AtomicBool::new(false));
    let started = Arc::new(AtomicBool::new(false));
    let hold = Hold {
        started: Arc::clone(&started),
        dropped: Arc::clone(&dropped),
    };
    let (guest, host) = tokio::io::duplex(1 << 20);
    let mut client = Session::new_client(guest, client_config());
    let mut control = client.control();
    tokio::spawn(async move { while client.next().await.is_some() {} });
    // The session runs in this task, so nothing else runs between its return and the check below.
    let (served, ()) = tokio::join!(
        serve_session(
            host,
            name(),
            SessionId::next(),
            Arc::new(puddle_types::NullSink),
            Arc::new(hold),
            HostConfig::default(),
        ),
        async {
            let mut stream = control.open_stream().await.unwrap();
            stream.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
            stream.flush().await.unwrap();
            eventually("the handler holds the stream", WAIT, || {
                started.load(Ordering::SeqCst)
            })
            .await;
            control.close().await;
        }
    );
    served.unwrap();
    assert!(
        dropped.load(Ordering::SeqCst),
        "the stream task outlived its session"
    );
}

#[tokio::test]
async fn a_proxied_stream_gets_the_full_window_once_the_host_reads_it() {
    let mut h = start();
    let mut s = h.control.open_stream().await.unwrap();
    s.write_all(b"CONNECT example.test:443 HTTP/1.1\r\n\r\n")
        .await
        .unwrap();
    // Echo reads to the end, so the guest can send as much as the window lets through.
    let sent = bytes_before_stall(&mut s, 4 << 20).await;
    assert!(sent >= 4 << 20, "the guest could send only {sent} bytes");
}

/// The drop count is logged once, when the next message gets through, and only when something
/// was dropped; a stream that ends with nothing left over logs nothing more.
#[tokio::test(start_paused = true)]
async fn dropped_control_messages_are_counted_in_one_line_when_the_next_gets_through() {
    use super::lookups::Logs;
    Logs::capture();
    let mut h = start_with(HostConfig {
        control_burst: 3,
        control_per_second: 1,
        ..HostConfig::default()
    });
    let mut c = h.control_stream().await;
    for pid in 1..=4 {
        send(&mut c, &AgentMessage::oom_kill(Some(pid), None)).await;
    }
    // The hello and two kills got through, the other two were dropped.
    for pid in 1..=2 {
        assert_eq!(
            h.next_event().await,
            Event::oom_kill(name(), pid, "unknown")
        );
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        !Logs::text().contains("over the rate limit"),
        "{}",
        Logs::text()
    );
    tokio::time::sleep(Duration::from_secs(10)).await;
    send(&mut c, &AgentMessage::oom_kill(Some(5), None)).await;
    assert_eq!(h.next_event().await, Event::oom_kill(name(), 5, "unknown"));
    let text = Logs::text();
    assert_eq!(text.matches("over the rate limit").count(), 1, "{text}");
    assert!(text.contains("dropped=2"), "{text}");
    c.shutdown().await.unwrap();
    drop(c);
    tokio::time::sleep(Duration::from_millis(50)).await;
    let text = Logs::text();
    assert_eq!(text.matches("over the rate limit").count(), 1, "{text}");
    h.close().await.unwrap();
}

/// A flood that stops reports its count when the stream ends.
#[tokio::test(start_paused = true)]
async fn a_flood_that_stops_logs_its_count_when_the_stream_ends() {
    use super::lookups::Logs;
    Logs::capture();
    let mut h = start_with(HostConfig {
        control_burst: 3,
        control_per_second: 0,
        ..HostConfig::default()
    });
    let mut c = h.control_stream().await;
    for pid in 1..=7 {
        send(&mut c, &AgentMessage::oom_kill(Some(pid), None)).await;
    }
    c.shutdown().await.unwrap();
    drop(c);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let text = Logs::text();
    assert_eq!(text.matches("over the rate limit").count(), 1, "{text}");
    assert!(text.contains("dropped=5"), "{text}");
    h.close().await.unwrap();
}

/// A second hello on one control stream is ignored: the first one stands.
#[tokio::test]
async fn a_second_hello_does_not_reach_the_handler_again() {
    struct Counting(std::sync::atomic::AtomicU32);
    impl StreamHandler for Counting {
        async fn handle(&self, _stream: GuestStream) {}

        async fn guest_link(&self, _link: GuestLink) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let handler = Arc::new(Counting(std::sync::atomic::AtomicU32::new(0)));
    let mut h = start_handler(Arc::clone(&handler), HostConfig::default());
    // `control_stream` says the first hello.
    let mut c = h.control_stream().await;
    send(&mut c, &AgentMessage::hello()).await;
    send(&mut c, &AgentMessage::oom_kill(Some(1), None)).await;
    assert_eq!(h.next_event().await, Event::oom_kill(name(), 1, "unknown"));
    assert_eq!(handler.0.load(Ordering::SeqCst), 1);
    h.close().await.unwrap();
}

/// An entrypoint that exits 0 is news at info level; any other status is a warning.
#[tokio::test]
async fn an_entrypoint_exit_is_logged_by_its_status() {
    use super::lookups::Logs;
    Logs::capture();
    let told = Arc::new(Told::default());
    let mut h = start_handler(
        Arc::new(Listening(Arc::clone(&told))),
        HostConfig::default(),
    );
    let mut c = h.control_stream().await;
    send(&mut c, &AgentMessage::entrypoint_exited(0, String::new())).await;
    eventually("the zero exit is handled", WAIT, || {
        told.reports.lock().unwrap().len() == 1
    })
    .await;
    let text = Logs::text();
    assert!(
        text.contains("INFO") && text.contains("exited with status 0"),
        "{text}"
    );
    assert!(!text.contains("exited with a failure"), "{text}");
    send(&mut c, &AgentMessage::entrypoint_exited(2, "boom".into())).await;
    eventually("the failure is handled", WAIT, || {
        told.reports.lock().unwrap().len() == 2
    })
    .await;
    let text = Logs::text();
    assert!(
        text.contains("WARN") && text.contains("exited with a failure"),
        "{text}"
    );
    h.close().await.unwrap();
}
