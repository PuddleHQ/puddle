// SPDX-License-Identifier: AGPL-3.0-or-later
//! A stream one side closed (its FIN) and then dropped without reading to the end: the other side
//! is told with a reset as soon as it sends more data, as TCP tells a peer that writes to a closed
//! socket. Before, a handle dropped after its own close sent nothing, the session dropped the data
//! that came after, and the guest's relay held its connection to the server half-open for good: a
//! browser window that opened an editor socket as it closed left one open socket in the editor
//! server per window.
#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a failed step fails the test"
)]

use std::time::Duration;

use futures_util::StreamExt;
use puddle_agent_proto::relay::splice;
use puddle_agent_proto::yamux::{client_config, server_config};
use tokio::io::{AsyncReadExt, AsyncWriteExt, ReadHalf, WriteHalf, duplex};
use tokio::net::{TcpListener, TcpStream};
use tokio_yamux::Session;

const DATA: u8 = 0;
const WINDOW_UPDATE: u8 = 1;
const PING: u8 = 2;
const SYN: u16 = 1;
const ACK: u16 = 2;
const FIN: u16 = 4;
const RST: u16 = 8;

/// Long enough for a loaded runner; the waits end as soon as their condition holds.
const BUDGET: Duration = Duration::from_secs(20);

fn header(kind: u8, flags: u16, stream: u32, length: u32) -> [u8; 12] {
    let mut h = [0u8; 12];
    h[1] = kind;
    h[2..4].copy_from_slice(&flags.to_be_bytes());
    h[4..8].copy_from_slice(&stream.to_be_bytes());
    h[8..12].copy_from_slice(&length.to_be_bytes());
    h
}

/// One frame header the session sent: its type, flags and stream. The session under test sends no
/// data to this peer, so only headers come back.
async fn next_header(rx: &mut ReadHalf<tokio::io::DuplexStream>) -> (u8, u16, u32) {
    let mut h = [0u8; 12];
    tokio::time::timeout(BUDGET, rx.read_exact(&mut h))
        .await
        .expect("the session sent a frame in time")
        .unwrap();
    (
        h[1],
        u16::from_be_bytes([h[2], h[3]]),
        u32::from_be_bytes([h[4], h[5], h[6], h[7]]),
    )
}

/// Reads frames until one for `stream` carries `flag`, and returns every frame read before it.
// flake-ok: reads frames off the pipe until one matches, so it consumes input and cannot be a poll;
// each read is bounded by BUDGET.
async fn until(
    rx: &mut ReadHalf<tokio::io::DuplexStream>,
    kind: u8,
    flag: u16,
    stream: u32,
) -> Vec<(u8, u16, u32)> {
    let mut before = Vec::new();
    loop {
        let frame = next_header(rx).await;
        if frame.0 == kind && frame.1 & flag != 0 && frame.2 == stream {
            return before;
        }
        before.push(frame);
    }
}

/// A server session with one stream the raw peer opened; the session's side of it has sent its
/// close and been dropped, and the peer has read that close.
async fn abandoned_stream() -> (
    ReadHalf<tokio::io::DuplexStream>,
    WriteHalf<tokio::io::DuplexStream>,
    tokio::task::JoinHandle<()>,
) {
    let (peer, ours) = duplex(1 << 20);
    let mut session = Session::new_server(ours, server_config());
    let driver = tokio::spawn(async move {
        while let Some(Ok(mut stream)) = session.next().await {
            tokio::spawn(async move {
                stream.shutdown().await.unwrap();
                drop(stream);
            });
        }
    });
    let (mut rx, mut tx) = tokio::io::split(peer);
    tx.write_all(&header(WINDOW_UPDATE, SYN, 1, 0))
        .await
        .unwrap();
    until(&mut rx, WINDOW_UPDATE, FIN, 1).await;
    (rx, tx, driver)
}

#[tokio::test]
async fn data_for_a_stream_closed_and_dropped_on_this_side_is_answered_with_a_reset() {
    let (mut rx, mut tx, driver) = abandoned_stream().await;

    tx.write_all(&header(DATA, 0, 1, 4)).await.unwrap();
    tx.write_all(b"ping").await.unwrap();

    until(&mut rx, WINDOW_UPDATE, RST, 1).await;
    driver.abort();
}

#[tokio::test]
async fn a_window_update_or_a_bare_close_for_that_stream_is_not_answered() {
    let (mut rx, mut tx, driver) = abandoned_stream().await;

    tx.write_all(&header(WINDOW_UPDATE, 0, 1, 1024))
        .await
        .unwrap();
    tx.write_all(&header(DATA, FIN, 1, 0)).await.unwrap();
    // A ping is answered after everything sent before it was handled.
    tx.write_all(&header(PING, SYN, 0, 7)).await.unwrap();

    let before = until(&mut rx, PING, ACK, 0).await;
    assert!(
        before.iter().all(|&(_, flags, _)| flags & RST == 0),
        "frames before the ping's answer: {before:?}"
    );
    driver.abort();
}

