// SPDX-License-Identifier: AGPL-3.0-or-later
//! Binding, serving and shutting down. Connections are served by hyper directly (not
//! `axum::serve`) so headers have a read timeout and every connection task has an owner.

use std::convert::Infallible;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::http::{Method, StatusCode, Uri};
use axum::response::IntoResponse;
use futures_util::future::OptionFuture;
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use puddle_netpolicy::{EndpointKind, NameRegistration, PuddleEndpoints, Registration};
use tokio::net::TcpListener;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;
use tower_http::timeout::TimeoutLayer;

mod services;

pub use services::Services;

use crate::admin::AdminService;
use crate::auth::{Guard, Listener, guard};
use crate::authz::{Isolation, Principal, authorize};
use crate::front::{FrontAddresses, REFRESH_EVERY};
use crate::remote::{NetworkListener, PublicHost, Remote, RemoteError, RemoteServing};
use crate::remote_editor::RemoteEditor;
use crate::routes::{AppState, api_router, file_upload_router, slow_router, upload_router};
use crate::signin::SignIn;
use crate::token::{ApiToken, ConnectionInfo};
use crate::ui::{UiAssets, UiService};
use puddle_services::error::ApiError;
use puddle_services::terminals::Registry;

/// Largest request body: a settings document may carry key bindings and editor settings of
/// `Keybindings::MAX_BYTES` and `CustomEditorSettings::MAX_BYTES` each, and JSON escaping can
/// grow a text six-fold (`\u00XX`), so 2 x 64 KiB x 6 plus room for the rest, rounded up.
const MAX_BODY_BYTES: usize = 1024 * 1024;

/// How long the routes of [`slow_router`] may take: the system check's test boot (up to about 30
/// s) and a few checks queued behind each other, the delete check's maintenance sandbox (a wait
/// of up to 15 s for its image, then a boot that took 19 s on a loaded host), the trust route's
/// wait for the user, which gives up after two minutes on its own, or the copy a backup makes
/// before it answers (the download itself is not under this limit, and neither is the restore
/// upload, see [`upload_router`]).
const SLOW_REQUEST_TIMEOUT: Duration = Duration::from_secs(150);

/// How long a client may take to send a request's headers.
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);

/// How long shutdown waits for open requests before ending them.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

/// How long shutdown waits for each of the API's tasks (the server's own 5 s grace for open
/// requests comes first) before it aborts the task.
const TASK_END_LIMIT: Duration = Duration::from_secs(15);

/// Pause after a failed `accept` (e.g. out of file descriptors) before trying again.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);

/// How the API listens. It binds `127.0.0.1`; the only other address is the opt-in
/// [`NetworkListener`] of remote serving, which names its interface and its allowed peers.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ApiConfig {
    /// Port on `127.0.0.1`; 0 (the default) lets the OS pick a free one, which clients learn
    /// from the connection file.
    pub port: u16,
    /// Browser origins besides the API's own that may call it, e.g. the desktop shell's
    /// (`tauri://localhost`). Empty by default. Calls from them still need the token.
    pub extra_origins: Vec<String>,
    /// Longest a non-streaming request may take before it gets a 408.
    pub request_timeout: Duration,
    /// Most connections served at once; further ones are closed at accept.
    pub max_connections: usize,
    /// The single-page app to serve outside `/api`, from the same origin. The default is the
    /// embedded build under feature `embedded-ui` and nothing without it.
    pub ui: Option<Arc<dyn UiAssets>>,
    /// Remote serving: the public names a reverse proxy may use. `None` (the default) keeps
    /// exactly the loopback behaviour.
    ///
    /// Its optional [`NetworkListener`] is the second listener, for a reverse proxy on another
    /// machine.
    pub remote: Option<Remote>,
    /// Whether users other than the owner may sign in. Off by default: everything belongs to the
    /// one owner.
    pub multi_user: bool,
    /// How often the admin reaper looks for deletions to finish when nobody asks. Tests shorten
    /// it; the default is the production interval.
    pub reap_every: Duration,
    /// The data folder, where the crash files and the start-up error are: the log bundle carries
    /// them and the app tells the user about the newest. `None` (the default) has neither.
    pub data_folder: Option<PathBuf>,
}

