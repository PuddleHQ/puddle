// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

#[tokio::test]
async fn protocol_v2_is_one_post_per_command_and_a_lone_flush_ends_it() {
    let mut host = Host2::answering([
        Reply::Ok(b"000eversion 2\n0013ls-refs=unborn\n0000"),
        Reply::Ok(b"0032abcd refs/heads/main\n0000"),
        Reply::Ok(b"000dpackfile\n0000"),
    ]);
    let command = command(GitService::Upload, Some("version=2"));
    let input = b"0014command=ls-refs\n00010009peel\n00000012command=fetch\n0000";
    let (out, result) = session(&mut host, &command, &[&input[..], b"0000"].concat()).await;
    result.unwrap();
    assert_eq!(
        out,
        "000eversion 2\n0013ls-refs=unborn\n00000032abcd refs/heads/main\n0000000dpackfile\n0000"
    );
    assert_eq!(
        host.targets(),
        [
            "GET /acme/web.git/info/refs?service=git-upload-pack",
            "POST /acme/web.git/git-upload-pack",
            "POST /acme/web.git/git-upload-pack",
        ]
    );
    assert_eq!(
        host.bodies(),
        [
            "",
            "0014command=ls-refs\n00010009peel\n0000",
            "0012command=fetch\n0000"
        ]
    );
    let get = &host.seen[0];
    assert_eq!(get.header("host"), Some("bound.test"));
    assert_eq!(get.header("user-agent"), Some("git/puddle-ssh"));
    assert_eq!(get.header("git-protocol"), Some("version=2"));
    assert_eq!(get.header("content-type"), None);
    let post = &host.seen[1];
    assert_eq!(
        post.header("content-type"),
        Some("application/x-git-upload-pack-request")
    );
    assert_eq!(
        post.header("accept"),
        Some("application/x-git-upload-pack-result")
    );
    assert_eq!(post.header("git-protocol"), Some("version=2"));
}

#[tokio::test]
async fn protocol_v2_ends_with_the_input_even_inside_a_command() {
    let mut host = Host2::answering([Reply::Ok(b"000eversion 2\n0000")]);
    let command = command(GitService::Upload, Some("version=1:version=2"));
    let (out, result) = session(&mut host, &command, b"0014command=ls-refs\n").await;
    result.unwrap();
    assert_eq!(out, "000eversion 2\n0000");
    assert_eq!(host.seen.len(), 1);
}

#[tokio::test]
async fn protocol_v0_sends_the_wants_and_every_have_so_far_in_each_round() {
    let mut host = Host2::answering([
        Reply::Ok(ADVERT_V0),
        Reply::Ok(b"0008NAK\n"),
        Reply::Ok(b"0031ACK 2222222222222222222222222222222222222222\n"),
        Reply::Ok(b"0008NAK\nPACK"),
    ]);
    let command = command(GitService::Upload, None);
    let want = "0032want 1111111111111111111111111111111111111111\n";
    let have_a = "0032have aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n";
    let have_b = "0032have bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\n";
    let input = format!("{want}0000{have_a}0000{have_b}00000009done\n");
    let (out, result) = session(&mut host, &command, input.as_bytes()).await;
    result.unwrap();
    assert_eq!(
        out,
        format!(
            "{ADVERT_V0_SSH}0008NAK\n0031ACK 2222222222222222222222222222222222222222\n0008NAK\nPACK"
        )
    );
    assert_eq!(
        host.bodies()[1..],
        [
            format!("{want}0000{have_a}0000"),
            format!("{want}0000{have_a}{have_b}0000"),
            format!("{want}0000{have_a}{have_b}0009done\n"),
        ]
    );
    assert_eq!(
        host.seen[0].header("git-protocol"),
        None,
        "version 0 sends none"
    );
}

#[tokio::test]
async fn protocol_v0_clone_is_the_wants_and_done_and_a_bare_done_counts() {
    let mut host = Host2::answering([Reply::Ok(ADVERT_V0), Reply::Ok(b"0008NAK\nPACK")]);
    let command = command(GitService::Upload, Some("version=1"));
    let want = "0032want 1111111111111111111111111111111111111111\n";
    let (_, result) = session(
        &mut host,
        &command,
        format!("{want}00000008done").as_bytes(),
    )
    .await;
    result.unwrap();
    assert_eq!(host.bodies()[1], format!("{want}00000009done\n"));
    assert_eq!(host.seen[1].header("git-protocol"), Some("version=1"));
}

#[tokio::test]
async fn protocol_v0_with_nothing_wanted_or_a_client_that_gives_up_asks_nothing_more() {
    for input in [
        &b""[..],
        b"0000",
        b"0032want 1111111111111111111111111111111111111111\n",
        b"0032want 1111111111111111111111111111111111111111\n0000",
    ] {
        let mut host = Host2::answering([Reply::Ok(ADVERT_V0)]);
        let (out, result) = session(&mut host, &command(GitService::Upload, None), input).await;
        result.unwrap();
        assert_eq!(out, ADVERT_V0_SSH, "{input:?}");
        assert_eq!(host.seen.len(), 1, "{input:?}");
    }
}

#[tokio::test]
async fn a_shallow_fetch_on_protocol_v0_is_refused_before_anything_is_asked() {
    for line in [
        "000cdeepen 1\n",
        "0035shallow 1111111111111111111111111111111111111111\n",
    ] {
        let mut host = Host2::answering([Reply::Ok(ADVERT_V0)]);
        let input = format!("0032want 1111111111111111111111111111111111111111\n{line}0000");
        let (_, result) = session(
            &mut host,
            &command(GitService::Upload, None),
            input.as_bytes(),
        )
        .await;
        let failure = result.unwrap_err();
        assert!(
            failure
                .message
                .contains("shallow fetch over SSH needs Git protocol version 2"),
            "{failure:?}"
        );
        assert_eq!(host.seen.len(), 1);
    }
}

#[tokio::test]
async fn protocol_v0_refuses_a_line_git_does_not_send_in_the_want_block() {
    let mut host = Host2::answering([Reply::Ok(ADVERT_V0)]);
    let (_, result) = session(&mut host, &command(GitService::Upload, None), b"0001").await;
    assert!(result.unwrap_err().message.contains("not Git's protocol"));
    let mut host = Host2::answering([Reply::Ok(ADVERT_V0)]);
    let (_, result) = session(&mut host, &command(GitService::Upload, None), b"00zz").await;
    assert!(result.unwrap_err().message.contains("not Git's protocol"));
}
