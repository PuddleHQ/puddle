// SPDX-License-Identifier: AGPL-3.0-or-later
//! The network-health report the API serves: the [`NetworkHealthService`] trait the route calls,
//! [`HostNetworkHealth`] that builds the report from the live pieces (proxy discovery, the
//! sign-in chain, the synced company roots, the pull proxy), and [`FakeNetworkHealth`] for tests
//! and the UI fixture.
//!
//! Everything in the report is safe to show (see [`crate::wire::NetworkHealth`]). The one place
//! text from outside enters it passes through [`puddle_upstream::redact_text`] or
//! [`puddle_upstream::redact_url`] first.

#[cfg(any(test, feature = "testing"))]
use std::sync::Mutex;
use std::sync::{Arc, PoisonError, RwLock};

use futures_util::future::BoxFuture;
use puddle_certs::{CertKind, CorporateRoots};
use puddle_store::Clock;
use puddle_types::{Event, EventSink};
use puddle_upstream::{
    Chain, DeadProxy as UpstreamDead, Detected, Discovery, ModeKind, ProxyHealth,
    ProxyProblem as UpstreamProblem, ProxyProblemKind as UpstreamKind, RouteSample, SignIn,
    SignInOutcome, redact_text,
};
use tokio::task::JoinHandle;

use puddle_netpolicy::{CompanySignals, NoSignals};

use crate::proxy_sign_in::ProxySignInService;
use crate::wire::{
    CompanyNetworkReport, DeadProxy, NetworkHealth, PacState, ProxyDetected, ProxyMode,
    ProxyProblem, ProxyProblemKind, ProxyReport, PullProxyReport, RootKind, RootsReport,
    RouteDecision, RouteSource, SignInAttempt, SignInReport, SignInResult, SkippedRoot, SyncedRoot,
};

/// How image pulls leave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullProxyState {
    /// They do not go through the pull proxy.
    Off,
    /// Through the pull proxy, which leaves directly.
    Direct,
    /// Through the pull proxy, which leaves through the company proxy.
    ViaUpstream,
}

/// Why a report could not be made.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum NetworkHealthError {
    /// The service is not wired in this build or state (503).
    #[error("{0}")]
    Unavailable(String),
}

/// Makes the network-health report.
pub trait NetworkHealthService: Send + Sync {
    /// The report now.
    fn report(&self) -> BoxFuture<'_, Result<NetworkHealth, NetworkHealthError>>;
}

/// The service when none is wired in: every call says so.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoNetworkHealth;

impl NetworkHealthService for NoNetworkHealth {
    fn report(&self) -> BoxFuture<'_, Result<NetworkHealth, NetworkHealthError>> {
        Box::pin(async {
            Err(NetworkHealthError::Unavailable(
                "the network-health report is not available in this build yet".into(),
            ))
        })
    }
}

/// What the synced-roots part of the report is made from.
#[derive(Debug, Clone)]
struct RootsState {
    roots: Arc<CorporateRoots>,
    at_ms: u64,
}

/// The real report, over the pieces that know. Cheap to share.
pub struct HostNetworkHealth {
    discovery: Arc<Discovery>,
    chain: Option<Arc<Chain>>,
    sign_ins: Option<Arc<dyn ProxySignInService>>,
    clock: Arc<dyn Clock>,
    roots: RwLock<Option<RootsState>>,
    /// Company certificates Puddle's own TLS client could not use.
    left_out_of_tls: RwLock<Vec<SkippedRoot>>,
    pull: RwLock<PullProxyReport>,
    company: Arc<dyn CompanySignals>,
}

impl std::fmt::Debug for HostNetworkHealth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostNetworkHealth").finish_non_exhaustive()
    }
}

impl HostNetworkHealth {
    /// A report over `discovery`, stamped by `clock`. Sign-in results appear once
    /// [`HostNetworkHealth::with_chain`] is given the chain that connects.
    #[must_use]
    pub fn new(discovery: Arc<Discovery>, clock: Arc<dyn Clock>) -> Self {
        Self {
            discovery,
            chain: None,
            sign_ins: None,
            clock,
            roots: RwLock::new(None),
            left_out_of_tls: RwLock::new(Vec::new()),
            pull: RwLock::new(PullProxyReport {
                active: false,
                via_upstream: false,
            }),
            company: Arc::new(NoSignals),
        }
    }

    /// Reports what `signals` found for the company-network category.
    #[must_use]
    pub fn with_company_signals(mut self, signals: Arc<dyn CompanySignals>) -> Self {
        self.company = signals;
        self
    }

