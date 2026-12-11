// SPDX-License-Identifier: AGPL-3.0-or-later
//! A real API on loopback and a raw HTTP/1.1 client, so tests control every header byte (a
//! normal client would fix up `Host` and refuse odd requests).

use std::fmt::Write as _;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use puddle_api::{
    ApiConfig, ApiServer, ApiToken, EventHub, MemorySettings, NoNames, RunningApi, Services,
};
use puddle_netpolicy::CompanySignals;
use puddle_secrets::MemoryStore;
use puddle_services::{
    backup::BackupService, block_check::BlockCheck, credentials::CredentialService,
    credentials::FakeCredentials, dev_cert::DevCertService, doctor::DoctorService,
    fake_workspaces::FakeLauncher, fake_workspaces::FakeWorkspaces, learned::FakeLearned,
    network_health::NetworkHealthService, ports::FakePorts, proxy_sign_in::FakeProxySignIns,
    repos::FakeRepos, restore::RestoreService, terminals::FakeTerminals, uploads::FakeUploads,
};
use puddle_store::{Limits, ManualClock, Store};
use puddle_types::{EgressRequest, Host, SuffixAllows, WorkspaceId};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// Epoch ms the test clock starts at.
pub(crate) const START_MS: u64 = 1_700_000_000_000;

/// How long any single network step in a test may take.
pub(crate) const STEP: Duration = Duration::from_secs(10);

pub(crate) struct Api {
    pub(crate) running: RunningApi,
    pub(crate) addr: SocketAddr,
    pub(crate) token: String,
    pub(crate) store: Arc<Store>,
    pub(crate) events: Arc<EventHub>,
    pub(crate) settings: Arc<MemorySettings>,
    pub(crate) clock: Arc<ManualClock>,
    pub(crate) workspaces: FakeWorkspaces,
    pub(crate) launcher: Arc<FakeLauncher>,
    /// The credentials service the API runs on, unless the test brought its own.
    pub(crate) credentials: Arc<FakeCredentials>,
    /// Where the API keeps the values of environment secrets.
    pub(crate) secrets: Arc<MemoryStore>,
    /// The repository lists the API runs on (not wired when the test started without them).
    pub(crate) repos: Arc<FakeRepos>,
    /// The ports service the API runs on.
    pub(crate) ports: Arc<FakePorts>,
    /// The uploads service the API runs on.
    pub(crate) uploads: Arc<FakeUploads>,
    /// The learned pass-through hosts the API serves.
    pub(crate) learned: Arc<FakeLearned>,
    /// The terminals service the API runs on.
    pub(crate) terminals: Arc<FakeTerminals>,
    /// The proxy sign-ins the API serves.
    pub(crate) proxy_sign_ins: Arc<FakeProxySignIns>,
}

pub(crate) async fn start() -> Api {
    start_with(ApiConfig::default()).await
}

pub(crate) async fn start_with(config: ApiConfig) -> Api {
    start_inner(Options {
        config,
        ..Options::default()
    })
    .await
}

/// An API serving this network-health report.
pub(crate) async fn start_with_network(network: Arc<dyn NetworkHealthService>) -> Api {
    start_inner(Options {
        network: Some(network),
        ..Options::default()
    })
    .await
}

/// An API making backups through `backup`.
pub(crate) async fn start_with_backup(backup: Arc<dyn BackupService>) -> Api {
    start_inner(Options {
        backup: Some(backup),
        ..Options::default()
    })
    .await
}

/// An API reading restore uploads through `restore`.
pub(crate) async fn start_with_restore(restore: Arc<dyn RestoreService>) -> Api {
    start_inner(Options {
        restore: Some(restore),
        ..Options::default()
    })
    .await
}

/// An API running the system check through `doctor`.
pub(crate) async fn start_with_doctor(doctor: Arc<dyn DoctorService>) -> Api {
    start_inner(Options {
        doctor: Some(doctor),
        ..Options::default()
    })
    .await
}

/// An API reporting the development certificate's state through `dev_cert`.
pub(crate) async fn start_with_dev_cert(dev_cert: Arc<dyn DevCertService>) -> Api {
    start_inner(Options {
        dev_cert: Some(dev_cert),
        ..Options::default()
    })
    .await
}

