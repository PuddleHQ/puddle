// SPDX-License-Identifier: AGPL-3.0-or-later
//! The rig: a host on a fake runtime, its data folder and the switches a test sets before a start.

use super::*;

pub(super) type Log = Arc<Mutex<Vec<String>>>;

/// What a test runs at each clone, with the clone's address.
pub(super) type CloneLook = Box<dyn Fn(&str) + Send>;

/// A machine that records every call and can refuse one.
pub(super) struct FakePlatform {
    pub(super) log: Log,
    pub(super) refuse: Option<&'static str>,
    pub(super) roots: CorporateRoots,
}

impl FakePlatform {
    pub(super) fn new(log: &Log) -> Self {
        Self {
            log: log.clone(),
            refuse: None,
            roots: CorporateRoots::default(),
        }
    }

    pub(super) fn call(&self, what: &'static str) -> Result<(), HostError> {
        self.log.lock().unwrap().push(what.to_owned());
        if self.refuse == Some(what) {
            return Err(HostError::Roots(
                puddle_certs::StoreError::DisallowedUnreadable {
                    store: SOURCES[0],
                    reason: format!("{what} refused"),
                },
            ));
        }
        Ok(())
    }
}

impl Platform for FakePlatform {
    fn check_runtime(&self, _: &RuntimeLayout, expected: &RuntimeVersion) -> Result<(), HostError> {
        assert_eq!(expected, &RuntimeVersion::built_for());
        self.call("check_runtime")
    }

    fn corporate_roots(&self) -> Result<CorporateRoots, HostError> {
        self.call("corporate_roots")?;
        Ok(self.roots.clone())
    }
}

/// The company roots of a machine that has one: a single self-signed root.
pub(super) fn company_roots() -> CorporateRoots {
    company_roots_with(|_| {})
}

/// As [`company_roots`], with `tweak` applied to the certificate's parameters first.
pub(super) fn company_roots_with(
    tweak: impl FnOnce(&mut rcgen::CertificateParams),
) -> CorporateRoots {
    let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "Corp Root CA");
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    params.not_after = rcgen::date_time_ymd(2090, 1, 1);
    tweak(&mut params);
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = params.self_signed(&key).unwrap();
    let mut snapshot = StoreSnapshot::new();
    snapshot.add(SOURCES[0], cert.der().to_vec());
    CorporateRoots::select(&snapshot, std::time::SystemTime::now())
}

/// Opens the shared `FakeRuntime` and records what it was given.
pub(super) struct FakeFactory {
    pub(super) runtime: FakeRuntime,
    pub(super) log: Log,
    pub(super) pull_proxy: Mutex<Option<String>>,
    pub(super) pull_url: Mutex<Option<String>>,
    pub(super) roots: Mutex<Option<usize>>,
    pub(super) ssh_login_key: Mutex<Option<String>>,
}

impl FakeFactory {
    pub(super) fn new(runtime: &FakeRuntime, log: &Log) -> Self {
        Self {
            runtime: runtime.clone(),
            log: log.clone(),
            pull_proxy: Mutex::new(None),
            pull_url: Mutex::new(None),
            roots: Mutex::new(None),
            ssh_login_key: Mutex::new(None),
        }
    }
}

impl RuntimeFactory for FakeFactory {
    type Runtime = FakeRuntime;

    fn open(
        &self,
        inputs: RuntimeInputs<'_>,
    ) -> impl Future<Output = Result<FakeRuntime, HostError>> + Send {
        self.log.lock().unwrap().push("open_runtime".to_owned());
        *self.pull_proxy.lock().unwrap() = Some(inputs.pull_proxy.addr().to_string());
        *self.pull_url.lock().unwrap() = Some(inputs.pull_proxy.expose().to_owned());
        *self.roots.lock().unwrap() = Some(inputs.registry_roots.len());
        self.ssh_login_key
            .lock()
            .unwrap()
            .clone_from(&inputs.ssh_login_key);
        assert!(inputs.guest_share.ends_with("guest-share"));
        assert!(inputs.guest_share.starts_with(&inputs.data));
        std::future::ready(Ok(self.runtime.clone()))
    }
}

