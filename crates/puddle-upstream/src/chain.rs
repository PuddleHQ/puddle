// SPDX-License-Identifier: AGPL-3.0-or-later
//! Connecting through the route [`Discovery`] picked: the hops in order, the `CONNECT`
//! and absolute-form exchanges with a proxy, and the `407` loop driven by [`ProxyAuth`].
//!
//! The caller (the workspace proxy, the pull proxy, a host-side client) has already decided that
//! the connection may happen: the rules said yes and the resolved addresses passed the guard.
//! [`Chain`] only decides *how* to reach the destination, and keeps that decision from widening
//! what was checked:
//!
//! - a `DIRECT` hop connects only to an address in [`Request::checked`], never to a name;
//! - a proxy hop is told the destination **name** only when the caller says every address the
//!   name resolved to passed ([`Request::name_ok`]) or the name could not be resolved here at all
//!   (the company's proxy does the resolving, as in networks without external DNS). Otherwise it
//!   is sent a checked **address**, so a name that also resolves to a denied address cannot make
//!   the proxy connect there.
//!
//! Hop order and fallback follow PAC rules: a hop that cannot be reached (connect error, timeout,
//! closed or garbled answer) is reported to [`Discovery::report_failure`] and the next hop is
//! tried. A proxy that answers (`403`, `407` it cannot satisfy, `5xx`) ends the attempt: browsers
//! do not fail over on an answer, and silently going `DIRECT` after a refusal would bypass the
//! company's policy.

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use zeroize::Zeroizing;

use crate::auth::{AuthSession, AuthStep, ProxyAuth};
use crate::consent::{Permit, SignInConsent, machine_suffixes};
use crate::discovery::{Discovery, RouteSource};
use crate::hop::{Destination, Hop, ProxyAddr};
use crate::network::{NetworkOs, system_network};
use crate::reroute::RouteWatch;
use crate::signin::{SignIn, SignInLog, SignInOutcome};
use crate::wire::{self, MAX_DRAIN, ResponseHead};

/// The host the authentication probe asks the proxy for. `.invalid` never resolves (RFC 6761), so
/// no origin server is ever contacted by it.
const PROBE_HOST: &str = "puddle.invalid";

/// Checked addresses tried per proxy when the proxy is sent an address and answers `5xx`.
const MAX_PINNED: usize = 4;

/// Timeouts and limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ChainConfig {
    /// Connecting to one address (the proxy, or a checked address for `DIRECT`).
    pub connect_timeout: Duration,
    /// One request/response exchange with a proxy, so a proxy that accepts and never answers
    /// counts as down.
    pub head_timeout: Duration,
    /// The host-side name lookup before a proxy is asked to resolve the name itself (see
    /// [`crate::host::connect`]). A resolver that does not answer must not stall the connection:
    /// the company's proxy may be the only one that knows the name.
    pub lookup_timeout: Duration,
    /// `407` rounds before giving up (NTLM needs three legs; a proxy that keeps asking is
    /// broken or hostile).
    pub max_legs: usize,
}

impl Default for ChainConfig {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(10),
            head_timeout: Duration::from_secs(15),
            lookup_timeout: Duration::from_secs(5),
            max_legs: 6,
        }
    }
}

impl ChainConfig {
    /// The defaults with another host-side lookup timeout.
    #[must_use]
    pub fn with_lookup_timeout(mut self, lookup: Duration) -> Self {
        self.lookup_timeout = lookup;
        self
    }

    /// The defaults with other timeouts.
    #[must_use]
    pub fn with_timeouts(mut self, connect: Duration, head: Duration) -> Self {
        self.connect_timeout = connect;
        self.head_timeout = head;
        self
    }
}

/// What the proxy is asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Form {
    /// `CONNECT host:port`: the connection becomes a tunnel to the destination.
    Tunnel,
    /// A plain-HTTP request in absolute form follows on the returned connection.
    Absolute,
}

/// One connection to make.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct Request<'a> {
    /// Where it is going. Its scheme and name pick the route (`Https` for a tunnel, `Http` for
    /// absolute form).
    pub destination: &'a Destination,
    /// Tunnel or absolute form.
    pub form: Form,
    /// The addresses the guard passed. `DIRECT` connects to these and nothing else.
    pub checked: &'a [SocketAddr],
    /// Whether a proxy may be told the destination's name (see the module documentation). Off by
    /// default: a proxy then gets a checked address.
    pub name_ok: bool,
}

impl<'a> Request<'a> {
    /// A request for `destination` that may use `checked` addresses; a proxy is sent an address.
    #[must_use]
    pub fn new(destination: &'a Destination, form: Form, checked: &'a [SocketAddr]) -> Self {
        Self {
            destination,
            form,
            checked,
            name_ok: false,
        }
    }

    /// Lets a proxy be told the destination's name.
    #[must_use]
    pub fn name_ok(mut self, ok: bool) -> Self {
        self.name_ok = ok;
        self
    }
}

