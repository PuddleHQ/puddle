// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

/// A server that never answers keeps the upstream driver busy with the request; dropping the
/// connection must cut it, or the socket would stay open past the pool.
#[tokio::test]
async fn dropping_an_h1_connection_closes_its_socket_even_with_a_request_in_flight() {
    use http_body_util::BodyExt as _;
    use tokio::io::AsyncReadExt as _;
    let (client, mut server) = tokio::io::duplex(64 * 1024);
    let (mut sender, connection) = http1::Builder::new()
        .handshake::<_, UpBody>(TokioIo::new(client))
        .await
        .unwrap();
    let driver = tokio::spawn(async move { drop(connection.with_upgrades().await) });
    let request = http::Request::builder()
        .uri("/")
        .header("host", "bound.test")
        .body(
            http_body_util::Empty::new()
                .map_err(|never| match never {})
                .boxed_unsync(),
        )
        .unwrap();
    let pending = tokio::spawn(sender.send_request(request));
    let mut head = [0_u8; 16];
    server.read_exact(&mut head).await.unwrap();
    // The request is in flight (the server has read its head), so the driver would stay on it
    // after the sender is gone; only the drop of the connection cuts it.
    drop(pending);
    let conn = H1Conn {
        sender,
        driver,
        slot: None,
        watch: None,
        route_guard: None,
    };
    drop(conn);
    let mut rest = Vec::new();
    let read = tokio::time::timeout(Duration::from_secs(5), server.read_to_end(&mut rest)).await;
    assert!(read.is_ok(), "the socket is still open after the drop");
}

#[test]
fn the_refusals_of_the_upstream_leg_say_what_happened() {
    let busy = busy_refusal("bound.test");
    assert_eq!(busy.status, "503 Service Unavailable");
    assert_eq!(busy.message, "all 8 connections to bound.test are busy");
    let setup = setup_refusal("bound.test", "connection reset");
    assert_eq!(setup.status, "502 Bad Gateway");
    assert_eq!(
        setup.message,
        "could not talk HTTP to bound.test: connection reset"
    );
    assert_eq!(not_offered().status, "502 Bad Gateway");
}

/// Only a server-side failure is remembered for pass-through; a bad name is the guest's own.
#[test]
fn only_server_side_tls_failures_are_passed_through() {
    use puddle_upstream::TlsConnectError as E;
    assert_eq!(
        tls_pass_through(&E::Certificate("x".into())),
        Some(PassThroughCode::ServerCertificate)
    );
    assert_eq!(
        tls_pass_through(&E::Handshake("x".into())),
        Some(PassThroughCode::ServerTls)
    );
    assert_eq!(tls_pass_through(&E::InvalidName("x".into())), None);
}

/// A route watch on a real (direct, loopback) connection and a handle that begins a new network
/// epoch: the watch has `epoch_moved` only after `bump_epoch` is called.
async fn route_watch() -> (RouteWatch, Arc<puddle_upstream::Discovery>) {
    use puddle_upstream::{
        Chain, ChainConfig, Config, Destination, Discovery, FakeOs, Form, NoAuth, ProxyConfig,
        Request, Scheme,
    };
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = server.local_addr().unwrap();
    let discovery = Discovery::new(FakeOs::new(ProxyConfig::default()), Config::default());
    let chain = Chain::with_config(
        Arc::clone(&discovery),
        Arc::new(NoAuth),
        ChainConfig::default(),
    );
    let destination = Destination::new(Scheme::Https, "bound.test", 443);
    let checked = [addr];
    let connected = chain
        .connect(&Request::new(&destination, Form::Tunnel, &checked))
        .await
        .unwrap();
    (chain.watch(&destination, &connected), discovery)
}

#[tokio::test]
async fn an_h2_connection_reports_a_moved_route_only_after_a_network_change() {
    let (client, _server) = tokio::io::duplex(64 * 1024);
    let (sender, _connection) = http2::Builder::new(TokioExecutor::new())
        .handshake::<_, UpBody>(TokioIo::new(client))
        .await
        .unwrap();
    let (watch, discovery) = route_watch().await;
    let conn = H2Conn {
        sender,
        connect_protocol: signal::channel(None).1,
        watch: Some(watch),
    };
    assert!(!conn.route_moved(), "no network change yet");
    discovery.bump_epoch();
    assert!(conn.route_moved(), "the network changed");
}