pub(super) struct Rig {
    pub(super) dev_cert: Arc<TestDevCert>,
    pub(super) dir: tempfile::TempDir,
    pub(super) log: Log,
    pub(super) runtime: FakeRuntime,
    pub(super) guest: Arc<Guest>,
    pub(super) launcher: Arc<RecordingLauncher>,
    /// Starts the host with a launcher that has no window ([`DesktopOnly`]).
    pub(super) windowless: AtomicBool,
    /// Where the host keeps the values of secrets: never the machine's own credential store.
    pub(super) secrets: Arc<MemoryStore>,
    /// Holds an author rewrite back when it starts, for a test that sets it before the start.
    pub(super) rewrite_gate: Mutex<Option<RewriteGate>>,
    /// Starts the host with SSH host keys for Git over SSH.
    pub(super) git_ssh: AtomicBool,
    /// Where new ids come from, for a test about them; else random ids, as on a real host.
    pub(super) ids: Mutex<Option<Arc<dyn puddle_services::workspaces::IdSource>>>,
    /// Whether the managed tools layer is on. Off by default: its background download runs a
    /// command at a moment no test chose, which would move the count of commands that a test
    /// injects a fault after.
    pub(super) mise_on: AtomicBool,
    /// Starts the host the way `puddle serve --headless` does: no store handed in, so the choice
    /// of store runs and picks the file vault, whose key is a file in this rig's config folder.
    pub(super) file_vault: AtomicBool,
    /// With `file_vault`: leaves the headless flag off, as a restart of a recorded install does.
    pub(super) without_headless_flag: AtomicBool,
    /// Keeps `secrets` behind the index the shipped host keeps, a new one for each start as a new
    /// process would have: the start-up clean-up then removes what nothing names, as it does on a
    /// real machine.
    pub(super) indexed: AtomicBool,
    /// Counts the deletes of `secrets` and holds back those a test names, like a keyring that
    /// waits for the user to unlock it.
    pub(super) deletes: Arc<HeldDeletes>,
    /// The drive the host reads its free space from, when a test sets one; else a fixed figure.
    pub(super) free_space: Mutex<Option<Arc<dyn puddle_host::Space>>>,
    /// The route discovery and the names the host resolves itself, when a test sets them; else
    /// the config's direct mode and no names.
    pub(super) network: Mutex<Option<(Arc<Discovery>, Arc<puddle_proxy::testing::StaticResolver>)>>,
    /// The clock the host reads, when a test sets one to move time by hand; else the wall clock.
    pub(super) clock: Mutex<Option<Arc<puddle_store::ManualClock>>>,
}

impl Rig {
    /// A rig whose workspaces get ids made from their names (`acme` gets `acme`), for a test that
    /// writes those ids into paths and URLs itself.
    pub(super) fn named_ids() -> Self {
        let rig = Self::new();
        *rig.ids.lock().unwrap() = Some(Arc::new(puddle_services::workspaces::NameIds));
        rig
    }

    /// Gives the host a manual clock that reads the wall clock now and moves only when the test
    /// moves it, for a window of minutes that a test must not sleep through.
    pub(super) fn manual_clock(&self) -> Arc<puddle_store::ManualClock> {
        use puddle_store::Clock as _;
        let clock = Arc::new(puddle_store::ManualClock::new(
            puddle_store::SystemClock.now_ms(),
        ));
        *self.clock.lock().unwrap() = Some(clock.clone());
        clock
    }

