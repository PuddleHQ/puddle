// SPDX-License-Identifier: AGPL-3.0-or-later
//! A decrypted connection cut with its agent session (the guest's link dropped, the connection
//! still open) leaves the one record the connection would have written: the refusal by a rule,
//! the connect result and the request line, not only the decision made at admission.
#![expect(
    clippy::unwrap_used,
    reason = "a helper outside #[test] fails the test by panicking"
)]
use crate::terminate_support;

use std::sync::Arc;

use puddle_proxy::{RequestRule, RequestRules};
use puddle_types::{
    ConnectionDecision, ConnectionEvent, ConnectionOutcome, ConnectionReason, Methods, PathPattern,
    RequestRuleId,
};
use terminate_support::h2_rig::{H2Server, Script, full, reply};
use terminate_support::{Client, FakeServer, Flaw, Pki, Reply, RigBuilder};

fn refuse_posts(id: i64) -> RequestRules {
    RequestRules::new(vec![
        RequestRule::new(
            RequestRuleId::from_stored(id),
            "api.test",
            Methods::parse(["POST"]).unwrap(),
            PathPattern::parse("/gists").unwrap(),
        )
        .unwrap(),
    ])
}

/// What a cut record must say, whichever protocol the connection spoke.
fn assert_refusal_survived(events: &[ConnectionEvent], id: i64) {
    assert_eq!(events.len(), 1, "one record per connection: {events:?}");
    let event = events.first().unwrap();
    assert_eq!(event.decision, ConnectionDecision::Deny, "{event:?}");
    assert_eq!(event.reason, ConnectionReason::RequestRule, "{event:?}");
    assert_eq!(
        event.request_rule,
        Some(RequestRuleId::from_stored(id)),
        "{event:?}"
    );
    assert_eq!(
        event.outcome,
        Some(ConnectionOutcome::Connected),
        "{event:?}"
    );
    assert!(event.resolved_ip.is_some(), "{event:?}");
    let line = event.http.as_ref().unwrap();
    assert_eq!((line.method(), line.path()), ("POST", "/gists"));
}

#[tokio::test]
async fn an_http_1_connection_cut_after_an_injected_request_keeps_the_binding_and_the_connect_result()
 {
    let pki = Pki::new();
    let server = FakeServer::tls(
        pki.server_config("bound.test", Flaw::None),
        Arc::new(|_| Reply::ok("served")),
    )
    .await;
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .build();
    let mut guest = rig.guest();
    let mut client: Client = guest.tls("bound.test:443", None).await.unwrap();
    client
        .send(b"GET /org/repo HTTP/1.1\r\nHost: bound.test\r\nConnection: keep-alive\r\n\r\n")
        .await;
    assert_eq!(client.response("GET").await.status, 200);

    // The session ends with the connection open and idle: no TLS close, the client is still held.
    drop(guest);
    let events = rig.events_exactly(1).await;
    let event = events.first().unwrap();
    assert!(event.injected, "{event:?}");
    assert_eq!(event.binding_id.as_deref(), Some("binding-1"), "{event:?}");
    assert_eq!(
        event.outcome,
        Some(ConnectionOutcome::Connected),
        "{event:?}"
    );
    assert!(event.resolved_ip.is_some(), "{event:?}");
    assert_eq!(event.http.as_ref().unwrap().path(), "/org/repo");
    drop(client);
}

#[tokio::test]
async fn an_http_2_connection_cut_after_a_refused_stream_keeps_the_refusal_and_the_connect_result()
{
    let pki = Pki::new();
    let script: Script = Arc::new(|_| reply(200, "served"));
    let server = H2Server::recording(&pki, "api.test", script).await;
    let rig = RigBuilder::new(&pki)
        .name("api.test", server.addr)
        .allow(vec!["api.test"])
        .request_rules(refuse_posts(8))
        .build();
    let mut guest = rig.guest();
    let mut client = guest.h2("api.test:443", &[b"h2"]).await;
    let got = client
        .request("POST", "api.test", "/gists", &[], full(bytes::Bytes::new()))
        .await;
    assert_eq!(got.status, 403);
    let early = rig.log.events();
    assert!(early.is_empty(), "the connection is still open: {early:?}");

    drop(guest);
    let events = rig.events_exactly(1).await;
    assert_refusal_survived(&events, 8);
    client.close().await;
}
