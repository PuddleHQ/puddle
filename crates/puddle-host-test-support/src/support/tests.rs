// SPDX-License-Identifier: AGPL-3.0-or-later
use tokio::net::TcpListener;

use super::*;

const SHORT: Duration = Duration::from_millis(300);

async fn serve(parts: Vec<Vec<u8>>, pause: Duration) -> (url::Url, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = url::Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let task = tokio::spawn(async move {
        let (mut conn, _) = listener.accept().await.unwrap();
        let mut seen = [0_u8; 4096];
        let _ = conn.read(&mut seen).await;
        // flake-ok: a scripted server pacing its writes so the client sees separate reads; it waits for nothing.
        for part in parts {
            conn.write_all(&part).await.unwrap();
            conn.flush().await.unwrap();
            tokio::time::sleep(pause).await;
        }
        // Hold the connection open: the test decides when it is over.
        tokio::time::sleep(Duration::from_secs(30)).await;
    });
    (url, task)
}

#[test]
fn dechunk_joins_chunks_and_counts_sizes_in_bytes() {
    // "é" is two bytes; the size says so and the body holds it whole.
    let body = "1\r\na\r\n2\r\n\u{e9}\r\n3;ext=1\r\nbcd\r\n0\r\n\r\n";
    assert_eq!(dechunk(body.as_bytes()).unwrap(), "a\u{e9}bcd".as_bytes());
}

#[test]
fn dechunk_refuses_a_malformed_size_instead_of_truncating() {
    let err = dechunk(b"1\r\na\r\nzz\r\nbb\r\n0\r\n\r\n").unwrap_err();
    assert!(err.contains("malformed chunk size"), "{err}");
}

#[test]
fn dechunk_refuses_a_body_that_stops_before_the_last_chunk() {
    let err = dechunk(b"3\r\nabc\r\n5\r\nab").unwrap_err();
    assert!(err.contains("before its last chunk"), "{err}");
}

#[test]
fn dechunk_refuses_a_chunk_without_its_crlf() {
    let err = dechunk(b"3\r\nabcXX0\r\n\r\n").unwrap_err();
    assert!(err.contains("not followed by CRLF"), "{err}");
}

#[test]
fn a_reply_is_split_on_bytes_so_a_non_utf8_head_cannot_shift_the_body() {
    let mut raw = b"HTTP/1.1 200 OK\r\nX-Junk: ".to_vec();
    raw.extend_from_slice(&[0xff, 0xfe, 0xff]);
    raw.extend_from_slice(b"\r\n\r\n{\"a\":1}");
    let reply = parse_reply(&raw).unwrap();
    assert_eq!((reply.status, reply.body.as_str()), (200, "{\"a\":1}"));
}

#[test]
fn a_chunked_reply_is_reassembled_and_a_broken_one_is_an_error() {
    let ok = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nhi\r\n0\r\n\r\n";
    assert_eq!(parse_reply(ok).unwrap().body, "hi");
    let bad = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nq\r\nhi\r\n0\r\n\r\n";
    assert!(
        parse_reply(bad)
            .unwrap_err()
            .contains("malformed chunk size")
    );
}

#[tokio::test]
#[should_panic(expected = "no complete answer within")]
async fn an_exchange_that_never_finishes_panics() {
    let (url, _server) = serve(
        vec![b"HTTP/1.1 200 OK\r\n\r\npart".to_vec()],
        Duration::ZERO,
    )
    .await;
    let api = Api::new(&url, "t");
    let head = format!("GET /api/stalls HTTP/1.1\r\nHost: {}\r\n\r\n", api.addr);
    api.exchange(head.as_bytes(), b"", SHORT).await;
}

