// SPDX-License-Identifier: AGPL-3.0-or-later
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::time::Duration;

use puddle_store::{Limits, ManualClock, UserName};
use puddle_types::{EgressRequest, Host, SuffixAllows};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::*;
use crate::events::EventHub;
use crate::openapi;
use crate::server::{ApiConfig, ApiServer, RunningApi, Services};
use crate::settings::MemorySettings;
use crate::token::ApiToken;
use puddle_secrets::MemoryStore;
use puddle_services::learned::LearnedService as _;
use puddle_services::{
    credentials::FakeCredentials, fake_workspaces::FakeWorkspaces, learned::FakeLearned,
};

const TOKEN_STEP: Duration = Duration::from_secs(10);

fn ann_principal(user: UserId) -> Principal {
    Principal {
        user,
        role: Role::User,
        via: Via::Device(DeviceId::from_stored(1)),
    }
}

/// Every operation the contract lists, plus the contract itself, as `(method, path)`.
fn operations() -> Vec<(Method, String)> {
    let spec = serde_json::to_value(openapi()).unwrap();
    let mut out = vec![(Method::GET, "/api/openapi.json".to_owned())];
    for (path, item) in spec["paths"].as_object().unwrap() {
        for method in item.as_object().unwrap().keys() {
            out.push((method.to_uppercase().parse().unwrap(), path.clone()));
        }
    }
    out
}

#[test]
fn every_route_declares_an_action_and_a_resource() {
    let operations = operations();
    assert_eq!(
        operations.len(),
        openapi::committed_operation_count() + 1,
        "every committed operation and the contract itself"
    );
    let missing: Vec<String> = operations
        .iter()
        .filter(|(method, path)| declaration(method, path).is_none())
        .map(|(method, path)| format!("{method} {path}"))
        .collect();
    assert!(
        missing.is_empty(),
        "routes with no declaration: {missing:?}"
    );
    // A path parameter the declaration names is one the route has.
    for (method, path) in &operations {
        if let Some(Declared {
            target: Target::Workspace(name),
            ..
        }) = declaration(method, path)
        {
            assert!(path.contains(&format!("{{{name}}}")), "{method} {path}");
        }
    }
    assert_eq!(declaration(&Method::GET, "/api/nothing-here"), None);
}

/// The resource a path names by its first parameter, from the path alone.
fn named_by(path: &str) -> Option<Target> {
    Some(match path {
        "/api/workspaces/{id}/terminals/{terminal}" => Target::Ticket,
        p if p.starts_with("/api/workspaces/{id}") => Target::Workspace("id"),
        p if p.starts_with("/api/settings/workspaces/{workspace}") => {
            Target::Workspace("workspace")
        }
        p if p.starts_with("/api/pending/{id}") => Target::Pending,
        p if p.starts_with("/api/rules/{id}") => Target::Rule,
        p if p.starts_with("/api/request-rules/{id}") => Target::RequestRule,
        _ => return None,
    })
}

