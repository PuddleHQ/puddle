// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

#[tokio::test]
async fn forwarding_in_either_direction_is_refused_with_a_reason() {
    let t = SshRig::new().await;
    let mut guest = t.git.rig.guest();
    let mut ssh = t.client(&mut guest, "bound.test:22").await;
    login(&mut ssh).await;
    let direct = ssh
        .channel_open_direct_tcpip("127.0.0.1", 9, "127.0.0.1", 1234)
        .await;
    let err = direct.expect_err("a forward is refused").to_string();
    assert!(err.contains("AdministrativelyProhibited"), "{err}");
    assert!(ssh.tcpip_forward("127.0.0.1", 2222).await.is_err());
    assert!(
        ssh.channel_open_direct_streamlocal("/var/run/docker.sock")
            .await
            .is_err()
    );
    assert!(ssh.channel_open_x11("127.0.0.1", 6000).await.is_err());
    assert!(ssh.streamlocal_forward("/tmp/guest.sock").await.is_err());
    let ran = exec(&ssh, &[], "git-upload-pack 'acme/web'", b"").await;
    assert_eq!(ran.exit, Some(0), "the connection still works: {ran:?}");
    assert_eq!(t.upstream.calls().len(), 1);
    drop(ssh);
    let events = t.events(1).await;
    assert_eq!(
        events[0].reason,
        ConnectionReason::Refused(ReasonCode::SshChannelRefused)
    );
}

