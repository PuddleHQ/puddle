// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

#[tokio::test]
async fn a_listed_repository_is_read_and_written_and_the_record_says_who_with_what() {
    let t = SshRig::new().await;
    let mut guest = t.git.rig.guest();
    let mut ssh = t.client(&mut guest, "bound.test:22").await;
    login(&mut ssh).await;
    let fetch = exec(
        &ssh,
        &[("GIT_PROTOCOL", "version=2")],
        "git-upload-pack '/acme/web.git'",
        b"0014command=ls-refs\n",
    )
    .await;
    assert_eq!(fetch.exit, Some(0), "{fetch:?}");
    assert_eq!(
        fetch.out,
        "HELLO git-upload-pack /acme/web.git\nGOT 20 bytes\n"
    );
    assert_eq!(fetch.replies, [true, true]);
    let push = exec(&ssh, &[], "git-receive-pack 'acme/web'", b"pack").await;
    assert_eq!(push.exit, Some(0), "{push:?}");
    assert!(push.out.starts_with("HELLO git-receive-pack /acme/web.git"));
    let calls = t.upstream.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].host.to_string(), "bound.test");
    assert_eq!(calls[0].git_protocol.as_deref(), Some("version=2"));
    assert_eq!(calls[1].git_protocol, None);
    assert!(
        calls[0]
            .binding_id
            .as_deref()
            .is_some_and(|id| id.starts_with("identity:"))
    );
    drop(ssh);
    let events = t.events(1).await;
    let event = &events[0];
    assert_eq!(event.decision, ConnectionDecision::Allow);
    assert_eq!(event.port, 22);
    let line = event.http.as_ref().unwrap();
    assert_eq!(
        (line.method(), line.path()),
        ("git-upload-pack", "/acme/web")
    );
    assert_eq!(line.protocol(), puddle_types::ConnectionProtocol::Ssh);
    assert!(event.injected);
    assert_eq!(
        event.binding_id, calls[0].binding_id,
        "the record names the binding the upstream call used"
    );
    assert!(event.bytes_up > 0 && event.bytes_down > 0);
    assert_eq!(t.git.raised(), []);
}

#[tokio::test]
async fn a_push_to_a_repository_off_the_list_ends_before_anything_goes_upstream() {
    let t = SshRig::new().await;
    t.git
        .world
        .switches(puddle_inject::testing::OnlyListed::Push);
    let mut guest = t.git.rig.guest();
    let mut ssh = t.client(&mut guest, "bound.test:22").await;
    login(&mut ssh).await;
    let refused = exec(&ssh, &[], "git-receive-pack 'acme/other.git'", b"").await;
    assert_eq!(refused.exit, Some(1), "{refused:?}");
    assert!(
        refused.err.starts_with(
            "puddle: Blocked this push: bound.test/acme/other is not in this workspace's allowed repositories for push"
        ),
        "{refused:?}"
    );
    assert_eq!(refused.out, "");
    // A fetch of it is another switch and goes through.
    let fetched = exec(&ssh, &[], "git-upload-pack 'acme/other.git'", b"").await;
    assert_eq!(fetched.exit, Some(0), "{fetched:?}");
    assert_eq!(t.upstream.calls().len(), 1);
    assert_eq!(t.upstream.calls()[0].service.command(), "git-upload-pack");
    drop(ssh);
    let events = t.events(1).await;
    assert_eq!(events[0].decision, ConnectionDecision::Blocked);
    assert_eq!(
        events[0].reason,
        ConnectionReason::Refused(ReasonCode::PushDenied)
    );
    let line = events[0].http.as_ref().unwrap();
    assert_eq!(
        (line.method(), line.path()),
        ("git-receive-pack", "/acme/other")
    );
    assert!(
        t.git
            .raised()
            .iter()
            .any(|e| matches!(e, puddle_types::Event::GitAccessDenied { .. }))
    );
}

#[tokio::test]
async fn the_owner_in_the_path_chooses_the_identity_and_an_alias_changes_nothing() {
    let t = SshRig::new().await;
    let mut guest = t.git.rig.guest();
    let mut ssh = t.client(&mut guest, "bound.test:22").await;
    // The SSH user name is whatever the guest likes; the owner decides.
    assert!(
        ssh.authenticate_none("github-work")
            .await
            .unwrap()
            .success()
    );
    exec(&ssh, &[], "git-upload-pack 'acme/web'", b"").await;
    exec(&ssh, &[], "git-upload-pack 'someone/else'", b"").await;
    let calls = t.upstream.calls();
    assert_eq!(calls.len(), 2);
    assert_ne!(calls[0].binding_id, calls[1].binding_id);
}

