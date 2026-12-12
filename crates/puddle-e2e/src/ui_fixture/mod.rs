// SPDX-License-Identifier: AGPL-3.0-or-later
//! The UI fixture backend: the real `puddle-api` router on an in-memory store, a manual
//! clock and in-memory settings, seeded from a [`Scenario`] and driven by scripted [`Step`]s.
//!
//! A UI test therefore exercises the real Host/Origin/token guard, error bodies, SSE framing and
//! wire types; only what sits behind the API is fake. When a later task puts a new service behind
//! the API, its fake is built in `Fixture::build_state`, and a field in [`Scenario`] seeds it
//! (workspaces are the first: [`WorkspaceSeed`]); new events need nothing here (an
//! [`Event`] in JSON
//! is a step).
//!
//! The fixture is for tests and development only. It listens on `127.0.0.1`, keeps nothing on
//! disk but the connection files, and is never a dependency of a product crate.
//!
//! Besides the API, a small control server (see [`control`]) lets a test or a developer emit
//! events, move the clock, run a script, restart the API (open event streams end) or reset the
//! data.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::Duration;

use puddle_api::{
    ApiConfig, ApiServer, ApiToken, ConnectionInfo, EventHub, MemorySettings, RunningApi, Services,
    SettingsRepo,
};
use puddle_api::{NoNames, PublicHost, Remote, RemoteServing};
use puddle_netpolicy::StaticSignals;
use puddle_secrets::{
    AccountName, DiscoveredAccount, Discovery, HostName, Listing as FoundListing, OrgName,
    SignInStart, SourceError, Tool,
};
use puddle_services::wire::{CredentialSource, DevCertificate, FoundAccount, FoundVia};
use puddle_services::{
    backup::FakeBackup, checkouts::Found, checkouts::FoundList, checkouts::RemoteNote,
    credentials::FakeCredentials, dev_cert::FakeDevCert, doctor::FakeDoctor,
    fake_workspaces::FakeLauncher, fake_workspaces::FakeWorkspaces, fake_workspaces::Unsaved,
    learned::FakeLearned, network_health::FakeNetworkHealth, ports::FakePorts,
    proxy_sign_in::FakeProxySignIns, terminals::FakeTerminals, workspaces::Listing,
    workspaces::Operation, workspaces::RepoFindings, workspaces::Repository,
    workspaces::RepositoryDraft, workspaces::ShellInitCheck, workspaces::StartFolder,
    workspaces::WorkspaceRecord, workspaces::check_repositories, workspaces::entry_id_from_text,
};
use puddle_settings::GLOBAL_SCHEMA_VERSION;
use puddle_store::AccountSecrets;
use puddle_store::{
    Actor, Clock, IdentityId, Limits, ManualClock, NewRequestRule, NewRule, Pattern, RepoRef,
    Scope, Store, UserId,
};
use puddle_types::{
    BlockReason, CompanySignal, ConnectionDecision, ConnectionEvent, ConnectionReason,
    EgressRequest, Event, EventSink, Host, HttpRequestLine, ImageRef, LocalCategory, MemoryMib,
    Methods, PathPattern, Problem, Problems, Program, RequestRuleId, SuffixAllows, WorkspaceId,
    WorkspaceStatus,
};
use tokio::sync::Mutex;

mod access_log;
pub mod cli;
pub mod control;
mod repos;
pub mod scenario;
pub mod stack;

pub use scenario::{CheckoutSeed, RemoteNoteSeed};
pub use scenario::{
    ConnectionSeed, CredentialsSeed, DecisionSeed, EffectSeed, EnvKindSeed, EnvSeed, GitRepoSeed,
    GitSeed, KeptLoginSeed, ProblemSeed, ProfileSeed, ReadBy, RepoItemSeed, RepoListSeed,
    RepoNoteSeed, RepoProblemSeed, RepoSeed, RequestLineSeed, RequestRuleSeed, RequestSeed,
    RuleSeed, Scenario, SettingsSeed, StatusSeed, Step, UnreadableSeed, UnreadableWhy, UnsavedSeed,
    WorkspaceOperationSeed, WorkspaceSeed,
};

/// The built-in scenarios (`ui/e2e/fixtures/*.json`), by name.
const BUILT_IN: [(&str, &str); 24] = [
    (
        "default",
        include_str!("../../../../ui/e2e/fixtures/default.json"),
    ),
    (
        "empty",
        include_str!("../../../../ui/e2e/fixtures/empty.json"),
    ),
    (
        "lived-in",
        include_str!("../../../../ui/e2e/fixtures/lived-in.json"),
    ),
    (
        "corporate-network",
        include_str!("../../../../ui/e2e/fixtures/corporate-network.json"),
    ),
    (
        "company-proxy-env",
        include_str!("../../../../ui/e2e/fixtures/company-proxy-env.json"),
    ),
    (
        "company-network",
        include_str!("../../../../ui/e2e/fixtures/company-network.json"),
    ),
    (
        "network-trouble",
        include_str!("../../../../ui/e2e/fixtures/network-trouble.json"),
    ),
    (
        "volume-missing",
        include_str!("../../../../ui/e2e/fixtures/volume-missing.json"),
    ),
    (
        "disks-full",
        include_str!("../../../../ui/e2e/fixtures/disks-full.json"),
    ),
    (
        "git-identities",
        include_str!("../../../../ui/e2e/fixtures/git-identities.json"),
    ),
    (
        "azure-cli",
        include_str!("../../../../ui/e2e/fixtures/azure-cli.json"),
    ),
    (
        "azure-cli-missing",
        include_str!("../../../../ui/e2e/fixtures/azure-cli-missing.json"),
    ),
    (
        "repo-lists",
        include_str!("../../../../ui/e2e/fixtures/repo-lists.json"),
    ),
    (
        "first-run",
        include_str!("../../../../ui/e2e/fixtures/first-run.json"),
    ),
    (
        "unmanaged-checkouts",
        include_str!("../../../../ui/e2e/fixtures/unmanaged-checkouts.json"),
    ),
    (
        "start-folder-missing",
        include_str!("../../../../ui/e2e/fixtures/start-folder-missing.json"),
    ),
    (
        "environment",
        include_str!("../../../../ui/e2e/fixtures/environment.json"),
    ),
    (
        "multi-user",
        include_str!("../../../../ui/e2e/fixtures/multi-user.json"),
    ),
    (
        "request-rules",
        include_str!("../../../../ui/e2e/fixtures/request-rules.json"),
    ),
    (
        "ids-differ",
        include_str!("../../../../ui/e2e/fixtures/ids-differ.json"),
    ),
    (
        "inbox-workspaces",
        include_str!("../../../../ui/e2e/fixtures/inbox-workspaces.json"),
    ),
    (
        "two-running",
        include_str!("../../../../ui/e2e/fixtures/two-running.json"),
    ),
    (
        "twelve-workspaces",
        include_str!("../../../../ui/e2e/fixtures/twelve-workspaces.json"),
    ),
    (
        "refused-by-design",
        include_str!("../../../../ui/e2e/fixtures/refused-by-design.json"),
    ),
];

/// Names of the built-in scenarios.
#[must_use]
pub fn built_in_names() -> Vec<&'static str> {
    BUILT_IN.iter().map(|(name, _)| *name).collect()
}

