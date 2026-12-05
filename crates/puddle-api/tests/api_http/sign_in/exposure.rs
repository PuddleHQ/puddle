// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a signed-in browser can read, session names in a URL, and the routes without accounts.

use super::*;

/// No answer to a signed-in browser carries a password, a hash, a refresh token or an invite:
/// not the lists, not the errors, not a body echoing what was sent.
#[tokio::test]
async fn nothing_a_signed_in_browser_can_read_carries_a_credential() {
    let site = site().await;
    let granted = site.setup().await;
    let (refresh, _) = set_cookie(&granted);
    let access = access_token(&granted);
    let second = site.sign_in("Tijs", password()).await;
    let (refresh_two, _) = set_cookie(&second);
    let secrets = [
        password(),
        "argon2",
        refresh.as_str(),
        refresh_two.as_str(),
        "$argon2id",
    ];
    let mut answers = Vec::new();
    for path in [
        "/api/devices",
        "/api/auth/status",
        "/api/auth/methods",
        "/api/health",
        "/api/pending",
        "/api/settings",
        "/api/audit",
        "/api/pending",
        "/api/rules",
        "/api/openapi.json",
    ] {
        answers.push((
            path,
            site.send("GET", path, &Req::bearer(&access), None).await,
        ));
    }
    answers.push((
        "refresh",
        site.send(
            "POST",
            "/api/auth/refresh",
            &Req::page().cookie(&format!("{COOKIE}={refresh}")),
            None,
        )
        .await,
    ));
    answers.push((
        "weak password",
        site.send(
            "PUT",
            "/api/auth/password",
            &Req::bearer(&access),
            Some(&json!({"current": password(), "new": "short"})),
        )
        .await,
    ));
    answers.push((
        "wrong password",
        site.send(
            "PUT",
            "/api/auth/password",
            &Req::bearer(&access),
            Some(&json!({"current": pw("wrong password here"), "new": "short"})),
        )
        .await,
    ));
    for (path, reply) in &answers {
        let text = format!("{reply:?}");
        for secret in secrets {
            assert!(!text.contains(secret), "{path} carries a secret");
        }
        if *path != "refresh" {
            assert!(reply.header("set-cookie").is_none(), "{path} sets a cookie");
        }
    }
    // The access token itself appears in no answer but a sign-in's.
    for (path, reply) in &answers {
        if *path != "refresh" {
            assert!(
                !reply.body.contains(&access),
                "{path} repeats the access token"
            );
        }
    }
    site.running.shutdown().await;
}

#[tokio::test]
async fn a_request_naming_a_session_in_a_url_or_a_header_is_not_a_session() {
    let site = site().await;
    let granted = site.setup().await;
    let (refresh, _) = set_cookie(&granted);
    let access = access_token(&granted);
    // Neither the cookie value nor a query parameter stands in for the bearer token.
    let cookie_only = format!("{COOKIE}={refresh}");
    for req in [
        Req::default().cookie(&cookie_only),
        Req::bearer(&refresh),
        Req::default(),
    ] {
        let reply = site.send("GET", "/api/devices", &req, None).await;
        assert_eq!(reply.status, 401, "{reply:?}");
    }
    let in_url = site
        .send(
            "GET",
            &format!("/api/devices?access_token={access}"),
            &Req::default(),
            None,
        )
        .await;
    assert_eq!(in_url.status, 401);
    site.running.shutdown().await;
}

#[tokio::test]
async fn with_remote_serving_off_there_is_nobody_to_sign_in_to() {
    let events = Arc::new(EventHub::default());
    let clock = Arc::new(ManualClock::new(START_MS));
    let store = Arc::new(Store::open_in_memory(clock.clone(), Limits::default()).unwrap());
    let services = Services::new(
        store.clone(),
        Arc::new(MemorySettings::default()),
        events,
        clock,
    )
    .with_account_secrets(store.take_account_secrets().unwrap());
    let token = ApiToken::generate().unwrap();
    let server = ApiServer::bind(ApiConfig::default(), token.clone(), services)
        .await
        .unwrap();
    let addr = server.local_addr();
    let running = server.spawn();
    let host = format!("127.0.0.1:{}", addr.port());
    let reply = raw(
        addr,
        head(
            "GET",
            "/api/auth/status",
            &Req::bearer(token.expose()).on(&host),
            None,
        )
        .as_bytes(),
    )
    .await;
    assert_eq!(reply.status, 404, "{reply:?}");
    let public = raw(
        addr,
        head("GET", "/api/auth/status", &Req::default(), None).as_bytes(),
    )
    .await;
    assert_eq!(public.status, 421, "a public name is refused: {public:?}");
    running.shutdown().await;
}

