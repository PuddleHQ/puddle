// SPDX-License-Identifier: AGPL-3.0-or-later
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt as _;
use puddle_agent_proto::tokio_yamux::Session;
use puddle_agent_proto::yamux::server_config;
use puddle_ipc::IpcRoot;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

use super::{Guest, Guests, Reply, bystander_round, guest_route, rig};
use crate::pull::{connect, send};

/// A yamux server on an IPC endpoint that gives every stream to `per_stream`, as a stand-in for a
/// proxy that answers (or fails to answer) in a way the real one does not. Returns the root (keep it
/// alive) and the endpoint.
fn serving<F, Fut>(per_stream: F) -> (IpcRoot, std::path::PathBuf)
where
    F: Fn(puddle_agent_proto::tokio_yamux::StreamHandle) -> Fut + Clone + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let root = IpcRoot::new().unwrap();
    let mut listener = root.listen().unwrap();
    let path = listener.endpoint().path().to_owned();
    tokio::spawn(async move {
        while let Ok(conn) = listener.accept().await {
            let per_stream = per_stream.clone();
            tokio::spawn(async move {
                let mut session = Session::new_server(conn, server_config());
                while let Some(Ok(stream)) = session.next().await {
                    tokio::spawn(per_stream.clone()(stream));
                }
            });
        }
    });
    (root, path)
}

#[test]
fn a_raw_reply_is_an_answer_a_close_or_a_time_out() {
    let answered = Reply::from_raw(b"HTTP/1.1 403 Forbidden\r\nx: y\r\n\r\nno entry", false);
    assert_eq!(
        answered,
        Reply::Answered {
            code: 403,
            body: "no entry".to_owned()
        }
    );
    assert_eq!(answered.code(), Some(403));
    assert_eq!(answered.answered(), (403, "no entry".to_owned()));
    // Something that is not an HTTP status line is no answer, whichever way it ended.
    assert_eq!(Reply::from_raw(b"SSH-2.0 x", false), Reply::Closed);
    assert_eq!(Reply::from_raw(b"", false), Reply::Closed);
    assert_eq!(Reply::from_raw(b"HTTP/1.1", true), Reply::TimedOut);
    assert_eq!(Reply::Closed.code(), None);
    assert_eq!(Reply::TimedOut.code(), None);
}

#[test]
#[should_panic(expected = "the proxy did not answer: TimedOut")]
fn asking_for_the_answer_of_a_timed_out_reply_fails_the_test() {
    let _ = Reply::from_raw(b"", true).answered();
}

#[test]
fn the_guest_route_is_unset_outside_a_guest_process() {
    assert!(guest_route().is_none());
}

#[tokio::test]
async fn a_stream_the_proxy_closes_with_no_answer_reads_as_closed() {
    let (_root, path) = serving(|stream| async move { drop(stream) });
    let mut guest = Guest::connect_at(&path).await;
    assert_eq!(guest.refused(Arc::from(&b"junk"[..])).await, Reply::Closed);
    let (reply, _stream) = guest.connect_status("127.0.0.1:9".parse().unwrap()).await;
    assert_eq!(reply, Reply::Closed);
}

#[tokio::test]
async fn a_refusal_is_complete_once_its_content_length_has_arrived() {
    // The stream stays open after the body: only the length says the answer is whole.
    let (_root, path) = serving(|mut stream| async move {
        let mut buf = [0_u8; 256];
        let _ = stream.read(&mut buf).await;
        let _ = stream
            .write_all(b"HTTP/1.1 403 Forbidden\r\ncontent-length: 4\r\n\r\nnope")
            .await;
        std::future::pending::<()>().await;
    });
    let mut guest = Guest::connect_at(&path).await;
    let reply = guest
        .refused(Arc::from(&b"GET / HTTP/1.1\r\n\r\n"[..]))
        .await;
    assert_eq!(reply.answered(), (403, "nope".to_owned()));
}