/// The converse of [`every_route_declares_an_action_and_a_resource`]: a route whose path names a
/// workspace, a request or a rule declares exactly that resource, so the check looks it up for the
/// principal (a route under a workspace's path declared as the principal's own collection would
/// run with no owner check), and only such a route declares one. Every other route with a
/// parameter is listed here by hand: its id is looked up in the principal's own collection by
/// the handler, or the route is the owner's alone, so a new one has to be placed on purpose.
#[test]
fn every_route_that_names_a_resource_declares_it_and_no_other_does() {
    let mut by_hand: Vec<String> = Vec::new();
    for (method, path) in operations() {
        let declared = declaration(&method, &path).unwrap();
        if let Some(target) = named_by(&path) {
            assert_eq!(declared.target, target, "{method} {path}");
            continue;
        }
        assert!(
            matches!(
                declared.target,
                Target::Own | Target::Install | Target::Service
            ),
            "{method} {path} declares {:?}, which its path does not name",
            declared.target
        );
        if path.contains('{') {
            by_hand.push(format!("{method} {path} {:?}", declared.target));
        }
    }
    by_hand.sort();
    assert_eq!(
        by_hand,
        [
            "DELETE /api/admin/users/{id} Install",
            "DELETE /api/credentials/stored/{id} Own",
            "DELETE /api/devices/{id} Own",
            "DELETE /api/env/{name} Own",
            "DELETE /api/identities/{id} Own",
            "DELETE /api/proxy-sign-in-questions/{host} Install",
            "DELETE /api/proxy-sign-ins/{proxy} Install",
            "DELETE /api/rule-sets/{id} Own",
            "DELETE /api/safety-copies/{name} Install",
            "GET /api/identities/{id} Own",
            "GET /api/rule-sets/{id}/entries Own",
            "POST /api/admin/users/{id}/invite Install",
            "POST /api/orphan-volumes/{id}/restore Install",
            "PUT /api/consents/{kind} Install",
            "PUT /api/env/{name} Own",
            "PUT /api/identities/{id} Own",
            "PUT /api/identities/{id}/default Own",
            "PUT /api/proxy-sign-in-questions/{host} Install",
            "PUT /api/rule-sets/{id} Own",
            "PUT /api/rule-sets/{id}/entry-switch Own",
            "PUT /api/rule-sets/{id}/switch Own",
        ]
    );
}

/// The reads across every user's data take the install's `AllUsers`, which the host takes before
/// it serves. The server's own jobs (the admin screen, the restore preview) hold it through the
/// files in `PLUMBING`; no other code in this crate (the request handlers, the event stream)
/// names it, so a handler cannot read past its principal's workspaces by accident: it would
/// have to take the capability on purpose, here, in review.
#[test]
fn no_request_handler_can_reach_the_reads_across_every_user() {
    /// The files that carry the capability from the host to the jobs that use it.
    const PLUMBING: [&str; 3] = ["server/services.rs", "routes/mod.rs", "admin.rs"];
    fn sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.is_dir() {
                // Unit tests live in `tests/` folders and `tests.rs` files.
                if name != "tests" {
                    sources(&path, out);
                }
            } else if path.extension().is_some_and(|e| e == "rs") && name != "tests.rs" {
                out.push(path);
            }
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&root, &mut files);
    assert!(files.len() > 50, "the walk found {} files", files.len());
    let mut found = Vec::new();
    for file in &files {
        let rel = file
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if PLUMBING.contains(&rel.as_str()) {
            continue;
        }
        let text = std::fs::read_to_string(file).unwrap();
        for (n, line) in text.lines().enumerate() {
            for word in [
                "AllUsers",
                "take_all_users",
                "_every_user",
                "puddle_store::testing",
            ] {
                if line.contains(word) {
                    found.push(format!("{}:{}: {word}", file.display(), n + 1));
                }
            }
        }
    }
    assert_eq!(found, Vec::<String>::new());
}

#[test]
fn owner_only_actions_and_the_install_token_rule() {
    for action in [
        Action::ReadInstall,
        Action::ChangeInstall,
        Action::UseComputerAccounts,
        Action::ManageUsers,
        Action::BackUp,
        Action::Restore,
        Action::SetRemoteServing,
    ] {
        assert!(action.owner_only(), "{action:?}");
    }
    // A user manages their own collections.
    for action in [
        Action::ReadService,
        Action::ReadWorkspace,
        Action::DecideRequests,
        Action::ReadAudit,
        Action::CreateWorkspace,
        Action::ReadWorkspaceGit,
        Action::ChangeWorkspaceGit,
        Action::ReadGlobalRules,
        Action::ChangeGlobalRules,
        Action::ReadIdentities,
        Action::ChangeIdentities,
        Action::ReadGlobalEnvironment,
        Action::ChangeGlobalEnvironment,
        Action::UseCredentials,
    ] {
        assert!(!action.owner_only(), "{action:?}");
    }
    assert!(Action::SetRemoteServing.needs_install_token());
    assert!(!Action::ManageUsers.needs_install_token());
}

fn store() -> Arc<Store> {
    Arc::new(Store::open_in_memory(Arc::new(ManualClock::new(1)), Limits::default()).unwrap())
}

