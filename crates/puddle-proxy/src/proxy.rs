// SPDX-License-Identifier: AGPL-3.0-or-later
//! One proxied guest connection: read the request head, decide, connect, splice.
//!
//! The order matters for security: the head is bounded in size and time before anything else;
//! the rules engine decides on the normalised name **before** it is resolved (R-10); every
//! resolved address is checked against its IP rules (R-27) and its address class (R-14), and the
//! proxy connects only to an address that passed.
//! Every refusal is an HTTP error response followed by a clean close (a reset could overtake the
//! response); every failure after the connection is open is passed on as a reset.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use puddle_agent_proto::forward::GuestLink;
use puddle_agent_proto::host::{
    AgentReport, AgentReports, AgentStream, GuestStream, GuestWatcher, SessionId, StreamHandler,
    UdpRefusal,
};
use puddle_agent_proto::resolve::{ResolveAnswer, ResolveQuery};
use puddle_types::{
    BlockReason, ConnectionDecision, ConnectionEvent, ConnectionLog, ConnectionReason, Decision,
    EgressRequest, EventSink, Host, HttpRequestLine, NullConnectionLog, Policy, PolicyError,
    ProtocolHint, ReasonCode, SuffixAllows, WorkspaceId,
};
use tokio::io::{AsyncBufRead, BufReader};
use tokio::sync::Semaphore;
use tracing::Instrument;

use puddle_netpolicy::{LocalAccess, NetPolicy, normalise_host};

use crate::coalesce::Coalescing;
use crate::counted::Counted;
use crate::destination::{AddressCheck, AddressVerdict, Resolver, SystemResolver};
use crate::http::{self, Body, Head, HeadError, RawTarget};
use crate::plain;
use crate::records::{RecordResolver, SystemRecords};
use crate::request_target::Target;
use crate::ssh;
use crate::terminate::{self, TerminationSource};
use crate::upstream::{Admitted, Upstream};

mod admit;
pub(crate) mod audit;
mod config;
mod forward;
mod plan;
mod refusal;
mod relay;

use admit::resolve_destination;
pub(crate) use admit::{Unresolved, admit, refuse_not_running};
pub(crate) use audit::AuditGuard;
pub use config::ProxyConfig;
pub(crate) use forward::{connect_first, tunnel};
pub(crate) use plan::Seen;
pub(crate) use plan::is_git_ssh_name;
pub(crate) use refusal::{Refusal, drain, refuse};
use relay::relay;

/// How long the rule check waits for a name to resolve before it answers without the lookup.
const CHECK_RESOLVE_BOUND: Duration = Duration::from_secs(2);

/// The egress proxy: one per Puddle process, shared by every workspace's route.
///
/// ```
/// # use std::sync::Arc;
/// # use puddle_proxy::Proxy;
/// # use puddle_types::{Decision, EgressRequest, NullSink, Policy, PolicyError, SuffixAllows};
/// # struct Store;
/// # impl Policy for Store {
/// #     fn decide(&self, _: &EgressRequest, _: SuffixAllows) -> Result<Decision, PolicyError> {
/// #         Err(PolicyError { reason: "demo".into() })
/// #     }
/// #     fn lookup(&self, _: &EgressRequest, _: SuffixAllows) -> Result<Option<Decision>, PolicyError> {
/// #         Ok(None)
/// #     }
/// # }
/// let proxy = Arc::new(Proxy::new(Arc::new(Store), Arc::new(NullSink)));
/// # let _ = proxy;
/// ```
pub struct Proxy {
    policy: Arc<dyn Policy>,
    resolver: Arc<dyn Resolver>,
    records: Arc<dyn RecordResolver>,
    addresses: Arc<dyn AddressCheck>,
    log: Arc<dyn ConnectionLog>,
    /// The threads of every store call this proxy makes ([`crate::lane`]).
    lane: Arc<crate::lane::Lane>,
    upstream: Option<Upstream>,
    terminations: Option<TerminationConfig>,
    git_ssh: Option<crate::ssh_git::GitSsh>,
    ssh_agents: Option<Arc<crate::ssh_agent::SshAgents>>,
    guest: Option<Arc<dyn GuestWatcher>>,
    pki: Arc<puddle_netpolicy::PkiDistributionPoints>,
    port_probe: Option<Arc<dyn crate::probe::PortProbe>>,
    pub(crate) sink: Arc<dyn EventSink>,
    reports: Option<Arc<dyn AgentReports>>,
    pub(crate) config: ProxyConfig,
    /// How many guest connections are being served right now, the audit record of each included.
    open_guest_streams: Arc<std::sync::atomic::AtomicUsize>,
    /// How many upstream connections have ended; tests wait on it through `upstream_connections_ended`.
    pub(crate) upstream_ended: Arc<std::sync::atomic::AtomicU64>,
}

