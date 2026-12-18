// SPDX-License-Identifier: AGPL-3.0-or-later
//! [`SshEndpoint`]: serves SSH to every client of a sandbox's owner-only endpoint.

use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use puddle_boot::{BootHook, GatedError, GatedSandbox};
use puddle_compute::{Sandbox, SshStream};
use puddle_ipc::{Connection, Endpoint, IpcError, Listener};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, ReadBuf};
use tokio::sync::oneshot;
use tokio::task::{JoinHandle, JoinSet};
use tracing::{info, warn};

use crate::refusal::{HELLO, refusal_line};

/// How long the endpoint waits before accepting again after an accept error, so a persistent
/// OS error doesn't spin.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);

/// How long writing the hello or a refusal line may take; a client that doesn't read is
/// dropped.
const WRITE_LIMIT: Duration = Duration::from_secs(5);

/// The most bytes read from a client while it waits to be admitted. An SSH client sends its
/// identification line at once; those bytes are handed to the server after the admission.
const EARLY_LIMIT: usize = 4096;

/// The most clients one endpoint serves (or holds waiting for admission) at once. Each one holds
/// a connection and a task on the host and an SSH connection in the guest, and the endpoint is
/// owner-only, so this guards against a runaway script of the user's own, not against an
/// attacker. A client over it is refused with a reason.
pub const MAX_SESSIONS: usize = 128;

/// What an [`SshEndpoint`] serves its clients with.
///
/// Puddle's implementation is [`GatedSandbox`]: a client is admitted once the sandbox's boot
/// hook has returned 0 (waiting while it boots) and then gets its own SSH connection from the
/// runtime. Tests implement it with other servers.
pub trait SshTarget: Send + Sync + 'static {
    /// What [`SshTarget::serve`] fails with.
    type Error: std::error::Error + Send + Sync + 'static;
    /// Why a client is refused: its message is what the client is shown.
    type Refusal: std::fmt::Display + Send + 'static;

    /// The name used in logs (the sandbox's).
    fn label(&self) -> String;

    /// Decides whether a new client is served, waiting while that isn't known yet. `Err` holds
    /// the reason the client is shown.
    fn admit(&self) -> impl Future<Output = Result<(), Self::Refusal>> + Send;

    /// Tells the owner that the endpoint, or one client's session, failed in a way the client
    /// can't be told about (the log has it too). `reason` is one sentence for the user. The
    /// default does nothing.
    fn failed(&self, reason: &str) {
        let _ = reason;
    }

    /// Tells the owner that the endpoint accepts clients again after a [`SshTarget::failed`]
    /// that said it kept trying. The default does nothing.
    fn recovered(&self) {}

    /// Serves one SSH connection on `stream` until it ends. Must not time out an idle session.
    ///
    /// # Errors
    ///
    /// Whatever ended the session abnormally; it is logged.
    fn serve<S: SshStream>(
        &self,
        stream: S,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;
}

impl<S: Sandbox> SshTarget for GatedSandbox<S> {
    type Error = GatedError;
    type Refusal = GatedError;

    fn label(&self) -> String {
        self.name().to_string()
    }

    async fn admit(&self) -> Result<(), GatedError> {
        self.gate()
            .wait_ready(BootHook::DEFAULT_READY_WAIT)
            .await
            .map_err(|reason| GatedError::NotReady {
                sandbox: self.name().to_string(),
                reason,
            })
    }

    async fn serve<T: SshStream>(&self, stream: T) -> Result<(), GatedError> {
        // Through the gate again: a stop between `admit` and here refuses instead of serving.
        self.serve_ssh(stream).await
    }
}

/// A sandbox's SSH endpoint: accepts clients on its [`Listener`] and serves each one with its
/// own connection from an [`SshTarget`], until [`SshEndpoint::close`] (or drop).
///
/// A refused client gets one [refusal line](crate::refusal_line) and a close, and so does every
/// client past [`MAX_SESSIONS`]. No session has a timeout. Sessions end when the client or the server ends them, or when the endpoint closes.
#[derive(Debug)]
pub struct SshEndpoint {
    endpoint: Endpoint,
    stop: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<Listener>>,
}

impl SshEndpoint {
    /// Starts serving `listener`'s clients with `target`.
    ///
    /// # Errors
    ///
    /// [`IpcError::NoRuntime`] outside a tokio runtime.
    pub fn start<T: SshTarget>(listener: Listener, target: Arc<T>) -> Result<Self, IpcError> {
        let handle = tokio::runtime::Handle::try_current().map_err(|_| IpcError::NoRuntime)?;
        let endpoint = listener.endpoint().clone();
        let (stop, stopped) = oneshot::channel();
        let task = handle.spawn(accept_loop(listener, target, stopped));
        Ok(Self {
            endpoint,
            stop: Some(stop),
            task: Some(task),
        })
    }