fn ws(text: &str) -> WorkspaceId {
    WorkspaceId::new(text).unwrap()
}

#[test]
fn the_owner_alone_does_install_things_and_only_with_the_token_widens_reach() {
    let store = store();
    let ann = store.add_user(&UserName::new("ann").unwrap()).unwrap().id;
    let isolation = Isolation::new(store);
    let owner = Principal::INSTALL;
    let owner_in_a_browser = Principal {
        via: Via::Device(DeviceId::from_stored(4)),
        ..owner
    };
    let ann = ann_principal(ann);
    let ok = |p: &Principal, a: Action, r: ResourceRef| isolation.check(p, a, &r).is_ok();
    assert!(ok(&owner, Action::ChangeInstall, ResourceRef::Install));
    assert!(ok(&owner, Action::SetRemoteServing, ResourceRef::Install));
    assert!(matches!(
        isolation.check(
            &owner_in_a_browser,
            Action::SetRemoteServing,
            &ResourceRef::Install
        ),
        Err(Denial::InstallTokenOnly)
    ));
    assert!(ok(
        &owner_in_a_browser,
        Action::ManageUsers,
        ResourceRef::Install
    ));
    for (action, resource) in [
        (Action::ReadInstall, ResourceRef::Install),
        (Action::ReadService, ResourceRef::Install),
        (Action::ManageUsers, ResourceRef::Own),
        (Action::BackUp, ResourceRef::Install),
        (Action::Restore, ResourceRef::Install),
        (Action::UseComputerAccounts, ResourceRef::Install),
    ] {
        assert!(
            matches!(
                isolation.check(&ann, action, &resource),
                Err(Denial::OwnerOnly)
            ),
            "{action:?} {resource:?}"
        );
    }
    assert!(ok(&ann, Action::ReadService, ResourceRef::Service));
    assert!(ok(&ann, Action::ListWorkspaces, ResourceRef::Own));
    assert!(ok(&ann, Action::ChangeGlobalRules, ResourceRef::Own));
    assert!(ok(&ann, Action::CreateWorkspace, ResourceRef::Own));
}

#[test]
fn a_users_resources_are_theirs_alone_and_the_owner_has_no_way_in() {
    let store = store();
    let ann = store.add_user(&UserName::new("ann").unwrap()).unwrap().id;
    store.set_workspace_owner(&ws("anns"), ann).unwrap();
    store
        .set_workspace_owner(&ws("owners"), UserId::OWNER)
        .unwrap();
    let pending = |workspace: &str| {
        let decision = store
            .decide(
                &EgressRequest::new(
                    ws(workspace),
                    Host::parse_normalised("a.example").unwrap(),
                    443,
                ),
                SuffixAllows::Count,
            )
            .unwrap();
        match decision {
            puddle_types::Decision::Pending(outcome) => outcome.pending_id().unwrap(),
            other => panic!("{other:?}"),
        }
    };
    let anns_request = pending("anns");
    let owners_request = pending("owners");
    let isolation = Isolation::new(store);
    let ann = ann_principal(ann);
    let owner = Principal::INSTALL;
    let check = |p: &Principal, r: ResourceRef| isolation.check(p, Action::ReadWorkspace, &r);
    assert!(check(&ann, ResourceRef::Workspace(ws("anns"))).is_ok());
    assert!(check(&ann, ResourceRef::Pending(anns_request)).is_ok());
    assert!(check(&owner, ResourceRef::Workspace(ws("owners"))).is_ok());
    assert!(check(&owner, ResourceRef::Pending(owners_request)).is_ok());
    // Another user's, and an id nobody has, answer alike for a user.
    let body = |r: Result<(), Denial>| match r {
        Err(Denial::NotFound(err)) => format!("{err:?}"),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        body(check(&ann, ResourceRef::Workspace(ws("owners")))).replace("owners", "x"),
        body(check(&ann, ResourceRef::Workspace(ws("nobody")))).replace("nobody", "x"),
    );
    assert!(matches!(
        check(&owner, ResourceRef::Workspace(ws("anns"))),
        Err(Denial::NotFound(_))
    ));
    assert!(matches!(
        check(&owner, ResourceRef::Pending(anns_request)),
        Err(Denial::NotFound(_))
    ));
    assert!(matches!(
        check(&ann, ResourceRef::Pending(PendingId::from_stored(9_999))),
        Err(Denial::NotFound(_))
    ));
    // An id nobody has, and a workspace with no recorded user, are nobody's: the owner gets no
    // more of them than anyone else. (Such a workspace has no requests: the store decides none.)
    for principal in [&owner, &ann] {
        for resource in [
            ResourceRef::Workspace(ws("nobodys")),
            ResourceRef::Pending(PendingId::from_stored(9_999)),
            ResourceRef::Rule(RuleId::from_stored(9_999)),
            ResourceRef::RequestRule(RequestRuleId::from_stored(9_999)),
        ] {
            assert!(
                matches!(check(principal, resource.clone()), Err(Denial::NotFound(_))),
                "{principal:?} {resource:?}"
            );
        }
    }
}

