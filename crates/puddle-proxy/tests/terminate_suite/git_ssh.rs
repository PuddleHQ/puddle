// SPDX-License-Identifier: AGPL-3.0-or-later
//! Git over SSH, the guest's side: a real SSH client (russh) through the agent's route, the real
//! proxy and the real Git injector, to a recording upstream. What the client may do, what the
//! table says about each repository, what the record says, and the limits.
#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "helpers outside #[test] functions fail the test by panicking"
)]
use crate::git_support::GitRig;
use crate::terminate_support::{Guest, Handler, Pki, Recorded, Reply, RigBuilder};

use std::borrow::Cow;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use puddle_agent_proto::ssh::{PROTOCOL_HEADER, SSH};
use puddle_proxy::{
    BoxFuture, GitSsh, GitSshAccount, GitSshAccounts, GitSshCommand, GitSshContext, GitSshFailure,
    GitSshGreeting, GitSshHostKey, GitSshHostKeys, GitSshHttps, GitSshLimits, GitSshStream,
    GitSshUpstream,
};
use puddle_types::{
    ConnectionDecision, ConnectionEvent, ConnectionReason, Host, ReasonCode, WorkspaceId,
};
use russh::ChannelMsg;
use russh::Preferred;
use russh::client::{self, Handle};
use russh::keys::PublicKeyOrCertificate;
use russh::keys::ssh_key::{Algorithm, EcdsaCurve, HashAlg, rand_core};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};

/// The operating system's random numbers, for the host key of a test.
struct Os;

impl rand_core::TryRng for Os {
    type Error = std::convert::Infallible;

    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        let mut bytes = [0; 4];
        getrandom::fill(&mut bytes).unwrap();
        Ok(u32::from_le_bytes(bytes))
    }

    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        let mut bytes = [0; 8];
        getrandom::fill(&mut bytes).unwrap();
        Ok(u64::from_le_bytes(bytes))
    }

    fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Self::Error> {
        getrandom::fill(dst).unwrap();
        Ok(())
    }
}

impl rand_core::TryCryptoRng for Os {}

fn host_key() -> GitSshHostKey {
    GitSshHostKey::random(&mut Os, Algorithm::Ed25519).unwrap()
}

/// An upstream that records what it was asked and plays a small Git host: it says which command
/// it got, then counts what the guest sends until the guest is done.
#[derive(Debug, Default)]
struct Recording {
    calls: Mutex<Vec<GitSshCommand>>,
    fail: Mutex<Option<String>>,
    greet: bool,
}

impl Recording {
    fn calls(&self) -> Vec<GitSshCommand> {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl GitSshUpstream for Recording {
    fn run<'a>(
        &'a self,
        _: &'a GitSshContext,
        command: &'a GitSshCommand,
        io: &'a mut dyn GitSshStream,
    ) -> BoxFuture<'a, Result<(), GitSshFailure>> {
        Box::pin(async move {
            self.calls
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(command.clone());
            let failure = self
                .fail
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            if let Some(message) = failure {
                return Err(GitSshFailure::new(message));
            }
            let hello = format!("HELLO {} {}\n", command.service.command(), command.path);
            io.write_all(hello.as_bytes()).await.unwrap();
            let mut received = Vec::new();
            io.read_to_end(&mut received).await.unwrap();
            io.write_all(format!("GOT {} bytes\n", received.len()).as_bytes())
                .await
                .unwrap();
            Ok(())
        })
    }

    fn greeting<'a>(
        &'a self,
        _: &'a GitSshContext,
        host: &'a Host,
    ) -> BoxFuture<'a, GitSshGreeting> {
        if self.greet {
            return Box::pin(std::future::ready(GitSshGreeting {
                message: format!("Hi octocat! You have authenticated to {host}.\n"),
                status: 1,
            }));
        }
        Box::pin(std::future::ready(GitSshGreeting {
            message: format!("puddle: no identity for {host}\n"),
            status: 255,
        }))
    }
}

/// A workspace with the Git rig of the HTTPS tests and Git over SSH on top of it.
struct SshRig {
    git: GitRig,
    upstream: Arc<Recording>,
    key: GitSshHostKey,
    /// How the server ended the last connection a client of this rig made (see `Trusting`).
    ended: Arc<Mutex<Option<bool>>>,
}

impl SshRig {
    async fn new() -> Self {
        Self::with(Recording::default(), GitSshLimits::default()).await
    }

    async fn with(upstream: Recording, limits: GitSshLimits) -> Self {
        Self::with_keys(upstream, limits, vec![host_key()]).await
    }

    /// The same with these host keys (at least one); `key` is the first.
    async fn with_keys(
        upstream: Recording,
        limits: GitSshLimits,
        keys: Vec<GitSshHostKey>,
    ) -> Self {
        let upstream = Arc::new(upstream);
        let git_ssh = GitSsh::new(upstream.clone(), keys.clone()).with_limits(limits);
        let host: Handler = Arc::new(|_: &Recorded| Reply::ok("never asked"));
        Self::serving(git_ssh, &keys, host, &[], upstream).await
    }

