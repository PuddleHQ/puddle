// SPDX-License-Identifier: AGPL-3.0-or-later
//! The HTTPS leg of Git over SSH: Puddle reaches the Git host as the workspace's own `git` would
//! for the HTTPS remote.
//!
//! Each command opens one HTTPS connection to the repository's host through the workspace's own
//! TLS termination, in memory, as a client that trusts the workspace's CA. So everything an HTTPS
//! request gets, this one gets the same way: the rules, the repository table, the identity's
//! credential added by the injector, a refused credential's own message, the request rules, the
//! company-proxy route and the check of the host's certificate. The guest never sees a key or a
//! token, and nothing it receives could be replayed.

use std::future::Future;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use http_body_util::BodyExt as _;
use hyper::client::conn::http1::SendRequest;
use hyper_util::rt::TokioIo;
use puddle_types::{EgressRequest, Host};
use rustls::pki_types::{CertificateDer, ServerName};
use tokio::io::{AsyncRead, AsyncReadExt as _, BufReader};
use tokio::task::JoinHandle;

use super::bridge::{self, SmartHttp};
use super::{
    GitSshAccount, GitSshAccounts, GitSshCommand, GitSshContext, GitSshFailure, GitSshGreeting,
    GitSshStream, GitSshUpstream, keep_leg,
};
use crate::counted::Counted;
use crate::destination::BoxFuture;
use crate::proxy::{Seen, admit, refuse_not_running};
use crate::request_target::Target;
use crate::terminate::h1::{BoxError, READY_WAIT, UpBody};
use crate::terminate::{self, Outcome};

/// The in-memory connection's buffer each way.
const PIPE: usize = 262_144;

/// Most bytes of the termination's `CONNECT` answer read before giving up on it.
const MAX_ANSWER: usize = 1024;

/// How long a finished command waits for its connection's record (the address reached upstream)
/// before it ends without it: the connection closes as soon as the client side drops, so this
/// only bounds a termination that is stuck.
const OUTCOME_WAIT: Duration = Duration::from_secs(5);

/// Git over SSH through the hosts' HTTPS: the default [`GitSshUpstream`] of a [`crate::GitSsh`].
/// Each command becomes the smart-HTTP requests `git` sends for the HTTPS remote, through the
/// workspace's own TLS termination. `accounts` names the account `ssh -T` greets.
#[derive(Debug)]
pub struct GitSshHttps {
    accounts: Arc<dyn GitSshAccounts>,
}

impl GitSshHttps {
    /// The HTTPS leg, greeting `ssh -T` with the account `accounts` names.
    #[must_use]
    pub fn new(accounts: Arc<dyn GitSshAccounts>) -> Self {
        Self { accounts }
    }
}

impl GitSshUpstream for GitSshHttps {
    fn run<'a>(
        &'a self,
        cx: &'a GitSshContext,
        command: &'a GitSshCommand,
        io: &'a mut dyn GitSshStream,
    ) -> BoxFuture<'a, Result<(), GitSshFailure>> {
        Box::pin(async move {
            let mut leg = Leg {
                cx,
                host: command.host.clone(),
                open: None,
            };
            let result = bridge::carry(&mut leg, command, io).await;
            leg.close().await;
            result
        })
    }

    fn greeting<'a>(
        &'a self,
        cx: &'a GitSshContext,
        host: &'a Host,
    ) -> BoxFuture<'a, GitSshGreeting> {
        Box::pin(async move {
            let account = self.accounts.account(cx.workspace(), host).await;
            greeting(host, &account)
        })
    }
}