impl std::fmt::Debug for Proxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Proxy")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl Proxy {
    /// A proxy that asks `policy`, resolves with the OS resolver (concurrent lookups of one name
    /// are shared), and reports agent events (OOM kills) to `sink`. Its address check is a [`NetPolicy`] with every local toggle off and no
    /// registered endpoints: public addresses only. The host program passes its own
    /// [`NetPolicy`] (settings-backed toggles, Puddle's endpoint registry) with
    /// [`Self::with_address_check`], and its audit (the store) with
    /// [`Self::with_connection_log`]; until then connections are not recorded.
    #[must_use]
    pub fn new(policy: Arc<dyn Policy>, sink: Arc<dyn EventSink>) -> Self {
        Self {
            policy,
            resolver: Arc::new(Coalescing::new(SystemResolver)),
            records: Arc::new(SystemRecords),
            addresses: Arc::new(NetPolicy::new(Arc::new(LocalAccess::NONE))),
            log: Arc::new(NullConnectionLog),
            lane: Arc::new(crate::lane::Lane::new()),
            upstream: None,
            terminations: None,
            git_ssh: None,
            ssh_agents: None,
            guest: None,
            pki: Arc::default(),
            port_probe: None,
            sink,
            reports: None,
            config: ProxyConfig::default(),
            open_guest_streams: Arc::default(),
            upstream_ended: Arc::default(),
        }
    }

    /// How many guest connections are open: from the moment the proxy took the stream until its
    /// audit record is written. Zero means every connection that ended has its record, so a reader
    /// that wants the whole audit of a flow waits for it instead of for a quiet period.
    #[must_use]
    pub fn open_guest_streams(&self) -> usize {
        self.open_guest_streams
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// How many connections to real servers have ended so far (feature `testing`): a test that
    /// cut one waits for this to rise instead of sleeping until the proxy has noticed.
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn upstream_connections_ended(&self) -> u64 {
        self.upstream_ended
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Passes the guest agents' reports (an entrypoint exit, stub DNS trouble) to `reports`, each
    /// with the workspace of the route it came on. Without it they are only logged.
    #[must_use]
    pub fn with_agent_reports(mut self, reports: Arc<dyn AgentReports>) -> Self {
        self.reports = Some(reports);
        self
    }

    /// Lets a plain-HTTP `GET` or `HEAD` of one of `points` through without a rule or a toggle
    /// when its host resolves only to company-network or private addresses: the CRL and
    /// authority-information-access URLs of the roots the host synced.
    #[must_use]
    pub fn with_pki_distribution_points(
        mut self,
        points: puddle_netpolicy::PkiDistributionPoints,
    ) -> Self {
        self.pki = Arc::new(points);
        self
    }

    /// Probes with `probe` whether this machine can reach `ssh.dev.azure.com:22` when a workspace
    /// asks for it, so the refusal can say that the company network blocks the port.
    /// Without a probe the refusal is the ordinary one.
    #[must_use]
    pub fn with_port_probe(mut self, probe: Arc<dyn crate::probe::PortProbe>) -> Self {
        self.port_probe = Some(probe);
        self
    }

    /// Uses `resolver` for allowed names.
    #[must_use]
    pub fn with_resolver(mut self, resolver: Arc<dyn Resolver>) -> Self {
        self.resolver = resolver;
        self
    }

    /// Uses `records` for the `SRV`, `TXT` and `MX` lookups of the guest's stub DNS.
    #[must_use]
    pub fn with_record_resolver(mut self, records: Arc<dyn RecordResolver>) -> Self {
        self.records = records;
        self
    }

    /// Uses `check` for resolved addresses.
    #[must_use]
    pub fn with_address_check(mut self, check: Arc<dyn AddressCheck>) -> Self {
        self.addresses = check;
        self
    }

    /// Reports every connection that got as far as a destination to `log` (the store's
    /// `connection` audit records, R-24): one event when it ends, with its decision, the address
    /// connected to and the bytes each way.
    #[must_use]
    pub fn with_connection_log(mut self, log: Arc<dyn ConnectionLog>) -> Self {
        self.log = log;
        self
    }

    /// Sends admitted connections out along the company proxy route instead of straight to the
    /// destination. Admission is unchanged: the rules, the address guard and the IP rules
    /// all run first, and `DIRECT` hops connect only to an address that passed.
    #[must_use]
    pub fn with_upstream(mut self, upstream: Upstream) -> Self {
        self.upstream = Some(upstream);
        self
    }

    /// Terminates the TLS of the hosts each workspace has a credential for (`source` says which
    /// workspace terminates what) and verifies the real servers with `tls`. Everything else is
    /// spliced as before. See [`crate::terminate`] for what a terminated connection does.
    #[must_use]
    pub fn with_termination(
        mut self,
        source: Arc<dyn TerminationSource>,
        tls: puddle_upstream::TlsClient,
    ) -> Self {
        self.terminations = Some(TerminationConfig { source, tls });
        self
    }

    /// Serves SSH to the Git hosts the workspace terminates (see [`crate::ssh_git::GitSsh`]): Puddle's own
    /// SSH server with `git`'s host keys, each command carried out by its upstream. Without it
    /// every SSH connection is refused (`ssh_unsupported`).
    #[must_use]
    pub fn with_git_ssh(mut self, git: crate::ssh_git::GitSsh) -> Self {
        self.git_ssh = Some(git);
        self
    }

    /// Serves the guest's agent streams through the filtered SSH agent `agents` (see
    /// [`crate::ssh_agent`]). Without it an agent stream is closed, and the agent is off for every
    /// host whatever the terminations say.
    #[must_use]
    pub fn with_ssh_agent(mut self, agents: Arc<crate::ssh_agent::SshAgents>) -> Self {
        self.ssh_agents = Some(agents);
        self
    }

    /// The watch on a spliced connection's key exchange, for SSH announced to a host the
    /// workspace has the filtered agent on for.
    fn kex_watch(
        &self,
        request: &EgressRequest,
        termination: Option<&terminate::Termination>,
    ) -> Option<crate::ssh_agent::KexWatch> {
        let agents = self.ssh_agents.as_ref()?;
        let on = request.protocol == Some(ProtocolHint::Ssh)
            && termination?.ssh_agent_hosts().contains_key(&request.host);
        on.then(|| {
            crate::ssh_agent::KexWatch::new(
                Arc::clone(agents),
                request.workspace.clone(),
                request.host.clone(),
            )
        })
    }

    /// Passes what each workspace's agent says about the guest (the way to open a stream to it,
    /// the ports it listens on) to `watcher`. Without one the proxy ignores both.
    #[must_use]
    pub fn with_guest_watcher(mut self, watcher: Arc<dyn GuestWatcher>) -> Self {
        self.guest = Some(watcher);
        self
    }

    /// Uses `config` for limits and timeouts.
    #[must_use]
    pub fn with_config(mut self, config: ProxyConfig) -> Self {
        self.config = config;
        self
    }

    /// Whether the proxy would refuse a request of `workspace` to `host:port` before it asks the
    /// rules, and why: a literal address in a local category whose toggle is off, a name that is
    /// local by itself (`localhost`, a metadata name) or one of Puddle's own endpoints. Read
    /// only: it records nothing and resolves nothing, so a name that only resolves to a local
    /// address is not seen here (see [`Self::blocked_after_resolving`]).
    #[must_use]
    pub fn blocked_before_rules(
        &self,
        workspace: &WorkspaceId,
        host: &Host,
        port: u16,
    ) -> Option<BlockReason> {
        let target = puddle_netpolicy::Target::from_host(host.clone());
        self.addresses.check_target(workspace, &target, port)
    }

    /// Whether the proxy would refuse `host:port` of `workspace` once the rules allowed it,
    /// because the name resolves only to addresses the guard blocks, and why. Resolves with the
    /// proxy's own resolver and asks the guard per address as the connect path does, but records
    /// nothing and gives up after `CHECK_RESOLVE_BOUND`: a failed or slow lookup, a literal
    /// address and a name with any usable address all answer `None`. The answer is the reason
    /// only, never an address. The caller asks only for names the rules allow, as the proxy
    /// resolves nothing else.
    pub async fn blocked_after_resolving(
        &self,
        workspace: &WorkspaceId,
        host: &Host,
        port: u16,
    ) -> Option<BlockReason> {
        let Host::Name(name) = host else { return None };
        let bound = self.config.resolve_timeout.min(CHECK_RESOLVE_BOUND);
        let addrs = tokio::time::timeout(bound, self.resolver.resolve(name, port))
            .await
            .ok()?
            .ok()?;
        let mut blocked = Vec::new();
        for addr in addrs {
            match self.addresses.check_named(workspace, host, addr) {
                AddressVerdict::Block(reason) => blocked.push(reason),
                AddressVerdict::Allow | AddressVerdict::ExactOnly(_) => return None,
            }
        }
        (!blocked.is_empty()).then(|| admit::shown_reason(&blocked))
    }

    /// The limits in use.
    #[must_use]
    pub fn config(&self) -> &ProxyConfig {
        &self.config
    }

    /// The [`StreamHandler`] for one workspace's route. `workspace` comes from the route, never from
    /// the guest. Each handler has its own stream cap, so give each route one handler.
    #[must_use]
    pub fn handler(self: &Arc<Self>, workspace: WorkspaceId) -> WorkspaceHandler {
        WorkspaceHandler {
            proxy: Arc::clone(self),
            streams: Arc::new(Semaphore::new(self.config.max_streams_per_workspace)),
            h2_streams: Arc::new(Semaphore::new(self.config.max_h2_streams_per_workspace)),
            lookups: Arc::new(Semaphore::new(self.config.max_lookups_per_workspace)),
            workspace,
        }
    }

    pub(crate) fn upstream(&self) -> Option<&Upstream> {
        self.upstream.as_ref()
    }

    /// The termination of `request`'s workspace, if this connection is to be terminated: a
    /// `CONNECT` to a name of the workspace's termination set on port 443. Reads the registry: for
    /// a leg made later than its connection (Git over SSH), which must see a stop.
    pub(crate) fn terminating(
        &self,
        request: &EgressRequest,
        from_container: bool,
    ) -> Option<(
        Arc<terminate::Termination>,
        terminate::Mode,
        &puddle_upstream::TlsClient,
    )> {
        let terminations = self.terminations.as_ref()?;
        let seen = self.seen(&request.workspace);
        let mode = seen.mode(request, from_container)?;
        let termination = Arc::clone(seen.termination()?);
        Some((termination, mode, &terminations.tls))
    }

    /// The termination for a Git-over-SSH leg to `request`'s host, whether or not the workspace
    /// decrypts the host. The leg's client is Puddle's own and trusts its CA, and the injector
    /// adds no credential where no identity covers the repository. The leg is always to port 443.
    /// `None` only when the workspace has no termination.
    pub(crate) fn terminating_ssh_leg(
        &self,
        request: &EgressRequest,
    ) -> Option<(
        Arc<terminate::Termination>,
        terminate::Mode,
        &puddle_upstream::TlsClient,
    )> {
        let terminations = self.terminations.as_ref()?;
        let termination = terminations.source.termination(&request.workspace)?;
        Some((termination, terminate::Mode::Bound, &terminations.tls))
    }

    pub(crate) fn addresses(&self) -> &dyn AddressCheck {
        self.addresses.as_ref()
    }

    pub(crate) fn resolver(&self) -> &dyn Resolver {
        self.resolver.as_ref()
    }

    pub(crate) fn record_resolver(&self) -> &dyn RecordResolver {
        self.records.as_ref()
    }

    /// Whether a name this host can't resolve may be left to the company proxy.
    pub(crate) fn company_proxy_may_resolve(&self) -> bool {
        self.upstream
            .as_ref()
            .is_some_and(Upstream::resolves_unknown_names)
    }

    /// The refusal text for SSH to Azure DevOps when this machine's own probe of the port failed
    ///; `None` for any other destination, port or answer, and without a probe.
    async fn azure_devops_ssh_message(&self, request: &EgressRequest) -> Option<String> {
        let probe = self.port_probe.as_ref()?;
        let is_azure = matches!(&request.host, Host::Name(name) if name.as_str() == puddle_netpolicy::AZURE_DEVOPS_SSH_HOST);
        if !is_azure || request.port != 22 {
            return None;
        }
        let reachable = probe
            .reachable(puddle_netpolicy::AZURE_DEVOPS_SSH_HOST, 22)
            .await;
        (!reachable).then(puddle_netpolicy::azure_devops_ssh_message)
    }

    /// A plain-HTTP `GET` or `HEAD` of a certificate distribution point named in a synced root
    ///: `Some` admits it with its record (`pki_distribution_point`, no rule, no toggle)
    /// unless a rule denies the name or an address, and when the host is a name or literal that resolves, and every address is a company-network or
    /// private one. `None` leaves the request to the ordinary decision, which is also what a
    /// public, late or missing answer gets.
    pub(crate) async fn admit_distribution_point(
        &self,
        request: &EgressRequest,
        method: &str,
        path: &str,
    ) -> Option<(Admitted, ConnectionEvent)> {
        if !self.pki.covers(&request.host, request.port, method, path) {
            return None;
        }
        // The exception stands in for "no rule", never over a deny: a deny of the name, or of any
        // address it resolved to, sends the request to the ordinary decision (R-27). The name's
        // rule is read before the lookup, so a denied name is never resolved here.
        let named = self.look_up_rule(request, SuffixAllows::Ignore);
        if matches!(
            named,
            Ok(Some(Decision::Deny { .. } | Decision::SetDeny { .. })) | Err(_)
        ) {
            return None;
        }
        let addrs = resolve_destination(self, &request.host, request.port)
            .await
            .ok()?;
        if !addrs
            .iter()
            .all(|addr| self.addresses.pki_address(&request.host, *addr))
            || addrs.iter().any(|addr| {
                !matches!(
                    admit::ip_rule(self, request, *addr),
                    Ok(admit::IpRule::NoRule | admit::IpRule::Allow(_))
                )
            })
        {
            return None;
        }
        let mut event = ConnectionEvent::new(
            request,
            ConnectionDecision::Allow,
            ConnectionReason::PkiDistributionPoint,
        );
        event.company_network = addrs
            .iter()
            .find_map(|addr| self.addresses.company_signal(&request.host, *addr));
        tracing::info!(workspace = %request.workspace, host = %request.host, port = request.port, "certificate distribution point allowed");
        Some((Admitted::checked(addrs, true), event))
    }

    /// The rule that decides `request`, without recording anything. Runs on the calling thread:
    /// [`Policy::lookup`] reads memory only.
    pub(crate) fn look_up_rule(
        &self,
        request: &EgressRequest,
        suffix_allows: SuffixAllows,
    ) -> Result<Option<Decision>, PolicyError> {
        self.policy.lookup(request, suffix_allows)
    }

    pub(crate) async fn decide(
        &self,
        request: &EgressRequest,
        suffix_allows: SuffixAllows,
    ) -> Result<Decision, PolicyError> {
        let policy = Arc::clone(&self.policy);
        let request = request.clone();
        let asked = (
            request.workspace.clone(),
            request.host.clone(),
            request.port,
        );
        // A miss writes a pending row, so the call may block on SQLite.
        let decided = self
            .lane
            .run(move || policy.decide(&request, suffix_allows))
            .await
            .unwrap_or_else(|_| {
                Err(PolicyError {
                    reason: "policy task failed".into(),
                })
            });
        // Names and ports only: never a header, a body or a query string.
        match &decided {
            Ok(decision) => {
                tracing::debug!(workspace = %asked.0, host = %asked.1, port = asked.2, ?decision, "egress decision");
            }
            Err(err) => {
                tracing::debug!(workspace = %asked.0, host = %asked.1, port = asked.2, reason = %err.reason, "egress decision failed");
            }
        }
        decided
    }

    /// How a refusal names `workspace`: its name, or its id when the policy knows none.
    pub(crate) async fn workspace_label(&self, workspace: &WorkspaceId) -> String {
        let policy = Arc::clone(&self.policy);
        let id = workspace.clone();
        self.lane
            .run(move || policy.workspace_name(&id))
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| workspace.to_string())
    }

    /// Hands `event` to the connection log on a lane thread without waiting for it: for a
    /// caller that cannot await (a drop). Outside a runtime the write happens on the caller.
    pub(crate) fn record_detached(&self, event: ConnectionEvent) {
        let log = Arc::clone(&self.log);
        if tokio::runtime::Handle::try_current().is_ok() {
            self.lane.detach(move || log.record(&event));
        } else {
            log.record(&event);
        }
    }

    /// Hands `event` to the connection log on a lane thread (it may write to SQLite).
    pub(crate) async fn record(&self, event: ConnectionEvent) {
        let log = Arc::clone(&self.log);
        tracing::debug!(workspace = ?event.workspace, host = %event.host, port = event.port, decision = ?event.decision, outcome = ?event.outcome, reason = ?event.reason, upstream = ?event.upstream, "connection recorded");
        if self.lane.run(move || log.record(&event)).await.is_err() {
            tracing::warn!("connection log panicked; record lost");
        }
    }
}

