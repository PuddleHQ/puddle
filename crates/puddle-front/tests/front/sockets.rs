// SPDX-License-Identifier: AGPL-3.0-or-later
//! WebSocket upgrades through the front: the bytes both ways, the count of open sockets, and who ends one.

use super::*;

/// Opens a WebSocket-style upgrade and returns the stream after the 101.
pub(super) async fn upgrade(rig: &Rig, host: &str, extra: &str) -> (TcpStream, String) {
    upgrade_at(rig, "/ws", host, extra).await
}

/// [`upgrade`] on `path`.
async fn upgrade_at(rig: &Rig, path: &str, host: &str, extra: &str) -> (TcpStream, String) {
    let mut stream = TcpStream::connect(rig.front.local_addr()).await.unwrap();
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Key: abc\r\nSec-WebSocket-Version: 13\r\n{extra}\r\n"
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let head = read_head(&mut stream).await.unwrap();
    (stream, head)
}

#[tokio::test]
async fn a_websocket_upgrade_carries_bytes_both_ways_and_is_counted_while_it_is_open() {
    let rig = rig();
    let a = Server::start("alpha").await;
    rig.running.start("a", Some(a.addr), Flavour::CodeServer);
    let name = WorkspaceId::new("a").unwrap();
    let h = host(&rig, "a");
    assert_eq!(rig.front.connected(&name), 0);
    let (mut one, head) = upgrade(&rig, &h, &format!("Origin: http://{h}\r\n")).await;
    assert!(head.starts_with("HTTP/1.1 101"), "{head}");
    let (mut two, _) = upgrade(&rig, &h, "").await;
    eventually("two counted", Duration::from_secs(5), || {
        rig.front.connected(&ws(&name)) == 2
    })
    .await;
    for (stream, word) in [(&mut one, &b"first"[..]), (&mut two, b"second")] {
        stream.write_all(word).await.unwrap();
        let mut back = vec![0_u8; word.len()];
        stream.read_exact(&mut back).await.unwrap();
        assert_eq!(back, word);
    }
    drop(one);
    eventually("one left", Duration::from_secs(5), || {
        rig.front.connected(&ws(&name)) == 1
    })
    .await;
    drop(two);
    eventually("none left", Duration::from_secs(5), || {
        rig.front.connected(&ws(&name)) == 0
    })
    .await;
}

#[tokio::test]
async fn a_window_that_ends_its_socket_is_no_longer_counted_though_the_server_holds_its_side() {
    let rig = rig();
    let a = Server::start("alpha").await;
    rig.running.start("a", Some(a.addr), Flavour::CodeServer);
    let name = WorkspaceId::new("a").unwrap();
    let h = host(&rig, "a");
    let (stream, head) = upgrade_at(&rig, "/ws-held", &h, "").await;
    assert!(head.starts_with("HTTP/1.1 101"), "{head}");
    eventually("the window counted", Duration::from_secs(5), || {
        rig.front.connected(&name) == 1
    })
    .await;
    drop(stream);
    eventually("the server saw the end", Duration::from_secs(5), || {
        a.seen.client_ended.load(Ordering::SeqCst) == 1
    })
    .await;
    eventually(
        "the window no longer counted",
        Duration::from_secs(5),
        || rig.front.connected(&name) == 0,
    )
    .await;
}

#[tokio::test]
async fn a_socket_the_server_ends_ends_for_the_window_and_is_no_longer_counted() {
    let rig = rig();
    let a = Server::start("alpha").await;
    rig.running.start("a", Some(a.addr), Flavour::CodeServer);
    let name = WorkspaceId::new("a").unwrap();
    let h = host(&rig, "a");
    let (mut stream, head) = upgrade_at(&rig, "/ws-gone", &h, "").await;
    assert!(head.starts_with("HTTP/1.1 101"), "{head}");
    let mut buf = [0_u8; 8];
    let end = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf))
        .await
        .expect("the window's socket stayed open");
    assert!(matches!(end, Ok(0)), "{end:?}");
    // The window keeps its side open; the front ends it after the linger.
    eventually(
        "the window no longer counted",
        Duration::from_secs(15),
        || rig.front.connected(&name) == 0,
    )
    .await;
}

#[tokio::test]
async fn a_websocket_from_another_origin_is_refused_before_the_editor_hears_of_it() {
    let rig = rig();
    let a = Server::start("alpha").await;
    rig.running.start("a", Some(a.addr), Flavour::CodeServer);
    let h = host(&rig, "a");
    let (_stream, head) = upgrade(&rig, &h, "Origin: http://b.localhost:1\r\n").await;
    assert!(head.starts_with("HTTP/1.1 403"), "{head}");
    assert_eq!(a.seen.connections.load(Ordering::SeqCst), 0);
    assert_eq!(rig.front.connected(&WorkspaceId::new("a").unwrap()), 0);
}

#[tokio::test]
async fn closing_the_front_ends_its_websockets_and_frees_its_port() {
    let rig = rig();
    let a = Server::start("alpha").await;
    rig.running.start("a", Some(a.addr), Flavour::CodeServer);
    let h = host(&rig, "a");
    let (mut stream, _) = upgrade(&rig, &h, "").await;
    let addr = rig.front.local_addr();
    rig.front.close().await;
    let mut buf = [0_u8; 8];
    let end = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut buf))
        .await
        .expect("the socket outlived the front");
    assert!(matches!(end, Ok(0) | Err(_)), "{end:?}");
    assert!(
        TcpListener::bind(addr).await.is_ok(),
        "the port is still held"
    );
    drop(rig.dir);
}
