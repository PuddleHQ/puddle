// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

#[tokio::test]
async fn the_https_leg_sends_a_v2_command_as_gits_requests_with_the_identitys_credential() {
    let (t, _) = SshRig::https(smart_host(), GitSshAccount::Unnamed, &[]).await;
    let mut guest = t.git.rig.guest();
    let mut ssh = t.client(&mut guest, "bound.test:22").await;
    login(&mut ssh).await;
    let ran = exec(
        &ssh,
        &[("GIT_PROTOCOL", "version=2")],
        "git-upload-pack 'acme/web.git'",
        b"0014command=ls-refs\n00000000",
    )
    .await;
    assert_eq!(ran.exit, Some(0), "{ran:?}");
    assert_eq!(
        ran.out,
        format!("000eversion 2\n0013ls-refs=unborn\n00000032{SHA} refs/heads/main\n0000")
    );
    let seen = t.git.server.recorded();
    let asked: Vec<String> = seen
        .iter()
        .map(|r| format!("{} {}", r.method, r.target))
        .collect();
    assert_eq!(
        asked,
        [
            "GET /acme/web.git/info/refs?service=git-upload-pack",
            "POST /acme/web.git/git-upload-pack"
        ]
    );
    for request in &seen {
        assert_eq!(
            request.headers_named("authorization"),
            [crate::git_support::token_basic(crate::git_support::WORK)]
        );
        assert_eq!(request.header("git-protocol"), Some("version=2"));
    }
    assert_eq!(seen[1].body, b"0014command=ls-refs\n0000");
    assert_eq!(
        t.git
            .server
            .accepted
            .load(std::sync::atomic::Ordering::SeqCst),
        1,
        "one connection carries a command's requests"
    );
    drop(ssh);
    let events = t.events(1).await;
    let event = &events[0];
    assert_eq!(event.port, 22);
    assert!(event.injected);
    assert_eq!(event.resolved_ip, Some(t.git.server.addr.ip()), "{event:?}");
    assert_eq!(event.http.as_ref().unwrap().method(), "git-upload-pack");
}

#[tokio::test]
async fn a_clone_of_a_public_repository_over_ssh_needs_no_identity() {
    let (t, _) = SshRig::https(smart_host(), GitSshAccount::NoIdentity, &["github.com"]).await;
    let mut guest = t.git.rig.guest();
    let mut ssh = t.client(&mut guest, "github.com:22").await;
    login(&mut ssh).await;
    let ran = exec(
        &ssh,
        &[("GIT_PROTOCOL", "version=2")],
        "git-upload-pack 'acme/web.git'",
        b"0014command=ls-refs\n00000000",
    )
    .await;
    assert_eq!(ran.exit, Some(0), "{ran:?}");
    assert_eq!(ran.err, "", "{ran:?}");
    let seen = t.git.server.recorded();
    assert_eq!(seen.len(), 2, "{seen:?}");
    for request in &seen {
        assert!(
            request.headers_named("authorization").is_empty(),
            "no credential goes out without an identity"
        );
    }
}

#[tokio::test]
async fn a_push_a_rule_on_method_and_path_refuses_inside_the_https_leg_is_recorded_as_refused() {
    let rules = puddle_proxy::RequestRules::new(vec![
        puddle_proxy::RequestRule::new(
            puddle_types::RequestRuleId::from_stored(7),
            "bound.test",
            puddle_types::Methods::parse(["POST"]).unwrap(),
            puddle_types::PathPattern::parse("/acme/web.git/git-receive-pack").unwrap(),
        )
        .unwrap(),
    ]);
    let keys = vec![host_key()];
    let accounts = Arc::new(Accounts {
        account: GitSshAccount::Unnamed,
        asked: Mutex::new(Vec::new()),
    });
    let upstream = GitSshHttps::new(accounts);
    let t = SshRig::serving_ruled(
        GitSsh::new(Arc::new(upstream), keys.clone()),
        &keys,
        smart_host(),
        &[],
        Arc::default(),
        rules,
    )
    .await;
    let mut guest = t.git.rig.guest();
    let mut ssh = t.client(&mut guest, "bound.test:22").await;
    login(&mut ssh).await;
    let update =
        format!("{SHA} 2222222222222222222222222222222222222222 refs/heads/main\0report-status\n");
    let input = format!("{:04x}{update}0000", update.len() + 4).into_bytes();
    let ran = exec(&ssh, &[], "git-receive-pack 'acme/web.git'", &input).await;
    assert_ne!(ran.exit, Some(0), "the rule refused the push: {ran:?}");
    assert!(
        t.git.server.recorded().iter().all(|r| r.method != "POST"),
        "the push never reached the host"
    );
    drop(ssh);
    let events = t.events(1).await;
    let event = &events[0];
    assert_eq!(event.decision, ConnectionDecision::Deny, "{event:?}");
    assert_eq!(event.reason, ConnectionReason::RequestRule, "{event:?}");
    assert_eq!(
        event.request_rule,
        Some(puddle_types::RequestRuleId::from_stored(7))
    );
    assert_eq!(event.http.as_ref().unwrap().method(), "git-receive-pack");
}