#[tokio::test]
async fn events_decodes_a_character_split_across_reads() {
    let record = "data: {\"name\":\"x\u{e9}y\"}\n\n".as_bytes().to_vec();
    let at = record.iter().position(|b| *b == 0xc3).unwrap() + 1;
    let parts = vec![record[..at].to_vec(), record[at..].to_vec()];
    let (url, _server) = serve(parts, Duration::from_millis(100)).await;
    let mut events = Events::over(
        TcpStream::connect(url.socket_addrs(|| None).unwrap()[0])
            .await
            .unwrap(),
    );
    // The server reads one request first.
    events.stream.write_all(b"go").await.unwrap();
    let event = events.until(|_| true, Duration::from_secs(5)).await;
    assert_eq!(event["name"], "x\u{e9}y");
}

#[tokio::test]
async fn events_skips_a_keep_alive_comment_and_reads_chunked_framing() {
    let head = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
    let ka = b": ka\n\n";
    let rec = "data: {\"n\":\"\u{e9}\"}\n\n".as_bytes();
    // The record is split in the middle of the two-byte character, across two chunks.
    let cut = rec.iter().position(|b| *b == 0xc3).unwrap() + 1;
    let mut framed = Vec::new();
    for piece in [&ka[..], &rec[..cut], &rec[cut..]] {
        framed.extend_from_slice(format!("{:x}\r\n", piece.len()).as_bytes());
        framed.extend_from_slice(piece);
        framed.extend_from_slice(b"\r\n");
    }
    let (url, _server) = serve(vec![head, framed], Duration::from_millis(50)).await;
    let api = Api::new(&url, "t");
    let mut events = api.events().await;
    let event = events.until(|_| true, Duration::from_secs(5)).await;
    assert_eq!(event["n"], "\u{e9}");
    assert_eq!(events.seen.len(), 1, "the comment is not an event");
}

#[tokio::test]
#[should_panic(expected = "event data is not JSON")]
async fn events_panics_on_a_data_record_that_is_not_json() {
    let (url, _server) = serve(
        vec![b"data: {\"ok\":1}\n\ndata: not json\n\n".to_vec()],
        Duration::ZERO,
    )
    .await;
    let mut events = Events::over(
        TcpStream::connect(url.socket_addrs(|| None).unwrap()[0])
            .await
            .unwrap(),
    );
    events.stream.write_all(b"go").await.unwrap();
    events
        .until(|e| e["never"] == 1, Duration::from_secs(5))
        .await;
}

/// Answers one request after `delay`, then closes; returns the request it read.
async fn answer_late(delay: Duration) -> (url::Url, tokio::task::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = url::Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let task = tokio::spawn(async move {
        let (mut conn, _) = listener.accept().await.unwrap();
        let mut seen = [0_u8; 4096];
        let n = conn.read(&mut seen).await.unwrap();
        // flake-ok: a scripted server standing in for a slow safety check; the client's bound is far above the delay.
        tokio::time::sleep(delay).await;
        conn.write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\n\r\n")
            .await
            .unwrap();
        String::from_utf8_lossy(&seen[..n]).into_owned()
    });
    (url, task)
}

#[tokio::test]
async fn delete_within_waits_for_a_slow_answer_and_sends_the_body() {
    let (url, server) = answer_late(Duration::from_millis(200)).await;
    let api = Api::new(&url, "t");
    let reply = api
        .delete_within(
            "/api/workspaces/w",
            Some("{\"confirm\":true}"),
            Duration::from_secs(10),
        )
        .await;
    assert_eq!(reply.status, 202);
    let request = server.await.unwrap();
    assert!(
        request.starts_with("DELETE /api/workspaces/w HTTP/1.1"),
        "{request}"
    );
    assert!(request.ends_with("{\"confirm\":true}"), "{request}");
}

#[tokio::test]
#[should_panic(expected = "no complete answer within")]
async fn delete_within_gives_up_at_its_own_bound() {
    let (url, _server) = answer_late(Duration::from_secs(30)).await;
    let api = Api::new(&url, "t");
    api.delete_within("/api/workspaces/w", None, SHORT).await;
}

#[test]
fn scratch_dir_gives_a_folder_that_exists_and_goes_with_its_guard() {
    let dir = scratch_dir();
    let path = dir.path().to_path_buf();
    assert!(path.is_dir());
    drop(dir);
    assert!(!path.exists());
}

