// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

#[test]
fn the_loopback_listener_admits_loopback_peers_only() {
    let admission = Admission::Loopback;
    assert!(admission.admits(ip("127.0.0.1")));
    assert!(admission.admits(ip("::1")));
    assert!(!admission.admits(ip("192.168.1.20")));
}

#[test]
fn the_network_listener_admits_the_listed_proxies_only_also_when_written_as_mapped_ipv6() {
    let identity = {
        let dir = tempfile::tempdir().unwrap();
        let cert = puddle_certs::devcert::listener::ensure(
            dir.path(),
            &[ip("127.0.0.1")],
            &[],
            std::time::SystemTime::now(),
        )
        .unwrap();
        crate::remote::TlsIdentity::new(cert.cert_der().to_vec(), cert.key().pkcs8_der().to_vec())
    };
    let admission = Admission::Proxies {
        allowed: vec![ip("192.168.1.20"), ip("2001:db8::7")],
        tls: tls_acceptor(&identity).unwrap(),
    };
    assert!(admission.admits(ip("192.168.1.20")));
    assert!(admission.admits(ip("::ffff:192.168.1.20")));
    assert!(admission.admits(ip("2001:db8::7")));
    assert!(!admission.admits(ip("192.168.1.21")));
    assert!(!admission.admits(ip("127.0.0.1")));
}

#[tokio::test]
async fn the_unclaimed_warning_runs_while_no_owner_exists() {
    use puddle_store::{Limits, ManualClock, Store};
    let clock = Arc::new(ManualClock::new(1_000_000));
    let store = Arc::new(Store::open_in_memory(clock.clone(), Limits::default()).unwrap());
    let secrets = Arc::new(store.take_account_secrets().unwrap());
    let sign_in = Arc::new(SignIn::new(store, secrets, clock, false).unwrap());
    assert!(sign_in.status().await.unwrap().setup_open);
    let (log, _guard) = puddle_test_kit::capture_logs();
    warn_while_unclaimed(&sign_in).await;
    assert!(
        log.text().contains("no owner account exists yet"),
        "{}",
        log.text()
    );
}

#[tokio::test]
async fn the_unclaimed_warning_is_left_out_once_the_owner_exists() {
    use puddle_store::{Limits, ManualClock, Store, UserName};
    let clock = Arc::new(ManualClock::new(1_000_000));
    let store = Arc::new(Store::open_in_memory(clock.clone(), Limits::default()).unwrap());
    let secrets = Arc::new(store.take_account_secrets().unwrap());
    secrets
        .create_owner(&UserName::new("Tijs").unwrap(), "$argon2id$x")
        .unwrap();
    let sign_in = Arc::new(SignIn::new(store, secrets, clock, false).unwrap());
    assert!(!sign_in.status().await.unwrap().setup_open);
    let (log, _guard) = puddle_test_kit::capture_logs();
    warn_while_unclaimed(&sign_in).await;
    assert!(!log.text().contains("no owner account"), "{}", log.text());
}

#[tokio::test]
async fn two_listeners_share_one_connection_budget() {
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpStream;

    let first = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let second = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let (first_addr, second_addr) = (first.local_addr().unwrap(), second.local_addr().unwrap());
    let open = Arc::new(Semaphore::new(1));
    let (stop, shutdown) = watch::channel(false);
    let tasks = [first, second].map(|listener| {
        tokio::spawn(serve(
            listener,
            Admission::Loopback,
            Dispatch {
                router: Router::new(),
                editor: None,
            },
            open.clone(),
            None,
            shutdown.clone(),
        ))
    });

    // A silent client holds the only slot (the header read timeout is far off).
    let holder = TcpStream::connect(first_addr).await.unwrap();
    puddle_test_kit::eventually(
        "the silent client holds the slot",
        Duration::from_secs(5),
        || open.available_permits() == 0,
    )
    .await;
    // The other listener refuses: its stream is closed without a byte.
    let mut refused = TcpStream::connect(second_addr).await.unwrap();
    let mut byte = [0_u8; 1];
    let read = tokio::time::timeout(Duration::from_secs(5), refused.read(&mut byte))
        .await
        .expect("a refused connection is closed at once");
    assert!(matches!(read, Ok(0) | Err(_)), "{read:?}");

    drop(holder);
    stop.send(true).unwrap();
    for task in tasks {
        task.await.unwrap();
    }
}

#[tokio::test]
async fn the_network_share_refuses_a_connection_over_it_and_says_so() {
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpStream;

    let (log, _guard) = puddle_test_kit::capture_logs();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let open = Arc::new(Semaphore::new(10));
    let share = Arc::new(Semaphore::new(1));
    let (stop, shutdown) = watch::channel(false);
    let task = tokio::spawn(serve(
        listener,
        Admission::Loopback,
        Dispatch {
            router: Router::new(),
            editor: None,
        },
        open.clone(),
        Some(share.clone()),
        shutdown,
    ));

    let holder = TcpStream::connect(addr).await.unwrap();
    puddle_test_kit::eventually(
        "the silent client holds the network share",
        Duration::from_secs(5),
        || share.available_permits() == 0,
    )
    .await;
    let mut refused = TcpStream::connect(addr).await.unwrap();
    let mut byte = [0_u8; 1];
    let read = tokio::time::timeout(Duration::from_secs(5), refused.read(&mut byte))
        .await
        .expect("a refused connection is closed at once");
    assert!(matches!(read, Ok(0) | Err(_)), "{read:?}");
    assert!(
        log.text().contains("too many open on the network"),
        "{}",
        log.text()
    );

    drop(holder);
    stop.send(true).unwrap();
    task.await.unwrap();
}

