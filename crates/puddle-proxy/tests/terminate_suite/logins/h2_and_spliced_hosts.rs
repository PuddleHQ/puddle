// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

#[tokio::test]
#[expect(clippy::too_many_lines, reason = "one story, read top to bottom")]
async fn over_http2_a_claude_login_is_captured_and_swapped_the_same_way() {
    let pki = Pki::new();
    let token_script: Script = Arc::new(|seen| {
        let body: Value = serde_json::from_slice(&seen.body).unwrap_or_default();
        let value = match body.get("grant_type").and_then(Value::as_str) {
            Some("authorization_code") => tokens(ACCESS_1, REFRESH_1),
            Some("refresh_token")
                if body.get("refresh_token").and_then(Value::as_str) == Some(REFRESH_1) =>
            {
                tokens(ACCESS_2, REFRESH_2)
            }
            _ => json!({"error": "invalid_grant"}),
        };
        let text = value.to_string();
        let reply: H2Reply = http::Response::builder()
            .status(200)
            .header("content-type", "application/json")
            .body(
                http_body_util::Full::new(Bytes::from(text))
                    .map_err(|never| match never {})
                    .boxed_unsync(),
            )
            .unwrap();
        reply
    });
    let token = H2Server::recording(&pki, TOKEN_HOST, token_script).await;
    let api_script: Script = Arc::new(|_| terminate_support::h2_rig::reply(200, "ok"));
    let api = H2Server::recording(&pki, API_HOST, api_script).await;
    let registry = Arc::new(StandIns::new());
    let (logins, notices) = logins_on(&registry, &Arc::new(MemoryStore::new()), true);
    let rig = RigBuilder::new(&pki)
        .bound(vec![TOKEN_HOST, API_HOST])
        .allow(vec![TOKEN_HOST, API_HOST])
        .name(TOKEN_HOST, token.addr)
        .name(API_HOST, api.addr)
        .injector(TestInjector::new(|_| InjectDecision::PassThrough))
        .stand_ins(&registry)
        .exchanges(Arc::new(logins))
        .build();
    let mut guest = rig.guest();
    let mut client = guest
        .h2(&format!("{TOKEN_HOST}:443"), &[b"h2", b"http/1.1"])
        .await;
    let got = client
        .request(
            "POST",
            TOKEN_HOST,
            "/v1/oauth/token",
            &[
                ("content-type", "application/json"),
                ("accept-encoding", "gzip, br"),
            ],
            full(Bytes::from(authorization_code())),
        )
        .await;
    assert_eq!(got.status, 200);
    assert_no_real_token(&got.text());
    let given: Value = serde_json::from_slice(&got.body).unwrap();
    let access = given["access_token"].as_str().unwrap().to_owned();
    let refresh = given["refresh_token"].as_str().unwrap().to_owned();
    assert_eq!(
        got.header("content-length"),
        Some(got.body.len().to_string().as_str())
    );
    assert_eq!(token.recorded()[0].header("accept-encoding"), None);

    let mut api_client = guest.h2(&format!("{API_HOST}:443"), &[b"h2"]).await;
    let call = api_client
        .request(
            "GET",
            API_HOST,
            "/v1/messages",
            &[("authorization", &format!("Bearer {access}"))],
            full(Bytes::new()),
        )
        .await;
    assert_eq!(call.status, 200);
    assert_eq!(
        api.recorded()[0].header("authorization"),
        Some(format!("Bearer {ACCESS_1}").as_str())
    );

    let refreshed = client
        .request(
            "POST",
            TOKEN_HOST,
            "/v1/oauth/token",
            &[("content-type", "application/json")],
            full(Bytes::from(refresh_with(&refresh))),
        )
        .await;
    assert_eq!(refreshed.status, 200);
    let again: Value = serde_json::from_slice(&refreshed.body).unwrap();
    assert_eq!(again["access_token"], access.as_str());
    let sent: Value = serde_json::from_slice(&token.recorded()[1].body).unwrap();
    assert_eq!(sent["refresh_token"], REFRESH_1);
    let call = api_client
        .request(
            "GET",
            API_HOST,
            "/v1/messages",
            &[("authorization", &format!("Bearer {access}"))],
            full(Bytes::new()),
        )
        .await;
    assert_eq!(call.status, 200);
    assert_eq!(
        api.recorded()[1].header("authorization"),
        Some(format!("Bearer {ACCESS_2}").as_str())
    );
    assert!(notices.0.lock().unwrap().is_empty());
    assert_no_real_token(&captured_logs());
}