/// A secret header value that never prints, wiped from memory when dropped.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(Zeroizing<String>);

impl Secret {
    fn new(value: String) -> Self {
        Self(Zeroizing::new(value))
    }

    /// The value, for the one place that sends it.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

/// A connection that is ready for the caller.
#[derive(Debug)]
#[non_exhaustive]
pub struct Connected {
    /// For [`Form::Tunnel`]: the tunnel, after the proxy's `200` (or the direct connection). For
    /// [`Form::Absolute`]: a connection to the proxy that is ready for the request.
    pub stream: TcpStream,
    /// The hop that worked, for the audit.
    pub hop: Hop,
    /// The address connected to, for a `DIRECT` hop.
    pub addr: Option<SocketAddr>,
    /// The authority (`host:port`, brackets for IPv6) the proxy was told, for a proxy hop. An
    /// absolute-form request puts it in its URI.
    pub authority: Option<String>,
    /// A `Proxy-Authorization` value every absolute-form request on `stream` must carry (Basic
    /// credentials are per request; connection-based schemes need no header after the probe).
    pub authorization: Option<Secret>,
    /// The network epoch whose route the connection was made over (see [`Chain::watch`]).
    pub epoch: u64,
}

/// Why no connection was made.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ChainError {
    /// Every hop failed to connect. Each entry names the hop and why.
    #[error("no hop could be reached: {}", join(.tried))]
    Unreachable {
        /// The hops tried, with the reason for each.
        tried: Vec<(Hop, String)>,
        /// Every hop failed by not answering in time (a route with no hop tried is not one).
        timed_out: bool,
    },
    /// A proxy answered the request with a refusal (`403`, `5xx`, ...). It is passed on, not
    /// retried elsewhere.
    #[error("proxy {proxy} answered {status} {reason}")]
    Refused {
        /// The proxy.
        proxy: ProxyAddr,
        /// Its status code.
        status: u16,
        /// Its reason phrase.
        reason: String,
    },
    /// A proxy wants authentication Puddle cannot give (no implementation speaks the schemes it
    /// offers, or no credentials are configured).
    #[error("proxy {proxy} requires authentication ({})", schemes.join(", "))]
    AuthRequired {
        /// The proxy.
        proxy: ProxyAddr,
        /// The schemes it offers.
        schemes: Vec<String>,
    },
    /// Authentication was tried and failed (rejected credentials, a refused token, too many
    /// rounds).
    #[error("proxy {proxy} authentication failed: {why}")]
    AuthFailed {
        /// The proxy.
        proxy: ProxyAddr,
        /// What went wrong. Never contains a credential.
        why: String,
    },
    /// The network announced this proxy (WPAD) and it is outside the machine's DNS suffixes, so
    /// nothing was sent to sign in until the user answers ([`Chain::answer_sign_in`]).
    #[error("proxy {proxy} was announced by the network: {}", if *.declined { "signing in to it was declined" } else { "waiting for the user to allow signing in to it" })]
    SignInConsent {
        /// The proxy.
        proxy: ProxyAddr,
        /// The user already said no.
        declined: bool,
    },
}

fn join(tried: &[(Hop, String)]) -> String {
    tried
        .iter()
        .map(|(hop, why)| format!("{hop}: {why}"))
        .collect::<Vec<_>>()
        .join("; ")
}

/// What a hop attempt came to.
enum HopError {
    /// The proxy could not be used: mark it down and try the next hop.
    Down {
        why: String,
        /// It did not answer in time, as against refusing or failing.
        timed_out: bool,
    },
    /// Nothing was wrong with the hop, it just cannot serve this request (no address to send).
    Skip(String),
    /// The answer to give; no further hops.
    Final(ChainError),
}