    /// Reports the sign-ins of `chain`.
    #[must_use]
    pub fn with_chain(mut self, chain: Arc<Chain>) -> Self {
        self.chain = Some(chain);
        self
    }

    /// Reports the stored sign-ins `sign_ins` holds (names only).
    #[must_use]
    pub fn with_sign_ins(mut self, sign_ins: Arc<dyn ProxySignInService>) -> Self {
        self.sign_ins = Some(sign_ins);
        self
    }

    /// Records the company roots that were just read from the host's stores.
    pub fn set_roots(&self, roots: Arc<CorporateRoots>) {
        let at_ms = self.clock.now_ms();
        *self.roots.write().unwrap_or_else(PoisonError::into_inner) =
            Some(RootsState { roots, at_ms });
    }

    /// Records the company certificates the host's own TLS client left out (it could not use them),
    /// named from `roots` where they are the ones synced into workspaces.
    pub fn set_tls_left_out(
        &self,
        rejected: &[puddle_upstream::RejectedRoot],
        roots: &CorporateRoots,
    ) {
        let left_out = rejected
            .iter()
            .map(|root| {
                let fingerprint = puddle_certs::Fingerprint::of(root.der.as_ref());
                let subject = roots
                    .certificates()
                    .iter()
                    .find(|cert| cert.fingerprint() == fingerprint)
                    .and_then(|cert| cert.subject_cn());
                SkippedRoot {
                    subject: subject.map(redact_text),
                    fingerprint: fingerprint.to_string(),
                    reason: redact_text(&root.reason),
                }
            })
            .collect();
        *self
            .left_out_of_tls
            .write()
            .unwrap_or_else(PoisonError::into_inner) = left_out;
    }

    /// Records whether image pulls go through the pull proxy, and whether that proxy leaves
    /// through the company proxy.
    pub fn set_pull_proxy(&self, state: PullProxyState) {
        *self.pull.write().unwrap_or_else(PoisonError::into_inner) = PullProxyReport {
            active: state != PullProxyState::Off,
            via_upstream: state == PullProxyState::ViaUpstream,
        };
    }

    fn build(&self, proxy: &ProxyHealth) -> NetworkHealth {
        let now = self.clock.now_ms();
        let (methods, attempts) = self.chain.as_ref().map_or_else(
            || (Vec::new(), Vec::new()),
            |chain| (chain.auth_methods(), chain.sign_ins()),
        );
        NetworkHealth {
            generated_at: now,
            proxy: proxy_report(proxy),
            sign_in: SignInReport {
                methods: methods.into_iter().map(str::to_owned).collect(),
                attempts: attempts.iter().map(attempt).collect(),
                stored: self
                    .sign_ins
                    .as_ref()
                    .map_or_else(Vec::new, |sign_ins| sign_ins.list()),
            },
            roots: roots_report(
                self.roots
                    .read()
                    .unwrap_or_else(PoisonError::into_inner)
                    .as_ref(),
                self.left_out_of_tls
                    .read()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone(),
            ),
            pull_proxy: self
                .pull
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
            routes: proxy.routes.iter().map(route).collect(),
            company_network: {
                let found = self.company.found();
                CompanyNetworkReport {
                    private_access_client: found.private_access_client,
                    dns_suffixes: found.dns_suffixes,
                }
            },
        }
    }
}

impl NetworkHealthService for HostNetworkHealth {
    fn report(&self) -> BoxFuture<'_, Result<NetworkHealth, NetworkHealthError>> {
        Box::pin(async move { Ok(self.build(&self.discovery.health().await)) })
    }
}

/// Sends [`Event::NetworkChanged`] whenever `discovery` starts a new network epoch, until it is
/// dropped. Spawns on the current tokio runtime.
pub fn forward_network_changes(discovery: &Discovery, sink: Arc<dyn EventSink>) -> JoinHandle<()> {
    let mut epochs = discovery.subscribe();
    tokio::spawn(async move {
        while epochs.changed().await.is_ok() {
            let epoch = *epochs.borrow_and_update();
            sink.emit(Event::NetworkChanged { epoch });
        }
    })
}

/// Sends [`Event::ProxySignInFailed`] whenever signing in to a company proxy begins to fail,
/// until it is dropped. Spawns on the current tokio runtime.
pub fn forward_proxy_sign_in_failures(chain: &Chain, sink: Arc<dyn EventSink>) -> JoinHandle<()> {
    let mut failures = chain.sign_in_failures();
    tokio::spawn(async move {
        loop {
            match failures.recv().await {
                Ok(failed) => sink.emit(Event::ProxySignInFailed {
                    proxy: failed.proxy.to_string(),
                    scheme: failed.scheme,
                }),
                // Notices were dropped for a slow receiver: the next one still tells the user.
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            }
        }
    })
}