mod pool {
    //! [`H1Pool`] on duplex streams: no socket is opened, so a checkout that finds nothing idle
    //! stops at the workspace's connection limit.
    use tokio::io::DuplexStream;

    use super::*;
    use crate::terminate::test_context::context;

    const WAIT: Duration = Duration::from_millis(200);

    /// A pool whose first connection talks to a server that stays up for as long as the
    /// returned stream does.
    async fn pool(cx: &Context) -> (H1Pool, DuplexStream) {
        let (client, server) = tokio::io::duplex(64 * 1024);
        let ended = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let conn = h1(TokioIo::new(client), &ended).await.unwrap();
        (H1Pool::new(conn, Arc::clone(&cx.connections)), server)
    }

    async fn checkout(pool: &H1Pool, cx: &Context) -> Result<Lease, Refusal> {
        pool.checkout(cx, WAIT).await
    }

    #[tokio::test]
    async fn the_first_connection_is_leased_and_comes_back_when_the_exchange_ended() {
        let cx = context(0);
        let (pool, _server) = pool(&cx).await;
        let mut lease = checkout(&pool, &cx)
            .await
            .unwrap_or_else(|refusal| panic!("the first connection: {}", refusal.status));
        assert!(lease.sender().is_some());
        lease.mark_reusable();
        drop(lease);
        assert!(
            checkout(&pool, &cx).await.is_ok(),
            "a reusable connection is leased again without a new socket (the limit is 0)"
        );
    }

    #[tokio::test]
    async fn a_connection_whose_exchange_did_not_end_cleanly_is_not_reused() {
        let cx = context(0);
        let (pool, _server) = pool(&cx).await;
        drop(
            checkout(&pool, &cx)
                .await
                .unwrap_or_else(|refusal| panic!("the first connection: {}", refusal.status)),
        );
        let refusal = checkout(&pool, &cx).await.err().expect("nothing is idle");
        assert_eq!(refusal.status, "503 Service Unavailable");
        assert_eq!(refusal.code, Some(ReasonCode::ConnectionLimit));
    }

    #[tokio::test]
    async fn an_idle_connection_the_server_closed_is_not_leased() {
        let cx = context(0);
        let (pool, server) = pool(&cx).await;
        drop(server);
        let refusal = checkout(&pool, &cx)
            .await
            .err()
            .expect("the connection is closed");
        assert_eq!(refusal.code, Some(ReasonCode::ConnectionLimit));
    }

    #[tokio::test]
    async fn an_idle_connection_made_over_a_route_that_moved_is_not_leased() {
        let cx = context(0);
        let (pool, _server) = pool(&cx).await;
        let (watch, discovery) = route_watch().await;
        pool.inner.idle.lock().unwrap()[0].watch = Some(watch);
        discovery.bump_epoch();
        let refusal = checkout(&pool, &cx)
            .await
            .err()
            .expect("the route moved, and the limit allows no new socket");
        assert_eq!(refusal.code, Some(ReasonCode::ConnectionLimit));
    }

    #[tokio::test]
    async fn an_idle_connection_whose_route_did_not_move_is_leased() {
        let cx = context(0);
        let (pool, _server) = pool(&cx).await;
        let (watch, _discovery) = route_watch().await;
        pool.inner.idle.lock().unwrap()[0].watch = Some(watch);
        assert!(checkout(&pool, &cx).await.is_ok());
    }

    #[tokio::test]
    async fn no_more_than_the_pool_size_are_in_use_and_the_rest_wait_then_get_busy() {
        let cx = context(0);
        let (pool, _server) = pool(&cx).await;
        let held = Arc::clone(&pool.inner.permits)
            .acquire_many_owned(u32::try_from(MAX_POOLED).unwrap())
            .await
            .unwrap();
        let refusal = checkout(&pool, &cx).await.err().expect("all are in use");
        assert_eq!(refusal.status, "503 Service Unavailable");
        assert_eq!(refusal.message, "all 8 connections to bound.test are busy");
        drop(held);
        assert!(checkout(&pool, &cx).await.is_ok(), "a place came back");
    }

    #[tokio::test]
    async fn a_new_socket_needs_a_place_in_the_workspace_limit() {
        let cx = context(0);
        let (pool, _server) = pool(&cx).await;
        let first = checkout(&pool, &cx)
            .await
            .unwrap_or_else(|refusal| panic!("the first connection: {}", refusal.status));
        let refusal = checkout(&pool, &cx).await.err().expect("the limit is 0");
        assert_eq!(refusal.code, Some(ReasonCode::ConnectionLimit));
        assert_eq!(cx.connections.available_permits(), 0);
        drop(first);
    }
}