#[test]
fn scratch_dir_uses_the_system_folder_when_the_runner_set_tmpdir_or_no_ram_mount_exists() {
    for (tmpdir_set, shm) in [(true, "/dev/shm"), (false, "/no/such/ram/mount")] {
        let dir = scratch_dir_in(tmpdir_set, shm);
        assert!(dir.path().is_dir());
        assert!(
            !dir.path().starts_with("/no/such"),
            "{}",
            dir.path().display()
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn scratch_dir_prefers_a_writable_ram_mount_when_the_runner_set_no_tmpdir() {
    // Where /dev/shm is not a writable tmpfs (a Docker default is), the folder is the system one.
    let dir = scratch_dir_in(false, "/dev/shm");
    assert_eq!(
        dir.path().starts_with("/dev/shm"),
        is_ram_mount("/dev/shm"),
        "{}",
        dir.path().display()
    );
}

#[cfg(target_os = "linux")]
#[test]
fn a_ram_mount_is_a_writable_executable_tmpfs_of_that_name() {
    let table = "\
36 25 0:32 / /dev/shm rw,nosuid,nodev shared:4 - tmpfs tmpfs rw
37 25 0:33 / /run/ro ro,nosuid shared:5 - tmpfs tmpfs ro
38 25 0:34 / /run/noexec rw,noexec shared:6 - tmpfs tmpfs rw
39 25 0:35 / /mnt/disk rw shared:7 - ext4 /dev/sda1 rw
not a mount line
";
    assert!(ram_mount_in(table, "/dev/shm"));
    assert!(!ram_mount_in(table, "/run/ro"), "read-only");
    assert!(!ram_mount_in(table, "/run/noexec"), "no running programs");
    assert!(!ram_mount_in(table, "/mnt/disk"), "not tmpfs");
    assert!(!ram_mount_in(table, "/elsewhere"), "no such mount");
    assert!(!ram_mount_in("", "/dev/shm"));
}

#[test]
fn a_global_settings_save_names_every_required_key() {
    let filled: Value =
        serde_json::from_str(&fill_settings_keys("PUT", "/api/settings", "{}")).unwrap();
    for key in [
        "vscode_server",
        "ui",
        "tools",
        "limits",
        "workspace_defaults",
    ] {
        assert!(filled[key].is_object(), "{key}: {filled}");
    }
    let layer = &filled["workspace_defaults"];
    assert!(layer["memory"].is_null() && layer.get("memory").is_some());
    assert!(layer["editor"].is_object());
    assert!(layer["local_toggles"]["company_network"].is_null());
    assert!(layer["local_toggles"].get("company_network").is_some());
}

#[test]
fn a_workspace_override_save_names_the_overrides_layer_only() {
    let filled: Value = serde_json::from_str(&fill_settings_keys(
        "PUT",
        "/api/settings/workspaces/w",
        r#"{"overrides":{"memory":4096}}"#,
    ))
    .unwrap();
    assert_eq!(filled["overrides"]["memory"], 4096, "a named field stays");
    assert!(filled["overrides"].get("cpus").is_some());
    assert!(filled.get("ui").is_none(), "global keys are not added");
}

#[test]
fn a_request_that_is_not_a_settings_save_comes_back_as_it_is() {
    for (method, path, body) in [
        ("PUT", "/api/rules", "{\"a\":1}"),
        ("GET", "/api/settings", "{\"a\":1}"),
        ("PUT", "/api/settings", "not json"),
        ("PUT", "/api/settings", "[1]"),
    ] {
        assert_eq!(
            fill_settings_keys(method, path, body),
            body,
            "{method} {path}"
        );
    }
}

#[test]
fn a_layer_that_is_not_an_object_is_left_alone() {
    let filled: Value = serde_json::from_str(&fill_settings_keys(
        "PUT",
        "/api/settings/workspaces/w",
        r#"{"overrides":5}"#,
    ))
    .unwrap();
    assert_eq!(filled["overrides"], 5);
}

#[tokio::test]
async fn a_settings_save_keeps_the_revision_it_names_and_a_body_that_is_not_an_object() {
    // No server answers: neither case reads the current revision.
    let api = Api::new(&url::Url::parse("http://127.0.0.1:9").unwrap(), "t");
    let named = api.with_current_revision(r#"{"revision":"r7"}"#).await;
    assert_eq!(
        serde_json::from_str::<Value>(&named).unwrap()["revision"],
        "r7"
    );
    assert_eq!(api.with_current_revision("[1,2]").await, "[1,2]");
}

#[tokio::test]
async fn a_settings_save_without_a_revision_gets_the_one_a_read_returns() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = url::Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let server = tokio::spawn(async move {
        let (mut conn, _) = listener.accept().await.unwrap();
        let mut seen = [0_u8; 4096];
        let n = conn.read(&mut seen).await.unwrap();
        let body = r#"{"revision":"r9"}"#;
        conn.write_all(
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
        String::from_utf8_lossy(&seen[..n]).into_owned()
    });
    let api = Api::new(&url, "t");
    let filled = api.with_current_revision(r#"{"ui":{}}"#).await;
    let filled: Value = serde_json::from_str(&filled).unwrap();
    assert_eq!(filled["revision"], "r9");
    assert!(filled["ui"].is_object(), "the save's own fields stay");
    let request = server.await.unwrap();
    assert!(request.starts_with("GET /api/settings "), "{request}");
}

async fn connected(url: &url::Url) -> Events {
    Events::over(
        TcpStream::connect(url.socket_addrs(|| None).unwrap()[0])
            .await
            .unwrap(),
    )
}

#[tokio::test]
#[should_panic(expected = "the event stream ended")]
async fn an_event_stream_the_server_closed_panics_with_what_was_buffered() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = url::Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    tokio::spawn(async move {
        let (mut conn, _) = listener.accept().await.unwrap();
        conn.write_all(b"data: {\"a\":1}\n").await.unwrap();
    });
    let mut events = connected(&url).await;
    events
        .until(|e| e["never"] == 1, Duration::from_secs(5))
        .await;
}

#[tokio::test]
#[should_panic(expected = "event stream: ")]
async fn an_event_stream_that_resets_panics_with_the_error() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = url::Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    tokio::spawn(async move {
        let (conn, _) = listener.accept().await.unwrap();
        // A zero linger turns the close into a reset.
        #[expect(
            deprecated,
            reason = "a reset is the point: only a zero linger makes the close one"
        )]
        conn.set_linger(Some(Duration::ZERO)).unwrap();
        drop(conn);
    });
    let mut events = connected(&url).await;
    events
        .until(|e| e["never"] == 1, Duration::from_secs(5))
        .await;
}

#[tokio::test]
#[should_panic(expected = "timed out; buffer")]
async fn waiting_for_bytes_that_never_come_panics_with_the_buffer() {
    let (url, _server) = serve(vec![b"partial".to_vec()], Duration::ZERO).await;
    let mut events = connected(&url).await;
    events.stream.write_all(b"go").await.unwrap();
    events
        .fill_until(|b| b.ends_with(b"never"), Duration::from_millis(300))
        .await;
}

#[tokio::test]
#[should_panic(expected = "no matching event")]
async fn waiting_for_an_event_that_never_comes_lists_what_was_seen() {
    let (url, _server) = serve(vec![b"data: {\"a\":1}\n\n".to_vec()], Duration::ZERO).await;
    let mut events = connected(&url).await;
    events.stream.write_all(b"go").await.unwrap();
    events
        .until(|e| e["never"] == 1, Duration::from_millis(300))
        .await;
}

#[test]
fn the_log_sink_collects_what_it_is_given_and_flushes() {
    use std::io::Write;
    let logs = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut sink = Sink(Arc::clone(&logs));
    assert_eq!(sink.write(b"abc").unwrap(), 3);
    sink.write_all(b"def").unwrap();
    sink.flush().unwrap();
    assert_eq!(logs.lock().unwrap().as_slice(), b"abcdef");
}

#[test]
fn log_capture_sees_what_the_process_logs() {
    let logs = capture_logs();
    tracing::warn!("a line for the capture");
    assert!(String::from_utf8_lossy(&logs.lock().unwrap()).contains("a line for the capture"));
}

#[test]
fn the_test_certificate_is_given_only_after_give_and_counts_every_ask() {
    use puddle_services::dev_cert::DevCertService as _;
    let cert = TestDevCert::new();
    assert!(cert.guest_cert().is_none());
    assert_eq!(cert.asked(), 1);
    cert.give();
    assert!(cert.guest_cert().is_some());
    assert_eq!(cert.asked(), 2);
    cert.renew();
    assert!(cert.guest_cert().is_some(), "a renewed leaf is made again");
    assert!(matches!(
        cert.status(),
        puddle_services::wire::DevCertificate::Unsupported
    ));
    let trust = cert.trust();
    assert!(!trust.waiting && trust.detail.is_none());
    assert!(matches!(
        trust.dev_certificate,
        puddle_services::wire::DevCertificate::Unsupported
    ));
}

#[test]
fn a_host_without_a_development_certificate_gives_none_and_reports_not_checked() {
    use puddle_services::dev_cert::DevCertService as _;
    assert!(NoDevCert.guest_cert().is_none());
    assert!(matches!(
        NoDevCert.status(),
        puddle_services::wire::DevCertificate::NotChecked
    ));
    let trust = NoDevCert.trust();
    assert!(!trust.waiting && trust.detail.is_none());
    assert!(matches!(
        trust.dev_certificate,
        puddle_services::wire::DevCertificate::NotChecked
    ));
}

#[test]
fn hermetic_options_touch_nothing_of_the_machine_and_named_ids_add_only_the_id_scheme() {
    let hermetic = hermetic_options();
    assert!(hermetic.dev_cert.is_some());
    assert!(hermetic.free_space.is_some());
    assert!(hermetic.host_lookup.is_some());
    assert!(hermetic.front_resolver.is_some());
    assert!(hermetic.secret_store.is_some());
    assert!(hermetic.az_search_path.is_some());
    assert!(hermetic.workspace_ids.is_none(), "ids are random");
    let named = named_id_options();
    assert!(named.workspace_ids.is_some());
    assert!(named.secret_store.is_some());
}

#[test]
fn fixed_space_reports_its_figure() {
    use puddle_host::Space as _;
    assert_eq!(FixedSpace(7).free_bytes().unwrap(), 7);
}

#[test]
fn local_toggles_that_are_not_an_object_are_left_alone() {
    let filled: Value = serde_json::from_str(&fill_settings_keys(
        "PUT",
        "/api/settings",
        r#"{"workspace_defaults":{"local_toggles":5}}"#,
    ))
    .unwrap();
    assert_eq!(filled["workspace_defaults"]["local_toggles"], 5);
}

/// Answers every connection with `{"revision":"r1"}` and sends what each request looked like (the
/// head and the body as read) to the returned channel.
async fn recording_server() -> (url::Url, tokio::sync::mpsc::UnboundedReceiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = url::Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            let (mut conn, _) = listener.accept().await.unwrap();
            let tx = tx.clone();
            tokio::spawn(async move {
                let mut seen = Vec::new();
                let mut chunk = [0_u8; 4096];
                // The request ends where the client stops sending for a moment.
                while let Ok(Ok(n)) =
                    tokio::time::timeout(Duration::from_millis(150), conn.read(&mut chunk)).await
                {
                    if n == 0 {
                        break;
                    }
                    seen.extend_from_slice(&chunk[..n]);
                }
                let body = r#"{"revision":"r1"}"#;
                let _ = conn
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .await;
                let _ = tx.send(String::from_utf8_lossy(&seen).into_owned());
            });
        }
    });
    (url, rx)
}

