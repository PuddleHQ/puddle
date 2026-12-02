// SPDX-License-Identifier: AGPL-3.0-or-later
//! The guest's SSH agent socket: each client becomes one `ssh-agent` stream to the host, whose
//! filter answers it. Nothing here reads the protocol, so a client that talks to the stream
//! another way gets the same answers.
//!
//! The socket belongs to the session user, mode 0600. The user may not exist yet when the agent
//! starts (the boot hook makes it), so the owner is set as soon as the account can be read.

use std::future::Future;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use puddle_agent_proto::kind::StreamKind;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt as _};
use tokio::net::{UnixListener, UnixStream};

use crate::account::Account;
use crate::config::SshAgentConfig;
use crate::upstream::Upstream;

/// How often the session user is looked for.
const OWNER_POLL: Duration = Duration::from_millis(250);

/// How long the accept loop waits after a failed accept.
const ACCEPT_PAUSE: Duration = Duration::from_millis(100);

/// Binds the socket: an old one (from an earlier agent) is replaced, its folder made, its mode
/// 0600.
///
/// # Errors
///
/// When the folder can't be made or the socket can't be bound.
pub fn bind(socket: &Path) -> io::Result<UnixListener> {
    socket.parent().map(std::fs::create_dir_all).transpose()?;
    match std::fs::remove_file(socket) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let listener = UnixListener::bind(socket)?;
    std::fs::set_permissions(socket, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    Ok(listener)
}

/// Gives the socket to the session user once its account exists; `false` when it never did
/// within the wait or the owner could not be set (the socket then stays root's).
pub async fn own(config: &SshAgentConfig) -> bool {
    let deadline = tokio::time::Instant::now() + config.owner_wait;
    loop {
        match Account::read(&config.user) {
            Ok(account) => {
                return match account.own(&config.socket) {
                    Ok(()) => true,
                    Err(e) => {
                        tracing::warn!(socket = %config.socket.display(), user = %config.user, error = %e, "the ssh agent socket stays root's");
                        false
                    }
                };
            }
            Err(e) if tokio::time::Instant::now() >= deadline => {
                tracing::warn!(user = %config.user, error = %e, "no session user for the ssh agent socket; it stays root's");
                return false;
            }
            Err(_) => tokio::time::sleep(OWNER_POLL).await,
        }
    }
}

/// Serves the socket: binds it, sets its owner, then carries each client to the host.
pub async fn serve(config: SshAgentConfig, upstream: Arc<Upstream>) {
    let listener = match bind(&config.socket) {
        Ok(listener) => listener,
        Err(e) => {
            tracing::warn!(socket = %config.socket.display(), error = %e, "the ssh agent socket cannot be made; ssh in the workspace has no agent");
            return;
        }
    };
    tracing::info!(socket = %config.socket.display(), "ssh agent socket listening");
    tokio::spawn({
        let config = config.clone();
        async move { own(&config).await }
    });
    accept(listener, upstream).await;
}

/// Carries each client of `listener` to the host, for as long as the process runs. A failed accept
/// (a descriptor shortage, say) is logged and followed by a pause, never the end of the service.
pub async fn accept(listener: UnixListener, upstream: Arc<Upstream>) {
    accept_with(|| listener.accept(), ACCEPT_PAUSE, upstream).await;
}

/// [`accept`] over any source of clients: a separate step so a test can hand it one that fails.
async fn accept_with<F, Fut, A>(mut next: F, pause: Duration, upstream: Arc<Upstream>)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = io::Result<(UnixStream, A)>>,
{
    loop {
        match next().await {
            Ok((client, _)) => {
                tokio::spawn(relay(client, Arc::clone(&upstream)));
            }
            Err(e) => {
                tracing::warn!(error = %e, "the ssh agent socket failed to accept; trying again");
                tokio::time::sleep(pause).await;
            }
        }
    }
}

/// One client: an `ssh-agent` stream to the host, its bytes both ways until either side ends.
async fn relay(client: UnixStream, upstream: Arc<Upstream>) {
    let stream = match upstream.open().await {
        Ok(stream) => stream,
        Err(e) => {
            tracing::warn!(error = %e, "no stream to the host for an ssh agent client; closed");
            return;
        }
    };
    relay_over(client, stream).await;
}

/// [`relay`] once the stream to the host is open: a separate step so a test can hand it a
/// stream that fails where a host session breaks.
async fn relay_over<S>(mut client: UnixStream, mut stream: S)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    if stream
        .write_all(StreamKind::SshAgent.preamble())
        .await
        .is_err()
    {
        return;
    }
    if let Err(e) = tokio::io::copy_bidirectional(&mut client, &mut stream).await {
        tracing::debug!(error = %e, "an ssh agent client ended with an error");
    }
}

#[cfg(test)]
mod tests;
