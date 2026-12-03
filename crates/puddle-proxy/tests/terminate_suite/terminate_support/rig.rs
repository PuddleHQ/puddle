// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

pub(crate) fn host(h: &str) -> Host {
    Host::parse_normalised(h).unwrap()
}

pub(crate) fn workspace(name: &str) -> WorkspaceId {
    WorkspaceId::new(name).unwrap()
}

/// A workspace's CA.
pub(crate) fn workspace_ca(name: &str) -> Arc<WorkspaceCa> {
    Arc::new(
        CaBuilder::new(&format!("Puddle test CA ({name})"))
            .build()
            .unwrap(),
    )
}

pub(crate) struct RigBuilder {
    pub(crate) bound: Vec<&'static str>,
    pub(crate) config: ProxyConfig,
    pub(crate) injector: Arc<dyn Injector>,
    pub(crate) tls: Option<TlsClient>,
    pub(crate) names: Vec<(&'static str, SocketAddr)>,
    /// What a name resolves to from the second lookup on.
    pub(crate) later: Vec<(&'static str, SocketAddr)>,
    /// Which resolved addresses may be connected to (every one, unless a test brings the guard).
    pub(crate) address_check: Arc<dyn AddressCheck>,
    pub(crate) allow: Vec<&'static str>,
    pub(crate) upstream: Option<puddle_proxy::Upstream>,
    /// The stand-ins of the first workspace, `box`, and of the second, `other`.
    pub(crate) stand_ins: (Arc<StandIns>, Arc<StandIns>),
    /// The token exchanges `box` reads.
    pub(crate) exchanges: Option<Arc<dyn puddle_proxy::ExchangeRewriter>>,
    /// How `box` decrypts beyond its bound hosts (off by default).
    pub(crate) interception: Interception,
    /// The rules on method and path `box` has.
    pub(crate) request_rules: puddle_proxy::RequestRules,
    /// Git over SSH for the bound names (off by default).
    pub(crate) git_ssh: Option<puddle_proxy::GitSsh>,
    pub(crate) git_ssh_keys: Option<Arc<puddle_proxy::GitSshHostKeys>>,
    /// The hosts of `box`'s Git credentials (the bound names unless a test sets them).
    pub(crate) git_ssh_hosts: Option<Vec<&'static str>>,
    /// The warning about a credential Puddle did not add that `box` has (on by default).
    pub(crate) foreign_warning: Option<Arc<puddle_proxy::ForeignCredentialWarning>>,
    /// Where the proxy's events go.
    pub(crate) sink: Arc<puddle_types::CollectingSink>,
}

impl RigBuilder {
    pub(crate) fn new(pki: &Pki) -> Self {
        Self {
            bound: vec!["bound.test"],
            config: ProxyConfig::default(),
            injector: TestInjector::always(),
            tls: Some(pki.tls_client()),
            names: Vec::new(),
            later: Vec::new(),
            address_check: Arc::new(AnyAddress),
            allow: vec!["bound.test"],
            upstream: None,
            stand_ins: (Arc::new(StandIns::new()), Arc::new(StandIns::new())),
            exchanges: None,
            interception: Interception::default(),
            request_rules: puddle_proxy::RequestRules::default(),
            git_ssh: None,
            git_ssh_keys: None,
            git_ssh_hosts: None,
            foreign_warning: None,
            sink: Arc::new(puddle_types::CollectingSink::default()),
        }
    }

    /// Sets `box`'s warning about a credential Puddle did not add.
    pub(crate) fn foreign_warning(
        mut self,
        warning: &Arc<puddle_proxy::ForeignCredentialWarning>,
    ) -> Self {
        self.foreign_warning = Some(Arc::clone(warning));
        self
    }

    /// Collects the proxy's events in `sink`.
    pub(crate) fn sink(mut self, sink: &Arc<puddle_types::CollectingSink>) -> Self {
        self.sink = Arc::clone(sink);
        self
    }

    /// Serves the SSH of the bound names as Git hosts.
    pub(crate) fn git_ssh(mut self, git: puddle_proxy::GitSsh) -> Self {
        self.git_ssh = Some(git);
        self
    }

    /// Gives the `box` workspace the host keys of its own start for Git over SSH.
    pub(crate) fn git_ssh_keys(mut self, keys: Arc<puddle_proxy::GitSshHostKeys>) -> Self {
        self.git_ssh_keys = Some(keys);
        self
    }

    /// Gives `box` rules on method and path (they decrypt the hosts they name).
    pub(crate) fn request_rules(mut self, rules: puddle_proxy::RequestRules) -> Self {
        self.request_rules = rules;
        self
    }

    /// Makes `box` decrypt every host (`all`) except the names of `never`.
    pub(crate) fn decrypting_all(mut self, all: bool, never: &[&str]) -> Self {
        self.interception = self
            .interception
            .decrypt_all(all)
            .never_decrypt(TerminationSet::parse(never.iter().copied()).unwrap());
        self
    }

    /// Keeps what `box`'s tools refused in `learned`.
    pub(crate) fn learned(mut self, learned: Arc<puddle_proxy::PassThrough>) -> Self {
        self.interception = Interception::new(learned)
            .decrypt_all(self.interception.is_decrypting_all())
            .never_decrypt(self.interception.never().clone());
        self
    }

    /// Lets `box` have its token exchanges read by `exchanges`.
    pub(crate) fn exchanges(mut self, exchanges: Arc<dyn puddle_proxy::ExchangeRewriter>) -> Self {
        self.exchanges = Some(exchanges);
        self
    }

    /// Gives `box` this registry of stand-ins.
    pub(crate) fn stand_ins(mut self, stand_ins: &Arc<StandIns>) -> Self {
        self.stand_ins.0 = Arc::clone(stand_ins);
        self
    }

    /// Gives `other` this registry of stand-ins.
    pub(crate) fn other_stand_ins(mut self, stand_ins: &Arc<StandIns>) -> Self {
        self.stand_ins.1 = Arc::clone(stand_ins);
        self
    }

    pub(crate) fn name(mut self, name: &'static str, addr: SocketAddr) -> Self {
        self.names.push((name, addr));
        self
    }

    /// Makes `name` resolve to `addr` from the second lookup on: DNS rebinding.
    pub(crate) fn rebinding(mut self, name: &'static str, addr: SocketAddr) -> Self {
        self.later.push((name, addr));
        self
    }

    /// Decides which resolved addresses may be connected to, in place of letting every one
    /// through.
    pub(crate) fn address_check(mut self, check: Arc<dyn AddressCheck>) -> Self {
        self.address_check = check;
        self
    }

    pub(crate) fn injector(mut self, injector: Arc<dyn Injector>) -> Self {
        self.injector = injector;
        self
    }

    pub(crate) fn config(mut self, config: &ProxyConfig) -> Self {
        self.config = *config;
        self
    }

    /// Makes `hosts`, not the bound names, the hosts of `box`'s Git credentials.
    pub(crate) fn git_ssh_hosts(mut self, hosts: Vec<&'static str>) -> Self {
        self.git_ssh_hosts = Some(hosts);
        self
    }

    pub(crate) fn bound(mut self, bound: Vec<&'static str>) -> Self {
        self.bound = bound;
        self
    }

    pub(crate) fn tls(mut self, tls: TlsClient) -> Self {
        self.tls = Some(tls);
        self
    }

    pub(crate) fn allow(mut self, allow: Vec<&'static str>) -> Self {
        self.allow = allow;
        self
    }

    /// Sends the upstream legs through the company proxy `upstream` chains to.
    pub(crate) fn via(mut self, upstream: puddle_proxy::Upstream) -> Self {
        self.upstream = Some(upstream);
        self
    }

    pub(crate) fn build(self) -> Rig {
        capture_logs();
        let policy = Arc::new(StaticPolicy::new());
        for name in &self.allow {
            policy.allow(&host(name));
        }
        let log = Arc::new(CollectingConnectionLog::new());
        let mut resolver = Fixed::default();
        for (name, addr) in &self.names {
            resolver = resolver.with(name, *addr);
        }
        for (name, addr) in &self.later {
            resolver = resolver.then(name, *addr);
        }
        let lookups = Arc::clone(&resolver.lookups);
        let ca = workspace_ca("box");
        let terminations = Arc::new(Terminations::new());
        let mut termination = Termination::new(
            TerminationSet::parse(self.bound.iter().copied()).unwrap(),
            Arc::clone(&ca),
            Arc::clone(&self.injector),
        )
        .with_stand_ins(self.stand_ins.0)
        .with_interception(self.interception.clone())
        .with_request_rules(self.request_rules)
        .with_git_ssh_hosts(
            TerminationSet::parse(
                self.git_ssh_hosts
                    .as_ref()
                    .unwrap_or(&self.bound)
                    .iter()
                    .copied(),
            )
            .unwrap(),
        );
        if let Some(exchanges) = self.exchanges {
            termination = termination.with_exchanges(exchanges);
        }
        if let Some(warning) = self.foreign_warning {
            termination = termination.with_foreign_credential_warning(warning);
        }
        if let Some(keys) = self.git_ssh_keys {
            termination = termination.with_git_ssh_keys(keys);
        }
        terminations.insert(workspace("box"), termination);
        // A second workspace with its own CA for the same names.
        let other_ca = workspace_ca("other");
        terminations.insert(
            workspace("other"),
            Termination::new(
                TerminationSet::parse(self.bound.iter().copied()).unwrap(),
                Arc::clone(&other_ca),
                Arc::new(puddle_proxy::NoInjection),
            )
            .with_stand_ins(self.stand_ins.1),
        );
        let mut proxy = Proxy::new(policy.clone(), self.sink)
            .with_connection_log(log.clone())
            .with_resolver(Arc::new(resolver))
            .with_address_check(self.address_check)
            .with_config(self.config)
            .with_termination(terminations.clone(), self.tls.unwrap());
        if let Some(upstream) = self.upstream {
            proxy = proxy.with_upstream(upstream);
        }
        if let Some(git) = self.git_ssh {
            proxy = proxy.with_git_ssh(git);
        }
        let proxy = Arc::new(proxy);
        let root = IpcRoot::new().unwrap();
        let route = proxy.serve_route(root.listen().unwrap(), workspace("box"));
        let other_root = IpcRoot::new().unwrap();
        let other_route = proxy.serve_route(other_root.listen().unwrap(), workspace("other"));
        Rig {
            proxy,
            policy,
            log,
            route,
            other_route,
            ca,
            other_ca,
            terminations,
            injector: self.injector,
            interception: self.interception,
            lookups,
            _roots: (root, other_root),
        }
    }
}

pub(crate) struct Rig {
    proxy: Arc<Proxy>,
    pub(crate) policy: Arc<StaticPolicy>,
    pub(crate) log: Arc<CollectingConnectionLog>,
    pub(crate) route: Route,
    pub(crate) other_route: Route,
    pub(crate) ca: Arc<WorkspaceCa>,
    pub(crate) other_ca: Arc<WorkspaceCa>,
    terminations: Arc<Terminations>,
    injector: Arc<dyn Injector>,
    interception: Interception,
    lookups: Arc<AtomicUsize>,
    _roots: (IpcRoot, IpcRoot),
}

impl Rig {
    /// Guest connections the proxy still handles; zero means every record is written.
    pub(crate) fn open_guest_streams(&self) -> usize {
        self.proxy.open_guest_streams()
    }

    /// How many times the proxy asked the resolver for a name.
    pub(crate) fn lookups(&self) -> usize {
        self.lookups.load(Ordering::SeqCst)
    }

    /// Changes whether the running workspace `box` decrypts every host (and which names never),
    /// keeping its CA, injector and what it learned: the next connection sees the change.
    pub(crate) fn set_decrypting_all(&self, all: bool, never: &[&str]) {
        self.terminations.insert(
            workspace("box"),
            Termination::new(
                TerminationSet::parse(["bound.test"]).unwrap(),
                Arc::clone(&self.ca),
                Arc::clone(&self.injector),
            )
            .with_interception(
                self.interception
                    .clone()
                    .decrypt_all(all)
                    .never_decrypt(TerminationSet::parse(never.iter().copied()).unwrap()),
            ),
        );
    }

    /// Changes the hosts the running workspace `box` decrypts, keeping its CA and injector (the
    /// guest's trust is unchanged): the next connection sees the new set.
    pub(crate) fn set_bound(&self, bound: &[&str]) {
        self.terminations.insert(
            workspace("box"),
            Termination::new(
                TerminationSet::parse(bound.iter().copied()).unwrap(),
                Arc::clone(&self.ca),
                Arc::clone(&self.injector),
            ),
        );
    }

    /// Makes `box` decrypt with `ca` from the next connection on (the guest keeps trusting
    /// `self.ca`).
    pub(crate) fn use_ca(&self, ca: Arc<WorkspaceCa>) {
        self.terminations.insert(
            workspace("box"),
            Termination::new(
                TerminationSet::parse(["bound.test"]).unwrap(),
                ca,
                Arc::clone(&self.injector),
            ),
        );
    }

    pub(crate) fn guest(&self) -> Guest {
        Guest::new(&self.route, Arc::clone(&self.ca))
    }

    pub(crate) fn other_guest(&self) -> Guest {
        Guest::new(&self.other_route, Arc::clone(&self.other_ca))
    }

    /// Waits until the proxy has seen `count` of its connections to real servers end, so a test
    /// that cut one knows the next request finds the connection gone.
    pub(crate) async fn upstream_ended(&self, count: u64) {
        puddle_test_kit::eventually(
            &format!("the proxy saw {count} upstream connection(s) end"),
            Duration::from_secs(5),
            || self.proxy.upstream_connections_ended() >= count,
        )
        .await;
    }

    pub(crate) async fn events(&self, count: usize) -> Vec<ConnectionEvent> {
        let events = self.log.wait_for(count, Duration::from_secs(5)).await;
        assert!(events.len() >= count, "{count} events expected: {events:?}");
        events
    }

    /// Exactly `count` records: waits for them, then for every guest connection the proxy
    /// still handles to end (a record is written when its connection ends), then asserts no
    /// further record came. Close the guest's streams first, or this waits for them.
    pub(crate) async fn events_exactly(&self, count: usize) -> Vec<ConnectionEvent> {
        self.events(count).await;
        puddle_test_kit::eventually(
            "every guest connection ended and wrote its record",
            Duration::from_secs(5),
            || self.open_guest_streams() == 0,
        )
        .await;
        let events = self.log.events();
        assert_eq!(events.len(), count, "{count} events exactly: {events:?}");
        events
    }
}

/// The decision, how reaching the destination went and the reason of one record.
pub(crate) fn assert_record(
    event: &ConnectionEvent,
    decision: puddle_types::ConnectionDecision,
    outcome: Option<puddle_types::ConnectionOutcome>,
    reason: puddle_types::ConnectionReason,
) {
    assert_eq!(
        (event.decision, event.outcome, &event.reason),
        (decision, outcome, &reason),
        "{event:?}"
    );
}