    /// A rig whose Git host answers with `host`, serving SSH with `git_ssh` and `keys`, where
    /// `allow` names more names the rules allow.
    async fn serving(
        git_ssh: GitSsh,
        keys: &[GitSshHostKey],
        host: Handler,
        allow: &[&'static str],
        upstream: Arc<Recording>,
    ) -> Self {
        Self::serving_ruled(
            git_ssh,
            keys,
            host,
            allow,
            upstream,
            puddle_proxy::RequestRules::default(),
        )
        .await
    }

    /// As [`Self::serving`], with rules on method and path for the workspace.
    async fn serving_ruled(
        git_ssh: GitSsh,
        keys: &[GitSshHostKey],
        host: Handler,
        allow: &[&'static str],
        upstream: Arc<Recording>,
        request_rules: puddle_proxy::RequestRules,
    ) -> Self {
        let key = keys.first().expect("at least one host key").clone();
        let world = GitRig::world();
        let pki = Pki::new();
        let server = crate::terminate_support::FakeServer::tls(
            pki.server_config(
                "bound.test,github.com,gitlab.com,elsewhere.test",
                crate::terminate_support::Flaw::None,
            ),
            host,
        )
        .await;
        let mut builder = RigBuilder::new(&pki)
            .name("bound.test", server.addr)
            .name("github.com", server.addr)
            .name("ssh.github.com", server.addr)
            .name("gitlab.com", server.addr)
            .name("ssh.dev.azure.com", server.addr)
            .name("elsewhere.test", server.addr)
            .injector(world.injector.clone())
            .request_rules(request_rules)
            .git_ssh(git_ssh);
        builder.allow.extend_from_slice(allow);
        let rig = builder.build();
        Self {
            git: GitRig {
                world,
                server,
                rig,
                stand_in: String::new(),
            },
            upstream,
            key,
            ended: Arc::default(),
        }
    }

    /// An SSH client to `authority` through a `CONNECT` the way the agent's `connect` makes it.
    async fn client(&self, guest: &mut Guest, authority: &str) -> Handle<Trusting> {
        self.try_client(guest, authority).await.unwrap()
    }

    async fn try_client(
        &self,
        guest: &mut Guest,
        authority: &str,
    ) -> Result<Handle<Trusting>, String> {
        let (handle, shown) = self
            .handshake(guest, authority, client::Config::default())
            .await?;
        assert_eq!(shown, self.key.public_key().to_openssh().unwrap());
        Ok(handle)
    }

    /// The handshake with `config`; the connection and the host key the server showed.
    async fn handshake(
        &self,
        guest: &mut Guest,
        authority: &str,
        config: client::Config,
    ) -> Result<(Handle<Trusting>, String), String> {
        self.handshake_as(guest, authority, config, true).await
    }

    /// As [`Self::handshake`]; `announced` says whether the `CONNECT` marks itself as SSH, as the
    /// agent's `connect` does (a captured client that waits for the server is not marked).
    async fn handshake_as(
        &self,
        guest: &mut Guest,
        authority: &str,
        config: client::Config,
        announced: bool,
    ) -> Result<(Handle<Trusting>, String), String> {
        let mut stream = guest.open_stream().await;
        let mark = if announced {
            format!("{PROTOCOL_HEADER}: {SSH}\r\n")
        } else {
            String::new()
        };
        stream
            .write_all(
                format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n{mark}\r\n")
                    .as_bytes(),
            )
            .await
            .unwrap();
        let mut reader = BufReader::new(stream);
        let mut status = String::new();
        reader.read_line(&mut status).await.unwrap();
        if !status.contains(" 200 ") {
            return Err(status);
        }
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            if line == "\r\n" || line.is_empty() {
                break;
            }
        }
        let seen = Arc::new(Mutex::new(None));
        let handler = Trusting {
            seen: Arc::clone(&seen),
            ended: Arc::clone(&self.ended),
        };
        let handle = client::connect_stream(Arc::new(config), reader, handler)
            .await
            .map_err(|e| e.to_string())?;
        let shown = seen
            .lock()
            .unwrap()
            .clone()
            .ok_or("the server showed no key")?;
        Ok((handle, shown))
    }

    async fn events(&self, count: usize) -> Vec<ConnectionEvent> {
        self.git.rig.events(count).await
    }
}

/// A client that takes the server's key (and checks it is the one Puddle serves).
struct Trusting {
    seen: Arc<Mutex<Option<String>>>,
    /// How the server ended the connection: `Some(true)` when its SSH disconnect message arrived,
    /// `Some(false)` when the stream was cut without one.
    ended: Arc<Mutex<Option<bool>>>,
}

#[expect(
    clippy::unused_async_trait_impl,
    reason = "the method of russh's `Handler` is async"
)]
impl client::Handler for Trusting {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        if let PublicKeyOrCertificate::PublicKey { key, .. } = key {
            *self.seen.lock().unwrap() = Some(key.to_openssh().unwrap());
        }
        Ok(true)
    }

    async fn disconnected(
        &mut self,
        reason: client::DisconnectReason<Self::Error>,
    ) -> Result<(), Self::Error> {
        *self.ended.lock().unwrap() = Some(matches!(
            reason,
            client::DisconnectReason::ReceivedDisconnect(_)
        ));
        Ok(())
    }
}