#[tokio::test]
async fn each_verb_sends_its_method_the_token_and_the_body() {
    let (url, mut seen) = recording_server().await;
    let api = Api::new(&url, "tok");
    assert_eq!(api.get("/api/a").await.status, 200);
    assert_eq!(api.post("/api/b", "{\"x\":1}").await.status, 200);
    assert_eq!(api.put("/api/c", "{\"x\":2}").await.status, 200);
    assert_eq!(api.patch("/api/d", "{\"x\":3}").await.status, 200);
    assert_eq!(api.delete("/api/e", Some("{\"x\":4}")).await.status, 200);
    assert_eq!(api.delete("/api/f", None).await.status, 200);
    assert_eq!(api.post_bytes("/api/g", b"\x1f\x8b").await.status, 200);
    assert_eq!(api.request("GET", "/api/h", None, false).await.status, 200);
    let mut requests = Vec::new();
    for _ in 0..8 {
        requests.push(seen.recv().await.unwrap());
    }
    for (line, body) in [
        ("GET /api/a ", ""),
        ("POST /api/b ", "{\"x\":1}"),
        ("PUT /api/c ", "{\"x\":2}"),
        ("PATCH /api/d ", "{\"x\":3}"),
        ("DELETE /api/e ", "{\"x\":4}"),
        ("DELETE /api/f ", ""),
        ("POST /api/g ", "\u{1f}"),
    ] {
        let request = requests
            .iter()
            .find(|r| r.starts_with(line))
            .unwrap_or_else(|| panic!("no {line} in {requests:?}"));
        assert!(request.contains("Authorization: Bearer tok"), "{request}");
        assert!(request.contains(body), "{request}");
    }
    let open = requests
        .iter()
        .find(|r| r.starts_with("GET /api/h "))
        .unwrap();
    assert!(!open.contains("Authorization"), "{open}");
}