    pub(super) fn new() -> Self {
        let runtime = FakeRuntime::new();
        // The boot hook of the real guest adds the session user, which the fake guest never runs;
        // the fake runtime refuses an exec as a user its image lacks.
        runtime.add_guest_user(
            &ImageRef::new(puddle_services::workspaces::DEFAULT_IMAGE).unwrap(),
            "agent",
        );
        let guest = Arc::new(Guest::default());
        guest.install(&runtime);
        let rig = Self {
            dev_cert: Arc::new(TestDevCert::new()),
            dir: support::scratch_dir(),
            log: Log::default(),
            runtime,
            guest,
            launcher: Arc::new(RecordingLauncher::default()),
            windowless: AtomicBool::new(false),
            secrets: Arc::new(MemoryStore::new()),
            rewrite_gate: Mutex::new(None),
            git_ssh: AtomicBool::new(false),
            ids: Mutex::new(None),
            mise_on: AtomicBool::new(false),
            file_vault: AtomicBool::new(false),
            without_headless_flag: AtomicBool::new(false),
            indexed: AtomicBool::new(false),
            deletes: Arc::default(),
            free_space: Mutex::new(None),
            network: Mutex::new(None),
            clock: Mutex::new(None),
        };
        // A host that restarts reuses the port its front stored. A port the first run took from
        // port 0 is free again the moment it quits, and a parallel test's port 0 or source port can
        // take it before the restart binds (a flaky `front-port-moved` problem), so every rig starts
        // on a quiet port, below the ephemeral ranges.
        store_front_port(&rig, puddle_test_kit::quiet_port());
        rig
    }

    pub(super) fn config(&self) -> HostConfig {
        let root = self.dir.path();
        let agent = root.join("puddle-agent");
        std::fs::write(&agent, b"#!agent\n").unwrap();
        let layout =
            RuntimeLayout::new(root.join("runtime"), root.join("data").join("msb")).unwrap();
        let mut config = HostConfig::new(
            HostPaths::new(root.join("data")),
            layout,
            GuestSettings::new(agent),
        );
        // Never the machine's own proxy settings.
        config.upstream.discovery.mode = Mode::Direct;
        config.api.ui = Some(Arc::new(TestUi));
        config.operations_grace = Duration::from_secs(5);
        config.ssh.bridge_program = Some(root.join("puddle"));
        config.ssh.user_config = Some(self.user_ssh_config());
        config
    }

    /// The user's own ssh config of this rig's pretend home: never the real one.
    pub(super) fn user_ssh_config(&self) -> PathBuf {
        self.dir.path().join("home").join(".ssh").join("config")
    }

    /// Puddle's own ssh config file.
    pub(super) fn puddle_ssh_config(&self) -> PathBuf {
        self.dir.path().join("data").join("ssh").join("config")
    }

    pub(super) async fn start(&self) -> Host<FakeRuntime> {
        self.start_with(self.config()).await
    }

    /// Waits until a host that was dropped with no shutdown is as gone as a killed process: its
    /// hold on the data folder has ended and no route of its sandboxes still accepts. The hold
    /// ends with the drop of the host itself, but a route closes in its own task only after the
    /// host's tasks have dropped it, and on a slow runner that came after the next host was up:
    /// its start found the name served and refused it as another process's, which a killed
    /// process's routes (gone with it) never cause. A sandbox handle a late task drops (whose drop
    /// stops a fake VM) is not covered: a test that sets what became of a VM waits for that.
    pub(super) async fn await_dead_host(&self) {
        puddle_test_kit::eventually_async(
            "the dead host's hold on the data folder ends",
            Duration::from_secs(20),
            || async { prepare(self.config(), &FakePlatform::new(&self.log)).map(drop) },
        )
        .await;
        let data = self.dir.path().join("data");
        let sandboxes = self.runtime.list().await.unwrap();
        puddle_test_kit::eventually_async(
            "no route of the dead host still accepts",
            Duration::from_secs(20),
            || async {
                // The next host's own check: a bind succeeds once nobody serves the name.
                let ipc = puddle_ipc::IpcRoot::stable(&data).map_err(|e| e.to_string())?;
                for sandbox in &sandboxes {
                    ipc.listen_named(&sandbox.name)
                        .map_err(|e| format!("{}: {e}", sandbox.name))?;
                }
                Ok::<(), String>(())
            },
        )
        .await;
    }

    pub(super) async fn start_with(&self, config: HostConfig) -> Host<FakeRuntime> {
        self.start_on(config, |_| {}).await
    }