/// Reads a scenario: a built-in name, or the path of a JSON file.
///
/// # Errors
///
/// A readable message if the file can't be read or isn't a valid scenario.
pub fn load_scenario(name_or_path: &str) -> Result<Scenario, String> {
    let (label, text) = match BUILT_IN.iter().find(|(name, _)| *name == name_or_path) {
        Some((name, text)) => ((*name).to_owned(), (*text).to_owned()),
        None => (
            name_or_path.to_owned(),
            std::fs::read_to_string(name_or_path).map_err(|err| {
                format!(
                    "scenario {name_or_path:?} is neither a built-in ({}) nor a readable file: {err}",
                    built_in_names().join(", ")
                )
            })?,
        ),
    };
    let mut scenario: Scenario = serde_json::from_str(&text)
        .map_err(|err| format!("scenario {label:?} is not valid: {err}"))?;
    if scenario.name.is_empty() {
        scenario.name = label;
    }
    Ok(scenario)
}

/// How to start a fixture.
#[derive(Debug, Clone)]
pub struct FixtureOptions {
    /// Port of the API on `127.0.0.1`; 0 lets the OS pick.
    pub port: u16,
    /// Where to write the connection file (`{version, url, token}`, what `npm run dev` and the
    /// Playwright setup read). The control server's address goes to `<file>.control`.
    pub connection_file: Option<PathBuf>,
    /// What to start with.
    pub scenario: Scenario,
    /// A folder to write the access log of the app's files into (`access_log`), or none.
    pub access_log_dir: Option<PathBuf>,
}

/// What the API runs on. Replaced as a whole by [`Fixture::reset`].
struct State {
    store: Arc<Store>,
    clock: Arc<ManualClock>,
    events: Arc<EventHub>,
    settings: Arc<MemorySettings>,
    workspaces: FakeWorkspaces,
    network: Arc<FakeNetworkHealth>,
    /// The proxy sign-ins the Settings screen stores; they show in the network report too.
    proxy_sign_ins: Arc<FakeProxySignIns>,
    credentials: Arc<FakeCredentials>,
    /// Where the values of environment secrets are kept: in memory, so the screens can set one and
    /// the tests can see that it never comes back.
    secrets: Arc<puddle_secrets::MemoryStore>,
    repos: Arc<repos::HeldRepos>,
    doctor: Arc<FakeDoctor>,
    backup: Arc<FakeBackup>,
    restore: Arc<puddle_services::restore::FakeRestore>,
    dev_cert: Arc<FakeDevCert>,
    /// The background problems the API lists; kept here so they outlive a rebind of the API.
    problems: Arc<Problems>,
    /// Every workspace's ports: nothing listens until a test or scenario says so.
    ports: Arc<FakePorts>,
    /// Every workspace's learned pass-through hosts: none until a step says so.
    learned: Arc<FakeLearned>,
    /// The sign-in secrets of a multi-user scenario, kept so that a restart of the API reuses them
    /// (the store hands them out once).
    account_secrets: Option<Arc<AccountSecrets>>,
    api: Option<RunningApi>,
}

/// The public name a multi-user scenario's API answers to besides the loopback address.
const MULTI_USER_HOST: &str = "puddle.example.org";

/// A running fixture: the API, its fakes and the scenario that seeded them.
pub struct Fixture {
    state: Mutex<State>,
    scenario: Mutex<Scenario>,
    token: ApiToken,
    /// The requested port, then the bound one, so a restart comes back on the same port.
    port: AtomicU16,
    connection_file: Option<PathBuf>,
    access_log: Option<access_log::AccessLog>,
}

impl Fixture {
    /// Seeds the fakes from the scenario, binds the API and writes the connection file.
    ///
    /// # Errors
    ///
    /// A readable message if the port can't be bound, the scenario can't be applied or the
    /// connection file can't be written.
    pub async fn start(options: FixtureOptions) -> Result<Arc<Self>, String> {
        let token = ApiToken::generate().map_err(|err| err.to_string())?;
        let state = Self::build_state(&options.scenario)?;
        let access_log = options
            .access_log_dir
            .as_deref()
            .map(access_log::AccessLog::open)
            .transpose()?;
        let fixture = Arc::new(Self {
            state: Mutex::new(state),
            scenario: Mutex::new(options.scenario),
            token,
            port: AtomicU16::new(options.port),
            connection_file: options.connection_file,
            access_log,
        });
        fixture.bind().await?;
        Ok(fixture)
    }

    /// The fakes behind the API, seeded. The store emits its events into the same hub the API's
    /// streams read, so a scenario's decisions and rule changes reach the page as they would live.
    fn build_state(scenario: &Scenario) -> Result<State, String> {
        let start = scenario.start_ms();
        let clock = Arc::new(ManualClock::new(start));
        let events = Arc::new(EventHub::default());
        let store = Arc::new(
            Store::open_in_memory(clock.clone(), Limits::default())
                .map_err(|err| err.to_string())?
                .with_events(events.clone()),
        );
        let settings = Arc::new(MemorySettings::default());
        let workspaces = FakeWorkspaces::with_options(
            events.clone(),
            clock.clone(),
            Arc::new(FakeLauncher::new()),
            Duration::from_millis(scenario.workspace_step_delay_ms),
        );
        let proxy_sign_ins = Arc::new(FakeProxySignIns::new());
        let network =
            Arc::new(FakeNetworkHealth::new(clock.clone()).with_sign_ins(proxy_sign_ins.clone()));
        let credentials = Arc::new(FakeCredentials::new());
        let repos = Arc::new(repos::HeldRepos::new(credentials.clone()));
        let doctor = Arc::new(FakeDoctor::new());
        let backup = Arc::new(FakeBackup::new());
        let restore = Arc::new(puddle_services::restore::FakeRestore::new());
        let dev_cert = Arc::new(FakeDevCert::new(DevCertificate::NotChecked));
        let problems = Arc::new(Problems::new(events.clone()));
        let account_secrets = if scenario.multi_user {
            Some(sign_in_secrets(&store)?)
        } else {
            None
        };
        let state = State {
            store,
            clock,
            events,
            settings,
            workspaces,
            network,
            proxy_sign_ins,
            credentials,
            secrets: Arc::new(puddle_secrets::MemoryStore::new()),
            repos,
            doctor,
            backup,
            restore,
            dev_cert,
            problems,
            ports: Arc::new(FakePorts::new()),
            learned: Arc::new(FakeLearned::new()),
            account_secrets,
            api: None,
        };
        state.seed(scenario)?;
        Ok(state)
    }