impl Default for ApiConfig {
    fn default() -> Self {
        #[cfg(feature = "embedded-ui")]
        let ui: Option<Arc<dyn UiAssets>> = Some(Arc::new(crate::ui::EmbeddedUi));
        #[cfg(not(feature = "embedded-ui"))]
        let ui: Option<Arc<dyn UiAssets>> = None;
        Self {
            port: 0,
            extra_origins: Vec::new(),
            request_timeout: Duration::from_secs(30),
            max_connections: 256,
            ui,
            remote: None,
            multi_user: false,
            reap_every: crate::admin::REAP_EVERY,
            data_folder: None,
        }
    }
}

impl ApiConfig {
    /// The default configuration on a fixed port.
    #[must_use]
    pub fn with_port(port: u16) -> Self {
        Self {
            port,
            ..Self::default()
        }
    }
}

/// Why the API couldn't start.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ServeError {
    /// The port couldn't be bound.
    #[error("cannot listen on 127.0.0.1:{port}: {source}")]
    Bind {
        /// The requested port.
        port: u16,
        /// What failed.
        source: io::Error,
    },
    /// The network listener couldn't be bound.
    #[error("cannot listen on {addr} for a reverse proxy: {source}")]
    BindNetwork {
        /// The interface and port.
        addr: SocketAddr,
        /// What failed.
        source: io::Error,
    },
    /// The remote-serving settings do not fit together.
    #[error("{0}")]
    Remote(#[from] RemoteError),
    /// The listener's certificate or key cannot be used.
    #[error("the network listener's TLS certificate cannot be used: {0}")]
    Tls(String),
    /// Sign-in could not start (the system gave no randomness).
    #[error("browser sign-in cannot start: {0}")]
    SignIn(String),
}

/// A bound, not yet serving API.
pub struct ApiServer {
    listener: TcpListener,
    addr: SocketAddr,
    router: Router,
    token: ApiToken,
    max_connections: usize,
    stop: watch::Sender<bool>,
    registration: Registration,
    remote: Option<RemoteBound>,
    /// Finishes the deletions the owner started.
    admin: Option<Arc<AdminService>>,
    /// Answers the workspaces' names, when remote serving is on.
    editor: Option<Arc<RemoteEditor>>,
    /// Says who is told about each new request. It holds the store, so shutdown waits for it:
    /// the database closes only when its last handle goes.
    picker: JoinHandle<()>,
    /// The upgraded terminal sockets; they hold the store too.
    sockets: crate::routes::Sockets,
}

/// What remote serving binds and registers.
struct RemoteBound {
    network: Option<NetworkBound>,
    /// The external front's ports on every own address.
    fronts: Vec<Registration>,
    /// The public names, blocked for guests.
    names: Vec<NameRegistration>,
    /// The addresses of a front on another machine, blocked for guests.
    addresses: Arc<FrontAddresses>,
}

/// The bound network listener and how it admits peers.
struct NetworkBound {
    bound: BoundNetwork,
    router: Router,
}

/// The network listener before its routes exist.
struct BoundNetwork {
    listener: TcpListener,
    addr: SocketAddr,
    admission: Admission,
    registration: Registration,
}

/// Who may connect to a listener, decided at accept.
#[derive(Clone)]
enum Admission {
    /// Loopback peers only.
    Loopback,
    /// The listed proxy addresses only, then TLS.
    Proxies {
        allowed: Vec<IpAddr>,
        tls: TlsAcceptor,
    },
}

impl Admission {
    pub(crate) fn admits(&self, peer: IpAddr) -> bool {
        match self {
            Self::Loopback => peer.is_loopback(),
            Self::Proxies { allowed, .. } => {
                let peer = peer.to_canonical();
                allowed.iter().any(|a| a.to_canonical() == peer)
            }
        }
    }
}