/// What terminated connections need, set with [`Proxy::with_termination`].
struct TerminationConfig {
    source: Arc<dyn TerminationSource>,
    tls: puddle_upstream::TlsClient,
}

impl std::fmt::Debug for TerminationConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TerminationConfig").finish_non_exhaustive()
    }
}

/// Serves the proxied connections of one workspace. Made by [`Proxy::handler`].
#[derive(Debug, Clone)]
pub struct WorkspaceHandler {
    pub(crate) proxy: Arc<Proxy>,
    pub(crate) streams: Arc<Semaphore>,
    pub(crate) h2_streams: Arc<Semaphore>,
    pub(crate) lookups: Arc<Semaphore>,
    pub(crate) workspace: WorkspaceId,
}

impl WorkspaceHandler {
    /// The workspace this handler serves.
    #[must_use]
    pub fn workspace(&self) -> &WorkspaceId {
        &self.workspace
    }
}

impl StreamHandler for WorkspaceHandler {
    async fn handle(&self, stream: GuestStream) {
        let span = tracing::debug_span!("conn", workspace = %self.workspace);
        serve(self, stream).instrument(span).await;
    }

    async fn resolve(&self, query: ResolveQuery) -> ResolveAnswer {
        let span = tracing::debug_span!("resolve", workspace = %self.workspace);
        self.resolve_name(query).instrument(span).await
    }

