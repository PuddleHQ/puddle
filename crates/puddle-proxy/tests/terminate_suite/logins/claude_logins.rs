// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

#[tokio::test]
async fn a_claude_login_keeps_the_real_tokens_and_every_later_request_uses_them_through_the_stand_ins()
 {
    let pki = Pki::new();
    let login = claude_login(&pki, true, Arc::new(MemoryStore::new())).await;
    let mut guest = login.rig.guest();
    let mut client = guest.tls(&format!("{TOKEN_HOST}:443"), None).await.unwrap();

    // The code exchange.
    client
        .send(&request(
            "POST",
            TOKEN_HOST,
            "/v1/oauth/token",
            "Content-Type: application/json\r\nAccept-Encoding: gzip\r\n",
            &authorization_code(),
        ))
        .await;
    let response = client.response("POST").await;
    assert_eq!(response.status, 200);
    assert_no_real_token(&response.text());
    let given: Value = serde_json::from_slice(&response.body).unwrap();
    let access = given["access_token"].as_str().unwrap().to_owned();
    let refresh = given["refresh_token"].as_str().unwrap().to_owned();
    assert!(access.starts_with("sk-ant-oat01-") && access.len() == ACCESS_1.len());
    assert!(refresh.starts_with("sk-ant-ort01-") && refresh.len() == REFRESH_1.len());
    assert_eq!(
        given["expires_in"], 28800,
        "the rest of the answer is the service's"
    );
    assert_eq!(given["scope"], "user:inference user:profile");
    assert_eq!(
        response.header("content-length"),
        Some(response.body.len().to_string().as_str())
    );
    assert_eq!(login.registry.len(), 2);
    assert_eq!(login.token.recorded()[0].header("accept-encoding"), None);

    // The workspace's API call: the real token goes out, the stand-in does not.
    assert_eq!(
        api_call(&login, &access).await.as_deref(),
        Some(format!("Bearer {ACCESS_1}").as_str())
    );

    // A refresh with the stand-in: the real refresh token reaches the service, the answer is
    // captured behind the same stand-ins, and the API call now uses the new real token.
    client
        .send(&request(
            "POST",
            TOKEN_HOST,
            "/v1/oauth/token",
            "Content-Type: application/json\r\n",
            &refresh_with(&refresh),
        ))
        .await;
    let response = client.response("POST").await;
    assert_eq!(response.status, 200, "{}", response.text());
    assert_no_real_token(&response.text());
    let again: Value = serde_json::from_slice(&response.body).unwrap();
    assert_eq!(again["access_token"], access.as_str());
    assert_eq!(again["refresh_token"], refresh.as_str());
    let sent: Value = serde_json::from_slice(&login.token.recorded()[1].body).unwrap();
    assert_eq!(sent["refresh_token"], REFRESH_1);
    assert_eq!(sent["client_id"], "9d1c");
    assert_eq!(login.registry.len(), 2);
    assert_eq!(
        api_call(&login, &access).await.as_deref(),
        Some(format!("Bearer {ACCESS_2}").as_str())
    );
    assert!(login.notices.0.lock().unwrap().is_empty());

    // The audit rows and the logs name no token, real or stand-in.
    client.close().await;
    let events = login.rig.events(1).await;
    assert_no_real_token(&format!("{events:?}"));
    let logs = captured_logs();
    assert_no_real_token(&logs);
    assert!(!logs.contains(&access) && !logs.contains(&refresh));
}