    /// The endpoint clients connect to (`puddle ssh-bridge <endpoint>`).
    #[must_use]
    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// Stops accepting, ends every session, and returns once no new client can reach the
    /// endpoint.
    pub async fn close(mut self) {
        if let Some(stop) = self.stop.take() {
            // An error means the loop already ended (it owns the receiver).
            let _ignored = stop.send(());
        }
        if let Some(task) = self.task.take() {
            match task.await {
                Ok(listener) => listener.close().await,
                Err(e) => warn!(endpoint = %self.endpoint, error = %e, "ssh endpoint task failed"),
            }
        }
    }
}

impl Drop for SshEndpoint {
    /// Ends the accept loop and every session; the endpoint closes as its listener drops.
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

async fn accept_loop<T: SshTarget>(
    mut listener: Listener,
    target: Arc<T>,
    mut stopped: oneshot::Receiver<()>,
) -> Listener {
    let label = target.label();
    let endpoint = listener.endpoint().to_string();
    info!(sandbox = %label, endpoint, "ssh endpoint listening");
    // Owns every session: dropping or shutting it down ends them.
    let mut sessions = JoinSet::new();
    let mut next_id = 0_u64;
    let live = Arc::new(AtomicUsize::new(0));
    let mut accept_failing = false;
    loop {
        tokio::select! {
            _ = &mut stopped => break,
            Some(_) = sessions.join_next(), if !sessions.is_empty() => {}
            accepted = listener.accept() => match accepted {
                Ok(conn) => {
                    accept_recovered(|| target.recovered(), &mut accept_failing);
                    next_id += 1;
                    if live.load(Ordering::Acquire) >= MAX_SESSIONS {
                        warn!(sandbox = %label, endpoint, session = next_id, "ssh client refused: too many sessions");
                        sessions.spawn(refuse(conn, TOO_MANY.to_owned()));
                    } else {
                        live.fetch_add(1, Ordering::AcqRel);
                        let slot = Slot(Arc::clone(&live));
                        sessions.spawn(session(target.clone(), conn, next_id, slot));
                    }
                }
                Err(e @ IpcError::Closed { .. }) => {
                    warn!(sandbox = %label, endpoint, error = %e, "ssh endpoint stopped accepting");
                    accept_stopped(|reason| target.failed(&reason), &e);
                    // Keep the sessions until the endpoint is closed.
                    let _stopped = stopped.await;
                    break;
                }
                Err(e) => {
                    warn!(sandbox = %label, endpoint, error = %e, "ssh endpoint accept failed");
                    accept_failed(|reason| target.failed(&reason), &mut accept_failing, &e);
                    tokio::time::sleep(ACCEPT_BACKOFF).await;
                }
            },
        }
    }
    sessions.shutdown().await;
    info!(sandbox = %label, endpoint, "ssh endpoint closed");
    listener
}

/// Reports that the endpoint stopped for good.
fn accept_stopped(report: impl FnOnce(String), error: &IpcError) {
    report(format!(
        "the SSH endpoint stopped accepting connections ({error}); restart the workspace to get direct SSH back"
    ));
}

/// Reports that accepting failed, once per run of failures, so a persistent error is one notice
/// and not one per retry.
fn accept_failed(report: impl FnOnce(String), failing: &mut bool, error: &IpcError) {
    if !*failing {
        *failing = true;
        report(format!(
            "the SSH endpoint could not accept a connection ({error}); it keeps trying"
        ));
    }
}

/// Reports that accepting works again, once, after a failure that was reported.
fn accept_recovered(report: impl FnOnce(), failing: &mut bool) {
    if std::mem::take(failing) {
        report();
    }
}

/// What a client past [`MAX_SESSIONS`] is shown.
const TOO_MANY: &str =
    "too many SSH sessions are open to this workspace; close one and connect again";

/// One of the [`MAX_SESSIONS`] places: freed when its client's stream is dropped, or when the session's task ends, whichever is first.
struct Slot(Arc<AtomicUsize>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Tells a client past the cap why it is refused: the hello, a refusal line and a close. Bounded by
/// [`WRITE_LIMIT`], so a flood of such clients holds nothing for long.
async fn refuse(mut conn: Connection, reason: String) {
    let line = refusal_line(&reason);
    let _written = tokio::time::timeout(WRITE_LIMIT, async {
        conn.write_all(HELLO.as_bytes()).await?;
        conn.write_all(line.as_bytes()).await?;
        conn.flush().await?;
        conn.shutdown().await
    })
    .await;
}

/// One client: admitted and served with its own SSH connection, or refused with a reason.
async fn session<T: SshTarget>(target: Arc<T>, mut conn: Connection, id: u64, slot: Slot) {
    let label = target.label();
    let hello = tokio::time::timeout(WRITE_LIMIT, async {
        conn.write_all(HELLO.as_bytes()).await?;
        conn.flush().await
    })
    .await;
    if !matches!(hello, Ok(Ok(()))) {
        info!(sandbox = %label, session = id, "ssh client left before the hello");
        return;
    }
    let mut early = Vec::new();
    let admitted = tokio::select! {
        admitted = target.admit() => admitted,
        () = client_left(&mut conn, &mut early) => {
            info!(sandbox = %label, session = id, "ssh client left while waiting to be admitted");
            return;
        }
    };
    if let Err(reason) = admitted {
        let reason = reason.to_string();
        info!(sandbox = %label, session = id, reason, "ssh client refused");
        let line = refusal_line(&reason);
        let written = tokio::time::timeout(WRITE_LIMIT, async {
            conn.write_all(line.as_bytes()).await?;
            conn.flush().await?;
            conn.shutdown().await
        })
        .await;
        if !matches!(written, Ok(Ok(()))) {
            info!(sandbox = %label, session = id, "ssh client left before reading the refusal");
        }
        // Dropping the connection closes it: the only EOF a Windows pipe has.
        return;
    }
    info!(sandbox = %label, session = id, "ssh session started");
    let (conn, client_closed) = ClientWatch::new(conn, early);
    // The place goes with the stream, ahead of its close: a client that sees the close and
    // connects again is never refused for the place its last session still held.
    let conn = conn.holding(slot);
    match target.serve(conn).await {
        Ok(()) => info!(sandbox = %label, session = id, "ssh session ended"),
        // A client that stops at a host key prompt or after a refused login, or that is killed,
        // closes the stream without an SSH disconnect, and the server calls that an error. The
        // endpoint is fine and a restart would change nothing: no notice to the user.
        Err(e) if client_closed.load(Ordering::Acquire) => {
            info!(sandbox = %label, session = id, error = %e, "ssh client closed without a disconnect");
        }
        Err(e) => {
            warn!(sandbox = %label, session = id, error = %e, "ssh session ended with an error");
            target.failed(&format!(
                "an SSH session ended with an error: {e}; connect again, and restart the workspace if it keeps happening"
            ));
        }
    }
}

/// Completes when the client's side of `conn` ends or fails. What it sends meanwhile, up to
/// [`EARLY_LIMIT`] bytes, is kept in `early`; after that it reads no more and never completes.
async fn client_left<R: AsyncRead + Unpin>(conn: &mut R, early: &mut Vec<u8>) {
    let mut chunk = [0_u8; 512];
    while early.len() < EARLY_LIMIT {
        match conn.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(n) => early.extend_from_slice(chunk.get(..n).unwrap_or_default()),
        }
    }
    std::future::pending::<()>().await;
}

/// A client's stream that notes when the client closed its side: a read that ends the stream.
struct ClientWatch<S> {
    /// Declared first, so it is dropped (the place freed) before `inner` closes the client's side.
    slot: Option<Slot>,
    inner: S,
    /// Bytes the client sent before the stream was handed over: read first.
    early: io::Cursor<Vec<u8>>,
    closed: Arc<AtomicBool>,
}

impl<S> ClientWatch<S> {
    fn new(inner: S, early: Vec<u8>) -> (Self, Arc<AtomicBool>) {
        let closed = Arc::new(AtomicBool::new(false));
        let watch = Self {
            slot: None,
            inner,
            early: io::Cursor::new(early),
            closed: Arc::clone(&closed),
        };
        (watch, closed)
    }

    fn holding(mut self, slot: Slot) -> Self {
        self.slot = Some(slot);
        self
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for ClientWatch<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let taken = io::Read::read(&mut self.early, buf.initialize_unfilled())?;
        if taken > 0 {
            buf.advance(taken);
            return Poll::Ready(Ok(()));
        }
        let before = buf.filled().len();
        let polled = Pin::new(&mut self.inner).poll_read(cx, buf);
        // Ready with nothing added to a buffer that had room is the end of the stream.
        if matches!(polled, Poll::Ready(Ok(())))
            && buf.filled().len() == before
            && buf.remaining() > 0
        {
            self.closed.store(true, Ordering::Release);
        }
        polled
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for ClientWatch<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests;