/// The TLS acceptor for the network listener: TLS 1.2 and 1.3, HTTP/1.1, no client certificate
/// (who may connect is decided by address, before the handshake).
#[expect(
    deprecated,
    reason = "ring-only tree; rustls 0.23.48 deprecates the ring provider"
)]
fn tls_acceptor(identity: &crate::remote::TlsIdentity) -> Result<TlsAcceptor, ServeError> {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    let fail = |e: rustls::Error| ServeError::Tls(e.to_string());
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(identity.key_pkcs8_der().to_vec()));
    let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(fail)?
    .with_no_client_auth()
    .with_single_cert(
        vec![CertificateDer::from(identity.cert_der().to_vec())],
        key,
    )
    .map_err(fail)?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(config)))
}

/// Binds the network listener and registers its address, before anything serves.
fn bind_network(
    network: &NetworkListener,
    endpoints: &PuddleEndpoints,
) -> Result<BoundNetwork, ServeError> {
    let endpoint = network.endpoint();
    let requested = SocketAddr::new(endpoint.interface(), endpoint.port());
    let tls = tls_acceptor(network.tls())?;
    let bound = || {
        let (listener, registration) = endpoints.bind(requested, EndpointKind::RemoteApi)?;
        let addr = listener.local_addr()?;
        Ok::<_, io::Error>((TcpListener::from_std(listener)?, addr, registration))
    };
    let (listener, addr, registration) = bound().map_err(|source| ServeError::BindNetwork {
        addr: requested,
        source,
    })?;
    tracing::info!(%addr, "api listening for a reverse proxy (TLS)");
    Ok(BoundNetwork {
        listener,
        addr,
        admission: Admission::Proxies {
            allowed: endpoint.allowed_proxies().to_vec(),
            tls,
        },
        registration,
    })
}

/// The external front's ports on every own address: a guest dialing any of this host's
/// addresses on a port the front uses is refused, whatever the toggles and rules say.
fn front_registrations(remote: &RemoteServing, endpoints: &PuddleEndpoints) -> Vec<Registration> {
    let mut ports: Vec<u16> = remote.public_hosts().iter().map(PublicHost::port).collect();
    ports.sort_unstable();
    ports.dedup();
    ports
        .into_iter()
        .map(|port| {
            let any = SocketAddr::from((Ipv4Addr::UNSPECIFIED, port));
            endpoints.register(any, EndpointKind::ExternalFront)
        })
        .collect()
}

/// The public names and the workspace base domain, blocked by name: a front on another machine
/// has no address of this host, so only its name says what it is.
fn name_blocks(remote: &RemoteServing, endpoints: &PuddleEndpoints) -> Vec<NameRegistration> {
    let mut blocks: Vec<NameRegistration> = remote
        .public_hosts()
        .iter()
        .map(|h| endpoints.block_name(h.host(), false, EndpointKind::ExternalFront))
        .collect();
    let base = remote.workspace_names().base_domain();
    blocks.push(endpoints.block_name(base, true, EndpointKind::ExternalFront));
    blocks
}

/// Everything remote serving blocks for guests: the front's ports, its names and its addresses.
async fn front_blocks(
    remote: &Remote,
    services: &Services,
) -> (
    Vec<Registration>,
    Vec<NameRegistration>,
    Arc<FrontAddresses>,
) {
    let addresses = Arc::new(FrontAddresses::new(
        remote,
        &services.endpoints,
        services.front_resolver.clone(),
    ));
    // The first lookup is awaited, so the addresses are blocked before anything serves; a name
    // that does not answer in time is retried by the refresh task.
    addresses.refresh().await;
    (
        front_registrations(remote.serving(), &services.endpoints),
        name_blocks(remote.serving(), &services.endpoints),
        addresses,
    )
}

