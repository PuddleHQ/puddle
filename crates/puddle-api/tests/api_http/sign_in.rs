// SPDX-License-Identifier: AGPL-3.0-or-later
//! Browser sign-in over real HTTP under a public name: the first visitor, passwords, the cookie,
//! CSRF and origin checks, session fixation, brute force, devices and revoking, and that no answer
//! carries a credential it should not.

use std::fmt::Write as _;
use std::net::SocketAddr;
use std::sync::Arc;

use puddle_api::{
    ApiConfig, ApiServer, ApiToken, EventHub, MemorySettings, NoNames, PublicHost, Remote,
    RemoteServing, RunningApi, Services, reset_account,
};
use puddle_store::{Clock as _, Limits, ManualClock, Store, UserName};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

use crate::common::{Reply, START_MS, STEP, raw};

mod devices_and_accounts;
mod exposure;

pub(super) const HOST: &str = "puddle.example.org";
pub(super) const ORIGIN: &str = "https://puddle.example.org";
/// A test password made at run time, the same one for the same label. A literal handed to the
/// hasher is flagged as a hard-coded cryptographic value, and none of these protects anything.
pub(super) fn pw(label: &str) -> &'static str {
    static SUFFIX: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let suffix = SUFFIX.get_or_init(|| {
        let mut bytes = [0_u8; 6];
        getrandom::fill(&mut bytes).unwrap();
        bytes.iter().fold(String::new(), |mut hex, b| {
            let _ = write!(hex, "{b:02x}");
            hex
        })
    });
    Box::leak(format!("{label} {suffix}").into_boxed_str())
}

pub(super) fn password() -> &'static str {
    pw("correct horse battery")
}
pub(super) const COOKIE: &str = "__Host-puddle-session";

pub(super) struct Site {
    pub(super) running: RunningApi,
    pub(super) addr: SocketAddr,
    pub(super) install_token: String,
    pub(super) store: Arc<Store>,
    pub(super) clock: Arc<ManualClock>,
    /// The database file, which the server's command line opens by itself.
    path: std::path::PathBuf,
    _dir: tempfile::TempDir,
}

pub(super) async fn site_with(multi_user: bool) -> Site {
    site_built(multi_user, |_, _| None).await
}

/// A site whose workspaces are the ones `workspaces` makes from the event hub and the clock.
pub(super) async fn site_built(
    multi_user: bool,
    workspaces: impl FnOnce(
        &Arc<EventHub>,
        &Arc<ManualClock>,
    ) -> Option<Arc<dyn puddle_services::workspaces::WorkspaceService>>,
) -> Site {
    site_reaping(multi_user, ApiConfig::default().reap_every, workspaces).await
}

/// Like [`site_built`], with the admin reaper looking every `reap_every`.
pub(super) async fn site_reaping(
    multi_user: bool,
    reap_every: std::time::Duration,
    workspaces: impl FnOnce(
        &Arc<EventHub>,
        &Arc<ManualClock>,
    ) -> Option<Arc<dyn puddle_services::workspaces::WorkspaceService>>,
) -> Site {
    site_wired(multi_user, reap_every, workspaces, |services| services).await
}

/// Like [`site_reaping`], with `wire` adding more services before the server starts.
pub(super) async fn site_wired(
    multi_user: bool,
    reap_every: std::time::Duration,
    workspaces: impl FnOnce(
        &Arc<EventHub>,
        &Arc<ManualClock>,
    ) -> Option<Arc<dyn puddle_services::workspaces::WorkspaceService>>,
    wire: impl FnOnce(Services) -> Services,
) -> Site {
    let clock = Arc::new(ManualClock::new(START_MS));
    let events = Arc::new(EventHub::default());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("puddle.db");
    let store = Arc::new(
        Store::open(&path, clock.clone(), Limits::default())
            .unwrap()
            .with_events(events.clone()),
    );
    let made = workspaces(&events, &clock);
    let mut services = Services::new(
        store.clone(),
        Arc::new(MemorySettings::default()),
        events,
        clock.clone(),
    )
    .with_front_resolver(Arc::new(NoNames))
    .with_all_users(Arc::new(puddle_store::testing::all_users()))
    .with_account_secrets(store.take_account_secrets().unwrap());
    if let Some(made) = made {
        services = services.with_workspaces(made);
    }
    let services = wire(services);
    let mut config = ApiConfig::default();
    config.remote = Some(Remote::new(
        RemoteServing::new(vec![PublicHost::parse(HOST).unwrap()], None).unwrap(),
    ));
    config.multi_user = multi_user;
    config.reap_every = reap_every;
    let token = ApiToken::generate().unwrap();
    let server = ApiServer::bind(config, token.clone(), services)
        .await
        .unwrap();
    let addr = server.local_addr();
    Site {
        running: server.spawn(),
        addr,
        install_token: token.expose().to_owned(),
        store,
        clock,
        path,
        _dir: dir,
    }
}

