// SPDX-License-Identifier: AGPL-3.0-or-later
//! Windows: named pipes with an owner-only DACL, a first-instance check and a pool of acceptors.

#[expect(
    unsafe_code,
    reason = "Win32 calls for the user's SID and the pipe's security descriptor"
)]
mod security;

use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY};
use windows_sys::Win32::Storage::FileSystem::{SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT};

use crate::name::random_name;
use crate::{CONNECT_BUSY_TIMEOUT, IpcError, PIPE_ACCEPTORS};

/// Every endpoint name starts with this.
const PIPE_PREFIX: &str = r"\\.\pipe\puddle-";

/// Per-instance buffer size hint, from a throughput proof of concept.
const PIPE_BUFFER: u32 = 4 * 1024 * 1024;

/// How long [`connect`] waits between tries on a busy pipe.
const BUSY_RETRY: std::time::Duration = std::time::Duration::from_millis(10);

#[derive(Debug, Clone)]
pub(crate) struct Root {
    /// The owner-only security descriptor, as SDDL.
    sddl: Arc<str>,
    /// The install's id, in every name this root makes by name; `None` for a root of random names.
    install: Option<Arc<str>>,
}

impl Root {
    pub(crate) fn new() -> Result<Self, IpcError> {
        let sid = puddle_fs::win::current_user_sid().map_err(|source| IpcError::Root {
            path: PathBuf::from("the current user's SID"),
            source,
        })?;
        Ok(Self {
            sddl: puddle_fs::win::owner_only_sddl(&sid, "GA", false).into(),
            install: None,
        })
    }

    pub(crate) fn stable(install_id: &str) -> Result<Self, IpcError> {
        Ok(Self {
            install: Some(install_id.into()),
            ..Self::new()?
        })
    }

    /// The pipe `puddle-<install id>-<name>`. The id is what another user cannot guess before
    /// Puddle serves the name; the first-instance flag catches a user who does.
    pub(crate) fn named_path(&self, name: &str) -> Result<PathBuf, IpcError> {
        let install = self.install.as_deref().ok_or(IpcError::NotStable)?;
        Ok(PathBuf::from(format!("{PIPE_PREFIX}{install}-{name}")))
    }

    #[expect(
        clippy::unused_self,
        reason = "same interface as the Unix root, whose names live in its directory"
    )]
    pub(crate) fn endpoint_path(&self) -> Result<PathBuf, IpcError> {
        Ok(PathBuf::from(format!(
            "{PIPE_PREFIX}{}",
            random_name::<16>()?
        )))
    }

    pub(crate) fn bind(&self, path: &Path) -> Result<Listener, IpcError> {
        if !path
            .to_str()
            .is_some_and(|p| p.starts_with(PIPE_PREFIX) && p.len() > PIPE_PREFIX.len())
        {
            return Err(IpcError::ForeignEndpoint {
                endpoint: path.to_path_buf(),
                root: PathBuf::from(PIPE_PREFIX),
            });
        }
        // The first instance proves the name is new; every later one is created while one
        // of ours still exists, so the name can't change hands in between.
        let first = self
            .create(path, true)
            .map_err(|source| bind_error(path, source))?;
        let mut idle = Vec::with_capacity(PIPE_ACCEPTORS);
        idle.push(first);
        for _ in 1..PIPE_ACCEPTORS {
            idle.push(self.create(path, false).map_err(|source| IpcError::Io {
                op: "create an instance of",
                endpoint: path.to_path_buf(),
                source,
            })?);
        }
        let (tx, rx) = mpsc::channel(PIPE_ACCEPTORS);
        let mut tasks = JoinSet::new();
        for server in idle {
            let root = self.clone();
            let next_path = path.to_path_buf();
            tasks.spawn(acceptor(
                Idle(Some(server)),
                move || root.create(&next_path, false),
                path.to_path_buf(),
                tx.clone(),
            ));
        }
        Ok(Listener { rx, tasks })
    }

    fn create(&self, path: &Path, first: bool) -> io::Result<NamedPipeServer> {
        let mut options = ServerOptions::new();
        options
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .in_buffer_size(PIPE_BUFFER)
            .out_buffer_size(PIPE_BUFFER);
        security::create_pipe(&options, path.as_os_str(), &self.sddl)
    }
}