/// Resolves the front's names again every [`REFRESH_EVERY`] until the API stops.
async fn refresh_front_addresses(addresses: Arc<FrontAddresses>, mut stop: watch::Receiver<bool>) {
    let mut tick = tokio::time::interval(REFRESH_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick.tick().await; // the first tick is now, and bind already looked
    loop {
        tokio::select! {
            _ = tick.tick() => addresses.refresh().await,
            () = async { let _ = stop.wait_for(|stopped| *stopped).await; } => return,
        }
    }
}

/// Binds the network listener when remote serving has one.
fn bind_network_for(
    config: &ApiConfig,
    endpoints: &PuddleEndpoints,
) -> Result<Option<BoundNetwork>, ServeError> {
    match config.remote.as_ref().and_then(Remote::network_listener) {
        Some(network) => Ok(Some(bind_network(network, endpoints)?)),
        None => Ok(None),
    }
}

/// Browser sign-in, when remote serving is on and the host gave the API its sign-in secrets.
async fn sign_in_for(
    config: &ApiConfig,
    services: &Services,
) -> Result<Option<Arc<SignIn>>, ServeError> {
    let (Some(_), Some(secrets)) = (&config.remote, services.account_secrets.clone()) else {
        return Ok(None);
    };
    let sign_in = Arc::new(
        SignIn::new(
            services.store.clone(),
            secrets,
            services.clock.clone(),
            config.multi_user,
        )
        .map_err(|e| ServeError::SignIn(e.reason().to_owned()))?,
    );
    warn_while_unclaimed(&sign_in).await;
    Ok(Some(sign_in))
}

/// The shared state every route handler gets, built from the injected services.
fn app_state(
    services: Services,
    admin: Option<Arc<AdminService>>,
    sign_in: Option<Arc<SignIn>>,
    ui_build_id: Option<String>,
    data_folder: Option<PathBuf>,
    shutdown: watch::Receiver<bool>,
    sockets: crate::routes::Sockets,
) -> AppState {
    AppState {
        admin,
        authorizer: Arc::new(Isolation::new(services.store.clone())),
        store: services.store,
        settings: services.settings,
        events: services.events,
        streams: Arc::default(),
        presence: Arc::new(crate::presence::Presence::default()),
        problems: services.problems,
        ui_errors: Arc::new(crate::ui_errors::UiErrors::default()),
        clock: services.clock,
        workspaces: services.workspaces,
        restores: crate::routes::RestoresInFlight::default(),
        all_users: services.all_users,
        network_health: services.network_health,
        credentials: services.credentials,
        secrets: services.secrets,
        repos: services.repos,
        backup: services.backup,
        restore: services.restore,
        doctor: services.doctor,
        credential_store: services.credential_store,
        dev_cert: services.dev_cert,
        ports: services.ports,
        uploads: services.uploads,
        learned: services.learned,
        block_check: services.block_check,
        terminal_service: services.terminals,
        terminals: Arc::new(Registry::default()),
        proxy_sign_ins: services.proxy_sign_ins,
        company_signals: services.company_signals,
        sign_in,
        ui_build_id,
        data_folder,
        shutdown,
        sockets,
    }
}

/// The owner's admin screen: only with several users on, and only where there is sign-in.
fn admin_for(
    config: &ApiConfig,
    sign_in: Option<&Arc<SignIn>>,
    services: &Services,
) -> Option<Arc<AdminService>> {
    let sign_in = sign_in.filter(|_| config.multi_user)?;
    Some(Arc::new(AdminService::new(
        services.store.clone(),
        sign_in.clone(),
        services.workspaces.clone(),
        services.all_users.clone(),
        config.reap_every,
    )))
}

/// The editor under the workspaces' names, when remote serving is on.
fn editor_for(config: &ApiConfig, state: &AppState) -> Option<Arc<RemoteEditor>> {
    let remote = config.remote.as_ref()?;
    Some(Arc::new(RemoteEditor::new(
        remote.serving().workspace_names().clone(),
        state.workspaces.clone(),
        state.problems.clone(),
    )))
}

/// Says so in the log while nobody has made the owner account: the first visitor to the public
/// address would.
async fn warn_while_unclaimed(sign_in: &Arc<SignIn>) {
    if sign_in.status().await.is_ok_and(|status| status.setup_open) {
        tracing::warn!(
            "no owner account exists yet: the first visitor to the public address will create it"
        );
    }
}

/// What runs beside the routes: the picker of who is told about a new request, and the system
/// managed rules, which follow the stored setup from the first request on (rules spec R-41).
async fn start_background(state: &AppState) -> JoinHandle<()> {
    let picker = crate::presence::start(state);
    crate::system_managed::refresh(state).await;
    picker
}

impl ApiServer {
    /// Binds `127.0.0.1:<config.port>` and builds the routes.
    ///
    /// # Errors
    ///
    /// [`ServeError::Bind`] if the port is taken or can't be bound.
    pub async fn bind(
        config: ApiConfig,
        token: ApiToken,
        services: Services,
    ) -> Result<Self, ServeError> {
        Self::bind_as(config, token, services, Principal::INSTALL).await
    }

    /// [`ApiServer::bind`] with the token standing for `principal`.
    pub(crate) async fn bind_as(
        config: ApiConfig,
        token: ApiToken,
        services: Services,
        principal: Principal,
    ) -> Result<Self, ServeError> {
        let bind_err = |source| ServeError::Bind {
            port: config.port,
            source,
        };
        // Registered before anything can serve, so there is no moment a guest could reach it.
        let (listener, registration) = services
            .endpoints
            .bind((Ipv4Addr::LOCALHOST, config.port), EndpointKind::Api)
            .map_err(bind_err)?;
        let addr = listener.local_addr().map_err(bind_err)?;
        let listener = TcpListener::from_std(listener).map_err(bind_err)?;
        let network = bind_network_for(&config, &services.endpoints)?;
        let fronts_names =
            OptionFuture::from(config.remote.as_ref().map(|r| front_blocks(r, &services))).await;
        let (stop, shutdown) = watch::channel(false);
        let sign_in = sign_in_for(&config, &services).await?;
        let admin = admin_for(&config, sign_in.as_ref(), &services);
        let sockets = crate::routes::Sockets::default();
        let state = app_state(
            services,
            admin.clone(),
            sign_in.clone(),
            config.ui.as_deref().and_then(crate::ui::build_id),
            config.data_folder.clone(),
            shutdown,
            sockets.clone(),
        );
        let picker = start_background(&state).await;
        let editor = editor_for(&config, &state);
        let ui = config
            .ui
            .clone()
            .map(|assets| UiService::new(assets).with_opener_policy(config.remote.is_some()));
        let guard_for = |listener| {
            let guard = Guard::new(token.clone(), addr.port(), &config.extra_origins)
                .serving_ui(ui.is_some())
                .acting_as(principal);
            let guard = sign_in
                .iter()
                .fold(guard, |guard, sign_in| guard.signing_in(sign_in.clone()));
            config.remote.iter().fold(guard, |guard, remote| {
                guard.remote(remote.serving(), listener)
            })
        };
        let router = build_router(
            state.clone(),
            guard_for(Listener::Loopback),
            config.request_timeout,
            ui.clone(),
        );
        let remote = fronts_names.map(|(fronts, names, addresses)| RemoteBound {
            network: network.map(|bound| NetworkBound {
                router: build_router(
                    state.clone(),
                    guard_for(Listener::Network),
                    config.request_timeout,
                    ui.clone(),
                ),
                bound,
            }),
            fronts,
            names,
            addresses,
        });
        tracing::info!(%addr, "api listening");
        Ok(Self {
            listener,
            addr,
            router,
            token,
            max_connections: config.max_connections.max(1),
            stop,
            registration,
            remote,
            admin,
            editor,
            picker,
            sockets,
        })
    }

    /// The bound address (always `127.0.0.1`).
    #[must_use]
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// The network listener's bound address, when remote serving has one.
    #[must_use]
    pub fn network_addr(&self) -> Option<SocketAddr> {
        self.remote
            .as_ref()?
            .network
            .as_ref()
            .map(|network| network.bound.addr)
    }

    /// What a client needs to connect, for [`ConnectionInfo::write`].
    #[must_use]
    pub fn connection_info(&self) -> ConnectionInfo {
        ConnectionInfo {
            url: format!("http://{}", self.addr),
            token: self.token.clone(),
        }
    }

    /// Starts serving on a task owned by the returned handle.
    #[must_use]
    pub fn spawn(self) -> RunningApi {
        let Self {
            listener,
            addr,
            router,
            max_connections,
            stop,
            registration,
            remote,
            admin,
            editor,
            picker,
            sockets,
            ..
        } = self;
        let shutdown = stop.subscribe();
        // One budget for both listeners, so a second listener does not double the cap.
        let open = Arc::new(Semaphore::new(max_connections));
        // The network listener may take only part of it, so the desktop window and the CLI on
        // loopback still get in when remote users fill what they may have.
        let network_share = Arc::new(Semaphore::new(network_share(max_connections)));
        let mut tasks = vec![
            tokio::spawn(serve(
                listener,
                Admission::Loopback,
                Dispatch {
                    router,
                    editor: editor.clone(),
                },
                open.clone(),
                None,
                shutdown.clone(),
            )),
            picker,
        ];
        if let Some(admin) = admin {
            tasks.push(tokio::spawn(admin.run_reaper(shutdown.clone())));
        }
        let mut network_addr = None;
        let mut held: Vec<Box<dyn std::any::Any + Send>> = vec![Box::new(registration)];
        if let Some(RemoteBound {
            network,
            fronts,
            names,
            addresses,
        }) = remote
        {
            held.push(Box::new(fronts));
            held.push(Box::new(names));
            tasks.push(tokio::spawn(refresh_front_addresses(
                addresses.clone(),
                shutdown.clone(),
            )));
            held.push(Box::new(addresses));
            if let Some(NetworkBound { bound, router }) = network {
                let BoundNetwork {
                    listener,
                    addr,
                    admission,
                    registration,
                } = bound;
                network_addr = Some(addr);
                held.push(Box::new(registration));
                tasks.push(tokio::spawn(serve(
                    listener,
                    admission,
                    Dispatch { router, editor },
                    open,
                    Some(network_share),
                    shutdown,
                )));
            }
        }
        RunningApi {
            addr,
            network_addr,
            stop,
            tasks,
            sockets,
            _held: held,
        }
    }
}

/// A serving API. Dropping it without [`RunningApi::shutdown`] aborts the server task.
pub struct RunningApi {
    addr: SocketAddr,
    network_addr: Option<SocketAddr>,
    stop: watch::Sender<bool>,
    tasks: Vec<JoinHandle<()>>,
    sockets: crate::routes::Sockets,
    /// Keeps the listeners and the blocked names in the endpoint registry for as long as the API
    /// serves.
    _held: Vec<Box<dyn std::any::Any + Send>>,
}

impl RunningApi {
    /// The bound address.
    #[must_use]
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// The network listener's bound address, when remote serving has one.
    #[must_use]
    pub fn network_addr(&self) -> Option<SocketAddr> {
        self.network_addr
    }

    /// Stops accepting, ends event streams, lets open requests finish (up to 5 s) and returns
    /// when every connection is closed and every task the API started, terminal sockets included, has ended, so nothing it
    /// ran still holds the store.
    pub async fn shutdown(mut self) {
        // Receivers live in the server task; if it already ended there is nobody to tell.
        let _ = self.stop.send(true);
        for task in self.tasks.drain(..) {
            join_within(task, TASK_END_LIMIT).await;
        }
        // The serving tasks are done, so no new socket can start; the open ones end on the stop
        // signal (a terminal says so to its page, then waits for the page's close).
        self.sockets.drain().await;
    }
}

/// Waits for a task of the API to end, and aborts it when it has not within `limit`: the user
/// delete reaper may be in the middle of a long workspace delete, which it finishes on its next
/// start, so shutdown does not wait for it.
async fn join_within(mut task: JoinHandle<()>, limit: Duration) {
    match tokio::time::timeout(limit, &mut task).await {
        Ok(Ok(())) => {}
        Ok(Err(err)) => tracing::error!(error = %err, "api server task failed"),
        Err(_) => {
            tracing::warn!("an api task did not end in time; aborting it");
            task.abort();
            // An aborted task ends at its next await point.
            let _ = task.await;
        }
    }
}

impl Drop for RunningApi {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
        self.sockets.abort_all();
    }
}