#[tokio::test]
async fn without_accounts_the_routes_answer_unavailable() {
    let clock = Arc::new(ManualClock::new(START_MS));
    let store = Arc::new(Store::open_in_memory(clock.clone(), Limits::default()).unwrap());
    let services = Services::new(
        store,
        Arc::new(MemorySettings::default()),
        Arc::new(EventHub::default()),
        clock,
    )
    .with_front_resolver(Arc::new(NoNames));
    let mut config = ApiConfig::default();
    config.remote = Some(Remote::new(
        RemoteServing::new(vec![PublicHost::parse(HOST).unwrap()], None).unwrap(),
    ));
    let server = ApiServer::bind(config, ApiToken::generate().unwrap(), services)
        .await
        .unwrap();
    let addr = server.local_addr();
    let running = server.spawn();
    let reply = raw(
        addr,
        head("GET", "/api/auth/status", &Req::default(), None).as_bytes(),
    )
    .await;
    assert_eq!(reply.status, 503, "{reply:?}");
    // And no bearer token is ever accepted under the public name.
    let token = raw(
        addr,
        head("GET", "/api/health", &Req::bearer("anything"), None).as_bytes(),
    )
    .await;
    assert_eq!(token.status, 401);
    running.shutdown().await;
}

/// A terminal's WebSocket made for a signed-in browser closes when that browser is signed out.
#[tokio::test]
async fn signing_a_device_out_closes_its_open_terminal() {
    a_signed_out_device_closes_its_terminal(false).await;
}

/// The same while the session is still opening, which waits for the workspace to start.
#[tokio::test]
async fn signing_a_device_out_closes_a_terminal_that_is_still_opening() {
    a_signed_out_device_closes_its_terminal(true).await;
}

async fn a_signed_out_device_closes_its_terminal(opening: bool) {
    let mut config = ApiConfig::default();
    config.remote = Some(Remote::new(
        RemoteServing::new(vec![PublicHost::parse(HOST).unwrap()], None).unwrap(),
    ));
    let api = crate::common::start_with(config).await;
    let made = api
        .send(
            "POST",
            "/api/workspaces",
            Some(&json!({"name": "box", "repositories": [{"url": "https://github.com/acme/api.git"}]})),
        )
        .await;
    assert_eq!(made.status, 202, "{made:?}");
    api.workspaces.idle().await;
    let send = |method: &'static str, path: String, req: Req<'static>, body: Option<Value>| {
        let addr = api.addr;
        async move { raw(addr, head(method, &path, &req, body.as_ref()).as_bytes()).await }
    };
    let credentials = json!({"name": "Tijs", "password": password()});
    let one = send(
        "POST",
        "/api/auth/setup".into(),
        Req::page(),
        Some(credentials.clone()),
    )
    .await;
    assert_eq!(one.status, 201, "{one:?}");
    let two = send(
        "POST",
        "/api/auth/sign-in".into(),
        Req::page(),
        Some(credentials),
    )
    .await;
    let (access_one, access_two) = (access_token(&one), access_token(&two));
    let access_one: &'static str = Box::leak(access_one.into_boxed_str());
    let access_two: &'static str = Box::leak(access_two.into_boxed_str());
    let made = send(
        "POST",
        "/api/workspaces/box/terminals".into(),
        Req::bearer(access_one),
        Some(json!({"cols": 80, "rows": 24})),
    )
    .await;
    assert_eq!(made.status, 201, "{made:?}");
    let (terminal, ticket) = (
        made.json()["terminal"].as_u64().unwrap(),
        made.json()["ticket"].as_str().unwrap().to_owned(),
    );
    if opening {
        api.terminals.hang_next_open();
    }
    let mut socket = crate::common::RawSocket::open(
        api.addr,
        &format!("/api/workspaces/box/terminals/{terminal}"),
        Some(HOST),
        &format!(
            "{}, ticket.{ticket}",
            puddle_services::terminals::SUBPROTOCOL
        ),
    )
    .await;
    let id = one.json()["device"]["id"].as_i64().unwrap();
    let revoked = send(
        "DELETE",
        format!("/api/devices/{id}"),
        Req::bearer(access_two),
        None,
    )
    .await;
    assert_eq!(revoked.status, 204, "{revoked:?}");
    assert_eq!(socket.read_close().await, 1008);
    // The host waits for the page's close before it drops the connection.
    socket.answer_close_after_a_pause().await;
    api.running.shutdown().await;
}
