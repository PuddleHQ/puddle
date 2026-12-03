// SPDX-License-Identifier: AGPL-3.0-or-later
//! The upstream leg of a terminated connection: connecting to the real server with the protocols
//! the guest offered, and the connections it yields.
//!
//! One guest connection owns its upstream connections and never shares them: one HTTP/2
//! connection that carries every stream, or HTTP/1.1 connections that carry one request at a time
//! (one for an HTTP/1.1 guest, a small pool for an HTTP/2 guest talking to an HTTP/1.1 server).

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context as TaskContext, Poll};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::combinators::UnsyncBoxBody;
use hyper::client::conn::{http1, http2};
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use puddle_types::{ConnectionOutcome, PassThroughCode, ReasonCode};
use puddle_upstream::RouteWatch;
use puddle_upstream::TlsConnectError;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch as signal};
use tokio::task::JoinHandle;

use super::context::Context;
use super::guest::{ALPN_HTTP11, Proto};
use crate::proxy::Refusal;
use crate::upstream::connect_out;

/// An error a body carries from one leg to the other.
pub(crate) type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// A request body as the upstream clients take it.
pub(crate) type UpBody = UnsyncBoxBody<Bytes, BoxError>;

/// Most upstream HTTP/1.1 connections one HTTP/2 guest connection opens.
pub(crate) const MAX_POOLED: usize = 8;

/// How long an idle pooled connection may take to prove it is still usable.
pub(crate) const READY_WAIT: Duration = Duration::from_secs(10);

/// How often an HTTP/2 connection with streams open is pinged, and how long it may stay silent
/// after a ping before it is dropped. A gRPC watch or an event stream is idle by design; the ping
/// is what tells a live peer from a dead one.
pub(crate) const PING_INTERVAL: Duration = Duration::from_secs(30);
pub(crate) const PING_TIMEOUT: Duration = Duration::from_secs(20);

/// The largest HTTP/2 frame payload accepted on either leg, announced to the peer. The default,
/// 16 KiB, made a bulk transfer through the proxy several times slower than a pass-through of
/// the same connection: every frame costs a parse and a copy on each leg.
pub(crate) const MAX_FRAME_SIZE: u32 = 64 * 1024;

/// The flow-control windows announced to an HTTP/2 server: per stream, and for the whole connection.
/// Fixed, not adaptive. hyper's adaptive window (BDP estimation) pings the server and raises the
/// windows again and again while a download runs, and real servers answer that by closing the
/// connection or resetting the streams: 5 to 8 of 12 two-stream downloads of a 42 MB npm tarball
/// from registry.npmjs.org failed with an abrupt TLS close, none of 24 with fixed windows. The
/// guest sees that as curl exit 92 (`INTERNAL_ERROR`, `PROTOCOL_ERROR`). The windows are twice the
/// guest leg's, so the proxy can buffer a little ahead of a slow guest and no more.
pub(crate) const UPSTREAM_STREAM_WINDOW: u32 = 1024 * 1024;
pub(crate) const UPSTREAM_CONNECTION_WINDOW: u32 = 4 * 1024 * 1024;

/// The largest header list accepted from the upstream on HTTP/2 (RFC 9113 §6.5.2).
const MAX_UPSTREAM_HEADER_LIST: u32 = 64 * 1024;

/// An HTTP/1.1 connection to the real server and its driver task.
pub(crate) struct H1Conn {
    pub(crate) sender: http1::SendRequest<UpBody>,
    driver: JoinHandle<()>,
    /// The place this socket holds in the workspace's connection limit, when it is one more than
    /// the guest connection's own.
    slot: Option<OwnedSemaphorePermit>,
    /// Fires when the network changes and the route no longer has the hop this connection was
    /// made over; `None` without an upstream configured.
    pub(crate) watch: Option<RouteWatch>,
    /// Closes the connection when `watch` fires; see [`Self::close_with_route`].
    route_guard: Option<JoinHandle<()>>,
}