impl HopError {
    /// A proxy that did not answer in time.
    fn slow(why: &str) -> Self {
        Self::Down {
            why: why.to_owned(),
            timed_out: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AuthState {
    /// The proxy let a request through without credentials.
    Open,
    /// The proxy asked for credentials.
    Required,
}

#[derive(Debug, Clone)]
struct Memo {
    epoch: u64,
    state: AuthState,
    /// The Basic header that worked, sent up front next time.
    basic: Option<Secret>,
}

impl Memo {
    fn basic_header(&self) -> Option<String> {
        self.basic.as_ref().map(|basic| basic.expose().to_owned())
    }
}

/// A name lookup that stands in for the system resolver (see [`Chain::with_lookup`]).
#[derive(Clone)]
pub struct HostLookup(Arc<LookupFn>);

type LookupAnswer = Pin<Box<dyn Future<Output = io::Result<Vec<SocketAddr>>> + Send>>;
type LookupFn = dyn Fn(&str, u16) -> LookupAnswer + Send + Sync;

impl HostLookup {
    /// A lookup that calls `lookup` with the name and port.
    #[must_use]
    pub fn new<F, Fut>(lookup: F) -> Self
    where
        F: Fn(&str, u16) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = io::Result<Vec<SocketAddr>>> + Send + 'static,
    {
        Self(Arc::new(move |name, port| Box::pin(lookup(name, port))))
    }

    pub(crate) fn call(&self, name: &str, port: u16) -> LookupAnswer {
        (self.0)(name, port)
    }
}

impl fmt::Debug for HostLookup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HostLookup(..)")
    }
}

/// Connects along the route [`Discovery`] picks, authenticating to proxies with [`ProxyAuth`].
/// Cheap to share: wrap in an [`Arc`].
#[derive(Debug)]
pub struct Chain {
    discovery: Arc<Discovery>,
    auth: Arc<dyn ProxyAuth>,
    config: ChainConfig,
    lookup: Option<HostLookup>,
    memo: Mutex<HashMap<ProxyAddr, Memo>>,
    sign_in_log: SignInLog,
    /// The epoch `auth` was last told about.
    auth_epoch: AtomicU64,
    consent: SignInConsent,
    /// Where the machine's own DNS suffixes are read, for [`SignInConsent`].
    network: Arc<dyn NetworkOs>,
}

impl Chain {
    /// A chain over `discovery`, answering `407`s with `auth`.
    #[must_use]
    pub fn new(discovery: Arc<Discovery>, auth: Arc<dyn ProxyAuth>) -> Arc<Self> {
        Self::with_config(discovery, auth, ChainConfig::default())
    }

    /// Like [`Chain::new`] with other timeouts and limits.
    #[must_use]
    pub fn with_config(
        discovery: Arc<Discovery>,
        auth: Arc<dyn ProxyAuth>,
        config: ChainConfig,
    ) -> Arc<Self> {
        Arc::new(Self {
            discovery,
            auth,
            config,
            lookup: None,
            memo: Mutex::default(),
            sign_in_log: SignInLog::default(),
            auth_epoch: AtomicU64::new(0),
            consent: SignInConsent::default(),
            network: system_network(),
        })
    }

    /// Like [`Chain::with_config`] with `lookup` in place of the system resolver for the
    /// host-side lookup of [`crate::host::connect`], so a test does not depend on the DNS of the
    /// machine it runs on.
    #[must_use]
    pub fn with_lookup(
        discovery: Arc<Discovery>,
        auth: Arc<dyn ProxyAuth>,
        config: ChainConfig,
        lookup: HostLookup,
    ) -> Arc<Self> {
        Arc::new(Self {
            discovery,
            auth,
            config,
            lookup: Some(lookup),
            memo: Mutex::default(),
            sign_in_log: SignInLog::default(),
            auth_epoch: AtomicU64::new(0),
            consent: SignInConsent::default(),
            network: system_network(),
        })
    }

    /// Like [`Chain::with_config`] with `network` in place of the system's for the DNS suffixes
    /// that make a discovered proxy trusted (see [`Chain::answer_sign_in`]).
    #[must_use]
    pub fn with_network(
        discovery: Arc<Discovery>,
        auth: Arc<dyn ProxyAuth>,
        config: ChainConfig,
        network: Arc<dyn NetworkOs>,
    ) -> Arc<Self> {
        Arc::new(Self {
            discovery,
            auth,
            config,
            lookup: None,
            memo: Mutex::default(),
            sign_in_log: SignInLog::default(),
            auth_epoch: AtomicU64::new(0),
            consent: SignInConsent::default(),
            network,
        })
    }

    /// The proxies the network announced that met a sign-in and wait for the user's answer. Until
    /// [`Chain::answer_sign_in`] says yes, nothing identifying the user is sent to them.
    #[must_use]
    pub fn sign_in_questions(&self) -> Vec<ProxyAddr> {
        self.consent.waiting()
    }

    /// The user's answer to "sign in to this proxy as you?" for the proxy host `host` the network
    /// announced, kept for every port of the host until the process ends or
    /// [`Chain::forget_sign_in`]. The host keeps the answers and gives them again at start.
    pub fn answer_sign_in(&self, host: &str, allow: bool) {
        self.consent.answer(host, allow);
    }

    /// Takes back the answer for the proxy host `host` (the user removed it), so its next sign-in
    /// asks again.
    pub fn forget_sign_in(&self, host: &str) {
        self.consent.forget(host);
    }

    /// A receiver of the proxies whose host began to wait for the user's answer: one notice per
    /// host until it is answered. [`Chain::sign_in_questions`] lists the same proxies.
    #[must_use]
    pub fn sign_in_asks(&self) -> tokio::sync::broadcast::Receiver<ProxyAddr> {
        self.consent.asks()
    }

    /// The stand-in for the system resolver, if one was given.
    #[must_use]
    pub fn host_lookup(&self) -> Option<&HostLookup> {
        self.lookup.as_ref()
    }

    /// What the last sign-in to each proxy came to, for the network-health report. Never holds a
    /// token or a password.
    #[must_use]
    pub fn sign_ins(&self) -> Vec<SignIn> {
        self.sign_in_log.all()
    }