/// An API with this `config` reporting the development certificate's state through `dev_cert`.
pub(crate) async fn start_with_config_and_dev_cert(
    config: ApiConfig,
    dev_cert: Arc<dyn DevCertService>,
) -> Api {
    start_inner(Options {
        config,
        dev_cert: Some(dev_cert),
        ..Options::default()
    })
    .await
}

/// An API whose services have no workspaces implementation (what `Services::new` gives).
pub(crate) async fn start_without_workspaces() -> Api {
    start_inner(Options {
        with_workspaces: false,
        ..Options::default()
    })
    .await
}

/// An API whose credentials service is `credentials` (`Api::credentials` is then an unused fake).
pub(crate) async fn start_with_credentials(credentials: Arc<dyn CredentialService>) -> Api {
    start_inner(Options {
        own_credentials: Some(credentials),
        ..Options::default()
    })
    .await
}

/// An API whose services have no repository lists (what `Services::new` gives).
pub(crate) async fn start_without_repos() -> Api {
    start_inner(Options {
        with_repos: false,
        ..Options::default()
    })
    .await
}

/// An API whose host reads the company network through `signals`.
pub(crate) async fn start_with_company_signals(signals: Arc<dyn CompanySignals>) -> Api {
    start_inner(Options {
        company_signals: Some(signals),
        ..Options::default()
    })
    .await
}

/// An API whose proxy refuses what `blocks` says before it asks the rules.
pub(crate) async fn start_with_block_check(blocks: Arc<dyn BlockCheck>) -> Api {
    start_inner(Options {
        block_check: Some(blocks),
        ..Options::default()
    })
    .await
}

/// What a test's API is wired with; the default is the usual server with every fake wired.
struct Options {
    config: ApiConfig,
    with_workspaces: bool,
    network: Option<Arc<dyn NetworkHealthService>>,
    own_credentials: Option<Arc<dyn CredentialService>>,
    doctor: Option<Arc<dyn DoctorService>>,
    backup: Option<Arc<dyn BackupService>>,
    restore: Option<Arc<dyn RestoreService>>,
    with_repos: bool,
    dev_cert: Option<Arc<dyn DevCertService>>,
    company_signals: Option<Arc<dyn CompanySignals>>,
    block_check: Option<Arc<dyn BlockCheck>>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            config: ApiConfig::default(),
            with_workspaces: true,
            network: None,
            own_credentials: None,
            doctor: None,
            backup: None,
            restore: None,
            with_repos: true,
            dev_cert: None,
            company_signals: None,
            block_check: None,
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one list of the fakes every API test is wired with"
)]
async fn start_inner(options: Options) -> Api {
    let Options {
        config,
        with_workspaces,
        network,
        own_credentials,
        doctor,
        backup,
        restore,
        with_repos,
        dev_cert,
        company_signals,
        block_check,
    } = options;
    let clock = Arc::new(ManualClock::new(START_MS));
    let events = Arc::new(EventHub::default());
    let store = Arc::new(
        Store::open_in_memory(clock.clone(), Limits::default())
            .unwrap()
            .with_events(events.clone()),
    );
    let settings = Arc::new(MemorySettings::default());
    let launcher = Arc::new(FakeLauncher::new());
    let workspaces = FakeWorkspaces::with_options(
        events.clone(),
        clock.clone(),
        launcher.clone(),
        Duration::ZERO,
    );
    let token = ApiToken::generate().unwrap();
    let services = Services::new(
        store.clone(),
        settings.clone(),
        events.clone(),
        clock.clone(),
    )
    .with_front_resolver(Arc::new(NoNames))
    .with_all_users(Arc::new(puddle_store::testing::all_users()));
    let services = if with_workspaces {
        services.with_workspaces(Arc::new(workspaces.clone()))
    } else {
        services
    };
    let services = match network {
        Some(network) => services.with_network_health(network),
        None => services,
    };
    let secrets = Arc::new(MemoryStore::new());
    let services = services.with_secret_store(secrets.clone());
    let credentials = Arc::new(FakeCredentials::new());
    let services =
        services.with_credentials(own_credentials.unwrap_or_else(|| credentials.clone()));
    let services = doctor.into_iter().fold(services, Services::with_doctor);
    let services = backup.into_iter().fold(services, Services::with_backup);
    let services = restore.into_iter().fold(services, Services::with_restore);
    let services = dev_cert.into_iter().fold(services, Services::with_dev_cert);
    let repos = Arc::new(FakeRepos::new());
    let services = if with_repos {
        services.with_repos(repos.clone())
    } else {
        services
    };
    let ports = Arc::new(FakePorts::new());
    let services = services.with_ports(ports.clone());
    let uploads = Arc::new(FakeUploads::new());
    let services = services.with_uploads(uploads.clone());
    let learned = Arc::new(FakeLearned::new());
    let services = services.with_learned(learned.clone());
    let terminals = Arc::new(FakeTerminals::new());
    let services = services.with_terminals(terminals.clone());
    let proxy_sign_ins = Arc::new(FakeProxySignIns::new());
    let services = services.with_proxy_sign_ins(proxy_sign_ins.clone());
    let services = services.with_account_secrets(store.take_account_secrets().unwrap());
    let services = company_signals
        .into_iter()
        .fold(services, Services::with_company_signals);
    let services = block_check
        .into_iter()
        .fold(services, Services::with_block_check);
    let server = ApiServer::bind(config, token.clone(), services)
        .await
        .unwrap();
    let addr = server.local_addr();
    let running = server.spawn();
    Api {
        running,
        addr,
        token: token.expose().to_owned(),
        store,
        events,
        settings,
        clock,
        workspaces,
        launcher,
        credentials,
        secrets,
        repos,
        ports,
        uploads,
        learned,
        terminals,
        proxy_sign_ins,
    }
}