    async fn udp_refused(&self, refusal: UdpRefusal) {
        self.record_udp_refusal(&refusal).await;
    }

    fn agent_report(&self, report: AgentReport) -> impl Future<Output = ()> + Send {
        if let Some(reports) = &self.proxy.reports {
            reports.report(&self.workspace, report);
        }
        std::future::ready(())
    }

    fn guest_link(&self, link: GuestLink) -> impl Future<Output = ()> + Send {
        if let Some(watcher) = &self.proxy.guest {
            watcher.link(&self.workspace, link);
        }
        std::future::ready(())
    }

    fn guest_ports(&self, ports: Vec<u16>) -> impl Future<Output = ()> + Send {
        if let Some(watcher) = &self.proxy.guest {
            watcher.ports(&self.workspace, ports);
        }
        std::future::ready(())
    }

    async fn ssh_agent(&self, stream: AgentStream) {
        let Some(agents) = &self.proxy.ssh_agents else {
            tracing::warn!(workspace = %self.workspace, "ssh-agent stream with no filtered agent on this host, closed");
            return;
        };
        let Ok(_permit) = Arc::clone(&self.streams).try_acquire_owned() else {
            tracing::warn!(workspace = %self.workspace, "ssh-agent stream over the stream limit, closed");
            return;
        };
        let terminations = self
            .proxy
            .terminations
            .as_ref()
            .map(|t| Arc::clone(&t.source));
        crate::ssh_agent::serve(
            Arc::clone(agents),
            terminations,
            self.workspace.clone(),
            stream,
            crate::ssh_agent::IDLE_LIMIT,
        )
        .await;
    }
}