#[tokio::test]
async fn a_stand_in_goes_only_toward_its_own_hosts_and_the_refresh_token_only_to_the_token_endpoint()
 {
    let pki = Pki::new();
    let login = claude_login(&pki, true, Arc::new(MemoryStore::new())).await;
    let mut guest = login.rig.guest();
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
    let given: Value = serde_json::from_slice(&client.response("POST").await.body).unwrap();
    let access = given["access_token"].as_str().unwrap();
    let refresh = given["refresh_token"].as_str().unwrap();

    // The refresh stand-in as a header toward the API host: a decrypted host it is not for.
    assert_eq!(
        api_call(&login, refresh).await.as_deref(),
        Some(format!("Bearer {refresh}").as_str()),
        "unchanged"
    );
    // The access stand-in toward a decrypted host that is not the service's.
    let elsewhere = server(&pki, "elsewhere.test", Arc::new(|_| Reply::ok("x"))).await;
    let rig = RigBuilder::new(&pki)
        .bound(vec![TOKEN_HOST, "elsewhere.test"])
        .allow(vec![TOKEN_HOST, "elsewhere.test"])
        .name("elsewhere.test", elsewhere.addr)
        .name(TOKEN_HOST, login.token.addr)
        .injector(TestInjector::new(|_| InjectDecision::PassThrough))
        .stand_ins(&login.registry)
        .exchanges(Arc::new(login.logins.clone()))
        .build();
    let mut other = rig.guest();
    let mut away = other.tls("elsewhere.test:443", None).await.unwrap();
    away.send(&request(
        "GET",
        "elsewhere.test",
        "/",
        &format!("Authorization: Bearer {access}\r\n"),
        "",
    ))
    .await;
    assert_eq!(away.response("GET").await.status, 200);
    away.close().await;
    assert_eq!(
        elsewhere.recorded()[0].header("authorization"),
        Some(format!("Bearer {access}").as_str())
    );
    let events = rig.events(1).await;
    assert!(!events[0].unswapped_stand_ins.is_empty() && !events[0].injected);

    // The refresh token in the body of a request to another path of the token host: not an
    // exchange, so nothing is swapped and the service sees the stand-in (and refuses it).
    client
        .send(&request(
            "POST",
            TOKEN_HOST,
            "/v1/oauth/other",
            "Content-Type: application/json\r\n",
            &refresh_with(refresh),
        ))
        .await;
    assert_eq!(client.response("POST").await.status, 400);
    let sent = login.token.recorded();
    assert!(String::from_utf8_lossy(&sent.last().unwrap().body).contains(refresh));
    assert_no_real_token(&captured_logs());
}

#[tokio::test]
async fn hostile_hg34_a_captured_stand_in_means_nothing_in_another_workspace() {
    let pki = Pki::new();
    let login = claude_login(&pki, true, Arc::new(MemoryStore::new())).await;
    let mut guest = login.rig.guest();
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
    let given: Value = serde_json::from_slice(&client.response("POST").await.body).unwrap();
    let access = given["access_token"].as_str().unwrap().to_owned();
    let refresh = given["refresh_token"].as_str().unwrap().to_owned();

    // The second workspace has stand-ins of its own (none) for the same hosts: what the first
    // one captured goes out from there as the text it is, in a header and in a refresh body.
    let mut other = login.rig.other_guest();
    let mut to_api = other.tls(&format!("{API_HOST}:443"), None).await.unwrap();
    to_api
        .send(&request(
            "GET",
            API_HOST,
            "/v1/messages",
            &format!("Authorization: Bearer {access}\r\n"),
            "",
        ))
        .await;
    assert_eq!(to_api.response("GET").await.status, 200);
    assert_eq!(
        login.api.recorded().last().unwrap().header("authorization"),
        Some(format!("Bearer {access}").as_str())
    );
    let mut to_token = other.tls(&format!("{TOKEN_HOST}:443"), None).await.unwrap();
    to_token
        .send(&request(
            "POST",
            TOKEN_HOST,
            "/v1/oauth/token",
            "Content-Type: application/json\r\n",
            &refresh_with(&refresh),
        ))
        .await;
    assert_eq!(to_token.response("POST").await.status, 400);
    let sent = login.token.recorded();
    assert!(String::from_utf8_lossy(&sent.last().unwrap().body).contains(&refresh));
    assert_no_real_token(&captured_logs());
}

/// Signs in through the proxy and returns what the tool gets.
async fn sign_in(login: &Login) -> terminate_support::Response {
    let mut guest = login.rig.guest();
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
    client.response("POST").await
}

/// What a refused login looks like to the tool and to the user: a `502` that names the reason
/// and carries nothing of the real answer, one notice, nothing kept and nothing swapped.
fn assert_refused(login: &Login, response: &terminate_support::Response, problem: Problem) {
    assert_eq!(response.status, 502);
    assert_eq!(response.header("x-puddle-blocked"), Some("login_not_kept"));
    let all = format!("{response:?}{}", String::from_utf8_lossy(&response.body));
    assert_no_real_token(&all);
    assert!(
        String::from_utf8_lossy(&response.body).contains("Claude Code sign-in"),
        "the tool is told which sign-in: {all}"
    );
    assert_eq!(*login.notices.0.lock().unwrap(), [problem]);
    assert_eq!(login.registry.len(), 0);
}

#[tokio::test]
async fn a_login_whose_token_cannot_be_kept_fails_with_a_notice_and_the_real_token_never_arrives() {
    let pki = Pki::new();
    let login = claude_login(&pki, true, Arc::new(MemoryStore::new())).await;
    // The credential store goes away after the workspace started.
    login.store.break_it();
    let response = sign_in(&login).await;
    assert_refused(&login, &response, Problem::StoreUnavailable);
    assert!(
        String::from_utf8_lossy(&response.body).contains("credential store"),
        "the reason is named"
    );
    // The tool has nothing to use: its real token never left the host.
    assert_eq!(login.registry.len(), 0);
}