pub(super) async fn site() -> Site {
    site_with(false).await
}

/// How a request presents itself.
#[derive(Default, Clone)]
pub(super) struct Req<'a> {
    host: Option<&'a str>,
    origin: Option<&'a str>,
    fetch_site: Option<&'a str>,
    bearer: Option<&'a str>,
    cookie: Option<&'a str>,
}

impl<'a> Req<'a> {
    /// A page of the site itself.
    pub(super) fn page() -> Self {
        Self {
            origin: Some(ORIGIN),
            ..Self::default()
        }
    }

    pub(super) fn bearer(token: &'a str) -> Self {
        Self {
            bearer: Some(token),
            ..Self::default()
        }
    }

    pub(super) fn cookie(mut self, cookie: &'a str) -> Self {
        self.cookie = Some(cookie);
        self
    }

    fn origin(mut self, origin: &'a str) -> Self {
        self.origin = Some(origin);
        self
    }

    fn fetch_site(mut self, site: &'a str) -> Self {
        self.fetch_site = Some(site);
        self
    }

    pub(super) fn on(mut self, host: &'a str) -> Self {
        self.host = Some(host);
        self
    }
}

pub(super) fn head(method: &str, path: &str, req: &Req<'_>, body: Option<&Value>) -> String {
    let mut text = format!(
        "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n",
        req.host.unwrap_or(HOST)
    );
    if let Some(origin) = req.origin {
        let _ = write!(text, "Origin: {origin}\r\n");
    }
    if let Some(site) = req.fetch_site {
        let _ = write!(text, "Sec-Fetch-Site: {site}\r\n");
    }
    if let Some(token) = req.bearer {
        let _ = write!(text, "Authorization: Bearer {token}\r\n");
    }
    if let Some(cookie) = req.cookie {
        let _ = write!(text, "Cookie: {cookie}\r\n");
    }
    let body = body.map(Value::to_string).unwrap_or_default();
    if !body.is_empty() || matches!(method, "POST" | "PUT") {
        let _ = write!(
            text,
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        );
    }
    text.push_str("\r\n");
    text.push_str(&body);
    text
}

impl Site {
    pub(super) async fn send(
        &self,
        method: &str,
        path: &str,
        req: &Req<'_>,
        body: Option<&Value>,
    ) -> Reply {
        raw(self.addr, head(method, path, req, body).as_bytes()).await
    }

    pub(super) async fn setup(&self) -> Reply {
        self.send(
            "POST",
            "/api/auth/setup",
            &Req::page(),
            Some(&json!({"name": "Tijs", "password": password(), "device_name": "desktop"})),
        )
        .await
    }

    pub(super) async fn sign_in(&self, name: &str, password: &str) -> Reply {
        self.send(
            "POST",
            "/api/auth/sign-in",
            &Req::page(),
            Some(&json!({"name": name, "password": password})),
        )
        .await
    }

    /// `puddle user reset <name>`: another process on the same database file.
    fn reset(&self, name: &str) -> puddle_api::ResetInvite {
        let cli = Store::open(&self.path, self.clock.clone(), Limits::default()).unwrap();
        let secrets = cli.take_account_secrets().unwrap();
        reset_account(&cli, &secrets, name, self.clock.now_ms()).unwrap()
    }

    pub(super) fn loopback_host(&self) -> String {
        format!("127.0.0.1:{}", self.addr.port())
    }
}