impl Proxy {
    /// Tells the guest watcher that agent session `session` of `workspace` ended.
    pub(crate) fn session_ended(&self, workspace: &WorkspaceId, session: SessionId) {
        if let Some(watcher) = &self.guest {
            watcher.session_ended(workspace, session);
        }
    }
}

impl WorkspaceHandler {
    /// Audits UDP, or IPv6, the guest's capture rules refused: a `blocked` record with reason
    /// `udp_unsupported` (IPv4) or `ipv6_unsupported` (an IPv6 destination, TCP or UDP: the
    /// report names no protocol, and IPv6 is the first thing that is not supported about it),
    /// never a pending row (nothing can approve it). The report is the guest's
    /// claim, so only a plain IP address is taken as a destination, and the audit's own rate limit
    /// (R-26) bounds the records.
    async fn record_udp_refusal(&self, refusal: &UdpRefusal) {
        let Ok(ip) = refusal.address.parse::<IpAddr>() else {
            tracing::debug!(workspace = %self.workspace, "UDP refusal report without an IP address ignored");
            return;
        };
        let request = EgressRequest::new(self.workspace.clone(), Host::Ip(ip), refusal.port);
        let event = ConnectionEvent::new(
            &request,
            ConnectionDecision::Blocked,
            ConnectionReason::Blocked(if ip.is_ipv6() {
                BlockReason::Ipv6Unsupported
            } else {
                BlockReason::UdpUnsupported
            }),
        );
        self.proxy.record(event).await;
    }
}

