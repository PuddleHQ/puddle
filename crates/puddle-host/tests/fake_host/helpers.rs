// SPDX-License-Identifier: AGPL-3.0-or-later
//! Helpers the tests share: API calls, waits and readers of the rig.

use super::*;

pub(super) fn api(host: &Host<FakeRuntime>) -> Api {
    Api::new(host.url(), host.token())
}

pub(super) const REPO: &str = "https://example.org/acme/api.git";

pub(super) fn new_workspace(name: &str) -> String {
    json!({"name": name, "repositories": [{"url": REPO}]}).to_string()
}

pub(super) async fn create(api: &Api, events: &mut support::Events, name: &'static str) {
    create_as(api, events, name, name).await;
}

/// Creates a workspace called `name` and checks that it got the id `id` (the hermetic options
/// make ids from names: `acme`, then `acme-2` while `acme` is taken).
pub(super) async fn create_as(api: &Api, events: &mut support::Events, name: &str, id: &str) {
    let reply = api.post("/api/workspaces", &new_workspace(name)).await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    assert_eq!(reply.json()["id"], id, "{}", reply.body);
    let end = events.until(ended(id), Duration::from_secs(20)).await;
    assert_eq!(
        end["step"], "done",
        "the create of {id} did not finish: {end}"
    );
}

/// Turns the file at `path` into a non-empty folder: replacing it then fails on every OS.
pub(super) fn make_unwritable(path: &std::path::Path) {
    if path.is_file() {
        std::fs::remove_file(path).unwrap();
    }
    std::fs::create_dir_all(path).unwrap();
    std::fs::write(path.join("keep"), b"x").unwrap();
}

pub(super) fn status_of(reply: &support::Reply) -> String {
    reply.json()["status"].as_str().unwrap().to_owned()
}

// ---- where a test keeps its data ------------------------------------------------------------

// ---- the start-up order -------------------------------------------------------------------

// ---- the daemon end to end ----------------------------------------------------------------

/// The id of the list entry in `dir` on `workspace`'s list. Entry ids are generated, so a test
/// reads them from the workspace.
pub(super) async fn entry_of(api: &Api, workspace: &str, dir: &str) -> String {
    let ws = api
        .get(&format!("/api/workspaces/{workspace}"))
        .await
        .json();
    let found = ws["repositories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["directory"] == dir)
        .unwrap();
    found["entry"].as_str().unwrap().to_owned()
}

pub(super) async fn checkouts_of(api: &Api, name: &str) -> serde_json::Value {
    let reply = api.get(&format!("/api/workspaces/{name}/checkouts")).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    reply.json()
}

/// Holds the calling guest command until the test sends or lets go, and panics after 20 seconds, without keeping the
/// runtime's thread from running the rest of the test.
/// Whether `sandbox` sees a checkout put under `owner` (`None` is every sandbox's).
pub(super) fn sees(owner: Option<&String>, sandbox: &str) -> bool {
    owner.is_none_or(|o| o == sandbox)
}

/// The volume a command works on, named by its workspace's sandbox: a maintenance sandbox
/// (`m--<id>`) mounts the volume of the sandbox it is for.
pub(super) fn volume_key(ctx: &ExecContext<'_>) -> String {
    let name = ctx.sandbox().to_string();
    match name.strip_prefix("m--") {
        Some(id) => id.to_owned(),
        None => name,
    }
}

// flake-ok: a fake guest command that blocks until the test releases it, not a test waiting for a
// condition (nothing is polled); the 20 s cap is below nextest's kill, so a test that never sends fails
// here instead of hanging.
pub(super) fn wait_for(hold: &std::sync::mpsc::Receiver<()>) {
    tokio::task::block_in_place(|| {
        let word = hold.recv_timeout(Duration::from_secs(20));
        assert_ne!(
            word,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout),
            "a held command was not released within 20 s"
        );
    });
}