/// Every kind of forwarding and agent request is recorded as a refusal on its own connection,
/// so none of them passes unnoticed in the audit.
#[tokio::test]
async fn each_forwarding_request_is_recorded_as_a_channel_refusal() {
    let t = SshRig::new().await;
    for round in 0..6 {
        let mut guest = t.git.rig.guest();
        let mut ssh = t.client(&mut guest, "bound.test:22").await;
        login(&mut ssh).await;
        match round {
            0 => {
                let _ = ssh
                    .channel_open_direct_tcpip("127.0.0.1", 9, "127.0.0.1", 1234)
                    .await;
            }
            1 => {
                let _ = ssh.channel_open_direct_streamlocal("/var/run/x.sock").await;
            }
            2 => {
                let _ = ssh.channel_open_x11("127.0.0.1", 6000).await;
            }
            3 => {
                let _ = ssh.tcpip_forward("127.0.0.1", 2222).await;
            }
            4 => {
                let _ = ssh.streamlocal_forward("/tmp/guest.sock").await;
            }
            _ => {
                let mut channel = ssh.channel_open_session().await.unwrap();
                channel.agent_forward(true).await.unwrap();
                assert!(!collect_one(&mut channel).await);
            }
        }
        drop(ssh);
        let events = t.events(round + 1).await;
        assert_eq!(
            events[round].reason,
            ConnectionReason::Refused(ReasonCode::SshChannelRefused),
            "round {round}"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Which connections are served, and the limits.

#[tokio::test]
async fn ssh_to_a_name_that_is_not_a_git_host_is_not_served_but_spliced_to_the_real_host() {
    let t = SshRig::new().await;
    t.git
        .rig
        .policy
        .allow(&crate::terminate_support::host("elsewhere.test"));
    let mut guest = t.git.rig.guest();
    // The name goes to the rules, then upstream: Puddle's server never answers, so the server key
    // check of `try_client` is never reached and the client sees the real host's bytes.
    let refused = t.try_client(&mut guest, "elsewhere.test:22").await;
    assert!(refused.is_err_and(|e| !e.contains(" 403 ")));
    let events = t.events(1).await;
    assert_eq!(events[0].decision, ConnectionDecision::Allow);
    assert_eq!(t.upstream.calls().len(), 0, "no Git command was served");
}

#[tokio::test]
async fn a_git_host_the_rules_do_not_allow_is_not_served() {
    let t = SshRig::new().await;
    t.git
        .rig
        .policy
        .deny_host(&crate::terminate_support::host("bound.test"));
    let mut guest = t.git.rig.guest();
    assert!(t.try_client(&mut guest, "bound.test:22").await.is_err());
    assert_eq!(t.upstream.calls().len(), 0);
    let e = t.events(1).await;
    crate::terminate_support::assert_record(
        &e[0],
        ConnectionDecision::Deny,
        None,
        ConnectionReason::Rule,
    );
}

#[tokio::test]
async fn the_built_in_git_hosts_are_served_whether_or_not_an_identity_covers_them() {
    let t = SshRig::new().await;
    for name in [
        "github.com",
        "ssh.github.com",
        "gitlab.com",
        "ssh.dev.azure.com",
    ] {
        t.git
            .rig
            .policy
            .allow(&crate::terminate_support::host(name));
    }
    let mut guest = t.git.rig.guest();
    for (name, command, host, path) in [
        (
            "github.com:22",
            "git-upload-pack 'a/b.git'",
            "github.com",
            "/a/b.git",
        ),
        (
            "ssh.github.com:443",
            "git-upload-pack '/a/b'",
            "github.com",
            "/a/b.git",
        ),
        (
            "gitlab.com:22",
            "git-upload-pack 'g/s/p.git'",
            "gitlab.com",
            "/g/s/p.git",
        ),
        (
            "ssh.dev.azure.com:22",
            "git-upload-pack 'v3/org/My%20Proj/repo'",
            "dev.azure.com",
            "/org/My%20Proj/_git/repo",
        ),
    ] {
        let mut ssh = t.client(&mut guest, name).await;
        login(&mut ssh).await;
        let ran = exec(&ssh, &[], command, b"").await;
        assert_eq!(ran.exit, Some(0), "{name}: {ran:?}");
        let call = t.upstream.calls().pop().unwrap();
        assert_eq!(
            (call.host.to_string().as_str(), call.path.as_str()),
            (host, path)
        );
    }
}

#[tokio::test]
async fn a_guest_that_never_finishes_its_handshake_is_closed() {
    let limits = GitSshLimits {
        handshake: Duration::from_millis(300),
        ..GitSshLimits::default()
    };
    let t = SshRig::with(Recording::default(), limits).await;
    let guest = t.git.rig.guest();
    let mut stream = guest.open_stream().await;
    stream
        .write_all(
            format!(
                "CONNECT bound.test:22 HTTP/1.1\r\nHost: bound.test:22\r\n{PROTOCOL_HEADER}: {SSH}\r\n\r\n"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    // The 200 and Puddle's banner come, then the guest says nothing.
    let mut sink = Vec::new();
    // The close may come as a reset: what matters is that it comes.
    let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut sink))
        .await
        .expect("the proxy closes the connection");
    t.events(1).await;
}

#[tokio::test]
async fn a_connection_with_no_open_channel_is_closed_after_the_idle_limit() {
    let limits = GitSshLimits {
        idle: Duration::from_millis(300),
        ..GitSshLimits::default()
    };
    let t = SshRig::with(Recording::default(), limits).await;
    let mut guest = t.git.rig.guest();
    let mut ssh = t.client(&mut guest, "bound.test:22").await;
    login(&mut ssh).await;
    puddle_test_kit::eventually(
        "the idle connection is closed",
        Duration::from_secs(5),
        || ssh.is_closed(),
    )
    .await;
    t.events(1).await;
}

#[tokio::test]
async fn a_connection_whose_only_channel_never_runs_a_command_is_closed_after_the_idle_limit() {
    let limits = GitSshLimits {
        idle: Duration::from_millis(300),
        ..GitSshLimits::default()
    };
    let t = SshRig::with(Recording::default(), limits).await;
    let mut guest = t.git.rig.guest();
    let mut ssh = t.client(&mut guest, "bound.test:22").await;
    login(&mut ssh).await;
    let _channel = ssh.channel_open_session().await.unwrap();
    puddle_test_kit::eventually(
        "the connection with a bare channel is closed",
        Duration::from_secs(5),
        || ssh.is_closed(),
    )
    .await;
}

#[tokio::test]
async fn an_idle_close_cuts_the_stream_without_an_ssh_disconnect_message() {
    let limits = GitSshLimits {
        idle: Duration::from_millis(300),
        ..GitSshLimits::default()
    };
    let t = SshRig::with(Recording::default(), limits).await;
    let mut guest = t.git.rig.guest();
    let mut ssh = t.client(&mut guest, "bound.test:22").await;
    login(&mut ssh).await;
    puddle_test_kit::eventually(
        "the client learns how the connection ended",
        Duration::from_secs(5),
        || t.ended.lock().unwrap().is_some(),
    )
    .await;
    // The cut is the close; a disconnect message sent as well would arrive after it and never reach
    // the client.
    assert_eq!(*t.ended.lock().unwrap(), Some(false), "the stream was cut");
}

#[tokio::test]
async fn a_busy_connection_is_not_closed_by_the_idle_limit_and_channels_are_capped() {
    let limits = GitSshLimits {
        idle: Duration::from_millis(200),
        channels: 2,
        ..GitSshLimits::default()
    };
    let t = SshRig::with(Recording::default(), limits).await;
    let mut guest = t.git.rig.guest();
    let mut ssh = t.client(&mut guest, "bound.test:22").await;
    login(&mut ssh).await;
    // Two commands that wait for the guest's input keep two channels open.
    let mut first = ssh.channel_open_session().await.unwrap();
    first
        .exec(true, "git-upload-pack 'acme/web'")
        .await
        .unwrap();
    let second = ssh.channel_open_session().await.unwrap();
    second
        .exec(true, "git-upload-pack 'acme/web'")
        .await
        .unwrap();
    assert!(
        ssh.channel_open_session().await.is_err(),
        "a third channel is over the cap"
    );
    // Barrier: a second connection that logs in later and then idles is closed by the same 200 ms
    // limit. Once it is closed, this connection's own deadline (earlier, had it been idle) has passed.
    let mut other_guest = t.git.rig.guest();
    let mut other = t.client(&mut other_guest, "bound.test:22").await;
    login(&mut other).await;
    puddle_test_kit::eventually(
        "the idle connection is closed by the limit",
        Duration::from_secs(5),
        || other.is_closed(),
    )
    .await;
    assert!(!ssh.is_closed(), "busy, so not idle");
    first.eof().await.unwrap();
    let ran = collect(&mut first, 1).await;
    assert_eq!(ran.exit, Some(0), "{ran:?}");
    second.eof().await.unwrap();
}