/// Counts one guest connection in [`Proxy::open_guest_streams`] until it is dropped.
struct OpenStream(Arc<std::sync::atomic::AtomicUsize>);

impl OpenStream {
    fn new(count: &Arc<std::sync::atomic::AtomicUsize>) -> Self {
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Self(Arc::clone(count))
    }
}

impl Drop for OpenStream {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

async fn serve(handler: &WorkspaceHandler, stream: GuestStream) {
    let proxy = &handler.proxy;
    let _open = OpenStream::new(&proxy.open_guest_streams);
    let (stream, counts) = Counted::new(stream);
    let mut reader = BufReader::new(stream);
    let Ok(_permit) = Arc::clone(&handler.streams).try_acquire_owned() else {
        refuse_over_limit(handler, reader).await;
        return;
    };
    let head = match read_request(&mut reader, proxy.config.head_timeout).await {
        Ok(head) => head,
        Err(None) => return,
        Err(Some(refusal)) => {
            Box::pin(handler.refuse_head_and_drain(&mut reader, &refusal)).await;
            return;
        }
    };
    let (target, path, _) = match parse_request(&head) {
        Ok(parsed) => parsed,
        Err(refusal) => {
            Box::pin(handler.refuse_head_and_drain(&mut reader, &refusal)).await;
            return;
        }
    };
    if let Some(path) = path {
        match plain::Incoming::checked(handler, head, target, path).await {
            Ok(first) => plain::serve(handler, reader, &counts, first).await,
            Err(refusal) => refuse(reader.get_mut(), &refusal).await,
        }
        return;
    }
    let mut request =
        EgressRequest::new(handler.workspace.clone(), target.host.clone(), target.port)
            .with_program(ssh::program(&head));
    if ssh::announced(&head) || ssh::started(reader.buffer()) {
        request = request.with_protocol(ProtocolHint::Ssh);
    }
    // From here every connection leaves a record, even when its task is aborted or panics. Until
    // the decision is made the snapshot is the fail-closed one `admit` starts from.
    let audit = AuditGuard::new(proxy, &counts);
    audit.snapshot(&ConnectionEvent::new(
        &request,
        ConnectionDecision::Blocked,
        ConnectionReason::PolicyUnavailable,
    ));
    let event = relay(handler, reader, &request, &head, &target, &audit).await;
    audit.finish(event).await;
}

/// How long a connection over its limit (a workspace's, or the image-pull proxy's) may take to send
/// its request head. Short: it holds a task and a descriptor but no slot.
pub(crate) const OVER_LIMIT_HEAD_TIMEOUT: Duration = Duration::from_secs(5);

/// Refuses a connection over the workspace's limit with a `503` that says why. The head is read
/// first (briefly) so the refusal reaches the audit with its destination: the user then sees
/// which connections were turned away, not just a warning in the log.
async fn refuse_over_limit(handler: &WorkspaceHandler, mut reader: GuestReader) {
    let proxy = &handler.proxy;
    let limit = proxy.config.max_streams_per_workspace;
    tracing::warn!(
        limit,
        workspace = %handler.workspace,
        "connection refused: workspace over its connection limit"
    );
    let wait = proxy.config.head_timeout.min(OVER_LIMIT_HEAD_TIMEOUT);
    let target = match read_request(&mut reader, wait).await {
        Ok(head) => parse_request(&head).ok().map(|(target, ..)| target),
        Err(_) => None,
    };
    let refusal = Refusal::new(
        "503 Service Unavailable",
        format!(
            "too many open connections from this workspace (limit {limit}); \
             retry when some have closed"
        ),
    );
    refuse(reader.get_mut(), &refusal).await;
    // The guest has its answer: end its stream before the audit row, which waits on a blocking
    // thread and can lag, so a flood of refusals does not keep a stream and its buffer each.
    drop(reader);
    if let Some(Target { host, port }) = target {
        let request = EgressRequest::new(handler.workspace.clone(), host, port);
        let event = ConnectionEvent::new(
            &request,
            ConnectionDecision::Blocked,
            ConnectionReason::ConnectionLimit,
        );
        proxy.record(event).await;
    }
}

/// The decision and reason a decrypted connection's end puts on its audit record.
pub(crate) fn apply_reason(event: &mut ConnectionEvent, done: &terminate::Outcome) {
    if let Some(refused) = &done.refused_by_rule {
        // A rule on method and path refused a request: the first one is the one recorded.
        event.decision = ConnectionDecision::Deny;
        event.reason = ConnectionReason::RequestRule;
        event.request_rule = Some(refused.rule);
    } else if done.sni_mismatch {
        event.decision = ConnectionDecision::Blocked;
        event.reason = ConnectionReason::SniMismatch;
    } else if done.certificate_unavailable {
        // Puddle's own failure, not the client's: the rule's decision stands.
        event.reason = ConnectionReason::CertificateUnavailable;
    } else if done.certificate_refused {
        // Puddle blocked nothing: the rule's decision stands and the tool refused.
        event.reason = ConnectionReason::GuestTlsRejected;
    } else if let Some(code) = done.ended {
        // Puddle blocked nothing at the start: the rule's decision stands, a limit cut it short.
        event.reason = ConnectionReason::LimitEnded(code);
    } else if let Some(code) = done.refused {
        event.decision = ConnectionDecision::Blocked;
        event.reason = ConnectionReason::Refused(code);
    } else if let Some(code) = done.passed_through {
        event.reason = ConnectionReason::PassedThrough(code);
    }
}

/// What the record of a connection says once a rule on method and path has decided about it.
type RecordChange = Box<dyn FnOnce(&mut ConnectionEvent) + Send>;

/// Applies the workspace's rules on method and path to what the proxy can read without
/// decrypting: a plain-HTTP request, and (because a tunnel's content is not readable) a tunnel
/// to a covered host on a port that is not decrypted. `None`: nothing refuses it.
pub(crate) fn refuse_by_request_rule(
    seen: &Seen,
    request: &EgressRequest,
    head: &Head,
    path: Option<&str>,
) -> Option<(Refusal, RecordChange)> {
    let rules = seen.request_rules()?;
    let covering = rules.covering(&request.host)?;
    let Some(path) = path else {
        if request.port == terminate::request::HTTPS_PORT {
            return None;
        }
        // Only port 443 is decrypted, so a tunnel to another port of a covered host would carry
        // requests the rules never see.
        let code = ReasonCode::RequestRulePort;
        let refusal = Refusal::new(
            "403 Forbidden",
            format!(
                "{} has rules on method and path (request rule {covering}), which Puddle can only apply to HTTPS on port 443 and to plain HTTP: a tunnel to port {} is refused. Use port 443, or delete the host's rules on method and path to open other ports",
                request.host, request.port
            ),
        )
        .coded(code)
        .header("x-puddle-request-rule", covering.to_string());
        let change: RecordChange = Box::new(move |event| {
            event.decision = ConnectionDecision::Blocked;
            event.reason = ConnectionReason::Refused(code);
            event.request_rule = Some(covering);
        });
        return Some((refusal, change));
    };
    let view = terminate::RequestView::new(&head.method, path, &head.headers);
    let rule = rules.refusing(&request.host, &view)?;
    let line = HttpRequestLine::new(head.method.as_str(), path);
    let refusal = terminate::request_rules::refusal(rule, &head.method, &request.host);
    let change: RecordChange = Box::new(move |event| {
        event.decision = ConnectionDecision::Deny;
        event.reason = ConnectionReason::RequestRule;
        event.request_rule = Some(rule);
        event.http = Some(line);
    });
    Some((refusal, change))
}

/// The client side of one proxied stream, counted for the audit.
pub(crate) type ClientReader<S> = BufReader<Counted<S>>;

/// The guest side of one proxied stream.
pub(super) type GuestReader = ClientReader<GuestStream>;

/// Reads the head within `limit`. `Err(None)`: the client closed or failed before a request, so
/// there is no one to answer.
pub(crate) async fn read_request<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    limit: Duration,
) -> Result<Head, Option<Refusal>> {
    match tokio::time::timeout(limit, http::read_head(reader)).await {
        Err(_) => Err(Some(Refusal::new(
            "408 Request Timeout",
            format!("request head not received within {}s", limit.as_secs()),
        ))),
        Ok(Err(err)) => {
            tracing::debug!(error = %err, "guest stream failed before a request");
            Err(None)
        }
        Ok(Ok(Err(HeadError::Empty))) => Err(None),
        Ok(Ok(Err(HeadError::TooLarge))) => Err(Some(Refusal::new(
            "431 Request Header Fields Too Large",
            format!("request head over {} KiB", http::MAX_HEAD / 1024),
        ))),
        Ok(Ok(Err(HeadError::Bad(why, line)))) => {
            let refusal = Refusal::new("400 Bad Request", why);
            let target = line
                .and_then(|(method, uri)| http::parse_target(&method, &uri).ok())
                .and_then(|raw| target_of(&raw.host, raw.port));
            Err(Some(match target {
                Some(target) => refusal.at(target),
                None => refusal,
            }))
        }
        Ok(Ok(Ok(head))) => Ok(head),
    }
}