/// `CreateNamedPipe` with `FILE_FLAG_FIRST_PIPE_INSTANCE` fails with access denied when the name
/// exists (or exists with a DACL that keeps us out), and with pipe-busy when it exists at its
/// instance limit. Either way somebody else has the name.
fn bind_error(path: &Path, source: io::Error) -> IpcError {
    match source.raw_os_error().and_then(|c| u32::try_from(c).ok()) {
        Some(ERROR_ACCESS_DENIED | ERROR_PIPE_BUSY) => IpcError::NameTaken {
            endpoint: path.to_path_buf(),
        },
        _ => IpcError::Io {
            op: "create",
            endpoint: path.to_path_buf(),
            source,
        },
    }
}

type Accepted = NamedPipeServer;

/// How long an acceptor waits before it retries a failed create of an instance.
const CREATE_RETRY: std::time::Duration = std::time::Duration::from_millis(100);

/// A pipe instance waiting for a client. Dropping a pipe server whose connect is pending only
/// cancels the connect: mio keeps the handle open, and the instance listening, until the I/O
/// driver dequeues the cancellation (mio issue 2003). Disconnecting first stops it listening at
/// once. Remove this workaround, and the disconnect, once the locked mio (1.2.4 when this was
/// written) is a release whose notes list the fix for that issue; `cargo update -p mio` shows the
/// newest one.
struct Idle(Option<NamedPipeServer>);

impl Idle {
    /// Waits for a client; `None` when the instance is already handed out (never, in `acceptor`).
    async fn connect(&mut self) -> Option<io::Result<()>> {
        match self.0.as_mut() {
            Some(server) => Some(server.connect().await),
            None => None,
        }
    }

    /// The instance a client connected to, which no longer needs the disconnect on drop.
    fn into_connected(mut self) -> Option<NamedPipeServer> {
        self.0.take()
    }
}

impl Drop for Idle {
    fn drop(&mut self) {
        if let Some(Err(err)) = self.0.as_ref().map(NamedPipeServer::disconnect) {
            tracing::debug!(%err, "pipe instance disconnect failed on close");
        }
    }
}

/// Waits for a client on `server`, hands it over, and arms the next instance; forever, until the
/// listener goes away. A client that connected is handed over even when the next instance can't
/// be created; the create is then retried, so the slot is never lost.
async fn acceptor(
    first: Idle,
    create: impl Fn() -> io::Result<NamedPipeServer>,
    path: PathBuf,
    tx: mpsc::Sender<Accepted>,
) {
    let mut server = first;
    loop {
        let Some(connected) = server.connect().await else {
            return;
        };
        // Create the next instance while the current one still holds the name.
        let next = create();
        let current = match next {
            Ok(next) => {
                let current = std::mem::replace(&mut server, Idle(Some(next)));
                match connected {
                    Ok(()) => match current.into_connected() {
                        Some(current) => current,
                        None => return,
                    },
                    // The client left before we saw it (e.g. ERROR_NO_DATA): drop that instance.
                    Err(err) => {
                        tracing::debug!(endpoint = %path.display(), %err, "pipe client vanished");
                        continue;
                    }
                }
            }
            Err(err) => {
                tracing::warn!(endpoint = %path.display(), %err, "pipe instance create failed; retrying");
                match connected {
                    Ok(()) => {
                        let Some(current) = server.into_connected() else {
                            return;
                        };
                        if tx.send(current).await.is_err() {
                            return;
                        }
                    }
                    Err(err) => {
                        tracing::debug!(endpoint = %path.display(), %err, "pipe client vanished");
                    }
                }
                match recreate(&create, &path, &tx).await {
                    Some(next) => {
                        server = next;
                        continue;
                    }
                    None => return,
                }
            }
        };
        if tx.send(current).await.is_err() {
            return;
        }
    }
}

/// Retries `create` until it works; `None` once the listener is gone.
async fn recreate(
    create: &impl Fn() -> io::Result<NamedPipeServer>,
    path: &Path,
    tx: &mpsc::Sender<Accepted>,
) -> Option<Idle> {
    loop {
        tokio::select! {
            () = tx.closed() => return None,
            () = tokio::time::sleep(CREATE_RETRY) => {}
        }
        match create() {
            Ok(next) => return Some(Idle(Some(next))),
            Err(err) => {
                tracing::warn!(endpoint = %path.display(), %err, "pipe instance create failed; retrying");
            }
        }
    }
}