/// What `ssh -T` says for `account` on `host`: the host's own greeting where Puddle knows it
/// (GitHub, GitLab), the GitHub form for any other host.
pub(crate) fn greeting(host: &Host, account: &GitSshAccount) -> GitSshGreeting {
    let name = match account {
        GitSshAccount::NoIdentity => return super::no_identity(host),
        GitSshAccount::Named(name) if printable(name) => Some(name.as_str()),
        GitSshAccount::Named(_) | GitSshAccount::Unnamed => None,
    };
    let host_name = host.to_string();
    if host_name == "gitlab.com" {
        return GitSshGreeting {
            message: name.map_or_else(
                || "Welcome to GitLab!\n".to_owned(),
                |name| format!("Welcome to GitLab, @{name}!\n"),
            ),
            status: 0,
        };
    }
    let product = if host_name == "github.com" {
        "GitHub"
    } else {
        host_name.as_str()
    };
    let hi = name.map_or_else(|| "Hi!".to_owned(), |name| format!("Hi {name}!"));
    GitSshGreeting {
        message: format!(
            "{hi} You've successfully authenticated, but {product} does not provide shell access.\n"
        ),
        status: 1,
    }
}

/// An account name as Git hosts spell one, so nothing else reaches the guest's terminal.
fn printable(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// One command's way to the host: an HTTP/1.1 connection into the termination, opened at the
/// first request.
struct Leg<'a> {
    cx: &'a GitSshContext,
    host: Host,
    open: Option<Open>,
}

struct Open {
    send: SendRequest<UpBody>,
    done: JoinHandle<Outcome>,
}

impl Leg<'_> {
    async fn sender(&mut self) -> Result<&mut SendRequest<UpBody>, GitSshFailure> {
        if self.open.is_none() {
            self.open = Some(self.connect().await?);
        }
        let open = self.open.as_mut().ok_or_else(closed)?;
        // A connection that does not settle is as good as closed.
        tokio::time::timeout(READY_WAIT, open.send.ready())
            .await
            .map_err(|_| closed())?
            .map_err(|_| closed())?;
        Ok(&mut open.send)
    }

    async fn connect(&self) -> Result<Open, GitSshFailure> {
        let handler = &self.cx.handler;
        let proxy = &handler.proxy;
        let https = EgressRequest::new(handler.workspace.clone(), self.host.clone(), 443);
        if matches!(proxy.seen(&https.workspace), Seen::NotRunning) {
            let (refusal, event) = refuse_not_running(&https);
            self.cx.leg_refused(event);
            return Err(GitSshFailure::new(refusal.message));
        }
        let (admitted, event) = admit(proxy, &https).await;
        let admitted = admitted.map_err(|refusal| {
            self.cx.leg_refused(event);
            GitSshFailure::new(refusal.message)
        })?;
        let (termination, mode, tls) = proxy
            .terminating(&https, false)
            .or_else(|| {
                // A built-in Git host with no identity on it is not in the workspace's decrypt
                // set, but a public repository there clones with no credential, as it does
                // over HTTPS.
                super::is_built_in_https(&self.host)
                    .then(|| proxy.terminating_ssh_leg(&https))
                    .flatten()
            })
            .ok_or_else(|| {
            GitSshFailure::new(format!(
                "Puddle does not decrypt {} for this workspace, so it cannot carry Git over SSH there",
                self.host
            ))
        })?;
        let root = termination.ca().certificate().der().clone();
        let context = Arc::new(terminate::Context {
            proxy: Arc::clone(proxy),
            termination,
            mode,
            tls: tls.clone(),
            workspace: handler.workspace.clone(),
            target: Target {
                host: self.host.clone(),
                port: 443,
            },
            admitted,
            connections: Arc::clone(&handler.streams),
            streams: Arc::clone(&handler.h2_streams),
        });
        let (mut client, server) = tokio::io::duplex(PIPE);
        let (server, _) = Counted::new(server);
        let done = record_when_done(self.cx.leg_log(), async move {
            let outcome = terminate::SharedOutcome::default();
            terminate::run(context, BufReader::new(server).into(), &outcome).await;
            outcome.take()
        });
        connected(&mut client).await?;
        let tls = tls_connector(root, &self.host)?
            .connect(server_name(&self.host)?, client)
            .await
            .map_err(|err| failed("connection to", &self.host, &err))?;
        let (send, connection) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
            .await
            .map_err(|err| failed("connection to", &self.host, &err))?;
        tokio::spawn(connection);
        Ok(Open { send, done })
    }

    /// Ends the connection. Its outcome reaches the connection's record from the leg's own task,
    /// so a command that is dropped before this runs loses nothing; this only gives the record a
    /// moment to hold the outcome before the command reports.
    async fn close(self) {
        let Some(open) = self.open else {
            return;
        };
        drop(open.send);
        // The wait only orders the record before the report: a timeout or a failed task changes nothing, the leg's own task keeps the outcome.
        let _ = tokio::time::timeout(OUTCOME_WAIT, open.done).await;
    }
}

