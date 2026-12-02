// SPDX-License-Identifier: AGPL-3.0-or-later
//! I tests of captured logins through the real proxy: a login made in the workspace ends with the
//! real tokens on the host and stand-ins in the workspace, the stand-ins are swapped back toward
//! the service's hosts and nowhere else, a refresh works with them, and a login that cannot be
//! captured still works. Fake servers stand in for Claude Code's and GitHub's.
#![expect(
    clippy::unwrap_used,
    reason = "helpers outside #[test] functions fail the test by panicking"
)]
use crate::terminate_support;

use std::sync::{Arc, Mutex, PoisonError};

use bytes::Bytes;
use http_body_util::BodyExt as _;
use puddle_logins::{LoginNotices, Logins, Problem, Profile, builtin};
use puddle_proxy::{InjectDecision, MAX_EXCHANGE_BODY, StandIns};
use puddle_secrets::{MemoryStore, SecretStore};
use puddle_types::WorkspaceId;
use serde_json::{Value, json};
use terminate_support::h2_rig::{H2Server, Reply as H2Reply, Script, full};
use terminate_support::{
    Client, FakeServer, Flaw, Handler, Pki, Recorded, Reply, Rig, RigBuilder, TestInjector,
    captured_logs,
};

pub(crate) const TOKEN_HOST: &str = "platform.claude.com";
const API_HOST: &str = "api.anthropic.com";

pub(crate) const ACCESS_1: &str =
    "sk-ant-oat01-CANARY-access-one-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
pub(crate) const REFRESH_1: &str =
    "sk-ant-ort01-CANARY-refresh-one-bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const ACCESS_2: &str =
    "sk-ant-oat01-CANARY-access-two-cccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const REFRESH_2: &str =
    "sk-ant-ort01-CANARY-refresh-two-dddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
const API_KEY: &str = "sk-ant-api03-CANARY-key-eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee-the-last-twenty";

const GH_TOKEN: &str = "gho_CANARYgithub0123456789abcdefghijkl";

const REALS: [&str; 6] = [ACCESS_1, REFRESH_1, ACCESS_2, REFRESH_2, API_KEY, GH_TOKEN];

#[derive(Default)]
struct Notices(Mutex<Vec<Problem>>);

impl LoginNotices for Notices {
    fn problem(&self, _: &WorkspaceId, _: &Profile, problem: Problem) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(problem);
    }
}

fn json_reply(value: &Value) -> Reply {
    let body = value.to_string();
    Reply::raw(format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    ))
}

fn form_reply(body: &str) -> Reply {
    Reply::raw(format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/x-www-form-urlencoded; charset=utf-8\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    ))
}

fn error_reply(status: u16) -> Reply {
    Reply::status(
        status,
        "content-type: application/json\r\n",
        r#"{"error":"invalid_grant"}"#,
    )
}

fn tokens(access: &str, refresh: &str) -> Value {
    json!({
        "token_type": "Bearer",
        "access_token": access,
        "expires_in": 28800,
        "refresh_token": refresh,
        "scope": "user:inference user:profile",
        "account": {"uuid": "u-1"},
    })
}

/// Claude Code's token endpoint: a code exchange gets the first tokens, a refresh with the first
/// refresh token gets the second, anything else is an error.
fn claude_token_server() -> Handler {
    Arc::new(|request: &Recorded| {
        let Ok(body) = serde_json::from_slice::<Value>(&request.body) else {
            return error_reply(400);
        };
        match body.get("grant_type").and_then(Value::as_str) {
            Some("authorization_code") => json_reply(&tokens(ACCESS_1, REFRESH_1)),
            Some("refresh_token")
                if body.get("refresh_token").and_then(Value::as_str) == Some(REFRESH_1) =>
            {
                json_reply(&tokens(ACCESS_2, REFRESH_2))
            }
            _ => error_reply(400),
        }
    })
}

pub(crate) struct Login {
    pub(crate) rig: Rig,
    logins: Logins,
    registry: Arc<StandIns>,
    store: Arc<MemoryStore>,
    notices: Arc<Notices>,
    token: FakeServer,
    api: FakeServer,
}

fn workspace() -> WorkspaceId {
    WorkspaceId::new("box").unwrap()
}

async fn server(pki: &Pki, name: &str, handler: Handler) -> FakeServer {
    FakeServer::tls(pki.server_config(name, Flaw::None), handler).await
}

fn logins_on(
    registry: &Arc<StandIns>,
    store: &Arc<MemoryStore>,
    enabled: bool,
) -> (Logins, Arc<Notices>) {
    let notices = Arc::new(Notices::default());
    let logins = Logins::new(
        workspace(),
        enabled,
        builtin(),
        Arc::clone(registry),
        store.clone(),
        notices.clone(),
        puddle_logins::Marker::none(),
    );
    (logins, notices)
}

pub(crate) async fn claude_login(pki: &Pki, enabled: bool, store: Arc<MemoryStore>) -> Login {
    claude_login_answering(pki, enabled, store, claude_token_server()).await
}

async fn claude_login_answering(
    pki: &Pki,
    enabled: bool,
    store: Arc<MemoryStore>,
    token_handler: Handler,
) -> Login {
    let token = server(pki, TOKEN_HOST, token_handler).await;
    let api = server(pki, API_HOST, Arc::new(|_| Reply::ok("hello"))).await;
    let registry = Arc::new(StandIns::new());
    let (logins, notices) = logins_on(&registry, &store, enabled);
    logins.load().await;
    let rig = RigBuilder::new(pki)
        .bound(vec![TOKEN_HOST, API_HOST, "elsewhere.test"])
        .allow(vec![TOKEN_HOST, API_HOST, "elsewhere.test"])
        .name(TOKEN_HOST, token.addr)
        .name(API_HOST, api.addr)
        .injector(TestInjector::new(|_| InjectDecision::PassThrough))
        .stand_ins(&registry)
        .exchanges(Arc::new(logins.clone()))
        .build();
    Login {
        rig,
        logins,
        registry,
        store,
        notices,
        token,
        api,
    }
}

pub(crate) fn request(method: &str, host: &str, path: &str, extra: &str, body: &str) -> Vec<u8> {
    format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\n{extra}Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

pub(crate) fn authorization_code() -> String {
    json!({"grant_type": "authorization_code", "code": "fakecode", "code_verifier": "v", "state": "s"})
        .to_string()
}

fn refresh_with(token: &str) -> String {
    json!({"grant_type": "refresh_token", "refresh_token": token, "client_id": "9d1c"}).to_string()
}

/// A request that should carry a token to the API host, and the `Authorization` it arrived with.
pub(crate) async fn api_call(login: &Login, bearer: &str) -> Option<String> {
    let mut guest = login.rig.guest();
    let mut client = guest.tls(&format!("{API_HOST}:443"), None).await.unwrap();
    client
        .send(&request(
            "GET",
            API_HOST,
            "/v1/messages",
            &format!("Authorization: Bearer {bearer}\r\n"),
            "",
        ))
        .await;
    assert_eq!(client.response("GET").await.status, 200);
    let seen = login.api.recorded();
    seen.last()
        .unwrap()
        .header("authorization")
        .map(str::to_owned)
}

fn assert_no_real_token(text: &str) {
    for real in REALS {
        assert!(!text.contains(real), "{real} leaked: {text}");
    }
    assert!(!text.contains("CANARY"), "a canary leaked: {text}");
}

mod claude_logins;
mod github_logins;
mod h2_and_spliced_hosts;