impl Api {
    /// Records the owner as the user of workspace `name`, made without a create (seeded, or an id
    /// only the store knows), as the first start does for the workspaces listed from before; one
    /// already recorded keeps its user. A workspace with no recorded user is nobody's: every route
    /// answers 404 for it.
    pub(crate) fn own(&self, name: &str) {
        let id = WorkspaceId::new(name).unwrap();
        if self.store.workspace_owner(&id).unwrap().is_none() {
            puddle_store::testing::own(&self.store, &id);
        }
    }

    pub(crate) fn host(&self) -> String {
        format!("127.0.0.1:{}", self.addr.port())
    }

    /// [`Self::send_exact`], except that a settings save is topped up with the keys the route
    /// requires (as `null`) and, on the global route, the `revision` of a read made now, so a
    /// test of anything else names only the field it sets. A test of what the route requires
    /// uses `send_exact`.
    pub(crate) async fn send(&self, method: &str, path: &str, body: Option<&Value>) -> Reply {
        let mut filled = body.map(|b| fill_settings_keys(method, path, b));
        if let Some(Value::Object(object)) = filled.as_mut()
            && method == "PUT"
            && path == "/api/settings"
            && !object.contains_key("revision")
        {
            let read = self.send_exact("GET", path, None).await.json();
            // Settings that cannot be read have no revision; the save is refused for that
            // before the revision is looked at.
            let revision = read["revision"].as_str().unwrap_or_default();
            object.insert("revision".to_owned(), revision.into());
        }
        self.send_exact(method, path, filled.as_ref()).await
    }

    /// A well-formed request with the token, our `Host` and `Connection: close`, body as given.
    pub(crate) async fn send_exact(&self, method: &str, path: &str, body: Option<&Value>) -> Reply {
        let mut head = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nConnection: close\r\n",
            self.host(),
            self.token
        );
        let body = body.map(Value::to_string).unwrap_or_default();
        if !body.is_empty() || matches!(method, "POST" | "PUT") {
            let _ = write!(
                head,
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                body.len()
            );
        }
        head.push_str("\r\n");
        head.push_str(&body);
        raw(self.addr, head.as_bytes()).await
    }

    /// A request whose body is `file` as it is (a file upload), with the token.
    pub(crate) async fn send_file(&self, method: &str, path: &str, file: &[u8]) -> Reply {
        let head = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nConnection: close\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n\r\n",
            self.host(),
            self.token,
            file.len()
        );
        let mut request = head.into_bytes();
        request.extend_from_slice(file);
        raw(self.addr, &request).await
    }

    pub(crate) async fn get(&self, path: &str) -> Reply {
        self.send("GET", path, None).await
    }

    /// Makes the workspace (the owner's unless recorded otherwise) ask for `host:443` once, as the
    /// proxy would; returns the pending id.
    pub(crate) fn request(&self, workspace: &str, host: &str) -> i64 {
        self.own(workspace);
        let decision = self
            .store
            .decide(
                &EgressRequest::new(
                    WorkspaceId::new(workspace).unwrap(),
                    Host::parse_normalised(host).unwrap(),
                    443,
                ),
                SuffixAllows::Count,
            )
            .unwrap();
        match decision {
            puddle_types::Decision::Pending(outcome) => outcome.pending_id().unwrap().get(),
            other => panic!("expected a pending decision, got {other:?}"),
        }
    }
}