    /// Starts a host on `config` with the rig's options, which `adjust` may change first.
    pub(super) async fn start_on(
        &self,
        config: HostConfig,
        adjust: impl FnOnce(&mut puddle_host::HostOptions),
    ) -> Host<FakeRuntime> {
        self.try_start_on(config, adjust).await.unwrap()
    }

    /// `start_on` for a test that expects the start to fail.
    pub(super) async fn try_start_on(
        &self,
        config: HostConfig,
        adjust: impl FnOnce(&mut puddle_host::HostOptions),
    ) -> Result<Host<FakeRuntime>, HostError> {
        let prepared = prepare(config, &FakePlatform::new(&self.log)).unwrap();
        self.try_start_prepared(
            prepared,
            &FakeFactory::new(&self.runtime, &self.log),
            adjust,
        )
        .await
    }

    /// Starts a host that a test prepared itself (on a machine with company roots, say) and on
    /// the factory it hands in (one the test reads afterwards, or one with another runtime), with
    /// the rig's options, which `adjust` may change first.
    pub(super) async fn start_prepared<F: RuntimeFactory>(
        &self,
        prepared: Prepared,
        factory: &F,
        adjust: impl FnOnce(&mut puddle_host::HostOptions),
    ) -> Host<F::Runtime> {
        self.try_start_prepared(prepared, factory, adjust)
            .await
            .unwrap()
    }

    /// `start_prepared` for a test that expects the start to fail.
    pub(super) async fn try_start_prepared<F: RuntimeFactory>(
        &self,
        prepared: Prepared,
        factory: &F,
        adjust: impl FnOnce(&mut puddle_host::HostOptions),
    ) -> Result<Host<F::Runtime>, HostError> {
        if !self.mise_on.load(Ordering::SeqCst) {
            let dir = self.dir.path().join("data").join("settings");
            let file = dir.join("global.json");
            if !file.exists() {
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(&file, br#"{"schema_version": 2, "tools": {"mise": false}}"#)
                    .unwrap();
            }
        }
        let mut options = hermetic_options();
        options.launcher = if self.windowless.load(Ordering::SeqCst) {
            Arc::new(DesktopOnly(self.launcher.clone()))
        } else {
            self.launcher.clone()
        };
        options.secret_store = Some(if self.indexed.load(Ordering::SeqCst) {
            Arc::new(puddle_secrets::IndexedStore::new(SharedSecrets(
                self.secrets.clone(),
            )))
        } else {
            Arc::new(Counted(self.secrets.clone(), self.deletes.clone()))
        });
        if self.file_vault.load(Ordering::SeqCst) {
            options.secret_store = None;
            options.secret_setup.headless = !self.without_headless_flag.load(Ordering::SeqCst);
            options.secret_setup.key_home = Some(self.dir.path().join("config"));
            options.secret_setup.tools = Some(puddle_secrets::ToolPaths::default());
            options.secret_setup.session = Some(puddle_secrets::LoginSession::NotGraphical);
        }
        options.git_ssh = self.git_ssh.load(Ordering::SeqCst);
        options
            .rewrite_gate
            .clone_from(&self.rewrite_gate.lock().unwrap());
        options.dev_cert = Some(self.dev_cert.clone());
        let taken = self.ids.lock().unwrap().clone();
        if let Some(ids) = taken {
            options.workspace_ids = Some(ids);
        }
        let taken = self.free_space.lock().unwrap().clone();
        if let Some(space) = taken {
            options.free_space = Some(space);
        }
        // No guest runs here, so nothing may ask the machine's DNS about a name.
        options.resolver = Some(Arc::new(puddle_proxy::testing::StaticResolver::new()));
        let taken = self.network.lock().unwrap().clone();
        if let Some((discovery, resolver)) = taken {
            options.discovery = Some(discovery);
            options.resolver = Some(resolver);
        }
        let taken = self.clock.lock().unwrap().clone();
        if let Some(clock) = taken {
            options.clock = Some(clock);
        }
        adjust(&mut options);
        Host::start(prepared, factory, options).await
    }

    pub(super) fn calls(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
}