impl H1Conn {
    /// Sets the route watch and ends the connection with the route it was made over, as a spliced
    /// tunnel ends: the driver is aborted, so a request in flight fails at once instead of being
    /// answered from the old route, and the socket closes.
    pub(crate) fn close_with_route(&mut self, watch: Option<RouteWatch>) {
        if let Some(mut route_watch) = watch.clone() {
            let driver = self.driver.abort_handle();
            self.route_guard = Some(tokio::spawn(async move {
                route_watch.changed().await;
                tracing::info!(
                    "upstream HTTP/1.1 connection cut: the route it was made over is gone"
                );
                driver.abort();
            }));
        }
        self.watch = watch;
    }

    /// Whether a network change happened since the connection was made: it is not reused then,
    /// so the next request takes the new route.
    pub(crate) fn route_moved(&self) -> bool {
        self.watch.as_ref().is_some_and(RouteWatch::epoch_moved)
    }
}

impl Drop for H1Conn {
    fn drop(&mut self) {
        self.driver.abort();
        if let Some(guard) = self.route_guard.take() {
            guard.abort();
        }
    }
}

/// An HTTP/2 connection to the real server. The driver ends by itself once every sender and
/// every stream is gone, so dropping this does not cut streams that are still running.
pub(crate) struct H2Conn {
    pub(crate) sender: http2::SendRequest<UpBody>,
    /// Whether the server's SETTINGS offer extended `CONNECT` (RFC 8441); `None` until they are in.
    pub(crate) connect_protocol: signal::Receiver<Option<bool>>,
    /// As [`H1Conn::watch`].
    watch: Option<RouteWatch>,
}

/// `SETTINGS_ENABLE_CONNECT_PROTOCOL` (RFC 8441 section 3).
const SETTINGS_ENABLE_CONNECT_PROTOCOL: u16 = 0x8;
/// The largest SETTINGS payload read for it; a server's own is a few bytes.
const MAX_SETTINGS_PAYLOAD: usize = 1024;

/// The server's connection preface is a SETTINGS frame (RFC 9113 section 3.4): reads it from the
/// first bytes of the stream and says whether it sets `SETTINGS_ENABLE_CONNECT_PROTOCOL` to 1. `None`
/// while the frame is not all in, and `Some(false)` for anything that is not a plain SETTINGS frame.
fn offers_connect_protocol(head: &[u8]) -> Option<bool> {
    let (header, rest) = head.split_at_checked(9)?;
    let &[len_hi, len_mid, len_lo, kind, ..] = header else {
        return None;
    };
    let length = usize::try_from(u32::from_be_bytes([0, len_hi, len_mid, len_lo])).ok()?;
    if kind != 0x4 || length > MAX_SETTINGS_PAYLOAD {
        return Some(false);
    }
    let payload = rest.get(..length)?;
    Some(payload.as_chunks::<6>().0.iter().any(|setting| {
        matches!(
            *setting,
            [id_hi, id_lo, 0, 0, 0, 1]
                if u16::from_be_bytes([id_hi, id_lo]) == SETTINGS_ENABLE_CONNECT_PROTOCOL
        )
    }))
}

/// An upstream stream that reads the server's SETTINGS as they go by.
struct NoteSettings<S> {
    inner: S,
    head: Vec<u8>,
    offered: Option<signal::Sender<Option<bool>>>,
    /// Ready once the route the connection was made over is gone: every read and write then fails.
    cut: Pin<Box<dyn Future<Output = ()> + Send>>,
}