#[derive(Debug)]
pub(crate) struct Reply {
    pub(crate) status: u16,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: String,
}

impl Reply {
    pub(crate) fn json(&self) -> Value {
        serde_json::from_str(&self.body)
            .unwrap_or_else(|e| panic!("not JSON ({e}): {:?}", self.body))
    }

    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// The `error` code of an error body.
    pub(crate) fn error(&self) -> String {
        self.json()["error"].as_str().unwrap_or_default().to_owned()
    }
}

/// Sends `request` as is and reads the reply until the server closes.
pub(crate) async fn raw(addr: SocketAddr, request: &[u8]) -> Reply {
    let mut stream = tokio::time::timeout(STEP, TcpStream::connect(addr))
        .await
        .unwrap()
        .unwrap();
    stream.write_all(request).await.unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(STEP, stream.read_to_end(&mut bytes))
        .await
        .expect("reply within the step timeout")
        .unwrap();
    parse(&bytes)
}

pub(crate) fn parse(bytes: &[u8]) -> Reply {
    let text = String::from_utf8_lossy(bytes);
    let (head, body) = text
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("no header end in {text:?}"));
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap();
    let status = status_line
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| panic!("bad status line {status_line:?}"));
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .collect();
    let chunked = headers.iter().any(|(k, v)| {
        k.eq_ignore_ascii_case("transfer-encoding") && v.eq_ignore_ascii_case("chunked")
    });
    let body = if chunked {
        dechunk(body)
    } else {
        body.to_owned()
    };
    Reply {
        status,
        headers,
        body,
    }
}

fn dechunk(mut rest: &str) -> String {
    let mut out = String::new();
    while let Some((size, after)) = rest.split_once("\r\n") {
        let size = usize::from_str_radix(size.trim(), 16).unwrap_or(0);
        if size == 0 {
            break;
        }
        out.push_str(&after[..size]);
        rest = after[size..].trim_start_matches("\r\n");
    }
    out
}

/// The handshake's nonce (a fixed one is fine: the host only echoes its hash).
const NONCE: &str = "AQIDBAUGBwgJCgsMDQ4PEA==";

/// A WebSocket client written by hand, so a test can see what a library client hides: whether the
/// host keeps the connection open until the page has answered its close.
pub(crate) struct RawSocket {
    stream: TcpStream,
    pending: Vec<u8>,
}

impl RawSocket {
    /// Opens `path` as a WebSocket with the given sub-protocols and, when given, a `Host`.
    pub(crate) async fn open(
        addr: SocketAddr,
        path: &str,
        host: Option<&str>,
        protocols: &str,
    ) -> Self {
        let host = host.map_or_else(|| addr.to_string(), str::to_owned);
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
             Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {NONCE}\r\n\
             Sec-WebSocket-Protocol: {protocols}\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut socket = Self {
            stream,
            pending: Vec::new(),
        };
        let head = loop {
            if let Some(end) = socket.pending.windows(4).position(|w| w == b"\r\n\r\n") {
                break socket.pending.drain(..end + 4).collect::<Vec<u8>>();
            }
            assert!(socket.fill(STEP).await, "the handshake ended early");
        };
        let head = String::from_utf8_lossy(&head);
        assert!(head.starts_with("HTTP/1.1 101"), "{head}");
        socket
    }