/// Sends [`Event::ProxySignInAsked`] whenever a proxy the network announced begins to wait for
/// the user's answer to signing in to it, until it is dropped. Spawns on the current tokio
/// runtime.
pub fn forward_proxy_sign_in_asks(chain: &Chain, sink: Arc<dyn EventSink>) -> JoinHandle<()> {
    let mut asks = chain.sign_in_asks();
    tokio::spawn(async move {
        loop {
            match asks.recv().await {
                Ok(proxy) => sink.emit(Event::ProxySignInAsked {
                    host: proxy.host().to_owned(),
                }),
                // A slow receiver missed some: the list behind `GET /api/proxy-sign-in-questions`
                // still has them, so say that it changed.
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    sink.emit(Event::ProxySignInAnswersChanged {});
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            }
        }
    })
}

fn millis(time: std::time::SystemTime) -> u64 {
    time.duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn proxy_report(health: &ProxyHealth) -> ProxyReport {
    ProxyReport {
        mode: match health.mode {
            ModeKind::System => ProxyMode::System,
            ModeKind::Direct => ProxyMode::Direct,
            ModeKind::Manual => ProxyMode::Manual,
            _ => ProxyMode::Unknown,
        },
        detected: match health.detected {
            Detected::Pac => ProxyDetected::Pac,
            Detected::Wpad => ProxyDetected::Wpad,
            Detected::Static => ProxyDetected::Static,
            Detected::Env => ProxyDetected::Env,
            Detected::Direct => ProxyDetected::Direct,
            _ => ProxyDetected::Unknown,
        },
        auto_detect: health.auto_detect,
        pac_url: health.pac_url.clone(),
        pac_state: pac_state(health.detected, health.pac_reachable, health.auto_detect),
        http_proxy: health.http_proxy.as_ref().map(ToString::to_string),
        https_proxy: health.https_proxy.as_ref().map(ToString::to_string),
        bypass_entries: u32::try_from(health.bypass_entries).unwrap_or(u32::MAX),
        settings_error: health.settings_error.clone(),
        problems: health.problems.iter().map(problem).collect(),
        epoch: health.epoch,
        last_change_at: health.changed_at.map(millis),
        dead_proxies: health.dead.iter().map(dead).collect(),
    }
}

fn problem(problem: &UpstreamProblem) -> ProxyProblem {
    ProxyProblem {
        kind: match problem.kind {
            UpstreamKind::UnusableSetting => ProxyProblemKind::UnusableSetting,
            UpstreamKind::ChangesNotNoticed => ProxyProblemKind::ChangesNotNoticed,
            _ => ProxyProblemKind::Other,
        },
        detail: problem.detail.clone(),
    }
}

/// Whether the PAC or WPAD answered. A setup this build cannot name, with nothing asked and no
/// automatic detection on, is `Unknown`: it may well use a PAC, so it must not read as "not used".
/// Automatic detection that finds no server (a home network has none) is not a failure: no script
/// was configured, so it is `NotUsed`, and only a configured script address can be `Unreachable`.
fn pac_state(detected: Detected, pac_reachable: Option<bool>, auto_detect: bool) -> PacState {
    match (detected, pac_reachable) {
        (Detected::Pac, Some(false)) => PacState::Unreachable,
        (_, Some(true)) => PacState::Answering,
        (Detected::Pac | Detected::Wpad, None) => PacState::NotAsked,
        (_, None) if auto_detect => PacState::NotAsked,
        (_, Some(false)) | (Detected::Static | Detected::Env | Detected::Direct, None) => {
            PacState::NotUsed
        }
        _ => PacState::Unknown,
    }
}

fn dead(dead: &UpstreamDead) -> DeadProxy {
    DeadProxy {
        proxy: dead.proxy.to_string(),
        retry_in_secs: dead.retry_in.as_secs(),
    }
}

fn attempt(sign_in: &SignIn) -> SignInAttempt {
    SignInAttempt {
        proxy: sign_in.proxy.to_string(),
        scheme: sign_in.scheme.clone(),
        result: match sign_in.outcome {
            SignInOutcome::SignedIn => SignInResult::SignedIn,
            SignInOutcome::NotRequired => SignInResult::NotRequired,
            SignInOutcome::Failed => SignInResult::Failed,
            SignInOutcome::Unsupported => SignInResult::Unsupported,
            _ => SignInResult::Unknown,
        },
        detail: sign_in.detail.clone(),
        at: millis(sign_in.at),
    }
}

fn route(sample: &RouteSample) -> RouteDecision {
    use puddle_upstream::RouteSource as Source;
    RouteDecision {
        scheme: sample.destination.scheme().as_str().to_owned(),
        host: sample.destination.host().to_owned(),
        port: sample.destination.port(),
        hops: sample
            .route
            .hops()
            .iter()
            .map(ToString::to_string)
            .collect(),
        source: match sample.source {
            Source::Loopback => RouteSource::Loopback,
            Source::Disabled => RouteSource::Disabled,
            Source::Manual => RouteSource::Manual,
            Source::Pac => RouteSource::Pac,
            Source::PacUnsupported => RouteSource::PacUnsupported,
            Source::System => RouteSource::System,
            Source::Env => RouteSource::Env,
            Source::Bypass => RouteSource::Bypass,
            Source::NoProxy => RouteSource::NoProxy,
            _ => RouteSource::Unknown,
        },
    }
}

fn roots_report(state: Option<&RootsState>, left_out_of_tls: Vec<SkippedRoot>) -> RootsReport {
    let Some(state) = state else {
        return RootsReport {
            synced: false,
            synced_at: None,
            roots: 0,
            intermediates: 0,
            certificates: Vec::new(),
            skipped: Vec::new(),
            unreadable_stores: Vec::new(),
            left_out_of_tls,
        };
    };
    let certificates: Vec<SyncedRoot> = state
        .roots
        .certificates()
        .iter()
        .map(|cert| SyncedRoot {
            subject: cert.subject_cn().map(redact_text),
            fingerprint: cert.fingerprint().to_string(),
            kind: match cert.kind() {
                CertKind::Root => RootKind::Root,
                CertKind::Intermediate => RootKind::Intermediate,
                _ => RootKind::Unknown,
            },
            not_after: cert.not_after_unix().saturating_mul(1000),
            sources: cert.sources().iter().map(ToString::to_string).collect(),
        })
        .collect();
    let count = |kind| {
        u32::try_from(certificates.iter().filter(|c| c.kind == kind).count()).unwrap_or(u32::MAX)
    };
    RootsReport {
        synced: true,
        synced_at: Some(state.at_ms),
        roots: count(RootKind::Root),
        intermediates: count(RootKind::Intermediate),
        certificates,
        skipped: state
            .roots
            .skipped()
            .iter()
            .map(|skipped| SkippedRoot {
                subject: skipped.subject_cn.as_deref().map(redact_text),
                fingerprint: skipped.fingerprint.to_string(),
                reason: skipped.reason.to_string(),
            })
            .collect(),
        unreadable_stores: state
            .roots
            .unreadable_stores()
            .iter()
            .map(|store| format!("{}: {}", store.source, redact_text(&store.reason)))
            .collect(),
        left_out_of_tls,
    }
}

#[cfg(any(test, feature = "testing"))]
/// An in-memory [`NetworkHealthService`] for tests and the UI fixture: it serves the report it
/// was given, stamped with the clock's time, and [`FakeNetworkHealth::set`] replaces it.
pub struct FakeNetworkHealth {
    report: Mutex<NetworkHealth>,
    clock: Arc<dyn Clock>,
    sign_ins: Option<Arc<dyn ProxySignInService>>,
}

#[cfg(any(test, feature = "testing"))]
impl std::fmt::Debug for FakeNetworkHealth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeNetworkHealth").finish_non_exhaustive()
    }
}