impl<S> NoteSettings<S> {
    fn check_cut(&mut self, task: &mut TaskContext<'_>) -> std::io::Result<()> {
        if self.cut.as_mut().poll(task).is_ready() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionAborted,
                "the route this connection was made over is gone",
            ));
        }
        Ok(())
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for NoteSettings<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        task: &mut TaskContext<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if let Err(err) = self.check_cut(task) {
            return Poll::Ready(Err(err));
        }
        let before = buf.filled().len();
        let polled = Pin::new(&mut self.inner).poll_read(task, buf);
        if self.offered.is_some() {
            let fresh = buf.filled().get(before..).unwrap_or_default().to_vec();
            self.head.extend_from_slice(&fresh);
            if let Some(answer) = offers_connect_protocol(&self.head)
                && let Some(offered) = self.offered.take()
            {
                offered.send_replace(Some(answer));
                self.head = Vec::new();
            }
        }
        polled
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for NoteSettings<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        task: &mut TaskContext<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        if let Err(err) = self.check_cut(task) {
            return Poll::Ready(Err(err));
        }
        Pin::new(&mut self.inner).poll_write(task, buf)
    }

    fn poll_flush(
        mut self: Pin<&mut Self>,
        task: &mut TaskContext<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(task)
    }

    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        task: &mut TaskContext<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(task)
    }
}

impl H2Conn {
    /// As [`H1Conn::route_moved`].
    pub(crate) fn route_moved(&self) -> bool {
        self.watch.as_ref().is_some_and(RouteWatch::epoch_moved)
    }
}

/// A verified connection to the real server.
pub(crate) enum Connected {
    H1(H1Conn),
    H2(H2Conn),
}

impl Connected {
    pub(crate) fn proto(&self) -> Proto {
        match self {
            Self::H1(_) => Proto::H1,
            Self::H2(_) => Proto::H2,
        }
    }

    /// The HTTP/1.1 connection, for a caller that offered only `http/1.1`.
    ///
    /// # Errors
    /// The server answered with a protocol that was not offered.
    pub(crate) fn into_h1(self) -> Result<H1Conn, Refusal> {
        match self {
            Self::H1(conn) => Ok(conn),
            Self::H2(_) => Err(not_offered()),
        }
    }
}

/// The server chose a protocol the proxy did not offer (TLS does not allow it).
fn not_offered() -> Refusal {
    Refusal::new(
        "502 Bad Gateway",
        "the server chose a protocol that was not offered",
    )
}

/// The HTTP client library could not start on a verified connection.
pub(crate) fn setup_refusal(name: &str, cause: &str) -> Refusal {
    Refusal::new(
        "502 Bad Gateway",
        format!("could not talk HTTP to {name}: {cause}"),
    )
    .failed(ConnectionOutcome::ConnectFailed)
}

/// Every connection of the pool is in use and none came back in time.
fn busy_refusal(host: impl std::fmt::Display) -> Refusal {
    Refusal::new(
        "503 Service Unavailable",
        format!("all {MAX_POOLED} connections to {host} are busy"),
    )
}

/// The workspace has no room for one more connection to the server.
fn over_limit(host: impl std::fmt::Display) -> Refusal {
    Refusal::new(
        "503 Service Unavailable",
        format!("too many open connections from this workspace; none left for another to {host}"),
    )
    .header("retry-after", "1")
    .coded(ReasonCode::ConnectionLimit)
}

/// A connection and what the audit learns from making it.
pub(crate) struct Made {
    pub(crate) conn: Connected,
    pub(crate) hop: Option<String>,
    pub(crate) ip: Option<std::net::IpAddr>,
    /// The server asked for a client certificate, which Puddle does not have.
    pub(crate) wants_client_certificate: bool,
}

/// Why the upstream connection was not made: the refusal for the guest, and, when the failure
/// was in TLS with the server, the pass-through code that says why a host decrypted only because
/// every host is decrypted may be passed through instead (see [`Mode`]).
pub(crate) struct ConnectError {
    pub(crate) refusal: Refusal,
    pub(crate) pass_through: Option<PassThroughCode>,
}

impl From<Refusal> for ConnectError {
    fn from(refusal: Refusal) -> Self {
        Self {
            refusal,
            pass_through: None,
        }
    }
}