    /// A receiver of the sign-ins to a proxy that began to fail (see [`SignIn`]): one notice per
    /// proxy until a sign-in works again. The network-health report lists the same attempts.
    #[must_use]
    pub fn sign_in_failures(&self) -> tokio::sync::broadcast::Receiver<SignIn> {
        self.sign_in_log.failures()
    }

    /// The sign-in schemes this chain can answer a proxy with (lower case), for the report.
    #[must_use]
    pub fn auth_methods(&self) -> Vec<&'static str> {
        self.auth.methods()
    }

    /// A watch on the route of a connection this chain made: it resolves when the network
    /// changes and the route to `destination` no longer contains the hop the connection used.
    #[must_use]
    pub fn watch(&self, destination: &Destination, connected: &Connected) -> RouteWatch {
        RouteWatch::new(
            &self.discovery,
            destination.clone(),
            connected.hop.clone(),
            connected.epoch,
        )
    }

    /// How long the host-side name lookup may take (see [`ChainConfig::lookup_timeout`]).
    #[must_use]
    pub fn lookup_timeout(&self) -> Duration {
        self.config.lookup_timeout
    }

    /// The discovery in use.
    #[must_use]
    pub fn discovery(&self) -> &Arc<Discovery> {
        &self.discovery
    }

    /// Connects to `request.destination` over the first hop that works.
    ///
    /// # Errors
    /// [`ChainError`]: every hop unreachable, or a proxy's refusal or authentication failure.
    pub async fn connect(&self, request: &Request<'_>) -> Result<Connected, ChainError> {
        let decision = self.discovery.route(request.destination).await;
        tracing::debug!(route = %decision.route, source = ?decision.source, "route for connection");
        if self.auth_epoch.swap(decision.epoch, Ordering::SeqCst) != decision.epoch {
            // What the sign-in learned about each proxy belongs to the network it learned it on.
            self.auth.network_changed();
        }
        // WPAD answers come from whatever network the machine is on; the other sources are the
        // user's or the administrator's own.
        let named_by_settings =
            decision.source != RouteSource::Pac || !self.discovery.pac_is_discovered();
        let mut tried = Vec::new();
        let mut slow = 0_usize;
        for hop in decision.route.hops() {
            match hop {
                Hop::Direct => match self.direct(request).await {
                    Ok(connected) => {
                        return Ok(Connected {
                            epoch: decision.epoch,
                            ..connected
                        });
                    }
                    Err((why, timed_out)) => {
                        slow += usize::from(timed_out);
                        tried.push((hop.clone(), why));
                    }
                },
                Hop::Proxy(proxy) => match self.via(proxy, request, named_by_settings).await {
                    Ok(connected) => {
                        return Ok(Connected {
                            epoch: decision.epoch,
                            ..connected
                        });
                    }
                    Err(HopError::Down { why, timed_out }) => {
                        tracing::info!(%proxy, %why, "upstream proxy unreachable, trying the next hop");
                        self.discovery.report_failure(proxy);
                        slow += usize::from(timed_out);
                        tried.push((hop.clone(), why));
                    }
                    Err(HopError::Skip(why)) => tried.push((hop.clone(), why)),
                    Err(HopError::Final(error)) => return Err(error),
                },
            }
        }
        let timed_out = !tried.is_empty() && slow == tried.len();
        Err(ChainError::Unreachable { tried, timed_out })
    }

    /// `Err` carries why, and whether the cause was a timeout.
    async fn direct(&self, request: &Request<'_>) -> Result<Connected, (String, bool)> {
        if request.checked.is_empty() {
            return Err(("no checked address to connect to".into(), false));
        }
        let (stream, addr) = connect_first(request.checked, self.config.connect_timeout)
            .await
            .map_err(|err| (err.to_string(), err.kind() == io::ErrorKind::TimedOut))?;
        Ok(Connected {
            stream,
            hop: Hop::Direct,
            addr: Some(addr),
            authority: None,
            authorization: None,
            epoch: 0,
        })
    }

    async fn via(
        &self,
        proxy: &ProxyAddr,
        request: &Request<'_>,
        named_by_settings: bool,
    ) -> Result<Connected, HopError> {
        let permit = self.consent.permit(proxy, named_by_settings, || {
            self.network
                .read()
                .map(|snapshot| machine_suffixes(&snapshot))
                .unwrap_or_default()
        });
        let targets: Vec<String> = if request.name_ok {
            vec![authority(
                request.destination.host(),
                request.destination.port(),
            )]
        } else {
            request
                .checked
                .iter()
                .take(MAX_PINNED)
                .map(ToString::to_string)
                .collect()
        };
        if targets.is_empty() {
            return Err(HopError::Skip(
                "no checked address to send the proxy".into(),
            ));
        }
        let mut last = HopError::Skip("nothing to try".into());
        for target in targets {
            match self.exchange(proxy, request.form, &target, permit).await {
                Ok(connected) => return Ok(connected),
                // The proxy could not reach this address: the next checked one may work. A name
                // is one target, so this is the end for it.
                Err(HopError::Final(ChainError::Refused { status, .. }))
                    if (500..=599).contains(&status) && !request.name_ok =>
                {
                    last = HopError::Final(ChainError::Refused {
                        proxy: proxy.clone(),
                        status,
                        reason: "upstream error".into(),
                    });
                }
                Err(other) => return Err(other),
            }
        }
        Err(last)
    }

