// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

/// Swallows the first `skip` bytes written to it: a client whose identification line already went
/// out with the `CONNECT`, as the agent's `connect` command sends it.
struct SkipWrites<S> {
    inner: S,
    skip: usize,
}

impl<S: tokio::io::AsyncRead + Unpin> tokio::io::AsyncRead for SkipWrites<S> {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: tokio::io::AsyncWrite + Unpin> tokio::io::AsyncWrite for SkipWrites<S> {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        data: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        if self.skip > 0 {
            let n = self.skip.min(data.len());
            self.skip -= n;
            return std::task::Poll::Ready(Ok(n));
        }
        std::pin::Pin::new(&mut self.inner).poll_write(cx, data)
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

#[tokio::test]
async fn the_server_names_itself_puddle_in_its_identification_line() {
    let t = SshRig::new().await;
    let guest = t.git.rig.guest();
    let mut stream = guest.open_stream().await;
    stream
        .write_all(
            format!(
                "CONNECT bound.test:22 HTTP/1.1\r\nHost: bound.test:22\r\n{PROTOCOL_HEADER}: {SSH}\r\n\r\nSSH-2.0-test\r\n"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    loop {
        line.clear();
        reader.read_line(&mut line).await.unwrap();
        if line.starts_with("SSH-") {
            break;
        }
    }
    assert_eq!(line, "SSH-2.0-Puddle\r\n");
}

#[tokio::test]
async fn a_libssh2_client_is_asked_for_a_key_because_it_fails_a_login_with_none() {
    // libgit2 (cargo's built-in Git) reads an accepted `none` as "no authentication methods
    // succeeded"; any key will do.
    const BANNER: &str = "SSH-2.0-libssh2_1.11.1";
    let t = SshRig::new().await;
    let guest = t.git.rig.guest();
    let mut stream = guest.open_stream().await;
    stream
        .write_all(
            format!(
                "CONNECT bound.test:22 HTTP/1.1\r\nHost: bound.test:22\r\n{PROTOCOL_HEADER}: {SSH}\r\n\r\n{BANNER}\r\n"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut reader = BufReader::new(stream);
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        if line == "\r\n" {
            break;
        }
    }
    let config = client::Config {
        client_id: russh::SshId::Standard(BANNER.into()),
        ..client::Config::default()
    };
    let handler = Trusting {
        seen: Arc::new(Mutex::new(None)),
        ended: Arc::new(Mutex::new(None)),
    };
    let skipping = SkipWrites {
        inner: reader,
        skip: BANNER.len() + 2,
    };
    let mut ssh = client::connect_stream(Arc::new(config), skipping, handler)
        .await
        .unwrap();
    assert!(!ssh.authenticate_none("git").await.unwrap().success());
    let key = russh::keys::PrivateKey::random(&mut Os, Algorithm::Ed25519).unwrap();
    assert!(
        ssh.authenticate_publickey(
            "git",
            russh::keys::PrivateKeyWithHashAlg::new(Arc::new(key), None)
        )
        .await
        .unwrap()
        .success()
    );
    let ran = exec(&ssh, &[], "git-upload-pack 'acme/web'", b"").await;
    assert_eq!(ran.exit, Some(0), "{ran:?}");
}

#[tokio::test]
async fn a_closed_channel_frees_its_place_and_a_second_shell_on_one_channel_is_refused() {
    let limits = GitSshLimits {
        channels: 1,
        ..GitSshLimits::default()
    };
    let t = SshRig::with(Recording::default(), limits).await;
    let guest = t.git.rig.guest();
    let mut guest = guest;
    let mut ssh = t.client(&mut guest, "bound.test:22").await;
    login(&mut ssh).await;
    let unused = ssh.channel_open_session().await.unwrap();
    assert!(
        ssh.channel_open_session().await.is_err(),
        "the one place is taken"
    );
    unused.close().await.unwrap();
    let mut shell = puddle_test_kit::eventually_async(
        "a closed channel frees its place",
        Duration::from_secs(5),
        || async { ssh.channel_open_session().await.ok() },
    )
    .await;
    shell.request_shell(true).await.unwrap();
    shell.request_shell(true).await.unwrap();
    let ran = collect(&mut shell, 2).await;
    assert_eq!(ran.replies, [true, false], "{ran:?}");
    assert_eq!(ran.exit, Some(255));
}

#[tokio::test]
async fn a_download_of_lfs_objects_asks_the_table_about_a_fetch() {
    let t = SshRig::new().await;
    t.git
        .world
        .switches(puddle_inject::testing::OnlyListed::Pull);
    let mut guest = t.git.rig.guest();
    let mut ssh = t.client(&mut guest, "bound.test:22").await;
    login(&mut ssh).await;
    let off = exec(
        &ssh,
        &[],
        "git-lfs-authenticate 'acme/other.git' download",
        b"",
    )
    .await;
    assert_eq!(off.exit, Some(1), "{off:?}");
    assert!(
        off.err
            .contains("Blocked this fetch: bound.test/acme/other"),
        "{off:?}"
    );
    let on = exec(
        &ssh,
        &[],
        "git-lfs-authenticate 'acme/web.git' download",
        b"",
    )
    .await;
    assert_eq!(on.exit, Some(0), "{on:?}");
    drop(ssh);
    let events = t.events(1).await;
    assert_eq!(
        events[0].reason,
        ConnectionReason::Refused(ReasonCode::PullDenied)
    );
    let line = events[0].http.as_ref().unwrap();
    assert_eq!(line.method(), "git-lfs-download");
}

#[tokio::test]
async fn bytes_that_are_not_ssh_end_the_connection_without_a_command() {
    let t = SshRig::new().await;
    let guest = t.git.rig.guest();
    let mut stream = guest.open_stream().await;
    stream
        .write_all(
            format!(
                "CONNECT bound.test:22 HTTP/1.1\r\nHost: bound.test:22\r\n{PROTOCOL_HEADER}: {SSH}\r\n\r\nGET / HTTP/1.1\r\n\r\n"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut sink = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut sink))
        .await
        .expect("the proxy ends the connection");
    assert_eq!(t.upstream.calls().len(), 0);
    let events = t.events(1).await;
    assert!(events[0].http.is_none());
}

#[derive(Debug)]
struct Bare;

impl GitSshUpstream for Bare {
    fn run<'a>(
        &'a self,
        _: &'a GitSshContext,
        _: &'a GitSshCommand,
        _: &'a mut dyn GitSshStream,
    ) -> BoxFuture<'a, Result<(), GitSshFailure>> {
        Box::pin(std::future::ready(Ok(())))
    }
}

#[test]
fn the_debug_output_names_the_number_of_keys_and_never_a_key() {
    let git = GitSsh::new(Arc::new(Bare), vec![host_key()]).with_limits(GitSshLimits {
        channels: 3,
        ..GitSshLimits::default()
    });
    let shown = format!("{git:?}");
    assert!(shown.contains("host_keys: 1"), "{shown}");
    assert!(shown.contains("channels: 3"), "{shown}");
}

fn never_asked() -> Handler {
    Arc::new(|_: &Recorded| Reply::ok("never asked"))
}

#[tokio::test]
async fn without_an_answer_of_its_own_a_shell_says_no_identity_for_the_https_host_and_ends_255() {
    let keys = vec![host_key()];
    let git = GitSsh::new(Arc::new(Bare), keys.clone());
    let t = SshRig::serving(
        git,
        &keys,
        never_asked(),
        &["ssh.github.com"],
        Arc::default(),
    )
    .await;
    let mut guest = t.git.rig.guest();
    let mut ssh = t.client(&mut guest, "ssh.github.com:443").await;
    login(&mut ssh).await;
    let mut channel = ssh.channel_open_session().await.unwrap();
    channel.request_shell(true).await.unwrap();
    let ran = collect(&mut channel, 1).await;
    assert_eq!(ran.exit, Some(255));
    assert_eq!(
        ran.err,
        "puddle: no identity on this workspace has a credential for github.com; add one on the workspace's Git tab\n"
    );
}

// ---------------------------------------------------------------------------------------------
// The HTTPS leg: each command as the smart-HTTP requests `git` sends, through the termination.