/// Connects to the real server for `cx`'s target and verifies it, offering `alpn`. A certificate
/// that is not accepted is a `502` that names the reason; no request byte has been sent.
///
/// # Errors
/// The refusal to give the guest.
pub(crate) async fn connect(cx: &Context, alpn: &[&[u8]]) -> Result<Made, Refusal> {
    connect_noting(cx, alpn).await.map_err(|err| err.refusal)
}

/// Runs an upstream HTTP/2 connection until it ends. It ends with the route it was made over, as
/// a spliced tunnel does: `cut` is set, the socket then fails, and every stream still on it is
/// reset (a piped WebSocket included).
fn drive_h2<C>(
    connection: C,
    mut route_watch: Option<RouteWatch>,
    cut: signal::Sender<bool>,
    ended: Arc<std::sync::atomic::AtomicU64>,
) where
    C: Future<Output = Result<(), hyper::Error>> + Send + 'static,
{
    tokio::spawn(async move {
        tokio::pin!(connection);
        let route_gone = async {
            match route_watch.as_mut() {
                Some(watch) => watch.changed().await,
                None => std::future::pending().await,
            }
        };
        let done = tokio::select! {
            done = connection.as_mut() => done,
            () = route_gone => {
                tracing::info!("upstream HTTP/2 connection cut: the route it was made over is gone");
                cut.send_replace(true);
                connection.await
            }
        };
        if let Err(err) = done {
            tracing::debug!(error = %err, "upstream HTTP/2 connection ended");
        }
        ended.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });
}

/// As [`connect`], saying what kind of failure it was and whether the server asked for a client
/// certificate.
///
/// # Errors
/// The refusal to give the guest, and whether the failure was one a pass-through avoids.
pub(crate) async fn connect_noting(cx: &Context, alpn: &[&[u8]]) -> Result<Made, ConnectError> {
    let config = cx.proxy.config;
    let out = connect_out(
        cx.proxy.upstream(),
        &cx.target,
        true,
        &cx.admitted,
        config.connect_timeout,
    )
    .await?;
    let hop = out.hop.clone();
    let watch = out.watch;
    let ip = out.addr.map(|addr| addr.ip());
    let name = cx.target.host.to_string();
    let tls = match tokio::time::timeout(
        config.tls_handshake_timeout,
        cx.tls
            .connect_alpn_noting_client_auth(&name, out.stream, alpn),
    )
    .await
    {
        Ok(Ok(made)) => made,
        Ok(Err(err)) => {
            let pass_through = tls_pass_through(&err);
            return Err(ConnectError {
                refusal: upstream_tls_refusal(&name, &err),
                pass_through,
            });
        }
        Err(_) => {
            return Err(Refusal::new(
                "504 Gateway Timeout",
                format!("the TLS handshake with {name} timed out"),
            )
            .header("x-puddle-blocked-by", "upstream-tls")
            .failed(ConnectionOutcome::Timeout)
            .into());
        }
    };
    let (tls, wants_client_certificate) = tls;
    let proto = Proto::from_alpn(tls.get_ref().1.alpn_protocol());
    let io = TokioIo::new(tls);
    let setup_failed = |err: hyper::Error| ConnectError::from(setup_refusal(&name, &short(&err)));
    let conn = match proto {
        Proto::H1 => {
            let mut conn = h1(io, &cx.proxy.upstream_ended)
                .await
                .map_err(setup_failed)?;
            conn.close_with_route(watch);
            Connected::H1(conn)
        }
        Proto::H2 => {
            let (offered, connect_protocol) = signal::channel(None);
            let (cut, mut cut_seen) = signal::channel(false);
            let io = TokioIo::new(NoteSettings {
                inner: io.into_inner(),
                head: Vec::new(),
                offered: Some(offered),
                cut: Box::pin(async move {
                    // `Err` means the driver task (the only sender) ended: the connection is over either way
                    let _ = cut_seen.wait_for(|cut| *cut).await;
                }),
            });
            let (sender, connection) = http2::Builder::new(TokioExecutor::new())
                .timer(TokioTimer::new())
                .initial_stream_window_size(UPSTREAM_STREAM_WINDOW)
                .initial_connection_window_size(UPSTREAM_CONNECTION_WINDOW)
                .max_frame_size(MAX_FRAME_SIZE)
                .keep_alive_interval(PING_INTERVAL)
                .keep_alive_timeout(PING_TIMEOUT)
                .max_header_list_size(MAX_UPSTREAM_HEADER_LIST)
                .handshake::<_, UpBody>(io)
                .await
                .map_err(setup_failed)?;
            drive_h2(
                connection,
                watch.clone(),
                cut,
                Arc::clone(&cx.proxy.upstream_ended),
            );
            Connected::H2(H2Conn {
                sender,
                connect_protocol,
                watch,
            })
        }
    };
    Ok(Made {
        conn,
        hop,
        ip,
        wants_client_certificate,
    })
}