/// Waits until the background listing after a start has run. It is the boot's last background
/// command, and the fake counts a command before it answers, so a fault armed after this returns
/// can only meet the test's own commands.
pub(super) async fn after_boot_listing(rig: &Rig) {
    eventually("a listing after the boot", APPLY, || {
        !rig.guest.listings.lock().unwrap().is_empty()
    })
    .await;
}

/// A guest agent that runs on this machine with a stand-in for the editor server, connected to
/// `name`'s route the way the real agent connects from inside the guest. The stand-in counts the
/// connections it accepts and answers every request with a greeting.
pub(super) struct EditorStandIn {
    pub(super) accepted: Arc<AtomicUsize>,
    /// Where the agent reads the editor's password from; removing it leaves the agent with none.
    pub(super) password_file: PathBuf,
    pub(super) _agent: puddle_agent::Agent,
    pub(super) _dir: tempfile::TempDir,
}

pub(super) async fn editor_stand_in(rig: &Rig, name: &str) -> EditorStandIn {
    editor_stand_in_watching(rig, name, None).await
}

/// [`editor_stand_in`] whose agent also reports the listeners the socket tables in `ports` show,
/// read every 100 ms (a folder of our own, so the report names exactly the ports a test writes).
pub(super) async fn editor_stand_in_watching(
    rig: &Rig,
    name: &str,
    ports: Option<&std::path::Path>,
) -> EditorStandIn {
    use puddle_agent::config::Target;
    use puddle_agent::editor::EditorConfig;
    use puddle_agent_proto::editor::EditorServer;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = server.local_addr().unwrap().port();
    let accepted = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&accepted);
    tokio::spawn(async move {
        while let Ok((mut conn, _)) = server.accept().await {
            count.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let mut head = [0_u8; 1024];
                let _ = conn.read(&mut head).await;
                let _ = conn
                    .write_all(
                        b"HTTP/1.1 200 OK\r\ncontent-length: 5\r\nconnection: close\r\n\r\nhello",
                    )
                    .await;
                let _ = conn.shutdown().await;
            });
        }
    });
    let dir = support::scratch_dir();
    let password_file = dir.path().join("editor-password");
    std::fs::write(&password_file, "0".repeat(64)).unwrap();
    // Its port is taken, so the agent starts no server of its own and the stand-in answers.
    let mut editor = EditorServer::new("/nonexistent/data", "/nonexistent/work", 120);
    // flake-ok: a path that must not exist; on Windows it is rooted on the current drive and still does not exist
    editor.dir = "/nonexistent/release".into();
    editor.port = port;
    let sandbox = WorkspaceId::new(name).unwrap().sandbox_name();
    let route = rig.runtime.routes(&sandbox).first().unwrap().host.clone();
    let agent = puddle_agent::Agent::start(puddle_agent::Config {
        listen: std::net::SocketAddr::new(std::net::Ipv4Addr::LOCALHOST.into(), 0),
        target: Target::Unix(route),
        oom: None,
        ports: ports.map(|dir| puddle_agent::config::PortWatch {
            dir: dir.to_owned(),
            poll: Duration::from_millis(100),
        }),
        editor: Some(EditorConfig {
            server: editor,
            password_file: password_file.clone(),
            boot_id: dir.path().join("boot_id"),
            root: dir.path().join("root"),
        }),
        ..puddle_agent::Config::default()
    })
    .await
    .unwrap();
    EditorStandIn {
        accepted,
        password_file,
        _agent: agent,
        _dir: dir,
    }
}

/// What a window gets for `GET /` at `origin` (`http://<workspace>.localhost:<port>`), without
/// resolving the name: the connection goes to the loopback and the `Host` header says the rest.
pub(super) async fn window_gets(origin: &str) -> String {
    window_sends(origin, "GET", "/").await
}