    /// Reads more bytes; false when the connection ended.
    async fn fill(&mut self, within: Duration) -> bool {
        let mut buffer = [0_u8; 4096];
        let read = tokio::time::timeout(within, self.stream.read(&mut buffer))
            .await
            .expect("bytes or the end of the connection in time");
        match read {
            Ok(0) | Err(_) => false,
            Ok(n) => {
                self.pending.extend_from_slice(&buffer[..n]);
                true
            }
        }
    }

    /// The next frame from the host as (opcode, payload).
    async fn frame(&mut self) -> (u8, Vec<u8>) {
        loop {
            if self.pending.len() >= 2 {
                let (opcode, short) = (self.pending[0] & 0x0f, usize::from(self.pending[1] & 0x7f));
                let (head, length) = match short {
                    126 if self.pending.len() >= 4 => (
                        4,
                        usize::from(u16::from_be_bytes([self.pending[2], self.pending[3]])),
                    ),
                    126 => (usize::MAX, 0),
                    127 => panic!("a frame this size is not expected"),
                    n => (2, n),
                };
                if head != usize::MAX && self.pending.len() >= head + length {
                    let payload = self.pending[head..head + length].to_vec();
                    self.pending.drain(..head + length);
                    return (opcode, payload);
                }
            }
            assert!(
                self.fill(STEP).await,
                "the host closed before the close frame"
            );
        }
    }

    /// Reads frames until the host's close frame; its status code.
    pub(crate) async fn read_close(&mut self) -> u16 {
        loop {
            let (opcode, payload) = self.frame().await;
            if opcode == 0x8 {
                return u16::from_be_bytes([payload[0], payload[1]]);
            }
        }
    }

    /// Sends one masked frame.
    pub(crate) async fn send(&mut self, opcode: u8, payload: &[u8]) {
        let mask = [1_u8, 2, 3, 4];
        let mut frame = vec![0x80 | opcode, 0x80 | u8::try_from(payload.len()).unwrap()];
        frame.extend_from_slice(&mask);
        frame.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        self.stream.write_all(&frame).await.unwrap();
    }

    /// After the host's close: the host must keep the connection open until the page answers, then
    /// end it. Dropping it at once resets the connection when the page is still sending.
    pub(crate) async fn answer_close_after_a_pause(&mut self) {
        let early = tokio::time::timeout(
            Duration::from_millis(300),
            self.stream.read(&mut [0_u8; 64]),
        )
        .await;
        assert!(
            early.is_err(),
            "the host closed the connection before the page answered: {early:?}"
        );
        self.send(0x8, &1000_u16.to_be_bytes()).await;
        while self.fill(STEP).await {}
    }
}

/// Adds the keys a settings save must carry, as `null`, to a body that lacks them.
fn fill_settings_keys(method: &str, path: &str, body: &Value) -> Value {
    let mut body = body.clone();
    let layer = if path == "/api/settings" {
        "workspace_defaults"
    } else if path.starts_with("/api/settings/workspaces/") {
        "overrides"
    } else {
        return body;
    };
    let Some(object) = body.as_object_mut().filter(|_| method == "PUT") else {
        return body;
    };
    if path == "/api/settings" {
        for key in ["vscode_server", "ui", "tools", "limits"] {
            object
                .entry(key)
                .or_insert_with(|| Value::Object(serde_json::Map::new()));
        }
    }
    let Value::Object(layer) = object
        .entry(layer)
        .or_insert_with(|| Value::Object(serde_json::Map::new()))
    else {
        return body;
    };
    layer
        .entry("editor")
        .or_insert_with(|| Value::Object(serde_json::Map::new()));
    for key in [
        "memory",
        "cpus",
        "reconnection_grace",
        "zoom_hotkeys",
        "wildcards_reach_local",
        "clipboard_read",
        "direct_ssh",
        "capture_logins",
        "accent",
        "warn_foreign_credentials",
    ] {
        layer.entry(key).or_insert(Value::Null);
    }
    if let Value::Object(toggles) = layer
        .entry("local_toggles")
        .or_insert_with(|| Value::Object(serde_json::Map::new()))
    {
        for key in [
            "loopback",
            "private",
            "link_local",
            "metadata",
            "special",
            "company_network",
        ] {
            toggles.entry(key).or_insert(Value::Null);
        }
    }
    body
}