#[tokio::test]
async fn any_login_method_is_accepted_and_none_of_it_is_kept() {
    let t = SshRig::new().await;
    let mut guest = t.git.rig.guest();
    let mut by_password = t.client(&mut guest, "bound.test:22").await;
    assert!(
        by_password
            .authenticate_password("git", "CANARY-PASSWORD")
            .await
            .unwrap()
            .success()
    );
    let mut by_key = t.client(&mut guest, "bound.test:22").await;
    let key = russh::keys::PrivateKey::random(&mut Os, Algorithm::Ed25519).unwrap();
    assert!(
        by_key
            .authenticate_publickey(
                "git",
                russh::keys::PrivateKeyWithHashAlg::new(Arc::new(key), None)
            )
            .await
            .unwrap()
            .success()
    );
    let ran = exec(&by_key, &[], "git-upload-pack 'acme/web'", b"").await;
    assert_eq!(ran.exit, Some(0));
    let mut by_prompt = t.client(&mut guest, "bound.test:22").await;
    assert!(matches!(
        by_prompt
            .authenticate_keyboard_interactive_start("git", None)
            .await
            .unwrap(),
        client::KeyboardInteractiveAuthResponse::Success
    ));
    drop((by_password, by_key, by_prompt));
    assert!(!format!("{:?}", t.events(3).await).contains("CANARY-PASSWORD"));
    assert!(!crate::terminate_support::captured_logs().contains("CANARY-PASSWORD"));
}

#[tokio::test]
async fn commands_outside_the_grammar_are_refused_and_nothing_goes_upstream() {
    let t = SshRig::new().await;
    let mut guest = t.git.rig.guest();
    let mut ssh = t.client(&mut guest, "bound.test:22").await;
    login(&mut ssh).await;
    for (command, code) in [
        (
            "git-upload-archive 'acme/web.git'",
            "ssh_command_unsupported",
        ),
        ("git upload-pack 'acme/web.git'", "ssh_command_unsupported"),
        ("; id", "ssh_command_unsupported"),
        ("sh -c id", "ssh_command_unsupported"),
        (
            "git-upload-pack 'acme/web.git' more",
            "ssh_command_unsupported",
        ),
        ("scp -t /tmp", "ssh_command_unsupported"),
        ("git-upload-pack '../etc'", "bad_git_path"),
        ("git-upload-pack 'acme/../web'", "bad_git_path"),
        ("git-upload-pack acme/web", "bad_git_path"),
        ("git-receive-pack 'acme/web;id'", "bad_git_path"),
    ] {
        let ran = exec(&ssh, &[], command, b"x").await;
        assert_eq!(ran.exit, Some(1), "{command}: {ran:?}");
        assert!(ran.err.starts_with("puddle: "), "{command}: {ran:?}");
        assert!(ran.err.contains(code), "{command}: {ran:?}");
        assert_eq!(ran.out, "", "{command}");
    }
    assert_eq!(t.upstream.calls().len(), 0);
    drop(ssh);
    let events = t.events(1).await;
    assert_eq!(
        events[0].reason,
        ConnectionReason::Refused(ReasonCode::SshCommandUnsupported)
    );
}

#[tokio::test]
async fn a_failure_of_the_upstream_is_one_line_and_exit_status_1() {
    let t = SshRig::new().await;
    *t.upstream.fail.lock().unwrap() = Some("the Git host did not answer".to_owned());
    let mut guest = t.git.rig.guest();
    let mut ssh = t.client(&mut guest, "bound.test:22").await;
    login(&mut ssh).await;
    let ran = exec(&ssh, &[], "git-upload-pack 'acme/web'", b"").await;
    assert_eq!(ran.exit, Some(1));
    assert_eq!(ran.err, "puddle: the Git host did not answer\n");
}