fn build_router(
    state: AppState,
    guard_state: Guard,
    request_timeout: Duration,
    ui: Option<UiService>,
) -> Router {
    let (router, _spec) = api_router().split_for_parts();
    let (slow, _spec) = slow_router().split_for_parts();
    let (upload, _spec) = upload_router()
        .merge(file_upload_router())
        .split_for_parts();
    // Every route, and only routes (not the app's files), goes through its declared check.
    let checked = axum::middleware::from_fn_with_state(state.clone(), authorize);
    router
        .route(
            "/api/openapi.json",
            axum::routing::get(|| async {
                (
                    [(axum::http::header::CONTENT_TYPE, "application/json")],
                    crate::openapi_json(),
                )
            }),
        )
        .route_layer(checked.clone())
        .fallback(move |method: Method, uri: Uri| {
            let ui = ui.clone();
            async move {
                match ui {
                    Some(ui) if !crate::auth::is_api_path(uri.path()) => {
                        ui.respond(&method, uri.path())
                    }
                    _ => ApiError::not_found("no such route").into_response(),
                }
            }
        })
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            request_timeout,
        ))
        .merge(
            slow.route_layer(checked.clone())
                .layer(TimeoutLayer::with_status_code(
                    StatusCode::REQUEST_TIMEOUT,
                    SLOW_REQUEST_TIMEOUT,
                )),
        )
        // No time limit on the whole request: the upload ends on its own when it stalls.
        .merge(upload.route_layer(checked))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(axum::middleware::from_fn_with_state(guard_state, guard))
        .layer(axum::middleware::from_fn(log_request))
        .with_state(state)
}