#[tokio::test]
async fn over_http2_a_login_capture_cannot_keep_fails_the_same_way() {
    let cases: [(&str, Option<&str>, Value, Problem); 3] = [
        (
            "store down",
            None,
            tokens(ACCESS_1, REFRESH_1),
            Problem::StoreUnavailable,
        ),
        (
            "compressed",
            Some("gzip"),
            tokens(ACCESS_1, REFRESH_1),
            Problem::UnexpectedAnswer,
        ),
        (
            "unnamed token",
            None,
            {
                let mut body = tokens(ACCESS_1, REFRESH_1);
                body["id_token"] = json!("CANARY-id-token-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
                body
            },
            Problem::UnnamedToken,
        ),
    ];
    for (name, encoding, body, problem) in cases {
        let pki = Pki::new();
        let token_script: Script = Arc::new(move |_| {
            let mut builder = http::Response::builder()
                .status(200)
                .header("content-type", "application/json");
            if let Some(encoding) = encoding {
                builder = builder.header("content-encoding", encoding);
            }
            let reply: H2Reply = builder
                .body(
                    http_body_util::Full::new(Bytes::from(body.to_string()))
                        .map_err(|never| match never {})
                        .boxed_unsync(),
                )
                .unwrap();
            reply
        });
        let token = H2Server::recording(&pki, TOKEN_HOST, token_script).await;
        let registry = Arc::new(StandIns::new());
        let store = Arc::new(MemoryStore::new());
        let (logins, notices) = logins_on(&registry, &store, true);
        if name == "store down" {
            store.break_it();
        }
        let rig = RigBuilder::new(&pki)
            .bound(vec![TOKEN_HOST])
            .allow(vec![TOKEN_HOST])
            .name(TOKEN_HOST, token.addr)
            .injector(TestInjector::new(|_| InjectDecision::PassThrough))
            .stand_ins(&registry)
            .exchanges(Arc::new(logins))
            .build();
        let mut guest = rig.guest();
        let mut client = guest
            .h2(&format!("{TOKEN_HOST}:443"), &[b"h2", b"http/1.1"])
            .await;
        let got = client
            .request(
                "POST",
                TOKEN_HOST,
                "/v1/oauth/token",
                &[("content-type", "application/json")],
                full(Bytes::from(authorization_code())),
            )
            .await;
        eprintln!("case: {name}");
        assert_eq!(got.status, 502);
        assert_eq!(got.header("x-puddle-blocked"), Some("login_not_kept"));
        assert_no_real_token(&got.text());
        assert_eq!(*notices.0.lock().unwrap(), [problem]);
        assert_eq!(registry.len(), 0);
    }
}

/// A workspace with Claude's login (capture `enabled` or not) and one more allowed host,
/// `spliced.test`, that is not decrypted and whose server is returned.
async fn login_beside_a_spliced_host(pki: &Pki, enabled: bool) -> (Rig, FakeServer, FakeServer) {
    let token = server(pki, TOKEN_HOST, claude_token_server()).await;
    let spliced = server(
        pki,
        "spliced.test",
        Arc::new(|_| Reply::ok("the real thing")),
    )
    .await;
    let registry = Arc::new(StandIns::new());
    let (logins, _) = logins_on(&registry, &Arc::new(MemoryStore::new()), enabled);
    logins.load().await;
    let rig = RigBuilder::new(pki)
        .bound(vec![TOKEN_HOST, API_HOST])
        .allow(vec![TOKEN_HOST, API_HOST, "spliced.test"])
        .name(TOKEN_HOST, token.addr)
        .name("spliced.test", spliced.addr)
        .injector(TestInjector::new(|_| InjectDecision::PassThrough))
        .stand_ins(&registry)
        .exchanges(Arc::new(logins))
        .build();
    (rig, token, spliced)
}

/// `CONNECT authority`, then a TLS handshake that trusts the fake internet and asks for `sni`.
async fn handshake_asking_for(
    rig: &Rig,
    pki: &Pki,
    authority: &str,
    sni: &str,
) -> (
    terminate_support::Guest,
    std::io::Result<terminate_support::TlsStream>,
) {
    let mut guest = rig.guest();
    let (code, reader) = guest.connect_to(authority).await;
    assert_eq!(code, 200);
    let config = terminate_support::Guest::client_config(std::slice::from_ref(&pki.root), &[]);
    let result = tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(
            rustls::pki_types::ServerName::try_from(sni.to_owned()).unwrap(),
            reader,
        )
        .await;
    // The guest stays with the caller: dropping it would cut the route under the record.
    (guest, result)
}

#[tokio::test]
async fn a_tunnel_to_another_host_that_asks_for_the_token_endpoint_is_refused() {
    let pki = Pki::new();
    let (rig, token, spliced) = login_beside_a_spliced_host(&pki, true).await;
    // Another name, another port: the proxy does not decrypt either, and the hello names the
    // token endpoint, so no refresh token or code can go to the real server unswapped.
    let mut guests = Vec::new();
    for authority in ["spliced.test:443", "spliced.test:8443"] {
        let (guest, refused) = handshake_asking_for(&rig, &pki, authority, TOKEN_HOST).await;
        assert!(refused.is_err(), "{authority}: the guest gets an alert");
        guests.push(guest);
    }
    let events = rig.events(2).await;
    for event in events {
        assert_eq!(event.reason.to_string(), "token_endpoint_spliced");
        assert_eq!(event.decision, puddle_types::ConnectionDecision::Blocked);
    }
    assert_eq!(token.accepted(), 0);
    assert_eq!(spliced.accepted(), 2, "connected, but never sent the hello");
    assert!(spliced.recorded().is_empty());
}

#[tokio::test]
async fn another_name_in_a_spliced_tunnel_and_the_decrypted_endpoint_itself_still_work() {
    let pki = Pki::new();
    let (rig, token, spliced) = login_beside_a_spliced_host(&pki, true).await;
    // Spliced and honest: the server's own certificate, no refusal.
    let mut other = rig.guest();
    let mut client = other
        .tls_trusting("spliced.test:443", std::slice::from_ref(&pki.root))
        .await
        .unwrap();
    assert_eq!(
        client.get("spliced.test", "/").await.text(),
        "the real thing"
    );
    drop(client);
    // A tunnel to the token endpoint itself is decrypted, as before.
    let mut guest = rig.guest();
    let mut client = guest.tls(&format!("{TOKEN_HOST}:443"), None).await.unwrap();
    client
        .send(&request(
            "POST",
            TOKEN_HOST,
            "/v1/oauth/token",
            "Content-Type: application/json\r\n",
            &authorization_code(),
        ))
        .await;
    assert_eq!(client.response("POST").await.status, 200);
    assert_eq!(spliced.recorded().len(), 1);
    assert_eq!(token.recorded().len(), 1);
    drop(client);
    for event in rig.events(2).await {
        assert_ne!(event.reason.to_string(), "token_endpoint_spliced");
    }
}

#[tokio::test]
async fn with_capture_off_a_tunnel_that_asks_for_the_token_endpoint_is_left_alone() {
    let pki = Pki::new();
    let (rig, token, _spliced) = login_beside_a_spliced_host(&pki, false).await;
    // Nothing is swapped for this workspace, so there is nothing to protect.
    let (_guest, result) = handshake_asking_for(&rig, &pki, "spliced.test:443", TOKEN_HOST).await;
    assert!(
        result.is_err(),
        "the server's certificate is for another name"
    );
    assert_eq!(rig.events(1).await[0].reason.to_string(), "rule");
    assert_eq!(token.accepted(), 0);
}

#[tokio::test]
async fn a_host_decrypted_only_because_everything_is_asks_for_the_token_endpoint_in_vain() {
    let pki = Pki::new();
    let token = server(&pki, TOKEN_HOST, claude_token_server()).await;
    let free = server(&pki, "free.test", Arc::new(|_| Reply::ok("free"))).await;
    let registry = Arc::new(StandIns::new());
    let (logins, _) = logins_on(&registry, &Arc::new(MemoryStore::new()), true);
    logins.load().await;
    let rig = RigBuilder::new(&pki)
        .bound(vec![TOKEN_HOST, API_HOST])
        .allow(vec![TOKEN_HOST, API_HOST, "free.test"])
        .name(TOKEN_HOST, token.addr)
        .name("free.test", free.addr)
        .injector(TestInjector::new(|_| InjectDecision::PassThrough))
        .stand_ins(&registry)
        .exchanges(Arc::new(logins))
        .decrypting_all(true, &[])
        .build();
    let (_guest, refused) = handshake_asking_for(&rig, &pki, "free.test:443", TOKEN_HOST).await;
    assert!(refused.is_err());
    let event = rig.events(1).await.remove(0);
    assert_eq!(event.reason.to_string(), "token_endpoint_spliced");
    assert_eq!(event.decision, puddle_types::ConnectionDecision::Blocked);
    assert_eq!(free.accepted(), 0);
}

/// A hello that reaches the proxy in two TLS records cannot be parsed from the first one, so the
/// connection is passed through; the token endpoint named in it is refused all the same.
#[tokio::test]
async fn a_hello_split_over_two_records_that_asks_for_the_token_endpoint_is_refused() {
    use rustls::pki_types::ServerName;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let pki = Pki::new();
    let token = server(&pki, TOKEN_HOST, claude_token_server()).await;
    let free = server(&pki, "free.test", Arc::new(|_| Reply::ok("free"))).await;
    let registry = Arc::new(StandIns::new());
    let (logins, _) = logins_on(&registry, &Arc::new(MemoryStore::new()), true);
    logins.load().await;
    let rig = RigBuilder::new(&pki)
        .bound(vec![TOKEN_HOST, API_HOST])
        .allow(vec![TOKEN_HOST, API_HOST, "free.test"])
        .name(TOKEN_HOST, token.addr)
        .name("free.test", free.addr)
        .injector(TestInjector::new(|_| InjectDecision::PassThrough))
        .stand_ins(&registry)
        .exchanges(Arc::new(logins))
        .decrypting_all(true, &[])
        .build();
    let config = terminate_support::Guest::client_config(std::slice::from_ref(&pki.root), &[]);
    let mut client = rustls::ClientConnection::new(
        Arc::new(config),
        ServerName::try_from(TOKEN_HOST.to_owned()).unwrap(),
    )
    .unwrap();
    let mut record = Vec::new();
    client.write_tls(&mut record).unwrap();
    // One handshake record, cut into two.
    let (header, payload) = record.split_at(5);
    let (first, second) = payload.split_at(20);
    let records: Vec<Vec<u8>> = [first, second]
        .iter()
        .map(|part| {
            let mut wire = header[..3].to_vec();
            wire.extend_from_slice(&u16::try_from(part.len()).unwrap().to_be_bytes());
            wire.extend_from_slice(part);
            wire
        })
        .collect();
    let mut guest = rig.guest();
    let (code, mut reader) = guest.connect_to("free.test:443").await;
    assert_eq!(code, 200);
    // The second record follows once the proxy has read the first on its own.
    reader.get_mut().write_all(&records[0]).await.unwrap();
    reader.get_mut().flush().await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    reader.get_mut().write_all(&records[1]).await.unwrap();
    let mut answer = Vec::new();
    // An alert or a reset: either way the hello never reaches the server.
    let _ = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        reader.read_to_end(&mut answer),
    )
    .await;
    let event = rig.events(1).await.remove(0);
    assert_eq!(event.reason.to_string(), "token_endpoint_spliced");
    assert_eq!(event.decision, puddle_types::ConnectionDecision::Blocked);
    assert!(free.recorded().is_empty());
}