#[derive(Debug)]
pub(crate) struct Listener {
    rx: mpsc::Receiver<Accepted>,
    /// Dropping the set aborts the acceptors, which stops every idle instance listening (see
    /// [`Idle`]) and closes it once the runtime gets to them; [`Listener::close`] waits for that.
    tasks: JoinSet<()>,
}

impl Listener {
    pub(crate) async fn close(mut self) {
        self.rx.close();
        self.tasks.shutdown().await;
        // Instances accepted but never handed out are connected, not listening; close them now.
        while self.rx.try_recv().is_ok() {}
    }

    pub(crate) async fn accept(&mut self, endpoint: &Path) -> Result<Stream, IpcError> {
        match self.rx.recv().await {
            Some(server) => Ok(Stream::Server(server)),
            None => Err(IpcError::Closed {
                endpoint: endpoint.to_path_buf(),
            }),
        }
    }
}

pub(crate) async fn connect(path: &Path) -> Result<Stream, IpcError> {
    connect_as(path, puddle_fs::win::current_user_sid).await
}

/// Connects, and refuses a pipe whose server process runs as a user other than the one `own_sid`
/// returns (a string SID): a second user can create a freed pipe name, and the client's access
/// list check does not look at who made the pipe.
///
/// `own_sid` runs only once the pipe is open. A caller the pipe's access list refuses (a
/// restricted token, which cannot even read its own process token) must get that refusal from
/// the open, not an unrelated error from looking up its own user first.
async fn connect_as(
    path: &Path,
    own_sid: impl Fn() -> io::Result<String>,
) -> Result<Stream, IpcError> {
    let deadline = tokio::time::Instant::now() + CONNECT_BUSY_TIMEOUT;
    let mut options = ClientOptions::new();
    // Identification only: the server learns who we are but can't act as us.
    options.security_qos_flags(SECURITY_IDENTIFICATION | SECURITY_SQOS_PRESENT);
    loop {
        match options.open(path) {
            Ok(client) => {
                let served_by =
                    puddle_fs::win::pipe_server_user_sid(&client).map_err(|source| {
                        IpcError::Io {
                            op: "check the owner of",
                            endpoint: path.to_path_buf(),
                            source,
                        }
                    })?;
                let own = own_sid().map_err(|source| IpcError::Io {
                    op: "read the user of",
                    endpoint: path.to_path_buf(),
                    source,
                })?;
                if served_by != own {
                    return Err(IpcError::WrongOwner {
                        endpoint: path.to_path_buf(),
                    });
                }
                return Ok(Stream::Client(client));
            }
            Err(err) if is_busy(&err) => {
                if tokio::time::Instant::now() >= deadline {
                    return Err(IpcError::Busy {
                        endpoint: path.to_path_buf(),
                    });
                }
                tokio::time::sleep(BUSY_RETRY).await;
            }
            Err(err) => return Err(crate::client_error(path, err)),
        }
    }
}

fn is_busy(err: &io::Error) -> bool {
    err.raw_os_error().and_then(|c| u32::try_from(c).ok()) == Some(ERROR_PIPE_BUSY)
}

/// A pipe connection: the server end from a [`Listener`], or the client end from [`connect`].
#[derive(Debug)]
pub(crate) enum Stream {
    Server(NamedPipeServer),
    Client(NamedPipeClient),
}

impl AsyncRead for Stream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Server(s) => Pin::new(s).poll_read(cx, buf),
            Self::Client(c) => Pin::new(c).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Stream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Server(s) => Pin::new(s).poll_write(cx, buf),
            Self::Client(c) => Pin::new(c).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Server(s) => Pin::new(s).poll_flush(cx),
            Self::Client(c) => Pin::new(c).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Server(s) => Pin::new(s).poll_shutdown(cx),
            Self::Client(c) => Pin::new(c).poll_shutdown(cx),
        }
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Server(s) => Pin::new(s).poll_write_vectored(cx, bufs),
            Self::Client(c) => Pin::new(c).poll_write_vectored(cx, bufs),
        }
    }

    fn is_write_vectored(&self) -> bool {
        match self {
            Self::Server(s) => s.is_write_vectored(),
            Self::Client(c) => c.is_write_vectored(),
        }
    }
}

#[cfg(test)]
mod tests;