/// A request the guard put no principal on is refused like a missing token.
#[tokio::test]
async fn a_request_without_a_principal_is_unauthorized() {
    let (mut parts, ()) = axum::http::Request::new(()).into_parts();
    let refused = Principal::from_request_parts(&mut parts, &())
        .await
        .unwrap_err();
    assert_eq!(refused.into_response().status(), StatusCode::UNAUTHORIZED);
    parts.extensions.insert(Principal::INSTALL);
    let found = Principal::from_request_parts(&mut parts, &())
        .await
        .unwrap();
    assert_eq!(found, Principal::INSTALL);
}

#[test]
fn a_denial_becomes_its_status() {
    for denial in [Denial::OwnerOnly, Denial::InstallTokenOnly] {
        assert_eq!(
            ApiError::from(denial).into_response().status(),
            StatusCode::FORBIDDEN
        );
    }
    let failed = ApiError::from(Denial::Failed(StoreError::InviteInvalid)).into_response();
    assert_eq!(failed.status(), StatusCode::INTERNAL_SERVER_ERROR);
}

/// Two servers on one set of services: one the owner calls, one Ann calls.
struct Pair {
    owner: (SocketAddr, RunningApi),
    ann: (SocketAddr, RunningApi),
    token: String,
    store: Arc<Store>,
    problems: Arc<puddle_types::Problems>,
    learned: Arc<FakeLearned>,
    ann_id: UserId,
}

async fn pair() -> Pair {
    let clock = Arc::new(ManualClock::new(1_000_000));
    let events = Arc::new(EventHub::default());
    let store = Arc::new(
        Store::open_in_memory(clock.clone(), Limits::default())
            .unwrap()
            .with_events(events.clone()),
    );
    let ann_id = store.add_user(&UserName::new("ann").unwrap()).unwrap().id;
    // The owner's workspace that the tests send requests from without creating it.
    puddle_store::testing::own(&store, &ws("ownerbox"));
    let services = Services::new(
        store.clone(),
        Arc::new(MemorySettings::default()),
        events.clone(),
        clock.clone(),
    )
    .with_workspaces(Arc::new(FakeWorkspaces::new(events, clock)))
    .with_credentials(Arc::new(FakeCredentials::new()))
    .with_secret_store(Arc::new(MemoryStore::new()));
    let learned = Arc::new(FakeLearned::new());
    let services = services.with_learned(learned.clone());
    let problems = services.problems.clone();
    let token = ApiToken::generate().unwrap();
    let start = |principal| {
        let services = services.clone();
        let token = token.clone();
        async move {
            let server = ApiServer::bind_as(ApiConfig::default(), token, services, principal)
                .await
                .unwrap();
            (server.local_addr(), server.spawn())
        }
    };
    Pair {
        owner: start(Principal::INSTALL).await,
        ann: start(ann_principal(ann_id)).await,
        token: token.expose().to_owned(),
        store,
        problems,
        learned,
        ann_id,
    }
}