/// Starts HTTP/1.1 on a connection to a server (TLS, or plain TCP for plain HTTP), with the
/// response-head limits every upstream HTTP/1.1 connection has.
///
/// # Errors
/// The client library could not start on the connection.
pub(crate) async fn h1<I>(
    io: I,
    upstream_ended: &Arc<std::sync::atomic::AtomicU64>,
) -> Result<H1Conn, hyper::Error>
where
    I: hyper::rt::Read + hyper::rt::Write + Unpin + Send + 'static,
{
    let (sender, connection) = http1::Builder::new()
        .max_buf_size(MAX_RESPONSE_HEAD)
        .max_headers(MAX_RESPONSE_HEADERS)
        .handshake::<_, UpBody>(io)
        .await?;
    let ended = Arc::clone(upstream_ended);
    let driver = tokio::spawn(async move {
        if let Err(err) = connection.with_upgrades().await {
            tracing::debug!(error = %err, "upstream connection ended");
        }
        ended.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });
    Ok(H1Conn {
        sender,
        driver,
        slot: None,
        watch: None,
        route_guard: None,
    })
}

/// The HTTP/1.1 connections an HTTP/2 guest connection uses toward an HTTP/1.1 server: idle ones
/// are kept for the next stream, and at most [`MAX_POOLED`] exist at once. The first is the guest
/// connection's own; each further socket takes a place in the workspace's connection limit for as
/// long as it exists, so a pool is not a way around that limit.
#[derive(Clone)]
pub(crate) struct H1Pool {
    inner: Arc<PoolInner>,
}

struct PoolInner {
    idle: Mutex<Vec<H1Conn>>,
    permits: Arc<Semaphore>,
    /// The workspace's connection limit.
    connections: Arc<Semaphore>,
}

impl H1Pool {
    /// A pool that starts with the already verified `first`; `connections` is the workspace's
    /// connection limit.
    pub(crate) fn new(first: H1Conn, connections: Arc<Semaphore>) -> Self {
        Self {
            inner: Arc::new(PoolInner {
                idle: Mutex::new(vec![first]),
                permits: Arc::new(Semaphore::new(MAX_POOLED)),
                connections,
            }),
        }
    }