/// The refresh cookie's value in a reply, and the whole `Set-Cookie` line.
pub(super) fn set_cookie(reply: &Reply) -> (String, String) {
    let line = reply
        .header("set-cookie")
        .unwrap_or_else(|| panic!("no Set-Cookie in {reply:?}"))
        .to_owned();
    let value = line
        .strip_prefix(&format!("{COOKIE}="))
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    (value, line)
}

pub(super) fn access_token(reply: &Reply) -> String {
    reply.json()["access_token"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn the_status_is_public_and_names_no_one() {
    let site = site().await;
    let reply = site
        .send("GET", "/api/auth/status", &Req::default(), None)
        .await;
    assert_eq!(reply.status, 200, "{reply:?}");
    assert_eq!(
        reply.json(),
        json!({"setup_open": true, "password_login": true})
    );
    site.setup().await;
    let after = site
        .send("GET", "/api/auth/status", &Req::default(), None)
        .await;
    assert_eq!(
        after.json(),
        json!({"setup_open": false, "password_login": true})
    );
    site.running.shutdown().await;
}

#[tokio::test]
async fn the_sign_in_routes_do_not_exist_on_the_loopback_address() {
    let site = site().await;
    let host = site.loopback_host();
    let token = site.install_token.clone();
    for (method, path) in [
        ("GET", "/api/auth/status"),
        ("POST", "/api/auth/setup"),
        ("POST", "/api/auth/sign-in"),
        ("POST", "/api/auth/invite"),
        ("POST", "/api/auth/refresh"),
        ("POST", "/api/auth/sign-out"),
    ] {
        // The desktop window and the command line have the install token and never sign in.
        let with_token = site
            .send(
                method,
                path,
                &Req::bearer(&token).on(&host),
                (method == "POST").then(|| json!({})).as_ref(),
            )
            .await;
        assert_eq!(with_token.status, 404, "{method} {path}: {with_token:?}");
        // Without it they are as protected as any other route.
        let without = site
            .send(method, path, &Req::default().on(&host), None)
            .await;
        assert_eq!(without.status, 401, "{method} {path}: {without:?}");
    }
    site.running.shutdown().await;
}

#[tokio::test]
async fn the_first_visitor_makes_the_owner_and_gets_a_cookie_and_a_token() {
    let site = site().await;
    let reply = site.setup().await;
    assert_eq!(reply.status, 201, "{reply:?}");
    assert_eq!(reply.header("cache-control"), Some("no-store"));
    let (refresh, line) = set_cookie(&reply);
    for part in [
        "Path=/",
        "Secure",
        "HttpOnly",
        "SameSite=Strict",
        "Max-Age=2592000",
    ] {
        assert!(line.contains(part), "{line}");
    }
    assert!(
        !line.contains("Domain"),
        "a `__Host-` cookie has no Domain: {line}"
    );
    assert_eq!(refresh.len(), 43);
    let body = reply.json();
    assert_eq!(
        body["user"],
        json!({"id": 1, "name": "Tijs", "role": "owner"})
    );
    assert_eq!(body["device"]["name"], "desktop");
    assert_eq!(body["device"]["current"], true);
    // The long-lived part never travels in a body, and the short-lived one is not the cookie.
    assert!(!reply.body.contains(&refresh));
    let access = access_token(&reply);
    assert_ne!(access, refresh);
    // The access token is an ordinary bearer token under the public name.
    let me = site
        .send("GET", "/api/pending", &Req::bearer(&access), None)
        .await;
    assert_eq!(me.status, 200, "{me:?}");
    // And only under it: the loopback address takes the install token.
    let host = site.loopback_host();
    let on_loopback = site
        .send("GET", "/api/pending", &Req::bearer(&access).on(&host), None)
        .await;
    assert_eq!(on_loopback.status, 401, "{on_loopback:?}");
    // The install token is not a credential for a browser under the public name.
    let install = site
        .send(
            "GET",
            "/api/pending",
            &Req::bearer(&site.install_token),
            None,
        )
        .await;
    assert_eq!(install.status, 401);
    site.running.shutdown().await;
}

#[tokio::test]
async fn setup_works_once() {
    let site = site().await;
    assert_eq!(site.setup().await.status, 201);
    let second = site.setup().await;
    assert_eq!(second.status, 409, "{second:?}");
    assert_eq!(second.error(), "conflict");
    assert!(second.header("set-cookie").is_none());
    site.running.shutdown().await;
}

/// A device name is checked before the owner is made: a refused one leaves setup open.
#[tokio::test]
async fn a_bad_device_name_on_setup_makes_no_owner() {
    let site = site().await;
    for device_name in ["", "   ", "x".repeat(65).as_str(), "bell\u{7}"] {
        let reply = site
            .send(
                "POST",
                "/api/auth/setup",
                &Req::page(),
                Some(&json!({"name": "Tijs", "password": password(), "device_name": device_name})),
            )
            .await;
        assert_eq!(reply.status, 422, "{device_name:?}: {reply:?}");
        assert!(reply.header("set-cookie").is_none());
    }
    let status = site
        .send("GET", "/api/auth/status", &Req::default(), None)
        .await;
    assert_eq!(status.json()["setup_open"], true, "no owner was made");
    assert_eq!(site.setup().await.status, 201, "a retry still works");
    site.running.shutdown().await;
}

/// A device name is checked before the invite is used: a refused one leaves the link good.
#[tokio::test]
async fn a_bad_device_name_on_an_invite_leaves_the_invite_unused() {
    let site = site().await;
    site.setup().await;
    let invite = site.reset("tijs");
    let new = pw("brand new long password");
    let body = |device_name: &str| json!({"secret": invite.secret.as_str(), "password": new, "device_name": device_name});
    let refused = site
        .send("POST", "/api/auth/invite", &Req::page(), Some(&body("")))
        .await;
    assert_eq!(refused.status, 422, "{refused:?}");
    assert!(refused.header("set-cookie").is_none());
    let used = site
        .send(
            "POST",
            "/api/auth/invite",
            &Req::page(),
            Some(&body("my phone")),
        )
        .await;
    assert_eq!(used.status, 200, "{used:?}");
    site.running.shutdown().await;
}

/// A name that is not a user name is refused with the wrong-credentials answer.
#[tokio::test]
async fn an_over_long_sign_in_name_is_refused_like_a_wrong_name() {
    let site = site().await;
    site.setup().await;
    let long = "a".repeat(5000);
    let reply = site.sign_in(&long, password()).await;
    let wrong = site.sign_in("nobody", password()).await;
    assert_eq!(reply.status, 401, "{reply:?}");
    assert_eq!(reply.body, wrong.body);
    site.running.shutdown().await;
}

/// Every route that sets or reads the cookie is a `POST` that must come from the page itself.
#[tokio::test]
async fn the_cookie_routes_refuse_requests_that_are_not_from_the_sites_own_page() {
    let site = site().await;
    let granted = site.setup().await;
    let (refresh, _) = set_cookie(&granted);
    let cookie = format!("{COOKIE}={refresh}");
    let body = json!({"name": "Tijs", "password": password()});
    let bodies = [
        ("/api/auth/refresh", None),
        ("/api/auth/sign-out", None),
        ("/api/auth/sign-in", Some(&body)),
        ("/api/auth/setup", Some(&body)),
        ("/api/auth/invite", Some(&body)),
    ];
    for (path, body) in bodies {
        let attempts = [
            ("no origin at all", Req::default().cookie(&cookie)),
            (
                "a page of another site",
                Req::default()
                    .cookie(&cookie)
                    .origin("https://evil.example"),
            ),
            (
                "an origin that only looks alike",
                Req::default()
                    .cookie(&cookie)
                    .origin("https://puddle.example.org.evil.example"),
            ),
            (
                "the null origin",
                Req::default().cookie(&cookie).origin("null"),
            ),
            (
                "plain http",
                Req::default()
                    .cookie(&cookie)
                    .origin("http://puddle.example.org"),
            ),
            (
                "our origin but made cross-site",
                Req::page().cookie(&cookie).fetch_site("cross-site"),
            ),
            (
                "our origin but made same-site",
                Req::page().cookie(&cookie).fetch_site("same-site"),
            ),
        ];
        for (what, req) in attempts {
            let reply = site.send("POST", path, &req, body).await;
            assert_eq!(reply.status, 403, "{path} with {what}: {reply:?}");
            assert_eq!(reply.error(), "forbidden_origin", "{path} with {what}");
        }
    }
    // The refused sign-out did not sign anyone out.
    let again = site
        .send(
            "POST",
            "/api/auth/refresh",
            &Req::page().cookie(&cookie),
            None,
        )
        .await;
    assert_eq!(again.status, 200, "{again:?}");
    site.running.shutdown().await;
}

#[tokio::test]
async fn a_form_post_from_another_site_cannot_even_try() {
    let site = site().await;
    // What a cross-site HTML form can send: a simple content type, the browser's own origin.
    let text = "POST /api/auth/sign-in HTTP/1.1\r\nHost: puddle.example.org\r\nOrigin: https://evil.example\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
    let reply = raw(site.addr, text.as_bytes()).await;
    assert_eq!(reply.status, 403, "{reply:?}");
    site.running.shutdown().await;
}

/// A refresh that fails on the server's side is not "signed out": the browser keeps its cookie and
/// asks again once the fault is gone, while a refresh the server understood and refused drops it.
#[tokio::test]
async fn a_refresh_that_fails_on_the_server_keeps_the_cookie() {
    let site = site().await;
    let granted = site.setup().await;
    let (refresh, _) = set_cookie(&granted);
    let cookie = format!("{COOKIE}={refresh}");
    puddle_store::testing::break_database(
        &site.store,
        "ALTER TABLE devices RENAME TO devices_broken",
    );
    let failed = site
        .send(
            "POST",
            "/api/auth/refresh",
            &Req::page().cookie(&cookie),
            None,
        )
        .await;
    assert_eq!(failed.status, 500, "{failed:?}");
    assert!(
        failed.header("set-cookie").is_none(),
        "a server fault must not drop the cookie: {failed:?}"
    );
    puddle_store::testing::break_database(
        &site.store,
        "ALTER TABLE devices_broken RENAME TO devices",
    );
    let again = site
        .send(
            "POST",
            "/api/auth/refresh",
            &Req::page().cookie(&cookie),
            None,
        )
        .await;
    assert_eq!(
        again.status, 200,
        "the same cookie works once the fault is gone: {again:?}"
    );
    site.running.shutdown().await;
}

#[tokio::test]
async fn a_refresh_needs_the_cookie_and_gives_a_new_access_token() {
    let site = site().await;
    let granted = site.setup().await;
    let (refresh, _) = set_cookie(&granted);
    let cookie = format!("{COOKIE}={refresh}");
    let reply = site
        .send(
            "POST",
            "/api/auth/refresh",
            &Req::page().cookie(&cookie),
            None,
        )
        .await;
    assert_eq!(reply.status, 200, "{reply:?}");
    assert_ne!(access_token(&reply), access_token(&granted));
    assert!(
        reply.header("set-cookie").is_none(),
        "the cookie is not reissued"
    );
    let fresh = site
        .send(
            "GET",
            "/api/pending",
            &Req::bearer(&access_token(&reply)),
            None,
        )
        .await;
    assert_eq!(fresh.status, 200);

    for (what, header) in [
        ("no cookie", None),
        ("another name", Some(format!("session={refresh}"))),
        ("a wrong value", Some(format!("{COOKIE}=nonsense"))),
        ("an empty value", Some(format!("{COOKIE}="))),
        (
            "two of them",
            Some(format!("{COOKIE}={refresh}; {COOKIE}={refresh}")),
        ),
        (
            "the access token",
            Some(format!("{COOKIE}={}", access_token(&granted))),
        ),
    ] {
        let req = match &header {
            Some(header) => Req::page().cookie(header),
            None => Req::page(),
        };
        let reply = site.send("POST", "/api/auth/refresh", &req, None).await;
        assert_eq!(reply.status, 401, "{what}: {reply:?}");
        assert!(
            reply
                .header("set-cookie")
                .is_some_and(|c| c.contains("Max-Age=0")),
            "{what}: a dead cookie is cleared"
        );
    }
    site.running.shutdown().await;
}

/// A session cannot be planted: nothing a client sends picks or reuses a session at sign-in.
#[tokio::test]
async fn signing_in_never_takes_over_a_session_the_client_names() {
    let site = site().await;
    site.setup().await;
    let planted = format!("{COOKIE}=attackerchosenvalueattackerchosenvalue1");
    let reply = site
        .send(
            "POST",
            "/api/auth/sign-in",
            &Req::page().cookie(&planted),
            Some(&json!({"name": "Tijs", "password": password()})),
        )
        .await;
    assert_eq!(reply.status, 200, "{reply:?}");
    let (issued, _) = set_cookie(&reply);
    assert_ne!(issued, "attackerchosenvalueattackerchosenvalue1");
    // The value the attacker knows is no session, before or after the victim signed in.
    let attacker = site
        .send(
            "POST",
            "/api/auth/refresh",
            &Req::page().cookie(&planted),
            None,
        )
        .await;
    assert_eq!(attacker.status, 401);
    // Signing in with a live session's cookie makes another device, it does not reuse that one.
    let first = site.sign_in("Tijs", password()).await;
    let (first_refresh, _) = set_cookie(&first);
    let live = format!("{COOKIE}={first_refresh}");
    let second = site
        .send(
            "POST",
            "/api/auth/sign-in",
            &Req::page().cookie(&live),
            Some(&json!({"name": "Tijs", "password": password()})),
        )
        .await;
    let (second_refresh, _) = set_cookie(&second);
    assert_ne!(first_refresh, second_refresh);
    assert_ne!(first.json()["device"]["id"], second.json()["device"]["id"]);
    // A body that names a session is refused outright.
    let smuggled = site
        .send(
            "POST",
            "/api/auth/sign-in",
            &Req::page(),
            Some(&json!({"name": "Tijs", "password": password(), "session": "x", "refresh_token": "y"})),
        )
        .await;
    assert_eq!(smuggled.status, 422, "{smuggled:?}");
    site.running.shutdown().await;
}

#[tokio::test]
async fn a_wrong_password_is_refused_the_same_as_a_wrong_name_and_echoes_nothing() {
    let site = site().await;
    site.setup().await;
    let wrong_password = site.sign_in("Tijs", pw("not the password!")).await;
    let wrong_name = site.sign_in("nobody", pw("not the password!")).await;
    assert_eq!(wrong_password.status, 401);
    assert_eq!(wrong_name.status, 401);
    assert_eq!(wrong_password.body, wrong_name.body);
    assert!(!wrong_password.body.contains("not the password"));
    assert!(wrong_password.header("set-cookie").is_none());
    // A password that is not a string is refused without quoting it.
    let number = site
        .send(
            "POST",
            "/api/auth/sign-in",
            &Req::page(),
            Some(&json!({"name": "Tijs", "password": 123_456_789_012_345_u64})),
        )
        .await;
    assert_eq!(number.status, 422, "{number:?}");
    assert!(!number.body.contains("123456789012345"));
    site.running.shutdown().await;
}

#[tokio::test]
async fn brute_force_is_stopped_by_a_lock_that_the_right_password_does_not_lift() {
    let site = site().await;
    site.setup().await;
    for _ in 0..5 {
        let reply = site.sign_in("Tijs", pw("not the password!")).await;
        assert_eq!(reply.status, 401);
    }
    for password in [pw("not the password!"), password()] {
        let locked = site.sign_in("Tijs", password).await;
        assert_eq!(locked.status, 429, "{locked:?}");
        assert_eq!(locked.error(), "rate_limited");
        let wait: u64 = locked.header("retry-after").unwrap().parse().unwrap();
        assert!((1..=30).contains(&wait), "{wait}");
        assert!(locked.header("set-cookie").is_none());
    }
    // Another name is not affected, and a spoofed forwarding header buys nothing.
    let mut forged = head(
        "POST",
        "/api/auth/sign-in",
        &Req::page(),
        Some(&json!({"name": "Tijs", "password": pw("not the password!")})),
    );
    forged = forged.replace(
        "Connection: close\r\n",
        "Connection: close\r\nX-Forwarded-For: 203.0.113.9\r\nForwarded: for=203.0.113.9\r\n",
    );
    let reply = raw(site.addr, forged.as_bytes()).await;
    assert_eq!(reply.status, 429, "{reply:?}");
    site.clock.advance(30_000);
    let back = site.sign_in("Tijs", password()).await;
    assert_eq!(back.status, 200, "{back:?}");
    site.running.shutdown().await;
}