async fn send(
    addr: SocketAddr,
    token: &str,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> (u16, String) {
    let body = body.map(Value::to_string).unwrap_or_default();
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n",
        addr.port()
    );
    if matches!(method, "POST" | "PUT" | "PATCH") {
        let _ = write!(
            request,
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        );
    }
    request.push_str("\r\n");
    request.push_str(&body);
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(TOKEN_STEP, stream.read_to_end(&mut bytes))
        .await
        .unwrap()
        .unwrap();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let status = text
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let body = text
        .split_once("\r\n\r\n")
        .map_or("", |(_, b)| b)
        .to_owned();
    (status, body)
}

/// `path` with the resource's parameter set to `resource` and every other one to `1` (the check
/// answers before any handler reads them).
fn fill(path: &str, resource: &str) -> String {
    path.split('/')
        .map(|part| match part {
            "{id}" | "{workspace}" => resource,
            p if p.starts_with('{') => "1",
            p => p,
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// What the owner has: a workspace, an open request of it, a rule and a rule on method and path
/// for it, and of their own collections an identity, a rule set, a global rule, a global
/// variable and a pasted token.
struct OwnersThings {
    workspace: String,
    pending: i64,
    rule: i64,
    request_rule: i64,
    identity: i64,
    rule_set: String,
    global_rule: i64,
    global_request_rule: i64,
    token: String,
}

/// A pasted token for the fake credential service, made at run time so no token-shaped literal is
/// in the source.
fn made_up_token(whose: &str) -> String {
    format!("ghp_{whose}{}", "0123456789")
}

fn identity_body(label: &str, source: &Value) -> Value {
    json!({
        "label": label,
        "author": {"name": label, "email": "me@example.com"},
        "credentials": [{
            "host": "github.com",
            "source": source,
            "covers": {"owners": ["acme"], "rest_of_host": false}
        }]
    })
}

/// Makes `what` at `path` from `addr` and gives back the answer's `id` (or `source.id`).
async fn make(addr: SocketAddr, token: &str, path: &str, what: &Value) -> Value {
    let method = if path.starts_with("/api/env/") {
        "PUT"
    } else {
        "POST"
    };
    let (status, body) = send(addr, token, method, path, Some(what)).await;
    assert!(status == 200 || status == 201, "{path}: {status} {body}");
    let made: Value = serde_json::from_str(&body).unwrap();
    if made["source"]["id"].is_string() {
        made["source"]["id"].clone()
    } else {
        made["id"].clone()
    }
}

async fn owners_things(pair: &Pair) -> OwnersThings {
    let (owner, token) = (pair.owner.0, pair.token.as_str());
    let id = |body: &str| serde_json::from_str::<Value>(body).unwrap()["id"].clone();
    let (status, created) = send(
        owner,
        token,
        "POST",
        "/api/workspaces",
        Some(&json!({"name": "box"})),
    )
    .await;
    assert_eq!(status, 202, "{created}");
    let workspace = id(&created).as_str().unwrap().to_owned();
    let request = EgressRequest::new(
        ws(&workspace),
        Host::parse_normalised("a.example").unwrap(),
        443,
    );
    let pending = match pair.store.decide(&request, SuffixAllows::Count).unwrap() {
        puddle_types::Decision::Pending(outcome) => outcome.pending_id().unwrap().get(),
        other => panic!("{other:?}"),
    };
    let rule = json!({"scope": {"type": "workspace", "workspace": workspace}, "pattern": "b.example", "effect": "allow"});
    let (status, rule) = send(owner, token, "POST", "/api/rules", Some(&rule)).await;
    assert_eq!(status, 201, "{rule}");
    let request_rule =
        json!({"workspace": workspace, "host": "c.example", "methods": ["POST"], "path": "/x"});
    let (status, request_rule) = send(
        owner,
        token,
        "POST",
        "/api/request-rules",
        Some(&request_rule),
    )
    .await;
    assert_eq!(status, 201, "{request_rule}");
    let token_source = make(
        owner,
        token,
        "/api/credentials/stored",
        &json!({"host": "github.com", "token": made_up_token("owners")}),
    )
    .await;
    let stored = json!({"kind": "stored", "id": token_source, "host": "github.com"});
    OwnersThings {
        pending,
        rule: id(&rule).as_i64().unwrap(),
        request_rule: id(&request_rule).as_i64().unwrap(),
        workspace,
        identity: make(
            owner,
            token,
            "/api/identities",
            &identity_body("Owners", &stored),
        )
        .await
        .as_i64()
        .unwrap(),
        rule_set: make(
            owner,
            token,
            "/api/rule-sets",
            &json!({"name": "Owners set", "description": ""}),
        )
        .await
        .as_str()
        .unwrap()
        .to_owned(),
        global_rule: make(
            owner,
            token,
            "/api/rules",
            &json!({"scope": {"type": "global"}, "pattern": "owners.example", "effect": "allow"}),
        )
        .await
        .as_i64()
        .unwrap(),
        global_request_rule: make(
            owner,
            token,
            "/api/request-rules",
            &json!({"workspace": null, "host": "owners.example", "methods": ["DELETE"], "path": "/x"}),
        )
        .await
        .as_i64()
        .unwrap(),
        token: {
            make(
                owner,
                token,
                "/api/env/OWNERS_ONLY",
                &json!({"kind": "plain", "value": "owners-value"}),
            )
            .await;
            token_source.as_str().unwrap().to_owned()
        },
    }
}

/// The owner's things from `owners_things`, with the two servers, for a test of Ann's reach.
async fn pair_with_owners_things() -> (Pair, OwnersThings) {
    let pair = pair().await;
    let things = owners_things(&pair).await;
    // The owner's SSH agent waits for a first-use answer.
    pair.store
        .start_ssh_agent_ask(
            &ws(&things.workspace),
            "owners.example",
            "SHA256:owners",
            "ssh-ed25519",
        )
        .unwrap();
    (pair, things)
}

async fn shut_down(pair: Pair) {
    pair.owner.1.shutdown().await;
    pair.ann.1.shutdown().await;
}

mod hostile;
mod users;

#[test]
fn a_method_without_a_declaration_is_405_on_a_declared_path_and_500_on_a_path_with_none() {
    let refused = undeclared(&Method::POST, "/api/rule-sets/{id}/switch");
    assert_eq!(refused.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(refused.headers()["allow"], "PUT");
    let missing = undeclared(&Method::GET, "/api/no-such-route");
    assert_eq!(missing.status(), StatusCode::INTERNAL_SERVER_ERROR);
}

/// Makes Ann's workspace from her session, answering as the API does, and gives its id.
async fn ann_makes_a_workspace(pair: &Pair) -> WorkspaceId {
    let (status, created) = send(
        pair.ann.0,
        pair.token.as_str(),
        "POST",
        "/api/workspaces",
        Some(&json!({"name": "anns"})),
    )
    .await;
    assert_eq!(status, 202, "{created}");
    let anns: Value = serde_json::from_str(&created).unwrap();
    ws(anns["id"].as_str().unwrap())
}

/// Ann's global rule for `anns.example`, made from her session; gives its id.
async fn ann_makes_a_global_rule(pair: &Pair) -> Value {
    make(
        pair.ann.0,
        pair.token.as_str(),
        "/api/rules",
        &json!({"scope": {"type": "global"}, "pattern": "anns.example", "effect": "allow"}),
    )
    .await
}

/// Ann's pasted token, made from her session; gives its source id.
async fn ann_pastes_a_token(pair: &Pair) -> String {
    let source = make(
        pair.ann.0,
        pair.token.as_str(),
        "/api/credentials/stored",
        &json!({"host": "github.com", "token": made_up_token("anns")}),
    )
    .await;
    source.as_str().unwrap().to_owned()
}

/// The owner's `DELETE` of each path is answered as an unknown one.
async fn owner_cannot_delete(pair: &Pair, paths: &[String]) {
    for path in paths {
        let (status, body) = send(pair.owner.0, pair.token.as_str(), "DELETE", path, None).await;
        assert_eq!(status, 404, "{path}: {body}");
    }
}

fn host_pattern(text: &str) -> puddle_types::HostPattern {
    puddle_types::HostPattern::parse_normalised(text).unwrap()
}