#[tokio::test]
async fn git_lfs_falls_back_to_https_with_no_token_in_the_answer() {
    let t = SshRig::new().await;
    let mut guest = t.git.rig.guest();
    let mut ssh = t.client(&mut guest, "bound.test:22").await;
    login(&mut ssh).await;
    let transfer = exec(&ssh, &[], "git-lfs-transfer 'acme/web.git' upload", b"").await;
    assert_eq!(
        (transfer.exit, transfer.out.as_str(), transfer.err.as_str()),
        (Some(127), "", "")
    );
    let auth = exec(&ssh, &[], "git-lfs-authenticate 'acme/web.git' upload", b"").await;
    assert_eq!(auth.exit, Some(0), "{auth:?}");
    assert_eq!(
        auth.out,
        "{\"href\":\"https://bound.test/acme/web.git/info/lfs\"}\n"
    );
    assert!(!auth.out.contains("token"));
    t.git
        .world
        .switches(puddle_inject::testing::OnlyListed::Push);
    let off = exec(
        &ssh,
        &[],
        "git-lfs-authenticate 'acme/other.git' upload",
        b"",
    )
    .await;
    assert_eq!(off.exit, Some(1));
    assert!(
        off.err.contains("Blocked this push: bound.test/acme/other"),
        "{off:?}"
    );
    assert_eq!(t.upstream.calls().len(), 0);
}

#[tokio::test]
async fn a_shell_without_a_terminal_gets_the_upstreams_greeting_and_exit_status() {
    let t = SshRig::with(
        Recording {
            greet: true,
            ..Recording::default()
        },
        GitSshLimits::default(),
    )
    .await;
    let mut guest = t.git.rig.guest();
    let mut ssh = t.client(&mut guest, "bound.test:22").await;
    login(&mut ssh).await;
    let mut channel = ssh.channel_open_session().await.unwrap();
    channel.request_shell(true).await.unwrap();
    let ran = collect(&mut channel, 1).await;
    assert_eq!(ran.exit, Some(1));
    assert_eq!(
        ran.err,
        "Hi octocat! You have authenticated to bound.test.\n"
    );
}

// ---------------------------------------------------------------------------------------------
// What a session may not do.

#[tokio::test]
async fn a_terminal_a_subsystem_agent_x11_a_second_command_and_other_variables_are_refused() {
    let t = SshRig::new().await;
    let mut guest = t.git.rig.guest();
    let mut ssh = t.client(&mut guest, "bound.test:22").await;
    login(&mut ssh).await;

    let mut pty = ssh.channel_open_session().await.unwrap();
    pty.request_pty(true, "xterm", 80, 24, 0, 0, &[])
        .await
        .unwrap();
    assert!(!collect_one(&mut pty).await);

    let mut sftp = ssh.channel_open_session().await.unwrap();
    sftp.request_subsystem(true, "sftp").await.unwrap();
    assert!(!collect_one(&mut sftp).await);

    let mut agent = ssh.channel_open_session().await.unwrap();
    agent.agent_forward(true).await.unwrap();
    assert!(!collect_one(&mut agent).await);

    let mut x11 = ssh.channel_open_session().await.unwrap();
    x11.request_x11(true, false, "MIT-MAGIC-COOKIE-1", "00", 0)
        .await
        .unwrap();
    assert!(!collect_one(&mut x11).await);

    let mut env = ssh.channel_open_session().await.unwrap();
    env.set_env(true, "LD_PRELOAD", "/tmp/x.so").await.unwrap();
    assert!(!collect_one(&mut env).await);
    env.set_env(true, "GIT_PROTOCOL", "version=9")
        .await
        .unwrap();
    assert!(!collect_one(&mut env).await);
    // A value that would do is not enough: only `GIT_PROTOCOL` is taken.
    env.set_env(true, "LD_PRELOAD", "version=2").await.unwrap();
    assert!(!collect_one(&mut env).await);
    env.set_env(true, "GIT_PROTOCOL", "version=2")
        .await
        .unwrap();
    assert!(collect_one(&mut env).await);

    let mut twice = ssh.channel_open_session().await.unwrap();
    twice
        .exec(true, "git-upload-pack 'acme/web'")
        .await
        .unwrap();
    twice
        .exec(true, "git-upload-pack 'acme/web'")
        .await
        .unwrap();
    // Once the command has started, `GIT_PROTOCOL` is too late.
    twice
        .set_env(true, "GIT_PROTOCOL", "version=2")
        .await
        .unwrap();
    twice.eof().await.unwrap();
    let ran = collect(&mut twice, 3).await;
    assert_eq!(ran.replies, [true, false, false], "{ran:?}");
    assert_eq!(ran.exit, Some(0));
    assert_eq!(t.upstream.calls().len(), 1);
}