#[tokio::test]
async fn a_git_ssh_connection_cut_after_a_rule_refused_a_push_keeps_the_refusal() {
    let rules = puddle_proxy::RequestRules::new(vec![
        puddle_proxy::RequestRule::new(
            puddle_types::RequestRuleId::from_stored(7),
            "bound.test",
            puddle_types::Methods::parse(["POST"]).unwrap(),
            puddle_types::PathPattern::parse("/acme/web.git/git-receive-pack").unwrap(),
        )
        .unwrap(),
    ]);
    let keys = vec![host_key()];
    let accounts = Arc::new(Accounts {
        account: GitSshAccount::Unnamed,
        asked: Mutex::new(Vec::new()),
    });
    let upstream = GitSshHttps::new(accounts);
    let t = SshRig::serving_ruled(
        GitSsh::new(Arc::new(upstream), keys.clone()),
        &keys,
        smart_host(),
        &[],
        Arc::default(),
        rules,
    )
    .await;
    let mut guest = t.git.rig.guest();
    let mut ssh = t.client(&mut guest, "bound.test:22").await;
    login(&mut ssh).await;
    let update =
        format!("{SHA} 2222222222222222222222222222222222222222 refs/heads/main\0report-status\n");
    let input = format!("{:04x}{update}0000", update.len() + 4).into_bytes();
    let ran = exec(&ssh, &[], "git-receive-pack 'acme/web.git'", &input).await;
    assert_ne!(ran.exit, Some(0), "the rule refused the push: {ran:?}");

    // The session ends with the SSH connection still open.
    drop(guest);
    let events = t.git.rig.events_exactly(1).await;
    drop(ssh);
    let event = &events[0];
    assert_eq!(event.decision, ConnectionDecision::Deny, "{event:?}");
    assert_eq!(event.reason, ConnectionReason::RequestRule, "{event:?}");
    assert_eq!(
        event.request_rule,
        Some(puddle_types::RequestRuleId::from_stored(7))
    );
    assert_eq!(event.http.as_ref().unwrap().method(), "git-receive-pack");
}

#[tokio::test]
async fn the_https_leg_streams_a_push_and_returns_the_hosts_report() {
    let (t, _) = SshRig::https(smart_host(), GitSshAccount::Unnamed, &[]).await;
    let mut guest = t.git.rig.guest();
    let mut ssh = t.client(&mut guest, "bound.test:22").await;
    login(&mut ssh).await;
    let update =
        format!("{SHA} 2222222222222222222222222222222222222222 refs/heads/main\0report-status\n");
    let mut input = format!("{:04x}{update}0000", update.len() + 4).into_bytes();
    input.extend(std::iter::repeat_n(b'P', 300_000));
    let ran = exec(&ssh, &[], "git-receive-pack 'acme/web.git'", &input).await;
    assert_eq!(ran.exit, Some(0), "{ran:?}");
    assert!(
        ran.out.starts_with(&format!("0069{SHA} refs/heads/main\0")),
        "{ran:?}"
    );
    assert!(
        ran.out.ends_with(&format!("GOT {} bytes", input.len())),
        "{ran:?}"
    );
    let seen = t.git.server.recorded();
    assert_eq!(seen[1].body, input);
    assert_eq!(seen[1].header("transfer-encoding"), Some("chunked"));
}