    fn memo(&self, proxy: &ProxyAddr) -> Option<Memo> {
        let epoch = self.discovery.epoch();
        self.memo
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(proxy)
            .filter(|m| m.epoch == epoch)
            .cloned()
    }

    fn remember(&self, proxy: &ProxyAddr, state: AuthState, basic: Option<Secret>) {
        let epoch = self.discovery.epoch();
        self.memo
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                proxy.clone(),
                Memo {
                    epoch,
                    state,
                    basic,
                },
            );
    }

    /// Drops every remembered Basic header, so the next connection asks the stored sign-ins again.
    /// Call it when a stored sign-in changed or was removed: a header remembered from the old one
    /// would otherwise keep being sent until the network changes.
    pub fn forget_basic_headers(&self) {
        for memo in self
            .memo
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values_mut()
        {
            memo.basic = None;
        }
    }

    fn forget_basic(&self, proxy: &ProxyAddr) {
        if let Some(memo) = self
            .memo
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(proxy)
        {
            memo.basic = None;
        }
    }

    async fn dial(&self, proxy: &ProxyAddr) -> Result<TcpStream, HopError> {
        let connect = TcpStream::connect((proxy.host(), proxy.port()));
        let stream = match tokio::time::timeout(self.config.connect_timeout, connect).await {
            Ok(Ok(stream)) => stream,
            Ok(Err(err)) => {
                return Err(HopError::Down {
                    why: format!("connect failed: {err}"),
                    timed_out: false,
                });
            }
            Err(_) => return Err(HopError::slow("connect timed out")),
        };
        if let Err(err) = stream.set_nodelay(true) {
            tracing::debug!(error = %err, "nodelay");
        }
        Ok(stream)
    }

    /// One request to `proxy`, with as many `407` rounds as it takes; the outcome is kept for
    /// the network-health report.
    async fn exchange(
        &self,
        proxy: &ProxyAddr,
        form: Form,
        authority: &str,
        permit: Permit,
    ) -> Result<Connected, HopError> {
        let mut scheme = None;
        let result = self
            .exchange_rounds(proxy, form, authority, permit, &mut scheme)
            .await;
        let outcome = match &result {
            Ok(_) if scheme.is_some() => Some((SignInOutcome::SignedIn, None)),
            Ok(_) => Some((SignInOutcome::NotRequired, None)),
            // The proxy answered the request after signing in: the sign-in itself worked.
            Err(HopError::Final(ChainError::Refused { .. })) if scheme.is_some() => {
                Some((SignInOutcome::SignedIn, None))
            }
            Err(HopError::Final(ChainError::AuthFailed { why, .. })) => {
                Some((SignInOutcome::Failed, Some(why.clone())))
            }
            Err(HopError::Final(ChainError::AuthRequired { schemes, .. })) => Some((
                SignInOutcome::Unsupported,
                Some(format!("the proxy offers {}", schemes.join(", "))),
            )),
            Err(_) => None,
        };
        if let Some((outcome, detail)) = outcome {
            self.sign_in_log.record(proxy, scheme, outcome, detail);
        }
        result
    }

    async fn exchange_rounds(
        &self,
        proxy: &ProxyAddr,
        form: Form,
        authority: &str,
        permit: Permit,
        used: &mut Option<String>,
    ) -> Result<Connected, HopError> {
        let failed = |why: String| {
            HopError::Final(ChainError::AuthFailed {
                proxy: proxy.clone(),
                why,
            })
        };
        // A Basic header remembered from a sign-in the user has since taken back is not sent.
        let memo = self.memo(proxy);
        let mut header = memo
            .as_ref()
            .filter(|_| permit == Permit::Allowed)
            .and_then(Memo::basic_header);
        *used = header.as_deref().and_then(scheme_word);
        let mut session = None;
        if header.is_none() && permit == Permit::Allowed {
            session = self.start_preemptive(proxy, used, &mut header)?;
        }
        let mut preemptive = session.is_some();
        let mut stream = self.dial(proxy).await?;
        if form == Form::Absolute
            && header.is_none()
            && memo.as_ref().is_some_and(|m| m.state == AuthState::Open)
        {
            // Known to need nothing: no probe round trip.
            return Ok(connected(stream, proxy, authority, None));
        }
        let mut legs = 0;
        loop {
            let head = self
                .round(&mut stream, form, authority, header.as_deref())
                .await?;
            if head.status != 407 {
                return self
                    .finish(proxy, form, authority, stream, &head, header)
                    .await;
            }
            legs += 1;
            if legs > self.config.max_legs {
                return Err(failed(format!("the proxy asked {legs} times")));
            }
            let challenges = head.challenges();
            if challenges.is_empty() {
                return Err(failed("407 without a Proxy-Authenticate header".into()));
            }
            let offered_owned = wire::schemes(&challenges);
            // A preemptive session (a token sent unasked) met a 407: ask again with what the proxy
            // actually offers, so a Basic-only proxy still works on the first request. Keep the
            // preemptive session when nothing else can answer, and when the 407 answers its token
            // with one of its own (NTLM's challenge): a new session has sent nothing yet, so the
            // Windows security package refuses that token (`SEC_E_UNSUPPORTED_FUNCTION`).
            if permit != Permit::Allowed {
                if permit == Permit::Ask {
                    self.consent.wait_for(proxy);
                }
                return Err(HopError::Final(ChainError::SignInConsent {
                    proxy: proxy.clone(),
                    declined: permit == Permit::Declined,
                }));
            }
            let restart = session.is_none() || (preemptive && !answers_a_token(&challenges));
            preemptive = false;
            if restart {
                let offered: Vec<&str> = offered_owned.iter().map(String::as_str).collect();
                match self.auth.begin(proxy, &offered) {
                    Ok(Some(started)) => session = Some(started),
                    Ok(None) if session.is_some() => {}
                    Ok(None) => {
                        return Err(HopError::Final(ChainError::AuthRequired {
                            proxy: proxy.clone(),
                            schemes: offered_owned,
                        }));
                    }
                    Err(err) => return Err(failed(err.to_string())),
                }
            }
            let combined = challenges.join(", ");
            let step = match session.as_mut() {
                Some(session) => session.step(Some(&combined)),
                None => return Err(failed("no session".into())),
            };
            match step {
                Ok(AuthStep::Authorization(value)) => adopt(used, &mut header, value),
                Ok(_) => {
                    return Err(failed(
                        "the proxy asked again after authentication was complete".into(),
                    ));
                }
                Err(err) => {
                    self.forget_basic(proxy);
                    return Err(failed(err.to_string()));
                }
            }
            // Same connection for the next leg when the proxy allows it (NTLM needs it); a fresh
            // one otherwise (Basic does not care).
            let reusable = head.keeps_alive()
                && match (form, head.content_length()) {
                    // A HEAD answer has no body, whatever Content-Length says.
                    (Form::Absolute, _) => true,
                    (Form::Tunnel, Some(n)) if n <= MAX_DRAIN => {
                        drain(&mut stream, n, self.config.head_timeout).await
                    }
                    (Form::Tunnel, _) => false,
                };
            if !reusable {
                stream = self.dial(proxy).await?;
            }
        }
    }

    /// A scheme that signs in without being asked (Kerberos): the first leg has no challenge, and
    /// the token goes with the first request.
    fn start_preemptive(
        &self,
        proxy: &ProxyAddr,
        used: &mut Option<String>,
        header: &mut Option<String>,
    ) -> Result<Option<Box<dyn AuthSession>>, HopError> {
        let failed = |why: String| {
            HopError::Final(ChainError::AuthFailed {
                proxy: proxy.clone(),
                why,
            })
        };
        let Some(mut started) = self
            .auth
            .begin(proxy, &[])
            .map_err(|e| failed(e.to_string()))?
        else {
            return Ok(None);
        };
        if let AuthStep::Authorization(value) =
            started.step(None).map_err(|e| failed(e.to_string()))?
        {
            adopt(used, header, value);
        }
        Ok(Some(started))
    }

    /// One request and its response head, within the head timeout.
    async fn round(
        &self,
        stream: &mut TcpStream,
        form: Form,
        authority: &str,
        header: Option<&str>,
    ) -> Result<ResponseHead, HopError> {
        let request = request_bytes(form, authority, header);
        let exchange = async {
            stream.write_all(&request).await?;
            wire::read_response_head(stream).await
        };
        match tokio::time::timeout(self.config.head_timeout, exchange).await {
            Ok(Ok(head)) => Ok(head),
            Ok(Err(err)) => Err(HopError::Down {
                why: format!("no usable answer: {err}"),
                timed_out: false,
            }),
            Err(_) => Err(HopError::slow("no answer in time")),
        }
    }

    async fn finish(
        &self,
        proxy: &ProxyAddr,
        form: Form,
        authority: &str,
        mut stream: TcpStream,
        head: &ResponseHead,
        header: Option<String>,
    ) -> Result<Connected, HopError> {
        if form == Form::Tunnel && !(200..300).contains(&head.status) {
            return Err(HopError::Final(ChainError::Refused {
                proxy: proxy.clone(),
                status: head.status,
                reason: head.reason.clone(),
            }));
        }
        let basic = header.clone().filter(|h| is_basic(h));
        match &header {
            // A refusal (`403`) before authentication says nothing about whether credentials
            // are needed: do not remember the proxy as open, probe again next time.
            None if form == Form::Absolute && (400..500).contains(&head.status) => {
                tracing::warn!(%proxy, status = head.status, "authentication probe was refused before a login was asked for");
            }
            None => self.remember(proxy, AuthState::Open, None),
            Some(_) => self.remember(proxy, AuthState::Required, basic.clone().map(Secret::new)),
        }
        if form == Form::Absolute && !head.keeps_alive() {
            if header.is_some() && basic.is_none() {
                // The probe authenticated this connection and the proxy now closes it: a
                // connection-based scheme cannot carry the request.
                return Err(HopError::Final(ChainError::AuthFailed {
                    proxy: proxy.clone(),
                    why: "the proxy closes the connection after each answer, so connection-based authentication cannot carry a plain-HTTP request".into(),
                }));
            }
            // Basic and "no authentication" carry no connection state: dial again.
            stream = self.dial(proxy).await?;
        }
        Ok(connected(stream, proxy, authority, basic))
    }
}