/// One token answer from the service, as raw HTTP/1.1.
type Answer = Box<dyn Fn() -> Reply + Send + Sync>;

fn answering(answer: Answer) -> Handler {
    Arc::new(move |_: &Recorded| answer())
}

fn raw_answer(head: &str, body: &str) -> Reply {
    Reply::raw(format!(
        "HTTP/1.1 200 OK\r\n{head}content-length: {}\r\n\r\n{body}",
        body.len()
    ))
}

#[tokio::test]
async fn every_answer_capture_cannot_read_fails_the_login_instead_of_passing_the_real_token() {
    let real = tokens(ACCESS_1, REFRESH_1).to_string();
    let json = "content-type: application/json\r\n";
    let padded = format!(
        r#"{{"access_token":"{ACCESS_1}","refresh_token":"{REFRESH_1}","pad":"{}"}}"#,
        "x".repeat(MAX_EXCHANGE_BODY)
    );
    let cases: Vec<(&str, Answer, Problem)> = vec![
        (
            "compressed",
            Box::new({
                let real = real.clone();
                move || raw_answer(&format!("{json}content-encoding: gzip\r\n"), &real)
            }),
            Problem::UnexpectedAnswer,
        ),
        (
            "larger than a token answer, with a length",
            Box::new(move || raw_answer(json, &padded)),
            Problem::UnexpectedAnswer,
        ),
        (
            "another content type",
            Box::new({
                let real = real.clone();
                move || raw_answer("content-type: text/html\r\n", &real)
            }),
            Problem::UnexpectedAnswer,
        ),
        (
            "not JSON though it says so",
            Box::new(move || raw_answer(json, "not json at all")),
            Problem::UnexpectedAnswer,
        ),
        (
            "bound to a key",
            Box::new(move || {
                let mut body = tokens(ACCESS_1, REFRESH_1);
                body["token_type"] = json!("DPoP");
                raw_answer(json, &body.to_string())
            }),
            Problem::BoundToken,
        ),
        (
            "a token a stand-in cannot copy",
            Box::new(move || {
                raw_answer(
                    json,
                    &tokens("sk-ant-oat01-CANARY with spaces in it", REFRESH_1).to_string(),
                )
            }),
            Problem::UnusableToken,
        ),
        (
            "a new token in a field the profile does not name",
            Box::new(move || {
                let mut body = tokens(ACCESS_1, REFRESH_1);
                body["id_token"] =
                    json!("eyJhbGciOiJub25lIn0.eyJzdWIiOiJ4In0.CANARYsignaturesignature");
                raw_answer(json, &body.to_string())
            }),
            Problem::UnnamedToken,
        ),
        (
            "a token nested in an object",
            Box::new(move || {
                let mut body = tokens(ACCESS_1, REFRESH_1);
                body["data"] = json!({"session_token": "CANARY-nested-session-token-0123456789"});
                raw_answer(json, &body.to_string())
            }),
            Problem::UnnamedToken,
        ),
        (
            "a named field the answer repeats",
            Box::new(move || {
                let body = format!(
                    "access_token={ACCESS_1}&access_token={ACCESS_2}&refresh_token={REFRESH_1}"
                );
                raw_answer("content-type: application/x-www-form-urlencoded\r\n", &body)
            }),
            Problem::UnnamedToken,
        ),
    ];
    for (name, answer, problem) in cases {
        let pki = Pki::new();
        let login =
            claude_login_answering(&pki, true, Arc::new(MemoryStore::new()), answering(answer))
                .await;
        let response = sign_in(&login).await;
        eprintln!("case: {name}");
        assert_refused(&login, &response, problem);
    }
}

#[tokio::test]
async fn an_answer_without_a_length_that_turns_out_too_large_fails_the_login() {
    let pki = Pki::new();
    let big = format!(
        r#"{{"access_token":"{ACCESS_1}","refresh_token":"{REFRESH_1}","pad":"{}"}}"#,
        "x".repeat(MAX_EXCHANGE_BODY)
    );
    let chunked = Reply::raw(format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ntransfer-encoding: chunked\r\n\r\n{:x}\r\n{big}\r\n0\r\n\r\n",
        big.len()
    ));
    let login = claude_login_answering(
        &pki,
        true,
        Arc::new(MemoryStore::new()),
        Arc::new(move |_: &Recorded| chunked.clone()),
    )
    .await;
    let response = sign_in(&login).await;
    assert_refused(&login, &response, Problem::UnexpectedAnswer);
}