    /// An idle connection, or a new one when fewer than [`MAX_POOLED`] are in use; otherwise
    /// waits (at most `wait`) for one to come back.
    ///
    /// # Errors
    /// No connection could be had: the refusal to give the guest.
    pub(crate) async fn checkout(&self, cx: &Context, wait: Duration) -> Result<Lease, Refusal> {
        let permit = tokio::time::timeout(wait, Arc::clone(&self.inner.permits).acquire_owned())
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or_else(|| busy_refusal(&cx.target.host))?;
        loop {
            let idle = self
                .inner
                .idle
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pop();
            let Some(mut conn) = idle else { break };
            // hyper 1.13 answers `ready` at once on a connection whose driver has not run yet, so
            // let the driver read first: one the server closed (or fed stray bytes) is then
            // closed here. After that `ready` waits until the connection has settled after its
            // last response. A connection that does not settle is as good as closed.
            tokio::task::yield_now().await;
            if !conn.route_moved()
                && !conn.sender.is_closed()
                && matches!(
                    tokio::time::timeout(READY_WAIT, conn.sender.ready()).await,
                    Ok(Ok(()))
                )
            {
                return Ok(Lease::new(conn, self, permit));
            }
        }
        let slot = Arc::clone(&self.inner.connections)
            .try_acquire_owned()
            .map_err(|_| over_limit(&cx.target.host))?;
        let mut conn = connect(cx, &[ALPN_HTTP11]).await?.conn.into_h1()?;
        conn.slot = Some(slot);
        Ok(Lease::new(conn, self, permit))
    }
}

/// An HTTP/1.1 connection checked out of a [`H1Pool`]. It goes back only when the exchange ended
/// cleanly ([`Self::reusable`]); otherwise it is dropped, which closes it.
pub(crate) struct Lease {
    conn: Option<H1Conn>,
    pool: Arc<PoolInner>,
    reusable: bool,
    _permit: OwnedSemaphorePermit,
}

impl Lease {
    fn new(conn: H1Conn, pool: &H1Pool, permit: OwnedSemaphorePermit) -> Self {
        Self {
            conn: Some(conn),
            pool: Arc::clone(&pool.inner),
            reusable: false,
            _permit: permit,
        }
    }

    pub(crate) fn sender(&mut self) -> Option<&mut http1::SendRequest<UpBody>> {
        self.conn.as_mut().map(|conn| &mut conn.sender)
    }

    /// The exchange is complete in both directions: the connection may carry another request.
    pub(crate) fn mark_reusable(&mut self) {
        self.reusable = true;
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.take()
            && self.reusable
            && !conn.sender.is_closed()
        {
            self.pool
                .idle
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(conn);
        }
    }
}

/// The pass-through reason a failed upstream TLS connect is remembered under; an invalid name
/// is the guest's own mistake and is never passed through.
fn tls_pass_through(err: &TlsConnectError) -> Option<PassThroughCode> {
    match err {
        TlsConnectError::Certificate(_) => Some(PassThroughCode::ServerCertificate),
        TlsConnectError::Handshake(_) => Some(PassThroughCode::ServerTls),
        TlsConnectError::InvalidName(_) => None,
    }
}

/// The upstream client's read buffer cap, which bounds a response head: heads up to this size are
/// always accepted and heads over twice this size never are (the client library may read a
/// little past the cap in one read, so the line between is not sharp). Real servers send a few
/// KiB.
pub(crate) const MAX_RESPONSE_HEAD: usize = 32 * 1024;

/// Most response header lines accepted from the upstream.
pub(crate) const MAX_RESPONSE_HEADERS: usize = 200;

pub(crate) fn upstream_tls_refusal(name: &str, err: &TlsConnectError) -> Refusal {
    tracing::info!(host = name, error = %err, "upstream TLS refused");
    let message = match err {
        TlsConnectError::Certificate(reason) => {
            format!("the certificate of {name} was not accepted ({reason}); nothing was sent")
        }
        TlsConnectError::InvalidName(_) | TlsConnectError::Handshake(_) => {
            format!("could not set up TLS with {name} ({err})")
        }
    };
    Refusal::new("502 Bad Gateway", message)
        .header("x-puddle-blocked-by", "upstream-tls")
        .failed(ConnectionOutcome::ConnectFailed)
}

#[cfg(test)]
mod tests;

/// The message of a hyper error, from its source when it has one.
pub(crate) fn short(err: &hyper::Error) -> String {
    use std::error::Error as _;
    err.source()
        .map_or_else(|| err.to_string(), ToString::to_string)
}
