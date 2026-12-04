// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;
use crate::bound_port;
use tokio::net::TcpListener;

/// Listens on a loopback port; answers each connection with what `reply` makes of the request it
/// read, then closes. Returns the client for it and the requests it will have seen.
fn serving(reply: impl Fn(&str) -> Vec<u8> + Send + 'static) -> Api {
    let (listener, port) = bound_port();
    listener.set_nonblocking(true).unwrap();
    let listener = TcpListener::from_std(listener).unwrap();
    tokio::spawn(async move {
        while let Ok((mut conn, _)) = listener.accept().await {
            let mut buf = vec![0_u8; 8192];
            let n = conn.read(&mut buf).await.unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..n]).into_owned();
            let _ = conn.write_all(&reply(&request)).await;
            let _ = conn.shutdown().await;
        }
    });
    Api::from_url(&format!("http://127.0.0.1:{port}/"), "tok")
}

fn ok(body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

#[test]
fn a_client_takes_the_address_from_a_loopback_url() {
    let api = Api::from_url("http://127.0.0.1:8080/", "t");
    assert_eq!(api.addr, "127.0.0.1:8080");
    assert_eq!(api.token, "t");
}

#[test]
#[should_panic(expected = "not a loopback http URL: https://x/")]
fn a_url_that_is_not_plain_http_is_refused() {
    let _ = Api::from_url("https://x/", "t");
}

#[tokio::test]
async fn a_call_sends_the_verb_path_token_and_body_and_reads_the_json_answer() {
    let api = serving(|request| {
        let sent_ok = request.starts_with("POST /api/x HTTP/1.1\r\n")
            && request.contains("Authorization: Bearer tok\r\n")
            && request.contains("Content-Length: 9\r\n")
            && request.ends_with("{\"a\":\"b\"}");
        ok(if sent_ok { "{\"seen\":true}" } else { "{}" })
    });
    let (status, body) = api
        .call("POST", "/api/x", Some(&serde_json::json!({"a": "b"})))
        .await;
    assert_eq!((status, body["seen"].as_bool()), (200, Some(true)));
}

#[tokio::test]
async fn a_call_without_a_body_sends_an_empty_one_and_a_non_json_answer_is_null() {
    let api = serving(|request| {
        assert!(request.contains("Content-Length: 0\r\n"), "{request}");
        b"HTTP/1.1 404 Not Found\r\n\r\nnot json".to_vec()
    });
    assert_eq!(api.call("GET", "/nope", None).await, (404, Value::Null));
}

#[tokio::test]
async fn a_chunked_answer_is_joined_before_it_is_parsed() {
    let api = serving(|_| {
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n7\r\n{\"a\":[1\r\n4\r\n,2]}\r\n0\r\n\r\n"
            .to_vec()
    });
    let (status, body) = api.call("GET", "/c", None).await;
    assert_eq!((status, body), (200, serde_json::json!({"a": [1, 2]})));
}

#[tokio::test]
#[should_panic(expected = "no status in")]
async fn an_answer_with_no_status_fails_the_test() {
    let api = serving(|_| b"garbage".to_vec());
    let _ = api.call("GET", "/x", None).await;
}

#[tokio::test]
async fn a_workspace_is_read_from_its_path() {
    let api = serving(|request| {
        assert!(request.starts_with("GET /api/workspaces/w1 "), "{request}");
        ok("{\"id\":\"w1\"}")
    });
    assert_eq!(api.workspace("w1").await["id"], "w1");
}

#[tokio::test]
#[should_panic(expected = "assertion `left == right` failed")]
async fn a_workspace_that_the_api_refuses_fails_the_test() {
    let api = serving(|_| b"HTTP/1.1 500 Oops\r\n\r\n{}".to_vec());
    let _ = api.workspace("w1").await;
}

fn event(json: &str) -> String {
    format!("data: {json}\n\n")
}

/// An event stream: the 200 head, then each record, then the connection stays open (the server task
/// holds it until the test ends).
fn streaming(records: Vec<String>) -> Api {
    let (listener, port) = bound_port();
    listener.set_nonblocking(true).unwrap();
    let listener = TcpListener::from_std(listener).unwrap();
    tokio::spawn(async move {
        if let Ok((mut conn, _)) = listener.accept().await {
            let mut buf = vec![0_u8; 4096];
            let _ = conn.read(&mut buf).await;
            let _ = conn
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n")
                .await;
            for record in records {
                let _ = conn.write_all(record.as_bytes()).await;
            }
            std::future::pending::<()>().await;
        }
    });
    Api::from_url(&format!("http://127.0.0.1:{port}/"), "tok")
}

#[tokio::test]
async fn the_end_of_one_workspaces_operation_is_found_among_other_events() {
    let api = streaming(vec![
        ": keep-alive\n\n".to_owned(),
        event("not json"),
        event(r#"{"type":"workspace_progress","workspace":"w1","step":"pulling"}"#),
        event(r#"{"type":"workspace_progress","workspace":"w2","step":"done"}"#),
        event(r#"{"type":"other","workspace":"w1","step":"done"}"#),
        event(r#"{"type":"workspace_progress","workspace":"w1","step":"failed","error":"x"}"#),
    ]);
    let mut events = api.events().await;
    let end = events.ended("w1", Duration::from_secs(5)).await;
    assert_eq!(end["step"], "failed");
    assert_eq!(end["error"], "x");
}

#[tokio::test]
async fn an_event_that_arrives_after_the_wait_began_is_read() {
    let (listener, port) = bound_port();
    listener.set_nonblocking(true).unwrap();
    let listener = TcpListener::from_std(listener).unwrap();
    tokio::spawn(async move {
        let (mut conn, _) = listener.accept().await.unwrap();
        let mut buf = vec![0_u8; 4096];
        let _ = conn.read(&mut buf).await;
        // The head and half a record arrive together, the rest of the record later.
        conn.write_all(b"HTTP/1.1 200 OK\r\n\r\ndata: {\"type\":\"workspace_prog")
            .await
            .unwrap();
        // flake-ok: simulated latency between the halves of one event
        tokio::time::sleep(Duration::from_millis(50)).await;
        conn.write_all(b"ress\",\"workspace\":\"w\",\"step\":\"done\"}\n\n")
            .await
            .unwrap();
        std::future::pending::<()>().await;
    });
    let mut events = Api::from_url(&format!("http://127.0.0.1:{port}"), "t")
        .events()
        .await;
    assert_eq!(
        events.ended("w", Duration::from_secs(5)).await["step"],
        "done"
    );
}

#[tokio::test]
#[should_panic(expected = "HTTP/1.1 401")]
async fn an_event_stream_the_api_refuses_fails_the_test() {
    let api = serving(|_| b"HTTP/1.1 401 Unauthorized\r\n\r\n".to_vec());
    let _ = api.events().await;
}

#[tokio::test]
#[should_panic(expected = "the event stream ended")]
async fn a_stream_that_ends_before_the_event_fails_the_test() {
    let api = serving(|_| b"HTTP/1.1 200 OK\r\n\r\n".to_vec());
    let mut events = api.events().await;
    let _ = events.ended("w", Duration::from_secs(5)).await;
}

#[tokio::test(start_paused = true)]
#[should_panic(expected = "nothing more within")]
async fn a_silent_stream_fails_the_test_at_the_deadline() {
    let api = streaming(Vec::new());
    let mut events = api.events().await;
    let _ = events.ended("w", Duration::from_secs(2)).await;
}

#[tokio::test]
#[should_panic(expected = "event stream:")]
async fn a_reset_stream_fails_the_test_with_the_error() {
    let (listener, port) = bound_port();
    listener.set_nonblocking(true).unwrap();
    let listener = TcpListener::from_std(listener).unwrap();
    tokio::spawn(async move {
        let (mut conn, _) = listener.accept().await.unwrap();
        let mut buf = vec![0_u8; 4096];
        let _ = conn.read(&mut buf).await;
        conn.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
        // flake-ok: simulated latency: the reset comes after the reader is waiting
        tokio::time::sleep(Duration::from_millis(100)).await;
        // A zero linger turns the close into a reset.
        conn.set_zero_linger().unwrap();
    });
    let mut events = Api::from_url(&format!("http://127.0.0.1:{port}"), "t")
        .events()
        .await;
    let _ = events.ended("w", Duration::from_secs(5)).await;
}

#[test]
fn dechunk_stops_at_the_last_chunk_or_at_a_size_that_is_not_hex() {
    assert_eq!(dechunk("3\r\nabc\r\n2\r\nde\r\n0\r\n\r\nignored"), "abcde");
    assert_eq!(dechunk("3\r\nabc\r\nzz\r\nde\r\n"), "abc");
    // A chunk cut short keeps what arrived.
    assert_eq!(dechunk("9\r\nabc"), "abc");
    assert_eq!(dechunk(""), "");
}