/// The raw answer to one request a window sends to the front at `origin`.
pub(super) async fn window_sends(origin: &str, method: &str, path: &str) -> String {
    window_try_sends(origin, method, path).await.unwrap()
}

pub(super) async fn window_try_sends(origin: &str, method: &str, path: &str) -> Option<String> {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let authority = origin.strip_prefix("http://").unwrap();
    let port: u16 = authority.rsplit(':').next().unwrap().parse().unwrap();
    let mut conn = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .ok()?;
    conn.write_all(
        format!(
            "{method} {path} HTTP/1.1\r\nHost: {authority}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .as_bytes(),
    )
    .await
    .ok()?;
    let mut answer = Vec::new();
    conn.read_to_end(&mut answer).await.ok()?;
    Some(String::from_utf8_lossy(&answer).into_owned())
}

/// Waits until the front carries a request at `origin` to the editor, and returns the answer.
pub(super) async fn served_at(origin: &str) -> String {
    puddle_test_kit::eventually_async(
        "the front carries a request to the workspace's editor",
        Duration::from_secs(20),
        || async {
            let answer = window_gets(origin).await;
            answer.starts_with("HTTP/1.1 200").then_some(answer)
        },
    )
    .await
}

/// The browser editor target the launcher was handed by the last attach, after an attach that
/// the launcher opened.
pub(super) async fn browser_target(rig: &Rig, api: &Api, workspace: &str) -> BrowserTarget {
    let reply = api
        .post(
            &format!("/api/workspaces/{workspace}/attach"),
            &json!({"mode": "browser"}).to_string(),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let body = reply.json();
    assert_eq!(
        body["opened"], true,
        "the launcher opened the window: {body}"
    );
    rig.launcher.browser.lock().unwrap().last().unwrap().clone()
}

/// The origin the launcher was told to open.
pub(super) async fn browser_origin(rig: &Rig, api: &Api, workspace: &str) -> String {
    browser_target(rig, api, workspace).await.origin
}

/// Stops `workspace` and waits for it to end.
pub(super) async fn stop_and_wait(
    api: &Api,
    events: &mut support::Events,
    workspace: &'static str,
) {
    let reply = api
        .post(&format!("/api/workspaces/{workspace}/stop"), "")
        .await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    let end = events
        .until(ended(workspace), Duration::from_secs(20))
        .await;
    assert_eq!(end["step"], "done", "the stop of {workspace} failed: {end}");
}

/// Deletes the stopped, clean `workspace` and waits for it to end.
pub(super) async fn delete_and_wait(
    api: &Api,
    events: &mut support::Events,
    workspace: &'static str,
) {
    let gone = api
        .delete(
            &format!("/api/workspaces/{workspace}"),
            Some(&json!({"confirm": true}).to_string()),
        )
        .await;
    assert_eq!(gone.status, 202, "{}", gone.body);
    let end = events
        .until(ended(workspace), Duration::from_secs(20))
        .await;
    assert_eq!(end["step"], "done", "{end}");
}

/// The port of the host's front, from the endpoints it registered.
pub(super) fn front_port_of(host: &Host<FakeRuntime>) -> u16 {
    let fronts: Vec<u16> = host
        .endpoints()
        .list()
        .iter()
        .filter(|(_, kind)| *kind == EndpointKind::BrowserFront)
        .map(|(addr, _)| addr.port())
        .collect();
    assert_eq!(fronts.len(), 1, "one front is registered: {fronts:?}");
    fronts[0]
}

pub(super) fn store_front_port(rig: &Rig, port: u16) {
    let file = HostPaths::new(rig.dir.path().join("data")).front_port_file();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, port.to_string()).unwrap();
}

/// Puts a damaged global settings file where the host reads it, before the host starts.
pub(super) fn damage_global_settings(rig: &Rig) -> PathBuf {
    let dir = rig.dir.path().join("data").join("settings");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("global.json");
    std::fs::write(&file, b"{ not json").unwrap();
    file
}

// ---- the shutdown order -------------------------------------------------------------------

// ---- after a restart ----------------------------------------------------------------------

// ---- the workspace list never costs a workspace its volume ------------------------------

pub(super) async fn volume_names(rig: &Rig) -> Vec<String> {
    rig.runtime
        .list_volumes()
        .await
        .unwrap()
        .into_iter()
        .map(|v| v.name)
        .collect()
}

pub(super) fn list_path(rig: &Rig) -> PathBuf {
    rig.dir.path().join("data").join("workspaces.json")
}

/// The `workspace_op` records the activity log shows for `query`, oldest first, as the API
/// answers them.
pub(super) async fn workspace_ops(query: &str, api: &Api) -> Vec<serde_json::Value> {
    let page = api
        .get(&format!("/api/audit?type=workspace_op&after=0&{query}"))
        .await;
    assert_eq!(page.status, 200, "{}", page.body);
    page.json()["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["record"].clone())
        .collect()
}

pub(super) async fn allow_direct_ssh(api: &Api, name: &str, on: bool) {
    let reply = api
        .put(
            &format!("/api/settings/workspaces/{name}"),
            &json!({"overrides": {"direct_ssh": on}}).to_string(),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
}

/// Creates `name` with direct SSH set `on` in its own settings. Settings belong to a workspace
/// that exists (its id is drawn at create), so it is made, stopped, set and started again.
pub(super) async fn create_with_direct_ssh(
    host: &Host<FakeRuntime>,
    api: &Api,
    events: &mut support::Events,
    name: &'static str,
    on: bool,
) {
    create(api, events, name).await;
    stop_and_wait(api, events, name).await;
    allow_direct_ssh(api, name, on).await;
    let reply = api.post(&format!("/api/workspaces/{name}/start"), "").await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    let end = events.until(ended(name), Duration::from_secs(20)).await;
    assert_eq!(end["step"], "done", "{end}");
    // The start is done, so the endpoint is open when direct SSH is on: say here, not in a later
    // attach, whether the open failed (the problems list says why) or the live entry lost it. A
    // host that cannot publish the ssh entry still opens the endpoint, so a problem alone is fine.
    if on {
        let id = WorkspaceId::new(name).unwrap();
        let endpoint = host.workspaces().ssh_endpoint(&id).await;
        assert!(
            endpoint.is_some(),
            "the start finished with direct SSH on and no ssh endpoint; problems: {:?}",
            problems_of(api).await
        );
    }
}

/// The hosts of Puddle's ssh config file that have an open entry, with a login and an endpoint
/// (none when there is no file).
pub(super) fn ssh_hosts(rig: &Rig) -> Vec<String> {
    ssh_blocks(rig)
        .into_iter()
        .filter(|(_, closed)| closed.is_none())
        .map(|(host, _)| host)
        .collect()
}

/// The hosts of Puddle's ssh config file that have a closed entry, with the state it names.
pub(super) fn closed_ssh_hosts(rig: &Rig) -> Vec<(String, String)> {
    ssh_blocks(rig)
        .into_iter()
        .filter_map(|(host, closed)| Some((host, closed?)))
        .collect()
}

/// Each `Host` of Puddle's ssh config file, and the `--closed` state its `ProxyCommand` names.
fn ssh_blocks(rig: &Rig) -> Vec<(String, Option<String>)> {
    let text = std::fs::read_to_string(rig.puddle_ssh_config()).unwrap_or_default();
    let mut blocks: Vec<(String, Option<String>)> = Vec::new();
    for line in text.lines() {
        if let Some(host) = line.strip_prefix("Host ") {
            blocks.push((host.to_owned(), None));
        } else if let (Some(block), Some((_, state))) =
            (blocks.last_mut(), line.split_once("ssh-bridge --closed "))
        {
            block.1 = Some(state.trim().to_owned());
        }
    }
    blocks
}

/// A yamux stream from a workspace's guest side over its proxy route, and the task that drives
/// the session (ended when this drops).
pub(super) struct GuestStream {
    pub(super) stream: puddle_agent_proto::tokio_yamux::StreamHandle,
    driver: tokio::task::JoinHandle<()>,
}

impl Drop for GuestStream {
    fn drop(&mut self) {
        self.driver.abort();
    }
}

/// Opens `workspace`'s proxy route as its guest would and sends `CONNECT <authority>`.
pub(super) async fn guest_connect_stream(
    rig: &Rig,
    workspace: &str,
    authority: &str,
) -> GuestStream {
    use futures_util::StreamExt as _;
    use tokio::io::AsyncWriteExt as _;
    let sandbox = WorkspaceId::new(workspace).unwrap().sandbox_name();
    let routes = rig.runtime.routes(&sandbox);
    let conn = puddle_ipc::connect(&routes.first().unwrap().host)
        .await
        .unwrap();
    let mut session = puddle_agent_proto::tokio_yamux::Session::new_client(
        conn,
        puddle_agent_proto::yamux::client_config(),
    );
    let mut control = session.control();
    let driver = tokio::spawn(async move { while let Some(Ok(_)) = session.next().await {} });
    let mut stream = control.open_stream().await.unwrap();
    let head = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n\r\n");
    stream.write_all(head.as_bytes()).await.unwrap();
    GuestStream { stream, driver }
}

pub(super) fn base64(input: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(input)
}

/// Seeds a workspace the list names whose volume is gone, then returns the rig and its host.
pub(super) async fn host_with_listed_workspace_whose_volume_is_gone() -> (Rig, Host<FakeRuntime>) {
    let rig = Rig::named_ids();
    let host = rig.start().await;
    let api1 = api(&host);
    let mut events = api1.events().await;
    create(&api1, &mut events, "acme").await;
    host.shutdown().await;
    drop(host);
    drop(events);
    rig.runtime
        .remove_volume(&WorkspaceId::new("acme").unwrap().volume_name())
        .await
        .unwrap();
    let again = rig.start().await;
    (rig, again)
}

// ---- credential injection: the CA, what is decrypted, the authors ---------------------------------

/// The path of the author file that holds `author`'s name (the file names follow the author's text).
pub(super) fn author_file(
    files: &std::collections::BTreeMap<String, Vec<u8>>,
    author: &str,
) -> String {
    let wanted = format!("name = \"{author}\"");
    let hits: Vec<_> = files
        .iter()
        .filter(|(path, bytes)| {
            path.starts_with("/etc/puddle/git-author-")
                && String::from_utf8_lossy(bytes).contains(&wanted)
        })
        .map(|(path, _)| path.clone())
        .collect();
    assert_eq!(hits.len(), 1, "one author file for {author}: {hits:?}");
    hits[0].clone()
}

pub(super) fn pem_of(files: &std::collections::BTreeMap<String, Vec<u8>>, path: &str) -> String {
    String::from_utf8(files[path].clone()).unwrap()
}

/// `POST /api/identities`: a `gh` credential on `host` covering the rest of it (or `owners`).
pub(super) async fn make_identity(api: &Api, label: &str, host: &str, owners: &[&str]) -> i64 {
    let body = json!({
        "label": label,
        "author": {"name": label, "email": format!("{}@example.org", label.to_lowercase())},
        "credentials": [{
            "host": host,
            "source": {"kind": "gh", "host": host, "account": "me"},
            "covers": {"owners": owners, "rest_of_host": owners.is_empty()}
        }]
    });
    let reply = api.post("/api/identities", &body.to_string()).await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    reply.json()["id"].as_i64().unwrap()
}

pub(super) async fn attach(api: &Api, workspace: &str, identity: i64) {
    let reply = api
        .post(
            &format!("/api/workspaces/{workspace}/identities"),
            &json!({"identity": identity}).to_string(),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
}

pub(super) fn name(workspace: &str) -> WorkspaceId {
    WorkspaceId::new(workspace).unwrap()
}

pub(super) fn decrypts(host: &Host<FakeRuntime>, workspace: &str, site: &str) -> bool {
    host.workspaces()
        .termination(&name(workspace))
        .is_some_and(|t| {
            t.set()
                .contains(&puddle_types::Host::parse_normalised(site).unwrap())
        })
}

/// How long a change may take to apply once the host has its event.
pub(super) const APPLY: Duration = Duration::from_secs(10);

pub(super) fn calls_of(rig: &Rig, op: &str) -> usize {
    rig.runtime
        .calls()
        .iter()
        .filter(|c| format!("{:?}", c.op) == op)
        .count()
}

/// Writes a global settings document where the host reads it, before the host starts: the choice
/// of Microsoft's server, with the consent as the document records it.
pub(super) fn write_global_settings(rig: &Rig, doc: &serde_json::Value) {
    let dir = rig.dir.path().join("data").join("settings");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("global.json"), doc.to_string()).unwrap();
}

pub(super) fn microsoft_chosen(terms: &str, telemetry: bool) -> serde_json::Value {
    json!({
        "schema_version": 2,
        "vscode_server": {"server": "microsoft", "telemetry": telemetry},
        "consents": {"vscode_server": {"state": "granted", "at": 1, "terms_version": terms}},
    })
}

/// Opens the host's database next to it and runs `sql` (a row the store would never write).
pub(super) fn damage_database(rig: &Rig, sql: &str) {
    let db = rusqlite::Connection::open(rig.dir.path().join("data").join("puddle.db")).unwrap();
    db.execute_batch(sql).unwrap();
}

pub(super) const UNREADABLE_GIT_ROW: &str = "INSERT INTO workspace_repos \
    (workspace_id, host, owner, repo, pull, push, created_at) \
    VALUES ('{}', 'github.com', 'acme', 'not a repo', 1, 1, 0)";

pub(super) fn has_problem(host: &Host<FakeRuntime>, key: &str) -> bool {
    host.problems().list().iter().any(|p| p.key == key)
}

pub(super) fn problem_of(host: &Host<FakeRuntime>, key: &str) -> puddle_types::Problem {
    let found = host.problems().list().into_iter().find(|p| p.key == key);
    assert!(
        found.is_some(),
        "no problem {key}: {:?}",
        host.problems().list()
    );
    found.unwrap()
}

/// Attaches a new identity to `workspace`, as a user clicking would.
pub(super) fn attach_a_new_identity(store: &puddle_store::Store, workspace: &WorkspaceId) {
    let host = puddle_secrets::HostName::new("github.com").unwrap();
    let credential = puddle_store::CredentialBinding::new(
        &host,
        puddle_secrets::SourceSpec::Gh {
            host: host.clone(),
            account: puddle_secrets::AccountName::new("me").unwrap(),
        },
        puddle_store::Coverage::new(std::collections::BTreeSet::new(), true).unwrap(),
    )
    .unwrap();
    let identity = store
        .create_identity(
            puddle_store::UserId::OWNER,
            puddle_store::IdentityDraft {
                label: "Ada".to_owned(),
                author: puddle_store::Author::new("Ada", "ada@example.org").unwrap(),
                credentials: vec![credential],
            },
        )
        .unwrap();
    // The first identity becomes the default, which a new workspace gets at its create; attach
    // is idempotent for this test's purpose.
    let _ = store.attach_identity(workspace, identity.id, None);
}

// ---- environment variables and secrets --------------------------------------------------------

pub(super) const REAL: &str = "ghp_CANARY-real-value-in-the-credential-store";

pub(super) async fn put_env(api: &Api, path: &str, body: serde_json::Value) {
    let reply = api.put(path, &body.to_string()).await;
    assert_eq!(reply.status, 200, "{path}: {}", reply.body);
}

pub(super) fn secret_body(value: Option<&str>, hosts: &[&str]) -> serde_json::Value {
    match value {
        Some(value) => json!({"kind": "secret", "value": value, "hosts": hosts}),
        None => json!({"kind": "secret", "hosts": hosts}),
    }
}

/// The stand-in `workspace` holds for the secret `var`, as the store keeps it.
pub(super) fn stand_in_of(host: &Host<FakeRuntime>, workspace: &str, var: &str) -> String {
    let vars = host
        .store()
        .env_for_start(&name(workspace), &mut |_| Err("already made".into()))
        .unwrap();
    let found = vars
        .into_iter()
        .find(|v| v.name.as_str() == var)
        .and_then(|v| match v.value {
            puddle_store::StartValue::Secret { stand_in, .. } => Some(stand_in),
            puddle_store::StartValue::Plain(_) => None,
        });
    assert!(found.is_some(), "no secret {var} in {workspace}");
    found.unwrap()
}

/// Whether `needle` is anywhere in what the guest was sent or made with: every boot plan, every
/// sandbox environment and every command with its arguments, environment and standard input.
pub(super) fn guest_has(rig: &Rig, needle: &str) -> bool {
    let plans = rig.guest.plans.lock().unwrap();
    let in_plans = plans
        .iter()
        .any(|(_, plan)| plan.windows(needle.len()).any(|w| w == needle.as_bytes()));
    let in_envs = rig.guest.boot_envs.lock().unwrap().iter().any(|env| {
        env.iter()
            .any(|(k, v)| k.contains(needle) || v.contains(needle))
    });
    let in_commands = rig.guest.commands().iter().any(|c| c.contains(needle));
    let in_exec_material = rig
        .guest
        .exec_material
        .lock()
        .unwrap()
        .iter()
        .any(|text| text.contains(needle));
    in_plans || in_envs || in_commands || in_exec_material
}

// ---- follow-up failures reach the user, not only the host's log -------------------------------

pub(super) fn disk_error(op: &'static str) -> puddle_compute::ComputeError {
    puddle_compute::ComputeError::Runtime {
        op,
        message: "no space left on device".into(),
    }
}

/// The problems `GET /api/problems` lists, as (key, workspace, title, detail).
pub(super) async fn problems_of(api: &Api) -> Vec<(String, Option<String>, String, String)> {
    let reply = api.get("/api/problems").await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    reply.json()["problems"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p["key"].as_str().unwrap().to_owned(),
                p["workspace"].as_str().map(str::to_owned),
                p["title"].as_str().unwrap().to_owned(),
                p["detail"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

/// A GitHub identity with a stored token, so a repository listing makes one request to
/// `api.github.com`.
pub(super) async fn add_github_identity(api: &Api, token: &str) {
    let stored = api
        .post(
            "/api/credentials/stored",
            &json!({"host": "github.com", "token": token}).to_string(),
        )
        .await;
    assert_eq!(stored.status, 201, "{}", stored.body);
    let source = stored.json()["source"].clone();
    let made = api
        .post(
            "/api/identities",
            &json!({
                "label": "Ada",
                "author": {"name": "Ada", "email": "ada@example.org"},
                "credentials": [{
                    "host": "github.com",
                    "source": source,
                    "covers": {"owners": [], "rest_of_host": true}
                }]
            })
            .to_string(),
        )
        .await;
    assert_eq!(made.status, 201, "{}", made.body);
}

/// Waits until the host has read its stored proxy sign-ins (it does so off the start-up path).
pub(super) async fn proxy_sign_ins_loaded(host: &Host<FakeRuntime>, count: usize) {
    eventually(
        &format!("{count} proxy sign-ins loaded"),
        Duration::from_secs(5),
        || host.proxy_passwords().proxies().len() == count,
    )
    .await;
}

// ---- shell init -------------------------------------------------------------------------------

/// The folder the guest sees a workspace's shell init in, on the host.
pub(super) fn shell_init_folder(rig: &Rig, workspace: &str) -> PathBuf {
    rig.dir
        .path()
        .join("data")
        .join("guest-share")
        .join("shell-init")
        .join(workspace)
}

pub(super) async fn put_shell_init(api: &Api, workspace: &str, content: &str) -> support::Reply {
    api.put(
        &format!("/api/workspaces/{workspace}/shell-init"),
        &json!({ "content": content }).to_string(),
    )
    .await
}

pub(super) fn is_event(
    kind: &'static str,
    workspace: &'static str,
) -> impl Fn(&serde_json::Value) -> bool {
    move |e| e["type"] == kind && e["workspace"] == workspace
}

/// Grows the root disk of `acme` to `size_mib` and waits for the operation to end; returns the
/// last progress event.
pub(super) async fn grow_root_disk(
    api: &Api,
    events: &mut support::Events,
    size_mib: u64,
) -> serde_json::Value {
    let reply = api
        .post(
            "/api/workspaces/acme/grow-root-disk",
            &format!(r#"{{"size_mib": {size_mib}}}"#),
        )
        .await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    assert_eq!(reply.json()["busy"], "growing_root_disk");
    events.until(ended("acme"), Duration::from_secs(20)).await
}

pub(super) fn gib(n: u32) -> puddle_compute::DiskSize {
    puddle_compute::DiskSize::gib(n)
}

/// Waits for the problem `key` to be there (or gone) in the problem list, and says what it is.
pub(super) async fn problem_is(api: &Api, key: &str, present: bool) -> Option<(String, String)> {
    let state = if present { "present" } else { "gone" };
    puddle_test_kit::eventually_async(
        &format!("the problem {key} {state}"),
        Duration::from_secs(10),
        || async {
            let found = problems_of(api)
                .await
                .into_iter()
                .find(|p| p.0 == key)
                .map(|p| (p.2, p.3));
            (found.is_some() == present).then_some(found)
        },
    )
    .await
}

// ---- the start folder and the editor's target --------------------------------------------

pub(super) async fn put_start_folder(
    api: &Api,
    workspace: &str,
    path: Option<&str>,
) -> support::Reply {
    api.put(
        &format!("/api/workspaces/{workspace}/start-folder"),
        &json!({ "path": path }).to_string(),
    )
    .await
}

// ---- reports from the guest agent ---------------------------------------------------------

pub(super) async fn wait_for_problem(host: &Host<FakeRuntime>, key: &str) -> puddle_types::Problem {
    eventually(&format!("the problem {key}"), APPLY, || {
        host.problems().list().into_iter().find(|p| p.key == key)
    })
    .await
}

// ---- ports ---------------------------------------------------------------------------------

// ---- starting from a checkout on this computer ------------------------------------------------

// ---- workspace disks the list does not name ------------------------------------------------

// ---- the terminal ------------------------------------------------------------------------

// ---- the managed tools' environment -----------------------------------------------------------

#[cfg(feature = "mise")]
pub(super) async fn restart(api: &Api, events: &mut support::Events, id: &'static str) {
    for verb in ["stop", "start"] {
        let reply = api.post(&format!("/api/workspaces/{id}/{verb}"), "").await;
        assert_eq!(reply.status, 202, "{verb} {id}: {}", reply.body);
        let end = events.until(ended(id), Duration::from_secs(20)).await;
        assert_eq!(end["step"], "done", "the {verb} of {id} failed: {end}");
    }
}

// ---- mise after a start -----------------------------------------------------------------------

#[cfg(feature = "mise")]
pub(super) fn mise_fetches(rig: &Rig) -> Vec<(Vec<String>, Option<String>)> {
    rig.guest.mise_fetches.lock().unwrap().clone()
}