    /// Binds the API on the fixed port (retrying briefly: a restart rebinds the port just
    /// released) and writes the connection file.
    async fn bind(&self) -> Result<(), String> {
        let mut state = self.state.lock().await;
        let mut last = String::new();
        // flake-ok: retries the bind (an operation) and returns its last error, which the kit's waits would panic on.
        for _ in 0..100 {
            let services = Services::new(
                state.store.clone(),
                state.settings.clone(),
                state.events.clone(),
                state.clock.clone(),
            )
            .with_workspaces(Arc::new(state.workspaces.clone()))
            // The server's own jobs (the system-managed plan) list every user's workspaces; without this reach they raise a problem at start.
            .with_all_users(Arc::new(puddle_store::testing::all_users()))
            .with_network_health(state.network.clone())
            // A private-access client is active, so an address in 100.64.0.0/10 is the company's.
            .with_company_signals(Arc::new(StaticSignals::new().with_private_access_client()))
            .with_credentials(state.credentials.clone())
            .with_secret_store(state.secrets.clone())
            .with_repos(state.repos.clone())
            .with_doctor(state.doctor.clone())
            .with_backup(state.backup.clone())
            .with_restore(state.restore.clone())
            .with_dev_cert(state.dev_cert.clone())
            .with_problems(state.problems.clone())
            .with_ports(state.ports.clone())
            .with_learned(state.learned.clone())
            // The proxy's guard refuses `localhost` before any rule while the loopback toggle is off.
            .with_block_check(Arc::new(puddle_services::FakeBlockCheck::default().with(
                "localhost",
                BlockReason::LocalToggle(LocalCategory::Loopback),
            )))
            .with_terminals(Arc::new(FakeTerminals::new()))
            .with_uploads(Arc::new(puddle_services::uploads::FakeUploads::new()))
            .with_proxy_sign_ins(state.proxy_sign_ins.clone());
            let mut config = ApiConfig::with_port(self.port.load(Ordering::SeqCst));
            if let Some(log) = &self.access_log {
                config.ui = config.ui.take().map(|assets| log.wrap(assets));
            }
            let mut services = services;
            if let Some(secrets) = &state.account_secrets {
                // Sign-in and the admin screen exist only on a public name: the desktop window's
                // token on the loopback address is still the owner.
                let host = PublicHost::parse(MULTI_USER_HOST).map_err(|err| err.to_string())?;
                let serving =
                    RemoteServing::new(vec![host], None).map_err(|err| err.to_string())?;
                config.remote = Some(Remote::new(serving));
                config.multi_user = true;
                services = services.with_front_resolver(Arc::new(NoNames));
                services.account_secrets = Some(secrets.clone());
            }
            match ApiServer::bind(config, self.token.clone(), services).await {
                Ok(server) => {
                    self.port
                        .store(server.local_addr().port(), Ordering::SeqCst);
                    if let Some(file) = &self.connection_file {
                        server
                            .connection_info()
                            .write(file)
                            .map_err(|err| err.to_string())?;
                    }
                    if let Some(log) = &self.access_log {
                        log.note(&format!("api bound {}", server.local_addr()));
                    }
                    state.api = Some(server.spawn());
                    return Ok(());
                }
                Err(err) => {
                    last = err.to_string();
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
        Err(last)
    }

    /// The API's address.
    pub async fn addr(&self) -> Option<SocketAddr> {
        self.state
            .lock()
            .await
            .api
            .as_ref()
            .map(RunningApi::local_addr)
    }

    /// What a client needs to reach the API.
    pub async fn connection_info(&self) -> Option<ConnectionInfo> {
        let addr = self.addr().await?;
        Some(ConnectionInfo {
            url: format!("http://{addr}"),
            token: self.token.clone(),
        })
    }

    /// Where events go: the hub the API's SSE streams read from.
    pub async fn event_sink(&self) -> Arc<dyn EventSink> {
        self.state.lock().await.events.clone()
    }

    /// Puts `event` on the stream, the workspace it names recorded as the owner's first (see
    /// `State::own`), so the owner's stream carries it.
    ///
    /// # Errors
    /// The workspace's user could not be recorded.
    pub async fn emit(&self, event: Event) -> Result<(), String> {
        let state = self.state.lock().await;
        event.workspace().map_or(Ok(()), |w| state.own(w))?;
        state.events.emit(event);
        Ok(())
    }

    /// The bearer token (the control server takes the same one).
    #[must_use]
    pub fn token(&self) -> &ApiToken {
        &self.token
    }

    /// The fixture clock, epoch ms.
    pub async fn now_ms(&self) -> u64 {
        self.state.lock().await.clock.now_ms()
    }

    /// The name of the running scenario.
    pub async fn scenario_name(&self) -> String {
        self.scenario.lock().await.name.clone()
    }

    /// The names of the scripts the running scenario has.
    pub async fn script_names(&self) -> Vec<String> {
        self.scenario.lock().await.scripts.keys().cloned().collect()
    }

    /// The ids of the pasted tokens the fake credential store keeps.
    pub async fn kept_tokens(&self) -> Vec<String> {
        self.state.lock().await.credentials.tokens()
    }

    /// How many requests wait for a decision.
    pub async fn pending_count(&self) -> usize {
        let state = self.state.lock().await;
        state
            .store
            .inbox(UserId::OWNER)
            .map(|groups| groups.iter().map(|g| g.rows.len()).sum())
            .unwrap_or_default()
    }

    /// Does one step.
    ///
    /// # Errors
    ///
    /// A readable message if the step names something invalid (a host, a pattern, a time in the
    /// past for an expiry).
    pub async fn apply(&self, step: &Step) -> Result<(), String> {
        if let Step::Wait { ms } = step {
            tokio::time::sleep(Duration::from_millis(*ms)).await;
            return Ok(());
        }
        self.state.lock().await.apply(step)
    }

    /// Runs the steps of a script in order.
    ///
    /// # Errors
    ///
    /// `Ok(false)` if the scenario has no such script; an error if a step fails (the earlier
    /// steps stay done).
    pub async fn run_script(&self, name: &str) -> Result<bool, String> {
        let steps = self.scenario.lock().await.scripts.get(name).cloned();
        let Some(steps) = steps else {
            return Ok(false);
        };
        for step in &steps {
            self.apply(step).await?;
        }
        Ok(true)
    }

    /// Drops every open connection (event streams end, so clients reconnect and refetch) and
    /// serves again on the same port with the same data.
    ///
    /// # Errors
    ///
    /// A readable message if the port can't be bound again.
    pub async fn restart(&self) -> Result<(), String> {
        let api = self.state.lock().await.api.take();
        if let Some(api) = api {
            api.shutdown().await;
        }
        self.bind().await
    }

    /// Starts over from a scenario (the running one when `None`): new store, clock and settings,
    /// the API restarted on the same port with the same token.
    ///
    /// # Errors
    ///
    /// A readable message if the scenario can't be applied or the port can't be bound again.
    pub async fn reset(&self, scenario: Option<Scenario>) -> Result<(), String> {
        let scenario = match scenario {
            Some(new) => new,
            None => self.scenario.lock().await.clone(),
        };
        let fresh = Self::build_state(&scenario)?;
        let old = std::mem::replace(&mut *self.state.lock().await, fresh).api;
        if let Some(api) = old {
            api.shutdown().await;
        }
        *self.scenario.lock().await = scenario;
        self.bind().await
    }

    /// Stops the API.
    pub async fn shutdown(&self) {
        let api = self.state.lock().await.api.take();
        if let Some(api) = api {
            api.shutdown().await;
        }
    }
}

/// Reads control files dropped into `dir` (one JSON object or an array per file; each is taken
/// once and deleted after its steps are applied). An object without `do` is read as a `request` (it has `host`) or a `bulk`
/// (it has `count`): the format the earlier `serve_ui` example took.
pub fn watch_drop_dir(fixture: Arc<Fixture>, dir: PathBuf) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let _ = tokio::fs::create_dir_all(&dir).await;
        let mut unreadable = HashSet::new();
        // flake-ok: a poller that runs until the task is aborted, not a wait for a condition.
        loop {
            drain_drop_dir(&fixture, &dir, &mut unreadable).await;
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
}

#[expect(
    clippy::print_stderr,
    reason = "a dev tool: a bad control file is reported on stderr, there is nobody else to tell"
)]
async fn drain_drop_dir(fixture: &Fixture, dir: &Path, unreadable: &mut HashSet<PathBuf>) {
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return;
    };
    let mut paths = Vec::new();
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "json") {
            paths.push(path);
        }
    }
    // Name order, so `a-1.json` applies before `a-2.json` whatever order the directory lists.
    paths.sort();
    unreadable.retain(|path| paths.contains(path));
    for path in paths {
        // Writers rename a finished file into place; a file that doesn't read or parse yet is
        // left for the next round, and said once so a typo isn't silent.
        let Ok(text) = tokio::fs::read_to_string(&path).await else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
            if unreadable.insert(path.clone()) {
                eprintln!(
                    "fixture: control file {} is not JSON yet; it stays until it parses",
                    path.display()
                );
            }
            continue;
        };
        let items = match value {
            serde_json::Value::Array(items) => items,
            item => vec![item],
        };
        for item in items {
            match step_from_drop(item) {
                Ok(step) => {
                    if let Err(err) = fixture.apply(&step).await {
                        eprintln!("fixture: control file {}: {err}", path.display());
                    }
                }
                Err(err) => eprintln!("fixture: control file {}: {err}", path.display()),
            }
        }
        // Deleted last: a writer that sees its file gone can rely on every step being applied.
        let _ = tokio::fs::remove_file(&path).await;
    }
}