/// What a command printed and how it ended.
#[derive(Debug, Default)]
struct Ran {
    out: String,
    err: String,
    exit: Option<u32>,
    /// The replies to the requests sent before the command, in order (`true` = success).
    replies: Vec<bool>,
}

async fn exec(handle: &Handle<Trusting>, env: &[(&str, &str)], command: &str, stdin: &[u8]) -> Ran {
    let mut channel = handle.channel_open_session().await.unwrap();
    for (name, value) in env {
        channel.set_env(true, *name, *value).await.unwrap();
    }
    channel.exec(true, command).await.unwrap();
    if !stdin.is_empty() {
        channel.data(stdin).await.unwrap();
    }
    channel.eof().await.unwrap();
    collect(&mut channel, env.len() + 1).await
}

async fn collect(channel: &mut russh::Channel<client::Msg>, replies: usize) -> Ran {
    let mut ran = Ran::default();
    while let Ok(Some(message)) = tokio::time::timeout(Duration::from_secs(5), channel.wait()).await
    {
        match message {
            ChannelMsg::Data { data } => ran.out.push_str(&String::from_utf8_lossy(&data)),
            ChannelMsg::ExtendedData { data, ext: 1 } => {
                ran.err.push_str(&String::from_utf8_lossy(&data));
            }
            ChannelMsg::ExitStatus { exit_status } => ran.exit = Some(exit_status),
            ChannelMsg::Success if ran.replies.len() < replies => ran.replies.push(true),
            ChannelMsg::Failure if ran.replies.len() < replies => ran.replies.push(false),
            ChannelMsg::Close => break,
            _ => {}
        }
    }
    ran
}

async fn login(handle: &mut Handle<Trusting>) {
    assert!(handle.authenticate_none("git").await.unwrap().success());
}

// ---------------------------------------------------------------------------------------------
// The guest's side: login, commands, the table, the record.


/// Whether the next reply to a request on `channel` is a success.
async fn collect_one(channel: &mut russh::Channel<client::Msg>) -> bool {
    loop {
        let message = tokio::time::timeout(Duration::from_secs(5), channel.wait())
            .await
            .expect("an answer")
            .expect("the channel is open");
        match message {
            ChannelMsg::Success => return true,
            ChannelMsg::Failure => return false,
            _ => {}
        }
    }
}


/// Names one account for every workspace and host, and keeps who asked.
#[derive(Debug)]
struct Accounts {
    account: GitSshAccount,
    asked: Mutex<Vec<String>>,
}

impl GitSshAccounts for Accounts {
    fn account<'a>(
        &'a self,
        workspace: &'a WorkspaceId,
        host: &'a Host,
    ) -> BoxFuture<'a, GitSshAccount> {
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(format!("{workspace} {host}"));
        Box::pin(std::future::ready(self.account.clone()))
    }
}

/// A smart-HTTP Git host with one repository, `acme/web`: protocol v2 when asked for it, v0
/// otherwise, and a push answered with the size of what it got.
fn smart_host() -> Handler {
    Arc::new(|seen: &Recorded| {
        let path = seen.target.split('?').next().unwrap_or_default();
        let v2 = seen
            .header("git-protocol")
            .is_some_and(|p| p.contains("version=2"));
        match (seen.method.as_str(), path) {
            ("GET", "/acme/web.git/info/refs") if v2 => {
                Reply::ok("000eversion 2\n0013ls-refs=unborn\n0000")
            }
            ("GET", "/acme/web.git/info/refs") => {
                let service = seen.target.rsplit('=').next().unwrap_or_default();
                Reply::ok(&crate::git_support::advert(service))
            }
            ("POST", "/acme/web.git/git-upload-pack") => {
                Reply::ok(&format!("0032{SHA} refs/heads/main\n0000"))
            }
            ("POST", "/acme/web.git/git-receive-pack") => {
                Reply::ok(&format!("GOT {} bytes", seen.body.len()))
            }
            _ => Reply::status(404, "", "Repository not found"),
        }
    })
}

const SHA: &str = crate::git_support::SHA;

impl SshRig {
    /// A workspace whose Git over SSH goes out through the HTTPS leg to `host`, greeting as
    /// `account`, with `allow` allowed on top of `bound.test`.
    async fn https(
        host: Handler,
        account: GitSshAccount,
        allow: &[&'static str],
    ) -> (Self, Arc<Accounts>) {
        let accounts = Arc::new(Accounts {
            account,
            asked: Mutex::new(Vec::new()),
        });
        let keys = vec![host_key()];
        let upstream = GitSshHttps::new(accounts.clone());
        let git = GitSsh::new(Arc::new(upstream), keys.clone());
        (
            Self::serving(git, &keys, host, allow, Arc::default()).await,
            accounts,
        )
    }
}

mod sessions;
mod forwarding_and_hosts;
mod limits_and_clients;
mod https_leg;
mod hostile;