/// One debug line for each request: the method, the path (never the query, a header or the body),
/// the status and how long it took. Outside the guard, so a refused request shows too.
async fn log_request(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let (method, path) = (request.method().clone(), request.uri().path().to_owned());
    let began = std::time::Instant::now();
    let response = next.run(request).await;
    tracing::debug!(
        %method,
        path,
        status = response.status().as_u16(),
        ms = u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX),
        "api request"
    );
    response
}

/// How many of `max` connections the network listener may hold: all but an eighth, which stays
/// for loopback (the desktop window and the CLI).
fn network_share(max: usize) -> usize {
    max - max / 8
}

/// Where a listener's requests go: the API's routes, or the workspaces' names under remote
/// serving.
#[derive(Clone)]
struct Dispatch {
    router: Router,
    editor: Option<Arc<RemoteEditor>>,
}

async fn serve(
    listener: TcpListener,
    admission: Admission,
    dispatch: Dispatch,
    open: Arc<Semaphore>,
    share: Option<Arc<Semaphore>>,
    shutdown: watch::Receiver<bool>,
) {
    let mut stopper = shutdown.clone();
    let mut connections = puddle_ipc::accept_tcp(
        listener,
        ACCEPT_BACKOFF,
        "api",
        async move {
            // either answer (stop asked, or the sender gone) ends the accepting
            let _ = stopper.wait_for(|stop| *stop).await;
        },
        |connections, stream, peer| {
            // Before any bytes are read, and for the network listener before the TLS handshake.
            if !admission.admits(peer.ip()) {
                tracing::warn!(%peer, "api connection refused: peer not admitted");
                return;
            }
            let share_permit = match &share {
                Some(share) => {
                    let Ok(permit) = share.clone().try_acquire_owned() else {
                        tracing::warn!(%peer, "api connection refused: too many open on the network");
                        return;
                    };
                    Some(permit)
                }
                None => None,
            };
            let Ok(permit) = open.clone().try_acquire_owned() else {
                tracing::warn!(%peer, "api connection refused: too many open");
                return;
            };
            let permit = (share_permit, permit);
            let dispatch = dispatch.clone();
            let stop = shutdown.clone();
            match &admission {
                Admission::Loopback => {
                    connections.spawn(serve_connection(stream, dispatch, stop, permit));
                }
                Admission::Proxies { tls, .. } => {
                    let tls = tls.clone();
                    connections.spawn(async move {
                        match tokio::time::timeout(HEADER_READ_TIMEOUT, tls.accept(stream)).await {
                            Ok(Ok(stream)) => serve_connection(stream, dispatch, stop, permit).await,
                            Ok(Err(err)) => {
                                tracing::debug!(error = %err, "api TLS handshake failed");
                            }
                            Err(_) => tracing::debug!("api TLS handshake timed out"),
                        }
                    });
                }
            }
        },
    )
    .await;
    let drained = async { while connections.join_next().await.is_some() {} };
    if tokio::time::timeout(SHUTDOWN_GRACE, drained).await.is_err() {
        tracing::warn!("api connections still open after the grace period; closing them");
    }
    connections.shutdown().await;
    tracing::info!("api stopped");
}