#[tokio::test]
async fn a_reset_for_that_stream_is_not_answered_with_a_reset() {
    let (mut rx, mut tx, driver) = abandoned_stream().await;

    tx.write_all(&header(DATA, RST, 1, 4)).await.unwrap();
    tx.write_all(b"gone").await.unwrap();
    tx.write_all(&header(PING, SYN, 0, 7)).await.unwrap();

    let before = until(&mut rx, PING, ACK, 0).await;
    assert!(
        before.iter().all(|&(_, flags, _)| flags & RST == 0),
        "frames before the ping's answer: {before:?}"
    );
    driver.abort();
}

/// A stream that answers and is dropped while the peer still sends: the answer and the close reach
/// the peer before any reset. The reset for the data that comes after the drop used to overtake the
/// answer when the session read the peer's frame before it took the stream's own, so a refusal sent
/// to a guest that was still writing its request was lost to a reset.
#[tokio::test]
async fn an_answer_sent_before_the_drop_reaches_the_peer_before_the_reset() {
    for round in 0..40 {
        let (peer, ours) = duplex(1 << 20);
        let mut session = Session::new_server(ours, server_config());
        let driver = tokio::spawn(async move {
            while let Some(Ok(mut stream)) = session.next().await {
                tokio::spawn(async move {
                    stream.write_all(b"refused").await.unwrap();
                    stream.shutdown().await.unwrap();
                    drop(stream);
                });
            }
        });
        let (mut rx, mut tx) = tokio::io::split(peer);
        tx.write_all(&header(WINDOW_UPDATE, SYN, 1, 0))
            .await
            .unwrap();
        let sender = tokio::spawn(async move {
            // flake-ok: sends a fixed number of frames, yielding so the session interleaves them; it
            // waits for nothing.
            for _ in 0..64 {
                if tx.write_all(&header(DATA, 0, 1, 1024)).await.is_err()
                    || tx.write_all(&[0u8; 1024]).await.is_err()
                {
                    return;
                }
                tokio::task::yield_now().await;
            }
        });
        let mut answered = false;
        loop {
            let (kind, flags, stream) = next_header(&mut rx).await;
            if kind == DATA && stream == 1 {
                let mut body = [0u8; 7];
                rx.read_exact(&mut body).await.unwrap();
                answered = true;
            }
            if flags & RST != 0 && stream == 1 {
                assert!(answered, "round {round}: the reset came before the answer");
                break;
            }
            if flags & FIN != 0 && stream == 1 {
                assert!(answered, "round {round}: the close came before the answer");
                break;
            }
        }
        sender.abort();
        driver.abort();
    }
}

/// The whole path of an editor socket: the host's stream, the guest's relay and the server's TCP
/// connection. The host half-closes its stream (the window went away) and drops it after a while
/// without reading the server's answer, as the front does when its linger runs out. A server that
/// keeps writing (a WebSocket's keep-alive) then gets its connection reset instead of keeping it
/// open for ever.
#[tokio::test]
async fn a_server_whose_client_half_closed_and_left_is_reset_when_it_writes_again() {
    let (host_io, guest_io) = duplex(1 << 20);
    let mut host = Session::new_client(host_io, client_config());
    let mut control = host.control();
    let host_driver = tokio::spawn(async move { while host.next().await.is_some() {} });

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server_addr = listener.local_addr().unwrap();
    let mut guest = Session::new_server(guest_io, server_config());
    let relay = tokio::spawn(async move {
        let mut stream = guest.next().await.unwrap().unwrap();
        stream.open_recv_window();
        let guest_driver = tokio::spawn(async move { while guest.next().await.is_some() {} });
        let mut tcp = TcpStream::connect(server_addr).await.unwrap();
        let relayed = splice(&mut tcp, &mut stream).await;
        guest_driver.abort();
        relayed.map_err(|e| e.kind())
    });

    let mut window = control.open_stream().await.unwrap();
    window.write_all(b"GET /").await.unwrap();
    let (mut server, _) = listener.accept().await.unwrap();
    let mut asked = [0u8; 5];
    server.read_exact(&mut asked).await.unwrap();
    window.shutdown().await.unwrap();
    let mut buf = [0u8; 16];
    assert_eq!(server.read(&mut buf).await.unwrap(), 0, "the half-close");
    drop(window);

    // The server writes until its connection fails; the first write after the host forgot the
    // stream draws the reset, the relay's next one fails and resets the server's connection.
    let server = std::sync::Arc::new(tokio::sync::Mutex::new(server));
    let ended = puddle_test_kit::eventually_async(
        "the server's connection is reset after the host left",
        BUDGET,
        || {
            let server = std::sync::Arc::clone(&server);
            async move {
                match server.lock().await.write_all(b"keep-alive").await {
                    Ok(()) => Err("the write went through".to_owned()),
                    Err(err) => Ok(err.kind()),
                }
            }
        },
    )
    .await;
    assert!(
        // Windows reports a reset connection as aborted (WSAECONNABORTED).
        matches!(
            ended,
            std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::ConnectionAborted
                | std::io::ErrorKind::BrokenPipe
        ),
        "{ended:?}"
    );
    assert!(
        tokio::time::timeout(BUDGET, relay)
            .await
            .unwrap()
            .unwrap()
            .is_err(),
        "the relay ended with an error, so it reset its side"
    );
    host_driver.abort();
}