#[tokio::test]
async fn a_push_written_in_pieces_with_a_pause_before_the_end_arrives_whole() {
    let (t, _) = SshRig::https(smart_host(), GitSshAccount::Unnamed, &[]).await;
    let mut guest = t.git.rig.guest();
    let mut ssh = t.client(&mut guest, "bound.test:22").await;
    login(&mut ssh).await;
    let update =
        format!("{SHA} 2222222222222222222222222222222222222222 refs/heads/main\0report-status\n");
    let mut input = format!("{:04x}{update}0000", update.len() + 4).into_bytes();
    input.extend(std::iter::repeat_n(b'P', 50_000));
    let (first, rest) = input.split_at(input.len() / 2);
    let mut channel = ssh.channel_open_session().await.unwrap();
    channel
        .exec(true, "git-receive-pack 'acme/web.git'")
        .await
        .unwrap();
    channel.data(first).await.unwrap();
    // A client that keeps its input open after a first piece: the command must wait for the end,
    // not treat the pause as one.
    tokio::time::sleep(Duration::from_millis(300)).await;
    channel.data(rest).await.unwrap();
    channel.eof().await.unwrap();
    let ran = collect(&mut channel, 1).await;
    assert_eq!(ran.exit, Some(0), "{ran:?}");
    assert!(
        ran.out.ends_with(&format!("GOT {} bytes", input.len())),
        "{ran:?}"
    );
    assert_eq!(t.git.server.recorded()[1].body, input);
}

#[tokio::test]
async fn a_host_that_answers_with_a_refusal_ends_the_command_with_its_status() {
    let (t, _) = SshRig::https(smart_host(), GitSshAccount::Unnamed, &[]).await;
    let mut guest = t.git.rig.guest();
    let mut ssh = t.client(&mut guest, "bound.test:22").await;
    login(&mut ssh).await;
    let ran = exec(&ssh, &[], "git-upload-pack 'acme/gone.git'", b"").await;
    assert_eq!(ran.exit, Some(1));
    assert_eq!(
        ran.err,
        "puddle: the Git host answered 404 Not Found for bound.test/acme/gone.git\n"
    );
}

#[tokio::test]
async fn the_https_leg_reaches_only_a_host_the_rules_allow() {
    let (t, _) = SshRig::https(smart_host(), GitSshAccount::Unnamed, &["ssh.github.com"]).await;
    let mut guest = t.git.rig.guest();
    // ssh.github.com is allowed, github.com (its HTTPS host) is not.
    let mut ssh = t.client(&mut guest, "ssh.github.com:443").await;
    login(&mut ssh).await;
    let ran = exec(&ssh, &[], "git-upload-pack 'acme/web.git'", b"").await;
    assert_eq!(ran.exit, Some(1));
    assert!(
        ran.err.starts_with("puddle: ") && ran.err.contains("github.com"),
        "{ran:?}"
    );
    assert!(t.git.server.recorded().is_empty());
    drop(ssh);
    // The rules refused the HTTPS host: the record says so, not the allow of the SSH name.
    let events = t.events(1).await;
    let record = events
        .iter()
        .find(|e| e.host.to_string() == "ssh.github.com")
        .expect("a record for the SSH name");
    assert_eq!(record.decision, ConnectionDecision::Pending, "{record:?}");
    assert!(record.pending_id.is_some(), "{record:?}");
}

#[tokio::test]
async fn ssh_t_through_the_https_leg_greets_the_account_puddle_would_use() {
    let (t, accounts) = SshRig::https(
        smart_host(),
        GitSshAccount::Named("octocat".to_owned()),
        &[],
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
        "Hi octocat! You've successfully authenticated, but bound.test does not provide shell access.\n"
    );
    assert_eq!(*accounts.asked.lock().unwrap(), ["box bound.test"]);
}

#[tokio::test]
async fn a_client_that_waits_for_the_server_on_port_22_gets_puddles_server() {
    let t = SshRig::new().await;
    let mut guest = t.git.rig.guest();
    // `ssh-keyscan` sends nothing before the server's identification, so nothing marks it as SSH.
    let (_, shown) = t
        .handshake_as(
            &mut guest,
            "bound.test:22",
            client::Config::default(),
            false,
        )
        .await
        .unwrap();
    assert_eq!(shown, t.key.public_key().to_openssh().unwrap());
    // On another port such a connection is not taken for SSH.
    assert!(
        t.handshake_as(
            &mut guest,
            "bound.test:2222",
            client::Config::default(),
            false
        )
        .await
        .is_err()
    );
}

// ---------------------------------------------------------------------------------------------
// The host keys of one start.

/// One start's keys for the whole test binary: the RSA key takes a moment to make.
fn start_keys() -> &'static GitSshHostKeys {
    static KEYS: OnceLock<GitSshHostKeys> = OnceLock::new();
    KEYS.get_or_init(|| GitSshHostKeys::generate().unwrap())
}