/// The normalised target, the origin-form path for a plain-HTTP request, and its body framing.
pub(crate) fn parse_request(head: &Head) -> Result<(Target, Option<String>, Body), Refusal> {
    let RawTarget { host, port, path } =
        http::parse_target(&head.method, &head.uri).map_err(|why| {
            Refusal::new(
                "400 Bad Request",
                format!(
                    "{why}; point the client at this proxy (CONNECT or an absolute http:// URI)"
                ),
            )
        })?;
    let host = normalise_host(&host)
        .map_err(|why| Refusal::new("400 Bad Request", why.to_string()))?
        .into_host();
    let target = Target { host, port };
    let body = if head.is_connect() {
        Body::None
    } else {
        http::body_framing(&head.headers)
            .map_err(|why| Refusal::new("400 Bad Request", why).at(target.clone()))?
    };
    Ok((target, path, body))
}

/// The normalised target of a raw host and port, if the host normalises.
fn target_of(host: &str, port: u16) -> Option<Target> {
    let host = normalise_host(host).ok()?.into_host();
    Some(Target { host, port })
}

impl WorkspaceHandler {
    /// [`Self::refuse_head`] on the guest's stream, then reads out what the guest still sends
    /// (see [`drain`]).
    async fn refuse_head_and_drain(&self, reader: &mut GuestReader, refusal: &Refusal) {
        self.refuse_head(reader.get_mut(), refusal).await;
        drain(reader).await;
    }

    /// Answers a head that never became a request and records the refusal against where it was
    /// going, as `bad_request` unless the refusal has its own code. A refusal that names no
    /// target (a timeout, a head with no readable request line) has no host to record against.
    pub(crate) async fn refuse_head<S: tokio::io::AsyncWrite + Unpin>(
        &self,
        stream: &mut S,
        refusal: &Refusal,
    ) {
        refuse(stream, refusal).await;
        let Some(target) = &refusal.target else {
            return;
        };
        let request = EgressRequest::new(self.workspace.clone(), target.host.clone(), target.port);
        let event = ConnectionEvent::new(
            &request,
            ConnectionDecision::Blocked,
            ConnectionReason::Refused(refusal.code.unwrap_or(ReasonCode::BadRequest)),
        );
        self.proxy.record(event).await;
    }
}

#[cfg(test)]
mod tests;