fn connected(
    stream: TcpStream,
    proxy: &ProxyAddr,
    authority: &str,
    authorization: Option<String>,
) -> Connected {
    Connected {
        stream,
        hop: Hop::Proxy(proxy.clone()),
        addr: None,
        authority: Some(authority.to_owned()),
        authorization: authorization.map(Secret::new),
        epoch: 0,
    }
}

/// Sends `value` from now on, and remembers which scheme it was for the sign-in report.
fn adopt(used: &mut Option<String>, header: &mut Option<String>, value: String) {
    *used = scheme_word(&value);
    *header = Some(value);
}

/// The scheme word of a `Proxy-Authorization` value (`Negotiate`, `NTLM`, `Basic`), nothing else.
fn scheme_word(header: &str) -> Option<String> {
    let word = header.split_once(' ').map_or(header, |(word, _)| word);
    (!word.is_empty() && word.len() <= 16 && word.chars().all(|c| c.is_ascii_alphanumeric()))
        .then(|| word.to_owned())
}

fn is_basic(header: &str) -> bool {
    header
        .split_once(' ')
        .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("basic"))
}

/// `host:port`, with brackets around an IPv6 literal.
fn authority(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn request_bytes(form: Form, authority: &str, header: Option<&str>) -> Vec<u8> {
    let mut out = match form {
        Form::Tunnel => format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n"),
        // The destination's own port: proxies commonly deny other ports before they authenticate,
        // which would hide the `407` the probe is there to provoke.
        Form::Absolute => {
            let port = authority.rsplit_once(':').map_or("80", |(_, port)| port);
            format!("HEAD http://{PROBE_HOST}:{port}/ HTTP/1.1\r\nHost: {PROBE_HOST}:{port}\r\n")
        }
    };
    out.push_str("Proxy-Connection: keep-alive\r\n");
    if let Some(value) = header {
        out.push_str("Proxy-Authorization: ");
        out.push_str(value);
        out.push_str("\r\n");
    }
    out.push_str("\r\n");
    out.into_bytes()
}

/// Reads and discards `len` bytes. False when the proxy cannot deliver them in time.
async fn drain(stream: &mut TcpStream, len: usize, within: Duration) -> bool {
    let mut left = len;
    let mut sink = [0_u8; 4096];
    let read = async {
        while left > 0 {
            let want = left.min(sink.len());
            let Some(buf) = sink.get_mut(..want) else {
                return false;
            };
            match stream.read(buf).await {
                Ok(0) | Err(_) => return false,
                Ok(n) => left -= n,
            }
        }
        true
    };
    tokio::time::timeout(within, read).await.unwrap_or(false)
}

/// How long a connection attempt runs alone before the next address is tried beside it: RFC 8305
/// (Happy Eyeballs) §5 recommends 250 ms. A route that drops a connection attempt otherwise costs the
/// kernel's retransmit (a second, then more) or the whole timeout, where curl, browsers and apt race
/// the next address.
const ATTEMPT_DELAY: Duration = Duration::from_millis(250);

/// How many more times a connect is tried when the system could not pick it a local port.
const PORT_RETRIES: u32 = 6;
const PORT_RETRY_DELAY: Duration = Duration::from_millis(20);

/// True for a connect that failed because the system could not give it a local port or buffer
/// right then, not because of the destination. Windows picks a random port from its dynamic range
/// and answers `WSAENOBUFS` (10055) when its draws keep landing on ports in use, which happens
/// with thousands of connections open at once; a fresh attempt draws again and usually succeeds.
fn is_port_pressure(err: &io::Error) -> bool {
    #[cfg(windows)]
    const NO_BUFFERS: i32 = 10055;
    #[cfg(target_os = "linux")]
    const NO_BUFFERS: i32 = 105;
    #[cfg(target_os = "macos")]
    const NO_BUFFERS: i32 = 55;
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    const NO_BUFFERS: i32 = -1;
    err.raw_os_error() == Some(NO_BUFFERS)
        || matches!(
            err.kind(),
            io::ErrorKind::AddrInUse | io::ErrorKind::AddrNotAvailable
        )
}

/// Runs `connect`, and again after a short pause when it failed for want of a local port or
/// buffer ([`is_port_pressure`]), up to [`PORT_RETRIES`] more times. Any other error returns at once.
async fn connect_through_port_pressure<F, Fut, T>(mut connect: F) -> io::Result<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = io::Result<T>>,
{
    let mut delay = PORT_RETRY_DELAY;
    for _ in 0..PORT_RETRIES {
        match connect().await {
            Err(err) if is_port_pressure(&err) => {
                tracing::debug!(error = %err, "connect found no local port, trying again");
                tokio::time::sleep(delay).await;
                delay *= 2;
            }
            other => return other,
        }
    }
    connect().await
}

/// Connects to the first address that answers, racing them as RFC 8305 does: the families alternate
/// (the first address's first), and each attempt runs alone for 250 ms before the next starts
/// beside it, or at once when it fails. Each attempt gives up after `per_address`.
///
/// # Errors
/// The last connect error, or [`io::ErrorKind::NotFound`] for an empty list.
pub async fn connect_first(
    addrs: &[SocketAddr],
    per_address: Duration,
) -> io::Result<(TcpStream, SocketAddr)> {
    let (stream, addr) = race_connect(addrs, per_address, TcpStream::connect).await?;
    if let Err(err) = stream.set_nodelay(true) {
        tracing::debug!(error = %err, "nodelay");
    }
    Ok((stream, addr))
}

/// The race of [`connect_first`] over any connector, so a test can stand in for the network.
async fn race_connect<T, F, Fut>(
    addrs: &[SocketAddr],
    per_address: Duration,
    connect: F,
) -> io::Result<(T, SocketAddr)>
where
    T: Send + 'static,
    F: Fn(SocketAddr) -> Fut + Copy + Send + 'static,
    Fut: Future<Output = io::Result<T>> + Send + 'static,
{
    let mut queue = interleaved(addrs).into_iter();
    let mut attempts = tokio::task::JoinSet::new();
    let start = |attempts: &mut tokio::task::JoinSet<_>, addr: SocketAddr| {
        attempts.spawn(async move {
            let connected = tokio::time::timeout(
                per_address,
                connect_through_port_pressure(move || connect(addr)),
            )
            .await
            .unwrap_or_else(|_| Err(io::Error::new(io::ErrorKind::TimedOut, "connect timed out")));
            (addr, connected)
        });
    };
    let mut last = io::Error::new(io::ErrorKind::NotFound, "no addresses");
    let Some(first) = queue.next() else {
        return Err(last);
    };
    start(&mut attempts, first);
    loop {
        tokio::select! {
            joined = attempts.join_next() => {
                match joined {
                    None => return Err(last),
                    Some(Ok((addr, Ok(stream)))) => return Ok((stream, addr)),
                    Some(Ok((_, Err(err)))) => last = err,
                    Some(Err(join)) => last = io::Error::other(join),
                }
                if let Some(addr) = queue.next() {
                    start(&mut attempts, addr);
                }
            }
            () = tokio::time::sleep(ATTEMPT_DELAY), if queue.len() > 0 => {
                if let Some(addr) = queue.next() {
                    start(&mut attempts, addr);
                }
            }
        }
    }
}

/// `addrs` with the families alternating, starting with the first address's, each family in its
/// own order (RFC 8305 §4): a family whose addresses all fail costs one attempt delay, not one per
/// address.
fn interleaved(addrs: &[SocketAddr]) -> Vec<SocketAddr> {
    let first_v6 = addrs.first().is_some_and(SocketAddr::is_ipv6);
    let (mut first, mut second): (Vec<_>, Vec<_>) =
        addrs.iter().partition(|addr| addr.is_ipv6() == first_v6);
    first.reverse();
    second.reverse();
    let mut out = Vec::with_capacity(addrs.len());
    while let Some(addr) = first.pop() {
        out.push(addr);
        if let Some(addr) = second.pop() {
            out.push(addr);
        }
    }
    out.extend(second.into_iter().rev());
    out
}

/// Whether a `407` carries a token of a connection-based scheme (`Negotiate <token>`, `NTLM
/// <token>`): the proxy's answer to a token that was sent, not an offer of schemes.
fn answers_a_token(challenges: &[&str]) -> bool {
    challenges.iter().any(|challenge| {
        let mut words = challenge.split_whitespace();
        words
            .next()
            .is_some_and(|w| w.eq_ignore_ascii_case("negotiate") || w.eq_ignore_ascii_case("ntlm"))
            && words.next().is_some()
    })
}

#[cfg(test)]
mod tests;