#[tokio::test]
async fn a_client_gets_the_key_of_the_type_it_asks_for_and_the_known_hosts_lines_list_it() {
    let keys = start_keys();
    let t = SshRig::with_keys(
        Recording::default(),
        GitSshLimits::default(),
        keys.keys().to_vec(),
    )
    .await;
    let hosts = [Host::parse_normalised("bound.test").unwrap()];
    let listed = keys.known_hosts(&hosts).unwrap();
    for (algorithm, kind) in [
        (Algorithm::Ed25519, "ssh-ed25519"),
        (
            Algorithm::Ecdsa {
                curve: EcdsaCurve::NistP256,
            },
            "ecdsa-sha2-nistp256",
        ),
        (
            Algorithm::Rsa {
                hash: Some(HashAlg::Sha512),
            },
            "ssh-rsa",
        ),
    ] {
        let config = client::Config {
            preferred: Preferred {
                key: Cow::Owned(vec![algorithm]),
                ..Preferred::default()
            },
            ..client::Config::default()
        };
        let mut guest = t.git.rig.guest();
        let (mut handle, shown) = t
            .handshake(&mut guest, "bound.test:22", config)
            .await
            .unwrap();
        login(&mut handle).await;
        assert!(shown.starts_with(kind), "{kind}: {shown}");
        // What the client saw is a line of the file the guest's `ssh` reads, in both spellings.
        let shown = shown.split(' ').take(2).collect::<Vec<_>>().join(" ");
        for pattern in ["bound.test", "[bound.test]:443"] {
            let line = format!("{pattern} {shown}");
            assert!(listed.lines().any(|l| l == line), "{line} not in {listed}");
        }
        let ran = exec(&handle, &[], "git-upload-pack '/acme/web.git'", b"").await;
        assert!(ran.out.starts_with("HELLO git-upload-pack"), "{ran:?}");
    }
}

#[tokio::test]
async fn a_workspace_with_keys_of_its_own_start_is_served_with_them_and_not_the_default_ones() {
    let keys = Arc::new(start_keys().clone());
    let decoy = host_key();
    let upstream = Arc::new(Recording::default());
    let git_ssh = GitSsh::new(upstream.clone(), vec![decoy.clone()]);
    let world = GitRig::world();
    let pki = Pki::new();
    let server = crate::terminate_support::FakeServer::tls(
        pki.server_config("bound.test", crate::terminate_support::Flaw::None),
        Arc::new(|_: &Recorded| Reply::ok("never asked")),
    )
    .await;
    let rig = RigBuilder::new(&pki)
        .name("bound.test", server.addr)
        .injector(world.injector.clone())
        .git_ssh(git_ssh)
        .git_ssh_keys(Arc::clone(&keys))
        .build();
    let t = SshRig {
        git: GitRig {
            world,
            server,
            rig,
            stand_in: String::new(),
        },
        upstream,
        key: keys.keys()[0].clone(),
        ended: Arc::default(),
    };
    let mut guest = t.git.rig.guest();
    let (mut handle, shown) = t
        .handshake(&mut guest, "bound.test:22", client::Config::default())
        .await
        .unwrap();
    login(&mut handle).await;
    assert_eq!(shown, keys.keys()[0].public_key().to_openssh().unwrap());
    assert_ne!(shown, decoy.public_key().to_openssh().unwrap());
}

#[tokio::test]
async fn a_push_whose_pack_comes_late_is_sent_whole_under_the_configured_pack_read_limit() {
    let (t, _) = SshRig::https(smart_host(), GitSshAccount::Unnamed, &[]).await;
    let mut guest = t.git.rig.guest();
    let mut ssh = t.client(&mut guest, "bound.test:22").await;
    login(&mut ssh).await;
    let update = format!("{SHA} 2222222222222222222222222222222222222222 refs/heads/main\n");
    let commands = format!("{:04x}{update}0000", update.len() + 4);
    let mut channel = ssh.channel_open_session().await.unwrap();
    channel
        .exec(true, "git-receive-pack 'acme/web.git'")
        .await
        .unwrap();
    channel.data(commands.as_bytes()).await.unwrap();
    // flake-ok: the guest is slow on purpose; a zero pack read limit would cut the push here.
    tokio::time::sleep(Duration::from_millis(150)).await;
    channel.data(&b"PACK"[..]).await.unwrap();
    channel.eof().await.unwrap();
    let ran = collect(&mut channel, 1).await;
    assert_eq!(ran.exit, Some(0), "{ran:?}");
    let seen = t.git.server.recorded();
    let push = seen.last().expect("a push reached the host");
    assert_eq!(push.body, format!("{commands}PACK").as_bytes());
}