fn settings_frame(settings: &[(u16, u32)]) -> Vec<u8> {
    let mut frame = vec![
        0,
        0,
        u8::try_from(settings.len() * 6).unwrap(),
        0x4,
        0,
        0,
        0,
        0,
        0,
    ];
    for (id, value) in settings {
        frame.extend_from_slice(&id.to_be_bytes());
        frame.extend_from_slice(&value.to_be_bytes());
    }
    frame
}

#[test]
fn a_settings_frame_offers_extended_connect_only_when_it_sets_the_flag_to_one() {
    assert_eq!(
        offers_connect_protocol(&settings_frame(&[(3, 100), (8, 1)])),
        Some(true)
    );
    assert_eq!(
        offers_connect_protocol(&settings_frame(&[(3, 100)])),
        Some(false)
    );
    assert_eq!(
        offers_connect_protocol(&settings_frame(&[(8, 0)])),
        Some(false)
    );
}

#[test]
fn a_settings_frame_that_is_not_all_in_is_not_judged_and_other_frames_offer_nothing() {
    let frame = settings_frame(&[(8, 1)]);
    assert_eq!(offers_connect_protocol(&frame[..5]), None);
    assert_eq!(offers_connect_protocol(&frame[..frame.len() - 1]), None);
    let mut headers = frame;
    headers[3] = 0x1;
    assert_eq!(offers_connect_protocol(&headers), Some(false));
}

/// A SETTINGS frame of `length` bytes (the header's length field) whose payload is `payload`.
fn frame_with_length(length: u32, payload: &[u8]) -> Vec<u8> {
    let [_, hi, mid, lo] = length.to_be_bytes();
    let mut frame = vec![hi, mid, lo, 0x4, 0, 0, 0, 0, 0];
    frame.extend_from_slice(payload);
    frame
}

#[test]
fn a_settings_frame_length_is_read_from_all_three_bytes_and_capped_at_one_kib() {
    // 43 settings: the length needs the middle byte (258), and the flag is the last one.
    let mut payload = [0_u8, 3, 0, 0, 0, 100].repeat(42);
    payload.extend_from_slice(&[0, 8, 0, 0, 0, 1]);
    assert_eq!(
        offers_connect_protocol(&frame_with_length(258, &payload)),
        Some(true)
    );
    // The high byte counts: 65542 is over the cap even though its low bytes are a valid length.
    assert_eq!(
        offers_connect_protocol(&frame_with_length(0x01_0006, &[0, 8, 0, 0, 0, 1])),
        Some(false)
    );
    // Exactly the cap is read; one more is refused before waiting for the payload.
    let mut at_cap = vec![0, 8, 0, 0, 0, 1];
    at_cap.resize(MAX_SETTINGS_PAYLOAD, 0);
    assert_eq!(
        offers_connect_protocol(&frame_with_length(1024, &at_cap)),
        Some(true)
    );
    assert_eq!(
        offers_connect_protocol(&frame_with_length(1025, &[])),
        Some(false)
    );
}

/// A stream that records which write-side calls reached it.
#[derive(Default)]
struct Calls {
    flushed: bool,
    shut_down: bool,
}

impl AsyncRead for Calls {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut TaskContext<'_>,
        _: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Calls {
    fn poll_write(
        self: Pin<&mut Self>,
        _: &mut TaskContext<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(mut self: Pin<&mut Self>, _: &mut TaskContext<'_>) -> Poll<std::io::Result<()>> {
        self.flushed = true;
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        _: &mut TaskContext<'_>,
    ) -> Poll<std::io::Result<()>> {
        self.shut_down = true;
        Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn the_settings_reader_passes_flush_and_shutdown_to_the_stream_it_wraps() {
    use tokio::io::AsyncWriteExt as _;
    let mut stream = NoteSettings {
        inner: Calls::default(),
        head: Vec::new(),
        offered: None,
        cut: Box::pin(std::future::pending()),
    };
    stream.flush().await.unwrap();
    assert!(stream.inner.flushed);
    assert!(!stream.inner.shut_down);
    stream.shutdown().await.unwrap();
    assert!(stream.inner.shut_down);
}