#[tokio::test]
async fn a_request_still_running_after_the_grace_period_is_cut_off_and_logged() {
    use axum::routing::get;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    let (log, _guard) = puddle_test_kit::capture_logs();
    let started = Arc::new(tokio::sync::Notify::new());
    let router = Router::new().route(
        "/slow",
        get({
            let started = started.clone();
            move || async move {
                started.notify_one();
                std::future::pending::<()>().await;
            }
        }),
    );
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop, shutdown) = watch::channel(false);
    let task = tokio::spawn(serve(
        listener,
        Admission::Loopback,
        Dispatch {
            router,
            editor: None,
        },
        Arc::new(Semaphore::new(1)),
        None,
        shutdown,
    ));

    let mut client = TcpStream::connect(addr).await.unwrap();
    client
        .write_all(b"GET /slow HTTP/1.1\r\nHost: x\r\n\r\n")
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("the handler started");
    let began = std::time::Instant::now();
    stop.send(true).unwrap();
    task.await.unwrap();
    assert!(
        began.elapsed() >= SHUTDOWN_GRACE,
        "serve returned after {:?}, before the grace period",
        began.elapsed()
    );
    assert!(
        log.text().contains("still open after the grace period"),
        "{}",
        log.text()
    );
    let mut byte = [0_u8; 1];
    let read = tokio::time::timeout(Duration::from_secs(5), client.read(&mut byte))
        .await
        .expect("the connection is closed once serve returns");
    assert!(matches!(read, Ok(0) | Err(_)), "{read:?}");
}

#[tokio::test]
async fn an_upgraded_socket_leaves_the_connection_budget_and_a_plain_request_holds_its_slot() {
    use axum::extract::ws::WebSocketUpgrade;
    use axum::routing::get;
    use futures_util::{FutureExt, StreamExt};

    let router = Router::new().route(
        "/socket",
        get(|upgrade: WebSocketUpgrade| async move {
            upgrade.on_upgrade(|mut socket| async move { while socket.recv().await.is_some() {} })
        }),
    );
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let open = Arc::new(Semaphore::new(1));
    let (stop, shutdown) = watch::channel(false);
    let task = tokio::spawn(serve(
        listener,
        Admission::Loopback,
        Dispatch {
            router,
            editor: None,
        },
        open.clone(),
        None,
        shutdown,
    ));

    let url = format!("ws://{addr}/socket");
    let (first, _) = tokio_tungstenite::connect_async(url.as_str())
        .await
        .unwrap();
    puddle_test_kit::eventually(
        "the upgraded socket gave its slot back",
        Duration::from_secs(5),
        || open.available_permits() == 1,
    )
    .await;
    // With the only slot free again, a second socket opens while the first is still open.
    let (mut second, _) = tokio_tungstenite::connect_async(url.as_str())
        .await
        .unwrap();
    assert!(second.next().now_or_never().is_none());
    drop((first, second));

    // A connection that has not upgraded keeps its slot.
    let holder = tokio::net::TcpStream::connect(addr).await.unwrap();
    puddle_test_kit::eventually(
        "a plain connection holds the slot",
        Duration::from_secs(5),
        || open.available_permits() == 0,
    )
    .await;
    drop(holder);
    stop.send(true).unwrap();
    task.await.unwrap();
}

#[tokio::test]
async fn a_task_that_outlasts_its_limit_is_aborted_and_one_that_ends_is_awaited() {
    let stuck = tokio::spawn(std::future::pending::<()>());
    // A hang here is a failure: the stuck task never ends on its own.
    tokio::time::timeout(
        Duration::from_secs(30),
        join_within(stuck, Duration::from_millis(50)),
    )
    .await
    .expect("the stuck task was aborted at its limit");

    let done = tokio::spawn(async { tokio::task::yield_now().await });
    join_within(done, Duration::from_secs(5)).await;
}

#[test]
fn the_network_listener_leaves_an_eighth_of_the_connections_to_loopback() {
    assert_eq!(network_share(256), 224);
    assert_eq!(network_share(1), 1);
    assert_eq!(network_share(7), 7);
    assert!(network_share(8) < 8);
}

#[tokio::test]
async fn dropping_a_running_api_aborts_a_task_that_ignores_the_stop_signal() {
    /// Tells `ended` when the task's future is dropped, which an abort does and a detached task never.
    struct Guard(Option<tokio::sync::oneshot::Sender<()>>);
    impl Drop for Guard {
        fn drop(&mut self) {
            if let Some(ended) = self.0.take() {
                let _ = ended.send(());
            }
        }
    }
    let (ended_tx, ended) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let _guard = Guard(Some(ended_tx));
        std::future::pending::<()>().await;
    });
    // Let the task start, so its guard exists.
    tokio::task::yield_now().await;
    let (stop, _stop_rx) = watch::channel(false);
    let running = RunningApi {
        addr: SocketAddr::new(ip("127.0.0.1"), 1),
        network_addr: None,
        stop,
        tasks: vec![task],
        sockets: crate::routes::Sockets::default(),
        _held: Vec::new(),
    };
    drop(running);
    tokio::time::timeout(Duration::from_secs(30), ended)
        .await
        .expect("the task was aborted when the API was dropped")
        .unwrap();
}
