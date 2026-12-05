// SPDX-License-Identifier: AGPL-3.0-or-later
use std::os::unix::fs::PermissionsExt as _;

use super::*;

#[tokio::test]
async fn the_socket_is_made_in_its_folder_mode_0600_and_replaces_an_old_one() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("run/puddle/ssh-agent.sock");
    let first = bind(&socket).unwrap();
    drop(first);
    // The old agent's socket file is still there; a new agent binds over it.
    let listener = bind(&socket).unwrap();
    let mode = std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let client = tokio::spawn({
        let socket = socket.clone();
        async move { UnixStream::connect(socket).await.is_ok() }
    });
    listener.accept().await.unwrap();
    assert!(client.await.unwrap());
}

#[tokio::test]
async fn a_session_user_that_never_appears_leaves_the_socket_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("ssh-agent.sock");
    let _listener = bind(&socket).unwrap();
    let config = SshAgentConfig {
        socket,
        user: "no-such-user-of-this-test".to_owned(),
        owner_wait: Duration::from_millis(10),
    };
    assert!(!own(&config).await);
}

/// This process's user name, from `/etc/passwd` and the owner of a file it just made.
fn this_user(dir: &Path) -> String {
    use std::os::unix::fs::MetadataExt as _;
    let uid = std::fs::metadata(dir).unwrap().uid().to_string();
    std::fs::read_to_string("/etc/passwd")
        .unwrap()
        .lines()
        .find_map(|l| {
            let mut f = l.split(':');
            let name = f.next()?;
            (f.nth(1)? == uid).then(|| name.to_owned())
        })
        .expect("this process's user is in /etc/passwd")
}

#[tokio::test]
async fn the_socket_goes_to_the_session_user_and_a_vanished_socket_stays_unowned() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("ssh-agent.sock");
    let _listener = bind(&socket).unwrap();
    let mut config = SshAgentConfig {
        socket: socket.clone(),
        user: this_user(dir.path()),
        owner_wait: Duration::from_millis(10),
    };
    assert!(own(&config).await);
    config.socket = dir.path().join("gone.sock");
    assert!(!own(&config).await);
}

fn unreachable_host() -> Arc<Upstream> {
    Arc::new(Upstream::new(&crate::Config {
        target: crate::config::Target::Unix("/nonexistent/puddle-route.sock".into()),
        ..crate::Config::default()
    }))
}

#[tokio::test]
async fn a_client_is_closed_when_the_host_cannot_be_reached() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("ssh-agent.sock");
    let config = SshAgentConfig {
        socket: socket.clone(),
        user: "no-such-user-of-this-test".to_owned(),
        owner_wait: Duration::from_millis(10),
    };
    let task = tokio::spawn(serve(config, unreachable_host()));
    puddle_test_kit::eventually("the agent socket", Duration::from_secs(5), || {
        socket.exists().then_some(())
    })
    .await;
    let mut client = UnixStream::connect(&socket).await.unwrap();
    let mut rest = Vec::new();
    let read = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::io::AsyncReadExt::read_to_end(&mut client, &mut rest),
    )
    .await
    .expect("the client is closed");
    assert!(read.is_err() || rest.is_empty(), "{read:?} {rest:?}");
    task.abort();
}

#[tokio::test]
async fn a_socket_that_cannot_be_made_ends_the_service_without_one() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a-file");
    std::fs::write(&file, b"").unwrap();
    let config = SshAgentConfig {
        socket: file.join("ssh-agent.sock"),
        user: "no-such-user-of-this-test".to_owned(),
        owner_wait: Duration::from_millis(10),
    };
    tokio::time::timeout(Duration::from_secs(5), serve(config, unreachable_host()))
        .await
        .expect("serve returns at once");
}

/// A stream to the host that breaks: its writes fail, or its reads do once the preamble went in.
struct Broken {
    fail_writes: bool,
}

impl AsyncRead for Broken {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
        _buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        std::task::Poll::Ready(Err(io::ErrorKind::ConnectionReset.into()))
    }
}

impl AsyncWrite for Broken {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<io::Result<usize>> {
        std::task::Poll::Ready(if self.fail_writes {
            Err(io::ErrorKind::BrokenPipe.into())
        } else {
            Ok(buf.len())
        })
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn a_host_session_that_breaks_before_or_after_the_first_write_closes_the_client() {
    for fail_writes in [true, false] {
        let (client, mut far) = UnixStream::pair().unwrap();
        relay_over(client, Broken { fail_writes }).await;
        let mut rest = Vec::new();
        let read = tokio::io::AsyncReadExt::read_to_end(&mut far, &mut rest).await;
        assert!(read.is_err() || rest.is_empty(), "{read:?} {rest:?}");
    }
}

#[tokio::test]
async fn a_failed_accept_does_not_end_the_service() {
    let (client, mut far) = UnixStream::pair().unwrap();
    let mut results = vec![
        Ok((client, ())),
        Err(io::Error::from_raw_os_error(24)),
        Err(io::Error::from_raw_os_error(24)),
    ];
    let task = tokio::spawn(accept_with(
        move || {
            let next = results.pop();
            async move {
                match next {
                    Some(result) => result,
                    None => std::future::pending().await,
                }
            }
        },
        Duration::from_millis(1),
        unreachable_host(),
    ));
    // The client arrives after two failures; the host is unreachable, so it is closed.
    let mut rest = Vec::new();
    let read = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::io::AsyncReadExt::read_to_end(&mut far, &mut rest),
    )
    .await
    .expect("the client after the failures is served and closed");
    assert!(read.is_err() || rest.is_empty(), "{read:?} {rest:?}");
    assert!(!task.is_finished());
    task.abort();
}

#[tokio::test]
async fn a_client_that_asks_and_hangs_up_gets_the_answer_and_the_host_sees_preamble_then_request() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let (client, mut far) = UnixStream::pair().unwrap();
    let (stream, mut host) = tokio::io::duplex(1024);
    let relay = tokio::spawn(relay_over(client, stream));
    far.write_all(b"ask").await.unwrap();
    far.shutdown().await.unwrap();
    let preamble = StreamKind::SshAgent.preamble();
    let mut seen = vec![0; preamble.len() + 3];
    host.read_exact(&mut seen).await.unwrap();
    assert_eq!(seen, [preamble, b"ask"].concat());
    host.write_all(b"answer").await.unwrap();
    host.shutdown().await.unwrap();
    let mut reply = Vec::new();
    far.read_to_end(&mut reply).await.unwrap();
    assert_eq!(reply, b"answer");
    relay.await.unwrap();
}