/// Runs `run` (a leg's termination) on its own task and keeps its outcome in `legs` when it ends.
/// The task holds the log, not the command, so the record has the leg however the command ends.
fn record_when_done(
    legs: Arc<Mutex<Vec<Outcome>>>,
    run: impl Future<Output = Outcome> + Send + 'static,
) -> JoinHandle<Outcome> {
    tokio::spawn(async move {
        let outcome = run.await;
        keep_leg(
            &mut legs.lock().unwrap_or_else(PoisonError::into_inner),
            outcome.clone(),
        );
        outcome
    })
}

impl SmartHttp for Leg<'_> {
    fn body_idle(&self) -> Duration {
        self.cx.handler.proxy.config.body_idle_timeout
    }

    fn send(
        &mut self,
        request: http::Request<UpBody>,
    ) -> BoxFuture<'_, Result<http::Response<UpBody>, GitSshFailure>> {
        Box::pin(async move {
            let host = self.host.clone();
            let answer = self
                .sender()
                .await?
                .send_request(request)
                .await
                .map_err(|err| failed("request to", &host, &err))?;
            Ok(answer.map(|body| body.map_err(BoxError::from).boxed_unsync()))
        })
    }
}

/// `the <what> <host> failed: <err>`.
fn failed(what: &str, host: &Host, err: &dyn std::fmt::Display) -> GitSshFailure {
    GitSshFailure::new(format!("the {what} {host} failed: {err}"))
}

fn closed() -> GitSshFailure {
    GitSshFailure::new("the connection to the Git host closed")
}

/// Reads the termination's answer to the in-memory `CONNECT`, which is always a `200`.
async fn connected<R: AsyncRead + Unpin>(client: &mut R) -> Result<(), GitSshFailure> {
    let mut head = Vec::new();
    let mut byte = [0_u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() >= MAX_ANSWER || client.read(&mut byte).await.unwrap_or(0) == 0 {
            return Err(closed());
        }
        head.extend_from_slice(&byte);
    }
    Ok(())
}

fn server_name(host: &Host) -> Result<ServerName<'static>, GitSshFailure> {
    ServerName::try_from(host.to_string())
        .map_err(|_| GitSshFailure::new(format!("{host} is not a name TLS can check")))
}

/// A TLS client that trusts only `root`, the workspace's CA, and speaks HTTP/1.1.
#[expect(
    deprecated,
    reason = "ring-only tree; rustls 0.23.48 deprecates the ring provider"
)]
fn tls_connector(
    root: CertificateDer<'static>,
    host: &Host,
) -> Result<tokio_rustls::TlsConnector, GitSshFailure> {
    static PROVIDER: OnceLock<Arc<rustls::crypto::CryptoProvider>> = OnceLock::new();
    let provider =
        Arc::clone(PROVIDER.get_or_init(|| Arc::new(rustls::crypto::ring::default_provider())));
    let unusable = |err: rustls::Error| failed("TLS set-up for", host, &err);
    let mut roots = rustls::RootCertStore::empty();
    roots.add(root).map_err(unusable)?;
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(unusable)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![terminate::ALPN_HTTP11.to_vec()];
    Ok(tokio_rustls::TlsConnector::from(Arc::new(config)))
}

#[cfg(test)]
mod tests;