/// The slots a connection holds in the budget: its share of the network listener, when it has one,
/// and its place among all connections.
type Slots = (Option<OwnedSemaphorePermit>, OwnedSemaphorePermit);

/// Serves one connection until it ends or shutdown asks it to finish. The connection gives its
/// slots back when it upgrades to a terminal socket: an open terminal is counted by the terminal
/// limits, and an idle one would otherwise hold a slot for as long as its page stays open.
async fn serve_connection<S>(
    stream: S,
    dispatch: Dispatch,
    mut stop: watch::Receiver<bool>,
    slots: Slots,
) where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let Dispatch { router, editor } = dispatch;
    let api = TowerToHyperService::new(router);
    let slots = Arc::new(std::sync::Mutex::new(Some(slots)));
    let service = hyper::service::service_fn(move |request: hyper::Request<Incoming>| {
        let api = api.clone();
        let editor = editor.clone();
        let slots = slots.clone();
        async move {
            match editor {
                Some(editor) if editor.claims(request.headers()) => {
                    Ok::<_, Infallible>(editor.handle())
                }
                _ => {
                    let response = hyper::service::Service::call(&api, request).await;
                    if matches!(&response, Ok(response) if response.status() == StatusCode::SWITCHING_PROTOCOLS)
                    {
                        drop(
                            slots
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .take(),
                        );
                    }
                    response
                }
            }
        }
    });
    // `with_upgrades` lets a terminal's WebSocket take the connection over.
    let mut connection = Box::pin(
        http1::Builder::new()
            .timer(TokioTimer::new())
            .header_read_timeout(HEADER_READ_TIMEOUT)
            .serve_connection(TokioIo::new(stream), service)
            .with_upgrades(),
    );
    let ended = tokio::select! {
        ended = connection.as_mut() => ended,
        () = async { let _ = stop.wait_for(|stop| *stop).await; } => {
            // Finishes the request in flight, then closes.
            connection.as_mut().graceful_shutdown();
            connection.await
        }
    };
    if let Err(err) = ended {
        tracing::debug!(error = %err, "api connection ended with an error");
    }
}

#[cfg(test)]
mod tests;
