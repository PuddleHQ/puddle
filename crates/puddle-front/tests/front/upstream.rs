// SPDX-License-Identifier: AGPL-3.0-or-later
//! An editor that resets, fails to write, never answers or is sent bytes that are not HTTP.

use super::*;

#[tokio::test]
async fn an_editor_that_resets_after_its_answer_still_gets_the_answer_through_and_the_end_is_logged()
 {
    let (log, _guard) = capture_logs();
    let rig = rig();
    let h = host(&rig, "a");
    start_editor(
        &rig,
        "a",
        Cut {
            request: format!("GET / HTTP/1.1\r\nhost: {h}\r\n\r\n"),
        },
    );
    let answer = ask(&rig.front, &get(&rig, &h, "/", "")).await;
    assert_eq!((answer.status, answer.text().as_str()), (200, "ok"));
    eventually(
        "the front logged the editor connection's end",
        Duration::from_secs(5),
        || {
            log.text()
                .contains("an editor connection ended with an error")
                .then_some(())
        },
    )
    .await;
}

#[tokio::test]
async fn an_editor_stream_that_fails_at_the_first_write_is_a_502_that_says_it_did_not_answer() {
    let rig = rig();
    start_editor(&rig, "a", Refuses);
    let h = host(&rig, "a");
    let answer = ask(&rig.front, &get(&rig, &h, "/", "")).await;
    assert_eq!(answer.status, 502);
    assert!(
        answer.text().contains("it did not answer"),
        "{}",
        answer.text()
    );
}
#[tokio::test(start_paused = true)]
async fn an_editor_that_never_answers_is_a_502_that_says_it_did_not_answer_in_time() {
    let rig = rig();
    start_editor(&rig, "a", Silent);
    let h = host(&rig, "a");
    let answer = ask_within(
        &rig.front,
        &get(&rig, &h, "/", ""),
        Duration::from_secs(300),
    )
    .await;
    assert_eq!(answer.status, 502);
    assert!(
        answer.text().contains("it did not answer in time"),
        "{}",
        answer.text()
    );
}

#[tokio::test(start_paused = true)]
async fn a_forwarded_port_app_that_answers_after_the_editor_limit_still_gets_its_answer_through() {
    let rig = rig();
    start_editor(&rig, "a", SlowApp);
    rig.running.listens("a", 5173);
    let h = forward_host(&rig, 5173, "a");
    let answer = ask_within(
        &rig.front,
        &get(&rig, &h, "/", ""),
        Duration::from_secs(300),
    )
    .await;
    assert_eq!((answer.status, answer.text().as_str()), (200, "slow"));
}

#[tokio::test]
async fn a_client_that_sends_bytes_that_are_not_http_is_answered_and_its_connection_logged() {
    let (log, _guard) = capture_logs();
    let rig = rig();
    let mut stream = TcpStream::connect(rig.front.local_addr()).await.unwrap();
    stream.write_all(b"\x01\x02\x03\r\n\r\n").await.unwrap();
    let mut raw = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), stream.read_to_end(&mut raw))
        .await
        .expect("the front did not close the connection")
        .unwrap();
    assert!(
        String::from_utf8_lossy(&raw).starts_with("HTTP/1.1 400"),
        "{raw:?}"
    );
    eventually(
        "the front logged the connection's end",
        Duration::from_secs(5),
        || {
            log.text()
                .contains("a front connection ended with an error")
                .then_some(())
        },
    )
    .await;
}

#[tokio::test]
async fn connections_that_have_all_ended_do_not_count_against_the_next_one() {
    // Both ends of every connection live in this process.
    let limit = puddle_fd_limit::raise_open_file_limit(puddle_fd_limit::Reach::Soft);
    assert!(
        limit.allows(3 * puddle_front::MAX_CONNECTIONS as u64),
        "{limit:?}"
    );
    let rig = rig();
    let mut open = Vec::new();
    for _ in 0..puddle_front::MAX_CONNECTIONS {
        open.push(TcpStream::connect(rig.front.local_addr()).await.unwrap());
    }
    drop(open);
    // The front reaps in its loop: a connection made before it is done is refused and answered with
    // nothing, so ask again until one gets an answer.
    let request = get(&rig, &host(&rig, "none"), "/whoami", "");
    let raw = puddle_test_kit::eventually_async(
        "a connection after the ended ones is answered",
        Duration::from_secs(10),
        || async {
            let mut stream = TcpStream::connect(rig.front.local_addr()).await.ok()?;
            stream.write_all(request.as_bytes()).await.ok()?;
            let mut raw = Vec::new();
            tokio::time::timeout(Duration::from_secs(2), stream.read_to_end(&mut raw))
                .await
                .ok()?
                .ok()?;
            (!raw.is_empty()).then_some(raw)
        },
    )
    .await;
    let head = String::from_utf8_lossy(&raw);
    assert!(head.starts_with("HTTP/1.1 404"), "{head}");
}