#[tokio::test]
async fn the_bystander_round_passes_through_a_proxy_that_allows_the_echo() {
    let rig = rig().await;
    let took = bystander_round(&rig.bystander, rig.echo).await;
    assert!(took > Duration::ZERO, "{took:?}");
}

#[tokio::test]
#[should_panic(expected = "HTTP/1.1 403")]
async fn a_bystander_round_through_a_proxy_that_refuses_the_echo_fails_the_test() {
    let rig = rig().await;
    // The policy allows 127.0.0.1 only.
    let elsewhere: SocketAddr = "127.0.0.2:9".parse().unwrap();
    let _ = bystander_round(&rig.bystander, elsewhere).await;
}

/// The test the parent re-runs as its guests: silent outside a guest process.
#[tokio::test]
async fn guests_that_never_end() {
    // skip-ok: a helper role, not a check: the parent test re-runs this one as its guests
    if guest_route().is_none() {
        return;
    }
    println!("up");
    // flake-ok: the guests that outlast the parent's limit; the parent kills this process
    tokio::time::sleep(Duration::from_secs(120)).await;
}

/// As above, ending at once with a line said.
#[tokio::test]
async fn guests_that_say_hello_and_end() {
    // skip-ok: a helper role, not a check: the parent test re-runs this one as its guests
    if guest_route().is_none() {
        return;
    }
    println!("hello");
}

#[tokio::test]
async fn guests_that_outlast_the_limit_are_reported_with_what_they_said() {
    let rig = rig().await;
    let mut guests = Guests::start("hostile::tests::guests_that_never_end", &rig.attacked);
    guests.until("up", Duration::from_secs(60)).await;
    let (ok, said) = guests.finish(Duration::from_millis(300)).await;
    assert!(!ok);
    assert!(said.contains("did not finish within 300ms"), "{said}");
    assert!(said.contains("up"), "{said}");
}

#[tokio::test]
async fn guests_that_end_report_their_exit_and_output() {
    let rig = rig().await;
    let mut guests = Guests::start(
        "hostile::tests::guests_that_say_hello_and_end",
        &rig.attacked,
    );
    guests.until("hello", Duration::from_secs(60)).await;
    let (ok, said) = guests.finish(Duration::from_secs(60)).await;
    assert!(ok, "{said}");
    assert!(said.contains("--- stdout ---"), "{said}");
    assert!(said.contains("hello"), "{said}");
}

#[tokio::test]
async fn a_pull_request_to_a_server_that_hangs_up_returns_an_empty_head() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut conn, _)) = listener.accept().await {
            let mut request = [0_u8; 512];
            let _ = conn.read(&mut request).await;
            let _ = conn.shutdown().await;
        }
    });
    let (head, _stream) = send(addr, &connect("registry.test:443", Some("Basic x"))).await;
    assert_eq!(head, "");
}

#[test]
fn a_connect_request_names_its_target_and_carries_the_credentials_it_is_given() {
    assert_eq!(
        connect("a.test:443", None),
        "CONNECT a.test:443 HTTP/1.1\r\nHost: a.test:443\r\n\r\n"
    );
    assert!(connect("a.test:443", Some("Basic x")).contains("Proxy-Authorization: Basic x\r\n"));
}

#[tokio::test]
async fn an_answer_that_arrives_in_pieces_is_read_until_its_body_is_whole() {
    let (_root, path) = serving(|mut stream| async move {
        let mut buf = [0_u8; 256];
        let _ = stream.read(&mut buf).await;
        // flake-ok: the pause is the point, a reply that arrives in pieces; the reader has no signal to wait on
        for piece in [
            &b"HTTP/1.1 403 Forbidden\r\ncontent-"[..],
            b"length: 4\r\n\r\nno",
            b"pe",
        ] {
            let _ = stream.write_all(piece).await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        std::future::pending::<()>().await;
    });
    let mut guest = Guest::connect_at(&path).await;
    let reply = guest
        .refused(Arc::from(&b"GET / HTTP/1.1\r\n\r\n"[..]))
        .await;
    assert_eq!(reply.answered(), (403, "nope".to_owned()));
}