/// An object from a control file as a [`Step`].
///
/// # Errors
///
/// A readable message if it is not a step.
pub fn step_from_drop(mut item: serde_json::Value) -> Result<Step, String> {
    if let Some(object) = item.as_object_mut()
        && !object.contains_key("do")
    {
        let kind = if object.contains_key("count") {
            "bulk"
        } else {
            "request"
        };
        object.insert("do".to_owned(), kind.into());
    }
    serde_json::from_value(item).map_err(|err| err.to_string())
}

impl State {
    /// Records the owner as the user of `workspace` unless one is recorded. The fixture serves
    /// the owner, as the desktop window does, and every workspace it names (seeded, asking for a
    /// host, given settings, named by an event) is theirs, as the install records it for a
    /// workspace listed from before; one with no recorded user would be nobody's.
    fn own(&self, workspace: &WorkspaceId) -> Result<(), String> {
        let recorded = self
            .store
            .workspace_owner(workspace)
            .map_err(|err| err.to_string())?;
        if recorded.is_none() {
            self.store
                .set_workspace_owner(workspace, UserId::OWNER)
                .map_err(|err| format!("workspace {workspace}: {err}"))?;
        }
        Ok(())
    }

    fn seed(&self, scenario: &Scenario) -> Result<(), String> {
        let start = scenario.start_ms();
        for rule in &scenario.rules {
            self.add_rule(rule, start)?;
        }
        for rule in &scenario.request_rules {
            self.add_request_rule(rule, start)?;
        }
        for request in &scenario.requests {
            self.request(request, start)?;
        }
        for connection in &scenario.connections {
            self.connection(connection, start)?;
        }
        for seed in &scenario.env {
            self.env_seed(&puddle_store::EnvScope::Global, seed)?;
        }
        let identities = self.identities(scenario)?;
        for workspace in &scenario.workspaces {
            self.workspace(workspace, start)?;
            self.workspace_git(workspace, &identities)?;
            self.workspace_environment(workspace)?;
        }
        self.credentials_seed(&scenario.credentials)?;
        self.repos
            .set_lists(repos::lists(&scenario.repo_lists, &identities, start)?);
        self.repos.set_profiles(&scenario.profiles)?;
        if let Some(global) = &scenario.settings.global {
            self.settings
                .save_global(global.clone())
                .map_err(|err| err.to_string())?;
        }
        for (name, document) in &scenario.settings.workspaces {
            self.own(&workspace(name)?)?;
            self.settings
                .save_workspace(&workspace(name)?, document.clone())
                .map_err(|err| err.to_string())?;
        }
        if let Some(report) = &scenario.network_health {
            self.network.set(report.clone());
        }
        if let Some(report) = &scenario.doctor {
            self.doctor.set(report.clone());
        }
        if let Some(state) = scenario.dev_certificate {
            self.dev_cert.set(state);
        }
        if !scenario.first_run_open {
            self.finish_first_run(start)?;
        }
        self.clock.set(start);
        Ok(())
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one arm per scenario step, read top to bottom"
    )]
    fn apply(&self, step: &Step) -> Result<(), String> {
        let now = self.clock.now_ms();
        match step {
            Step::Emit { event } => {
                if let Some(workspace) = event.workspace() {
                    self.own(workspace)?;
                }
                self.events.emit(event.clone());
            }
            Step::Advance { ms } => self.step_advance(*ms)?,
            // Handled by the caller: it must not hold the state while it sleeps.
            Step::Wait { .. } => {}
            Step::Request(request) => self.request(request, now)?,
            Step::SshAgentAsk {
                workspace: name,
                host: target,
                fingerprint,
            } => {
                let id = workspace(name)?;
                self.own(&id)?;
                self.store
                    .start_ssh_agent_ask(
                        &id,
                        target,
                        fingerprint
                            .as_deref()
                            .unwrap_or("SHA256:ZXhhbXBsZS1maXh0dXJlLWtleS1ub3QtcmVhbC0wMDA"),
                        "ssh-ed25519",
                    )
                    .map_err(|err| err.to_string())?;
            }
            Step::ProxySignInAsk { host } => {
                self.proxy_sign_ins.ask(host);
                self.events.emit(Event::ProxySignInAsked {
                    host: host.to_ascii_lowercase(),
                });
            }
            Step::Bulk {
                workspace,
                count,
                domain,
            } => self.step_bulk(workspace, *count, domain.as_deref(), now)?,
            Step::Spread { count } => self.step_spread(*count, now)?,
            Step::History { count } => self.step_history(*count, now)?,
            Step::LoginStoreRefuses { refuses } => {
                self.workspaces.set_login_store_refuses(*refuses);
            }
            Step::KeptLogins {
                workspace: name,
                logins,
                store_readable,
            } => self.step_kept_logins(name, logins, *store_readable)?,
            Step::OrphanVolume { id, remote } => {
                self.step_orphan_volume(id, remote.as_deref())?;
            }
            Step::NetworkHealth(report) => {
                let epoch = report.proxy.epoch;
                self.network.set((**report).clone());
                self.events.emit(Event::NetworkChanged { epoch });
            }
            Step::CredentialReadable { source, readable } => {
                let spec = source.clone().into_spec().map_err(|e| e.to_string())?;
                self.credentials
                    .set_unreadable(spec, (!readable).then_some(SourceError::NotSignedIn));
            }
            Step::CredentialRead {
                source,
                by,
                readable,
                ago_ms,
            } => self.step_credential_read(source, *by, *readable, *ago_ms)?,
            Step::CredentialsFound { accounts } => {
                self.credentials.set_found(found(accounts, &[])?);
            }
            Step::RepoLists { lists } => {
                let identities = self.identity_ids()?;
                self.repos.set_lists(repos::lists(lists, &identities, now)?);
            }
            Step::HoldRepos => self.repos.hold(),
            Step::ReleaseRepos => self.repos.release(),
            Step::Doctor(report) => self.doctor.set((**report).clone()),
            Step::BackupFails { reason } => self.backup.fail_with(reason.as_deref()),
            Step::RestorePreview {
                missing_disks,
                secrets,
            } => self
                .restore
                .set_facts(restore_facts(missing_disks, secrets)),
            Step::RestoreApplyFails { reason } => self.restore.fail_apply_with(reason.as_deref()),
            Step::RestoreResult { applied, message } => self
                .restore
                .set_result(restore_result(*applied, message.as_deref())),
            Step::SafetyCopies { names } => self.restore.set_safety_copies(safety_copies(names)),
            Step::DevCertificate {
                state,
                trust_answer,
                detail,
            } => self.step_dev_certificate(*state, *trust_answer, detail.as_deref()),
            Step::Problem(seed) => self.step_problem(seed)?,
            Step::ClearProblem { key } => self.problems.clear(key),
            Step::Listening {
                workspace: name,
                ports,
            } => self.step_listening(name, ports)?,
            Step::Learned {
                workspace: name,
                host,
                expires_in_secs,
                count,
            } => self.step_learned(name, host, *expires_in_secs, *count, now)?,
            Step::ShellInitCheck { refuses } => self.workspaces.set_shell_init_check(
                refuses
                    .clone()
                    .map_or(ShellInitCheck::Passed, ShellInitCheck::Refused),
            ),
            Step::Rule(rule) => self.add_rule(rule, now)?,
            Step::Connection(connection) => self.connection(connection, now)?,
            Step::HoldWorkspaces => self.workspaces.hold(),
            Step::ReleaseWorkspaces => self.workspaces.release(),
            Step::ChangeUnsavedWork {
                workspace: id,
                other,
            } => {
                self.workspaces
                    .set_unsaved_other(
                        &workspace(id)?,
                        Listing {
                            items: other.clone(),
                            more: 0,
                        },
                    )
                    .map_err(|err| err.to_string())?;
            }
            Step::FailWorkspace { operation, reason } => {
                self.step_fail_workspace(*operation, reason);
            }
        }
        Ok(())
    }

    fn step_advance(&self, ms: u64) -> Result<(), String> {
        self.clock.advance(ms);
        self.store
            .sweep()
            .map(|_| ())
            .map_err(|err| err.to_string())
    }

    fn step_bulk(
        &self,
        workspace: &str,
        count: u64,
        domain: Option<&str>,
        now: u64,
    ) -> Result<(), String> {
        let domain = domain.unwrap_or("bulk.example.org");
        for i in 0..count {
            self.request(
                &RequestSeed {
                    workspace: workspace.to_owned(),
                    host: format!("n{i}.{domain}"),
                    port: 443,
                    repeat: 1,
                    ago_ms: 0,
                    program: None,
                    request_line: None,
                },
                now,
            )?;
        }
        Ok(())
    }

    fn step_spread(&self, count: u64, now: u64) -> Result<(), String> {
        for i in 0..count {
            self.request(
                &RequestSeed {
                    workspace: format!("bulk-{}", i % 10),
                    host: format!("h{i}.d{}.example.org", i % 50),
                    port: 443,
                    repeat: 1,
                    ago_ms: 0,
                    program: None,
                    request_line: None,
                },
                now,
            )?;
        }
        Ok(())
    }

    fn step_history(&self, count: u64, now: u64) -> Result<(), String> {
        const WEEK_MS: u64 = 7 * 24 * 3_600_000;
        for i in 0..count {
            let decision = match i % 4 {
                0 => DecisionSeed::Allow,
                1 => DecisionSeed::Deny,
                2 => DecisionSeed::Pending,
                _ => DecisionSeed::Blocked,
            };
            self.connection(
                &ConnectionSeed {
                    workspace: format!("bulk-{}", i % 10),
                    host: format!("h{}.d{}.example.org", i % 200, i % 50),
                    port: 443,
                    decision,
                    reason: None,
                    request_line: None,
                    company_signal: None,
                    bytes_up: i % 5000,
                    bytes_down: (i % 700) * 1024,
                    ago_ms: (count - 1 - i) * WEEK_MS / count,
                },
                now,
            )?;
        }
        Ok(())
    }

    fn step_kept_logins(
        &self,
        name: &str,
        logins: &[KeptLoginSeed],
        store_readable: bool,
    ) -> Result<(), String> {
        let id = WorkspaceId::new(name).map_err(|err| format!("workspace id {name:?}: {err}"))?;
        self.workspaces.set_kept_logins(
            &id,
            puddle_services::workspaces::KeptLogins {
                logins: logins
                    .iter()
                    .map(|login| puddle_services::workspaces::KeptLogin {
                        service: login.service.clone(),
                        name: login.name.clone(),
                        since: login.since,
                    })
                    .collect(),
                store_readable,
            },
        );
        Ok(())
    }

    fn step_orphan_volume(&self, id: &str, remote: Option<&str>) -> Result<(), String> {
        let id = WorkspaceId::new(id).map_err(|err| format!("workspace id {id:?}: {err}"))?;
        let remote = remote
            .map(puddle_services::workspaces::RepoUrl::parse)
            .transpose()
            .map_err(|e| e.to_string())?;
        self.workspaces.add_orphan_volume(&id, remote);
        self.events.emit(Event::ProblemsChanged {});
        Ok(())
    }

    fn step_credential_read(
        &self,
        source: &CredentialSource,
        by: ReadBy,
        readable: bool,
        ago_ms: u64,
    ) -> Result<(), String> {
        let at = std::time::SystemTime::now() - Duration::from_millis(ago_ms);
        self.credentials.note_read_at(
            &source.clone().into_spec().map_err(|e| e.to_string())?,
            match by {
                ReadBy::Injection => puddle_secrets::ReadUse::Injection,
                ReadBy::RepositoryList => puddle_secrets::ReadUse::RepositoryList,
                ReadBy::Test => puddle_secrets::ReadUse::Test,
            },
            (!readable).then_some(SourceError::NotSignedIn),
            at,
        );
        self.events.emit(Event::IdentitiesChanged {});
        Ok(())
    }

    fn step_dev_certificate(
        &self,
        state: DevCertificate,
        trust_answer: Option<DevCertificate>,
        detail: Option<&str>,
    ) {
        self.dev_cert.set(state);
        self.dev_cert.set_trust_answer(
            trust_answer.unwrap_or(DevCertificate::Trusted),
            detail.map(str::to_owned),
        );
    }

    fn step_problem(&self, seed: &ProblemSeed) -> Result<(), String> {
        let mut problem = Problem::new(&seed.key, &seed.title, &seed.detail);
        if let Some(name) = &seed.workspace {
            problem = problem.about(workspace(name)?);
        }
        self.problems.raise(problem);
        Ok(())
    }

    fn step_listening(&self, name: &str, ports: &[u16]) -> Result<(), String> {
        let name = workspace(name)?;
        self.own(&name)?;
        self.ports.set_listening(&name, ports);
        self.events
            .emit(Event::WorkspacePortsChanged { workspace: name });
        Ok(())
    }

    fn step_learned(
        &self,
        name: &str,
        host: &str,
        expires_in_secs: Option<u64>,
        count: Option<u32>,
        now: u64,
    ) -> Result<(), String> {
        let name = workspace(name)?;
        self.own(&name)?;
        let count = count.unwrap_or(1);
        self.learned.learn_with_history(
            &name,
            host,
            Some(expires_in_secs.unwrap_or(12 * 3600)),
            count,
            now,
        );
        self.events.emit(Event::PassThroughLearned {
            workspace: name,
            host: host.to_owned(),
            count,
        });
        Ok(())
    }

    fn step_fail_workspace(&self, operation: WorkspaceOperationSeed, reason: &str) {
        self.workspaces.fail_next(
            match operation {
                WorkspaceOperationSeed::Create => Operation::Creating,
                WorkspaceOperationSeed::Start => Operation::Starting,
                WorkspaceOperationSeed::Stop => Operation::Stopping,
                WorkspaceOperationSeed::Reclaim => Operation::Reclaiming,
                WorkspaceOperationSeed::Delete => Operation::Deleting,
            },
            reason.to_owned(),
        );
    }

    /// Records in the global settings that the first-run flow has been through, keeping whatever
    /// else the scenario put there.
    fn finish_first_run(&self, at: u64) -> Result<(), String> {
        let mut document = self
            .settings
            .load_global()
            .map_err(|err| err.to_string())?
            .unwrap_or_else(|| serde_json::json!({ "schema_version": GLOBAL_SCHEMA_VERSION }));
        let Some(object) = document.as_object_mut() else {
            return Err("the scenario's global settings are not an object".to_owned());
        };
        object.insert(
            "first_run".to_owned(),
            serde_json::json!({ "completed_at": at }),
        );
        self.settings
            .save_global(document)
            .map_err(|err| err.to_string())?;
        // A finished setup includes the interception step, so the notice for installs that
        // predate it stays away; a test of that notice turns the flag back off.
        self.store
            .set_interception_settings(puddle_store::InterceptionSettings {
                notice_seen: true,
                ..puddle_store::InterceptionSettings::default()
            })
            .map_err(|err| err.to_string())
    }

    fn workspace(&self, seed: &WorkspaceSeed, now: u64) -> Result<(), String> {
        let name = puddle_services::workspaces::DisplayName::parse(&seed.name)
            .map_err(|err| format!("workspace name {:?}: {err}", seed.name))?;
        let id = WorkspaceId::new(seed.id())
            .map_err(|err| format!("workspace id {:?}: {err}", seed.id()))?;
        let at = |err: &dyn std::fmt::Display| format!("workspace {:?}: {err}", seed.name);
        let drafts: Vec<RepositoryDraft> = seed
            .repositories
            .iter()
            .map(|r| RepositoryDraft {
                url: r.url.clone(),
                directory: r.directory.clone(),
                ..RepositoryDraft::default()
            })
            .collect();
        let repositories = check_repositories(&drafts, |_| false)
            .map_err(|err| at(&err))?
            .into_iter()
            .map(|r| Repository {
                entry: entry_id_from_text(&format!("{}:{}", seed.id(), r.repository.directory)),
                ..r.repository
            })
            .collect();
        let mut record = WorkspaceRecord::new(id.clone(), UserId::OWNER, name, repositories);
        record.start_folder = seed
            .start_folder
            .as_deref()
            .map(StartFolder::parse)
            .transpose()
            .map_err(|err| at(&err))?;
        if let Some(image) = &seed.image {
            ImageRef::new(image)
                .map_err(|err| format!("workspace {:?}: {err}", seed.name))?
                .as_str()
                .clone_into(&mut record.image);
        }
        if let Some(mib) = seed.memory_mib {
            record.memory =
                MemoryMib::new(mib).map_err(|err| format!("workspace {:?}: {err}", seed.name))?;
        }
        record.status = match seed.status {
            StatusSeed::Created => WorkspaceStatus::Created,
            StatusSeed::Running => WorkspaceStatus::Running,
            StatusSeed::Stopped => WorkspaceStatus::Stopped,
            StatusSeed::Crashed => WorkspaceStatus::Crashed,
            StatusSeed::VolumeMissing => WorkspaceStatus::VolumeMissing,
        };
        record.created_at = now.saturating_sub(seed.ago_ms);
        record.disk_used_mib = seed.disk_used_mib;
        record.root_disk_size_mib = seed.root_disk_size_mib;
        record.root_disk_used_mib = seed.root_disk_used_mib;
        record.root_disk_read_at = seed
            .root_disk_read_ago_ms
            .map(|ago| now.saturating_sub(ago));
        let list = |items: &[String]| Listing {
            items: items.to_vec(),
            more: 0,
        };
        self.own(&id)?;
        self.workspaces.seed(
            record,
            Unsaved {
                repos: seed
                    .unsaved
                    .repos
                    .iter()
                    .map(|r| RepoFindings {
                        dir: r.dir.clone(),
                        uncommitted: list(&r.uncommitted),
                        unpushed: list(&r.unpushed),
                        stashes: list(&r.stashes),
                    })
                    .collect(),
                other: list(&seed.unsaved.other),
                errors: seed.unsaved.errors.clone(),
            },
        );
        self.workspaces.set_checkouts(&id, found_list(seed));
        Ok(())
    }

    /// The labels of the identities that exist, with their ids.
    fn identity_ids(&self) -> Result<Vec<(String, IdentityId)>, String> {
        Ok(self
            .store
            .identities(UserId::OWNER)
            .map_err(|err| err.to_string())?
            .into_iter()
            .map(|identity| (identity.label.clone(), identity.id))
            .collect())
    }

    /// Makes the scenario's identities, in order; the labels with their ids.
    fn identities(&self, scenario: &Scenario) -> Result<Vec<(String, IdentityId)>, String> {
        scenario
            .identities
            .iter()
            .map(|request| {
                let label = request.label.clone();
                let draft = request
                    .clone()
                    .into_store_draft()
                    .map_err(|e| e.to_string())?;
                let made = self
                    .store
                    .create_identity(UserId::OWNER, draft)
                    .map_err(|err| format!("identity {label:?}: {err}"))?;
                Ok((label, made.id))
            })
            .collect()
    }

    /// Makes one variable or secret of the scenario, through the same store calls the API uses. A
    /// secret's value goes to the in-memory vault under a fixed id; it is never read back.
    fn env_seed(&self, scope: &puddle_store::EnvScope, seed: &EnvSeed) -> Result<(), String> {
        let at = |err: &dyn std::fmt::Display| format!("variable {:?}: {err}", seed.name);
        let name = puddle_store::EnvName::new(&seed.name).map_err(|err| at(&err))?;
        let draft = match seed.kind {
            EnvKindSeed::Plain => {
                puddle_store::EnvDraft::plain(&seed.value).map_err(|err| at(&err))?
            }
            EnvKindSeed::Secret => {
                let id = puddle_secrets::StoredId::new(format!("env-seed-{}", seed.name))
                    .map_err(|err| at(&err))?;
                if !seed.value.is_empty() {
                    puddle_secrets::SecretStore::set(
                        self.secrets.as_ref(),
                        &id,
                        &puddle_secrets::Secret::new(seed.value.clone()),
                    )
                    .map_err(|err| at(&err))?;
                }
                let hosts = puddle_store::SecretHost::list(&seed.hosts).map_err(|err| at(&err))?;
                puddle_store::EnvDraft::secret(id, hosts).map_err(|err| at(&err))?
            }
        };
        self.store
            .set_env(UserId::OWNER, scope, &name, draft)
            .map(|_| ())
            .map_err(|err| at(&err))
    }

    /// A seeded workspace's own variables, shell init and listening ports.
    fn workspace_environment(&self, seed: &WorkspaceSeed) -> Result<(), String> {
        let name = workspace(seed.id())?;
        let at = |err: &dyn std::fmt::Display| format!("workspace {:?}: {err}", seed.name);
        for entry in &seed.env {
            self.env_seed(&puddle_store::EnvScope::Workspace(name.clone()), entry)?;
        }
        if let Some(text) = &seed.shell_init {
            let text = puddle_store::ShellInitText::new(text).map_err(|err| at(&err))?;
            self.store
                .set_shell_init(&name, &text)
                .map_err(|err| at(&err))?;
        }
        if !seed.listening_ports.is_empty() {
            self.ports.set_listening(&name, &seed.listening_ports);
        }
        Ok(())
    }

    /// A seeded workspace's identities, table and switches.
    fn workspace_git(
        &self,
        seed: &WorkspaceSeed,
        identities: &[(String, IdentityId)],
    ) -> Result<(), String> {
        let name = workspace(seed.id())?;
        let git = &seed.git;
        let ids = git
            .identities
            .iter()
            .map(|label| {
                identities
                    .iter()
                    .find(|(l, _)| l == label)
                    .map(|(_, id)| *id)
                    .ok_or_else(|| format!("workspace {:?}: no identity {label:?}", seed.name))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if !ids.is_empty() {
            self.store
                .set_workspace_identities(&name, &ids)
                .map_err(|err| format!("workspace {:?}: {err}", seed.name))?;
        }
        for row in &git.repos {
            let repo = RepoRef::new(&row.host, &row.owner, &row.repo)
                .map_err(|err| format!("workspace {:?}: {err}", seed.name))?;
            self.store
                .add_repo(
                    &name,
                    &repo,
                    puddle_store::RepoToggles {
                        pull: row.pull,
                        push: row.push,
                    },
                    None,
                )
                .map_err(|err| format!("workspace {:?}: {err}", seed.name))?;
        }
        if git.only_push_listed.is_some() || git.only_pull_listed.is_some() {
            self.store
                .set_git_switches(&name, git.only_push_listed, git.only_pull_listed)
                .map_err(|err| format!("workspace {:?}: {err}", seed.name))?;
        }
        Ok(())
    }

    fn credentials_seed(&self, seed: &CredentialsSeed) -> Result<(), String> {
        self.credentials.forget_all_tokens();
        self.credentials
            .set_found(found(&seed.found, &seed.missing)?);
        for source in &seed.signed_out {
            self.credentials.set_unreadable(
                source.clone().into_spec().map_err(|e| e.to_string())?,
                Some(SourceError::NotSignedIn),
            );
        }
        for item in &seed.unreadable {
            self.credentials.set_unreadable(
                item.source.clone().into_spec().map_err(|e| e.to_string())?,
                Some(match item.why {
                    UnreadableWhy::AzMissing => SourceError::ToolMissing(Tool::Az),
                    UnreadableWhy::WrongTenant => SourceError::WrongTenant,
                }),
            );
        }
        self.credentials.set_sign_in(match &seed.sign_in {
            Some(start) => SignInStart {
                code: start.code.clone(),
                url: start.url.clone(),
            },
            None => SignInStart {
                code: Some("ABCD-1234".into()),
                url: Some("https://github.com/login/device".into()),
            },
        });
        Ok(())
    }

    /// Runs `work` with the clock `ago_ms` before `now`, then puts the clock back.
    fn at<T>(&self, now: u64, ago_ms: u64, work: impl FnOnce() -> T) -> T {
        self.clock.set(now.saturating_sub(ago_ms));
        let out = work();
        self.clock.set(now);
        out
    }

    fn add_rule(&self, seed: &RuleSeed, now: u64) -> Result<(), String> {
        let created = now.saturating_sub(seed.ago_ms);
        let new = NewRule {
            scope: match &seed.workspace {
                Some(name) => {
                    let id = workspace(name)?;
                    self.own(&id)?;
                    Scope::Workspace(id)
                }
                None => Scope::Global,
            },
            pattern: Pattern::parse(&seed.pattern).map_err(|err| err.to_string())?,
            effect: match seed.effect {
                EffectSeed::Allow => puddle_store::Effect::Allow,
                EffectSeed::Deny => puddle_store::Effect::Deny,
            },
            expires_at: seed.expires_in_ms.map(|ms| created + ms),
            created_by: Actor::Ui,
        };
        self.at(now, seed.ago_ms, || {
            self.store.as_user(UserId::OWNER).add_rule(&new)
        })
        .map(|_| ())
        .map_err(|err| err.to_string())
    }

    fn add_request_rule(&self, seed: &RequestRuleSeed, now: u64) -> Result<(), String> {
        let scoped = seed.workspace.as_deref().map(workspace).transpose()?;
        if let Some(id) = &scoped {
            self.own(id)?;
        }
        let new = NewRequestRule {
            workspace: scoped,
            host: puddle_types::HostPattern::parse_normalised(&seed.host)
                .map_err(|err| err.to_string())?,
            methods: Methods::parse(seed.methods.iter().map(String::as_str))
                .map_err(|err| err.to_string())?,
            path: PathPattern::parse(&seed.path).map_err(|err| err.to_string())?,
            created_by: Actor::Api,
            precedence: puddle_store::Precedence::DEFAULT,
        };
        self.at(now, seed.ago_ms, || {
            self.store.as_user(UserId::OWNER).add_request_rule(&new)
        })
        .map(|_| ())
        .map_err(|err| err.to_string())
    }

    fn request(&self, seed: &RequestSeed, now: u64) -> Result<(), String> {
        let program = seed
            .program
            .as_deref()
            .map(|raw| Program::sanitise(raw).ok_or_else(|| format!("bad program {raw:?}")))
            .transpose()?;
        let request = EgressRequest::new(workspace(&seed.workspace)?, host(&seed.host)?, seed.port)
            .with_program(program);
        if seed
            .request_line
            .as_ref()
            .is_some_and(|line| line.rule.is_some())
        {
            return Err("a request step's request_line takes no rule".to_owned());
        }
        self.own(&request.workspace)?;
        self.at(now, seed.ago_ms, || {
            for _ in 0..seed.repeat {
                let decision = self
                    .store
                    .decide(&request, SuffixAllows::Count)
                    .map_err(|err| err.to_string())?;
                let mut event = ConnectionEvent::decided(&request, &decision);
                if let Some(line) = &seed.request_line {
                    event.http = Some(HttpRequestLine::new(line.method.as_str(), &line.path));
                }
                self.store
                    .record_connection(&event)
                    .map_err(|err| err.to_string())?;
            }
            Ok(())
        })
    }

    fn connection(&self, seed: &ConnectionSeed, now: u64) -> Result<(), String> {
        let request = EgressRequest::new(workspace(&seed.workspace)?, host(&seed.host)?, seed.port);
        self.own(&request.workspace)?;
        let (decision, default_reason) = match seed.decision {
            DecisionSeed::Allow => (ConnectionDecision::Allow, "rule"),
            DecisionSeed::Deny => (ConnectionDecision::Deny, "rule"),
            DecisionSeed::Pending => (ConnectionDecision::Pending, "no_rule"),
            DecisionSeed::Blocked => (ConnectionDecision::Blocked, "local_address"),
        };
        let reason = match seed.reason.as_deref().unwrap_or(default_reason) {
            "rule" => ConnectionReason::Rule,
            "no_rule" => ConnectionReason::NoRule,
            "request_rule" => ConnectionReason::RequestRule,
            "puddle_endpoint" => ConnectionReason::Blocked(BlockReason::PuddleEndpoint),
            "ssh_unsupported" => ConnectionReason::Blocked(BlockReason::SshUnsupported),
            "udp_unsupported" => ConnectionReason::Blocked(BlockReason::UdpUnsupported),
            "ipv6_unsupported" => ConnectionReason::Blocked(BlockReason::Ipv6Unsupported),
            "local_address" => ConnectionReason::Blocked(BlockReason::LocalAddress),
            "toggle:company_network" => {
                ConnectionReason::Blocked(BlockReason::LocalToggle(LocalCategory::CompanyNetwork))
            }
            other => return Err(format!("unknown connection reason {other:?}")),
        };
        let mut event = ConnectionEvent::new(&request, decision, reason);
        event.bytes_up = seed.bytes_up;
        event.bytes_down = seed.bytes_down;
        event.company_network = seed
            .company_signal
            .as_deref()
            .map(|code| {
                CompanySignal::ALL
                    .into_iter()
                    .find(|signal| signal.code() == code)
                    .ok_or_else(|| format!("unknown company signal {code:?}"))
            })
            .transpose()?;
        if let Some(line) = &seed.request_line {
            event.http = Some(HttpRequestLine::new(line.method.as_str(), &line.path));
            event.request_rule = line.rule.map(RequestRuleId::from_stored);
        }
        self.at(now, seed.ago_ms, || self.store.record_connection(&event))
            .map_err(|err| err.to_string())
    }
}

/// The accounts the fake "finds", and the listings whose tool is missing.
fn found(accounts: &[FoundAccount], missing: &[FoundVia]) -> Result<Discovery, String> {
    let listing = |via: FoundVia| match via {
        FoundVia::Gh => FoundListing::GhAuthStatus,
        FoundVia::GcmGithub => FoundListing::GcmGithub,
        FoundVia::GcmAzureRepos => FoundListing::GcmAzureRepos,
    };
    let name = |what: &str, err: &dyn std::fmt::Display| format!("found account {what}: {err}");
    Ok(Discovery {
        accounts: accounts
            .iter()
            .map(|a| {
                Ok(DiscoveredAccount {
                    via: listing(a.via),
                    host: HostName::new(&a.host).map_err(|e| name(&a.host, &e))?,
                    account: AccountName::new(&a.account).map_err(|e| name(&a.account, &e))?,
                    org: a
                        .org
                        .as_deref()
                        .map(OrgName::new)
                        .transpose()
                        .map_err(|e| name("org", &e))?,
                    signed_in: a.signed_in,
                })
            })
            .collect::<Result<_, String>>()?,
        problems: missing
            .iter()
            .map(|via| {
                let tool = if *via == FoundVia::Gh {
                    Tool::Gh
                } else {
                    Tool::Git
                };
                (listing(*via), SourceError::ToolMissing(tool))
            })
            .collect(),
    })
}

/// What a listing of a seeded workspace's guest finds.
fn found_list(seed: &WorkspaceSeed) -> FoundList {
    FoundList {
        checkouts: seed
            .checkouts
            .iter()
            .map(|c| Found {
                directory: c.directory.clone(),
                remote_url: c.remote_url.clone(),
                remote_note: c.remote_note.map(|note| match note {
                    RemoteNoteSeed::CredentialsRemoved => RemoteNote::CredentialsRemoved,
                    RemoteNoteSeed::Ssh => RemoteNote::Ssh,
                    RemoteNoteSeed::NotHttps => RemoteNote::NotHttps,
                    RemoteNoteSeed::NoRemote => RemoteNote::NoRemote,
                }),
                branch: c.branch.clone(),
                head: c.head.clone(),
                dirty: c.dirty,
                unreadable: c.unreadable.clone(),
            })
            .collect(),
        more: seed.checkouts_more,
    }
}

fn workspace(name: &str) -> Result<WorkspaceId, String> {
    WorkspaceId::new(name).map_err(|err| format!("workspace name {name:?}: {err}"))
}

/// The store hands its sign-in secrets out once; a second taker is told so.
fn sign_in_secrets(store: &Store) -> Result<Arc<AccountSecrets>, String> {
    store
        .take_account_secrets()
        .map(Arc::new)
        .ok_or_else(|| "the store's sign-in secrets were taken already".to_owned())
}

fn host(name: &str) -> Result<Host, String> {
    Host::parse_normalised(name).map_err(|err| format!("host {name:?}: {err}"))
}

#[cfg(test)]
mod tests;

/// The facts a restore preview answers with: one rule to add, the given workspaces without a disk
/// here and the given secrets without a value here.
fn restore_facts(
    missing_disks: &[String],
    secrets: &[String],
) -> puddle_services::restore::RestoreFacts {
    puddle_services::restore::RestoreFacts {
        staging_id: "0".repeat(32),
        format: 1,
        puddle_version: Some("0.1.0".to_owned()),
        schema_version: puddle_store::SCHEMA_VERSION,
        created_at_ms: Some(1_700_000_000_000),
        parts: vec![
            puddle_services::wire::RestorePart {
                name: puddle_services::wire::RestorePartName::Rules,
                in_backup: 5,
                add: 2,
                differ: 1,
                same: 2,
                only_here: 3,
            },
            puddle_services::wire::RestorePart {
                name: puddle_services::wire::RestorePartName::Settings,
                in_backup: 4,
                add: 0,
                differ: 0,
                same: 4,
                only_here: 0,
            },
        ],
        workspaces: missing_disks
            .iter()
            .map(|name| (format!("ws-{name}"), name.clone()))
            .collect(),
        secret_refs: secrets
            .iter()
            .map(|name| puddle_services::restore::SecretRef {
                workspace_id: None,
                name: name.clone(),
                secret_id: format!("restore-fixture-{name}"),
            })
            .collect(),
        token_refs: Vec::new(),
    }
}

/// What the last restore did, as a step says it.
fn restore_result(
    applied: bool,
    message: Option<&str>,
) -> Option<puddle_services::wire::RestoreResult> {
    message.map(|message| puddle_services::wire::RestoreResult {
        applied,
        mode: puddle_services::wire::RestoreMode::Add,
        safety_copy: "20231114T221320Z".to_owned(),
        at_ms: 1_700_000_000_000,
        message: message.to_owned(),
    })
}

/// The safety copies the list shows, each 2 KiB.
fn safety_copies(names: &[String]) -> Vec<puddle_services::wire::SafetyCopy> {
    names
        .iter()
        .map(|name| puddle_services::wire::SafetyCopy {
            name: name.clone(),
            size_bytes: 2048,
        })
        .collect()
}
