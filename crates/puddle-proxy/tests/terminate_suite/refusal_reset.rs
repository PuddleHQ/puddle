// SPDX-License-Identifier: AGPL-3.0-or-later
//! A guest that uploads a large body to a request the proxy refuses inside the decrypted tunnel
//! still reads the refusal: the proxy answers before the body is read, and a stream it dropped
//! while the guest was still writing was reset, which could reach the guest before the answer.
use crate::terminate_support;

use std::sync::Arc;

use puddle_proxy::{RequestRule, RequestRules};
use puddle_types::{Methods, PathPattern, RequestRuleId};
use terminate_support::{FakeServer, Flaw, Pki, Reply, RigBuilder};
use tokio::io::AsyncWriteExt;

const ROUNDS: usize = 100;
const BODY: usize = 4 * 1024 * 1024;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_upload_is_answered_even_when_the_guest_reads_only_after_sending_it() {
    let pki = Pki::new();
    let server = FakeServer::tls(
        pki.server_config("api.test", Flaw::None),
        Arc::new(|_| Reply::ok("served")),
    )
    .await;
    let rule = RequestRule::new(
        RequestRuleId::from_stored(7),
        "api.test",
        Methods::parse(["POST"]).unwrap(),
        PathPattern::parse("/gists").unwrap(),
    )
    .unwrap();
    let rig = RigBuilder::new(&pki)
        .name("api.test", server.addr)
        .allow(vec!["api.test"])
        .request_rules(RequestRules::new(vec![rule]))
        .build();
    let chunk = vec![b'a'; 64 * 1024];
    for round in 0..ROUNDS {
        let mut guest = rig.guest();
        let mut client = guest.tls("api.test:443", None).await.unwrap();
        let head =
            format!("POST /gists HTTP/1.1\r\nHost: api.test\r\nContent-Length: {BODY}\r\n\r\n");
        client.send(head.as_bytes()).await;
        for _ in 0..BODY / chunk.len() {
            if client.stream.write_all(&chunk).await.is_err() {
                break;
            }
        }
        let _ = client.stream.flush().await;
        let answer = client.try_response("POST").await;
        assert_eq!(
            answer.as_ref().map(|answer| answer.status),
            Some(403),
            "round {round}: {answer:?}"
        );
    }
    assert!(server.recorded().is_empty(), "nothing went upstream");
}