#[tokio::test]
async fn a_global_settings_save_carries_the_revision_a_read_just_returned() {
    let (url, mut seen) = recording_server().await;
    let api = Api::new(&url, "tok");
    assert_eq!(api.put("/api/settings", "{\"ui\":{}}").await.status, 200);
    let first = seen.recv().await.unwrap();
    let second = seen.recv().await.unwrap();
    assert!(first.starts_with("GET /api/settings "), "{first}");
    assert!(second.starts_with("PUT /api/settings "), "{second}");
    assert!(second.contains("\"revision\":\"r1\""), "{second}");
}

#[test]
fn an_answer_with_no_end_of_head_is_an_error_naming_what_came() {
    let err = parse_reply(b"HTTP/1.1 200 OK\r\nHost").unwrap_err();
    assert!(err.contains("no end of head"), "{err}");
    assert!(err.contains("HTTP/1.1 200 OK"), "{err}");
}

#[tokio::test]
async fn the_steps_of_a_workspace_are_its_progress_events_in_order() {
    let (url, _server) = serve(
        vec![
            b"data: {\"type\":\"workspace_progress\",\"workspace\":\"w\",\"step\":\"pull\"}\n\n".to_vec(),
            b"data: {\"type\":\"workspace_progress\",\"workspace\":\"other\",\"step\":\"boot\"}\n\n".to_vec(),
            b"data: {\"type\":\"other\",\"workspace\":\"w\",\"step\":\"nope\"}\n\n".to_vec(),
            b"data: {\"type\":\"workspace_progress\",\"workspace\":\"w\",\"step\":\"done\"}\n\n".to_vec(),
        ],
        Duration::from_millis(30),
    )
    .await;
    let mut events = connected(&url).await;
    events.stream.write_all(b"go").await.unwrap();
    events.until(ended("w"), Duration::from_secs(5)).await;
    assert_eq!(events.steps("w"), ["pull", "done"]);
    assert_eq!(events.steps("other"), ["boot"]);
}