#[tokio::test]
async fn an_answer_with_lifetimes_in_token_named_fields_still_passes_capture() {
    let pki = Pki::new();
    let login = claude_login_answering(
        &pki,
        true,
        Arc::new(MemoryStore::new()),
        answering(Box::new(|| {
            let mut body = tokens(ACCESS_1, REFRESH_1);
            body["refresh_token_expires_in"] = json!(15_897_600);
            body["token_type"] = json!("Bearer");
            raw_answer("content-type: application/json\r\n", &body.to_string())
        })),
    )
    .await;
    let response = sign_in(&login).await;
    assert_eq!(response.status, 200);
    assert_no_real_token(&String::from_utf8_lossy(&response.body));
    assert!(login.notices.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn with_capture_off_the_real_token_goes_to_the_workspace_and_nothing_is_decrypted_for_it() {
    let pki = Pki::new();
    let login = claude_login(&pki, false, Arc::new(MemoryStore::new())).await;
    assert!(login.logins.hosts().is_empty());
    let mut guest = login.rig.guest();
    let mut client = guest.tls(&format!("{TOKEN_HOST}:443"), None).await.unwrap();
    client
        .send(&request(
            "POST",
            TOKEN_HOST,
            "/v1/oauth/token",
            "Content-Type: application/json\r\nAccept-Encoding: gzip\r\n",
            &authorization_code(),
        ))
        .await;
    let response = client.response("POST").await;
    let given: Value = serde_json::from_slice(&response.body).unwrap();
    assert_eq!(given["access_token"], ACCESS_1);
    assert_eq!(login.registry.len(), 0);
    assert_eq!(
        login.token.recorded()[0].header("accept-encoding"),
        Some("gzip"),
        "nothing is read, so nothing is changed"
    );
    assert!(
        login
            .store
            .get(&puddle_secrets::StoredId::new("x").unwrap())
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn the_stand_ins_a_workspace_still_holds_after_a_restart_work_again() {
    let pki = Pki::new();
    let first = claude_login(&pki, true, Arc::new(MemoryStore::new())).await;
    let mut guest = first.rig.guest();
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
    let given: Value = serde_json::from_slice(&client.response("POST").await.body).unwrap();
    let access = given["access_token"].as_str().unwrap().to_owned();

    // A new start: new registry, new rig, the same credential store.
    let second = claude_login(&pki, true, Arc::clone(&first.store)).await;
    assert_eq!(second.registry.len(), 2);
    assert_eq!(
        api_call(&second, &access).await.as_deref(),
        Some(format!("Bearer {ACCESS_1}").as_str())
    );
}

#[tokio::test]
async fn the_api_key_a_login_creates_is_swapped_in_x_api_key_toward_the_api_host() {
    let pki = Pki::new();
    let login = claude_login(&pki, true, Arc::new(MemoryStore::new())).await;
    // The key endpoint answers on the API host.
    let key_api = server(
        &pki,
        API_HOST,
        Arc::new(|request: &Recorded| {
            if request.target == "/api/oauth/claude_cli/create_api_key" {
                json_reply(&json!({"raw_key": API_KEY}))
            } else {
                Reply::ok("hello")
            }
        }),
    )
    .await;
    let rig = RigBuilder::new(&pki)
        .bound(vec![TOKEN_HOST, API_HOST])
        .allow(vec![TOKEN_HOST, API_HOST])
        .name(TOKEN_HOST, login.token.addr)
        .name(API_HOST, key_api.addr)
        .injector(TestInjector::new(|_| InjectDecision::PassThrough))
        .stand_ins(&login.registry)
        .exchanges(Arc::new(login.logins.clone()))
        .build();
    let mut guest = rig.guest();
    let mut client = guest.tls(&format!("{API_HOST}:443"), None).await.unwrap();
    client
        .send(&request(
            "POST",
            API_HOST,
            "/api/oauth/claude_cli/create_api_key",
            "Authorization: Bearer whatever\r\nContent-Type: application/x-www-form-urlencoded\r\n",
            "",
        ))
        .await;
    let response = client.response("POST").await;
    let given: Value = serde_json::from_slice(&response.body).unwrap();
    let key = given["raw_key"].as_str().unwrap().to_owned();
    assert_ne!(key, API_KEY);
    assert!(key.starts_with("sk-ant-api03-"));
    assert!(
        key.ends_with(&API_KEY[API_KEY.len() - 20..]),
        "the end is kept"
    );
    client
        .send(&request(
            "GET",
            API_HOST,
            "/v1/messages",
            &format!("x-api-key: {key}\r\n"),
            "",
        ))
        .await;
    assert_eq!(client.response("GET").await.status, 200);
    let seen = key_api.recorded();
    assert_eq!(seen.last().unwrap().header("x-api-key"), Some(API_KEY));
    assert_no_real_token(&captured_logs());
}

// ------------------------------------------------------------------------------------------
// GitHub: a form answer for `gh`, a JSON answer for Copilot CLI, Git's Basic credentials.