#[cfg(any(test, feature = "testing"))]
impl FakeNetworkHealth {
    /// Serves a machine with no proxy until [`FakeNetworkHealth::set`] says otherwise.
    #[must_use]
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        let report = NetworkHealth::direct(clock.now_ms());
        Self {
            report: Mutex::new(report),
            clock,
            sign_ins: None,
        }
    }

    /// Reports the stored sign-ins of `sign_ins` in place of the ones in the served report.
    #[must_use]
    pub fn with_sign_ins(mut self, sign_ins: Arc<dyn ProxySignInService>) -> Self {
        self.sign_ins = Some(sign_ins);
        self
    }

    /// Serves `report` from now on.
    pub fn set(&self, report: NetworkHealth) {
        *self.report.lock().unwrap_or_else(PoisonError::into_inner) = report;
    }
}

#[cfg(any(test, feature = "testing"))]
impl NetworkHealthService for FakeNetworkHealth {
    fn report(&self) -> BoxFuture<'_, Result<NetworkHealth, NetworkHealthError>> {
        Box::pin(async move {
            let mut report = self
                .report
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            report.generated_at = self.clock.now_ms();
            if let Some(sign_ins) = &self.sign_ins {
                report.sign_in.stored = sign_ins.list();
            }
            Ok(report)
        })
    }
}

#[cfg(test)]
mod tests;
