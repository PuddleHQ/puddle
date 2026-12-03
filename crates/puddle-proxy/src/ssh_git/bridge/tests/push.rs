// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

#[tokio::test]
async fn a_push_is_one_post_of_the_commands_and_the_pack_to_the_end_of_input() {
    let mut host = Host2::answering([
        Reply::Ok(ADVERT_PUSH),
        Reply::Ok(b"0030\x01000eunpack ok\n0019ok refs/heads/main\n00000000"),
    ]);
    let commands = format!(
        "{}{}0000",
        pkt(&format!(
            "{OLD} {NEW} refs/heads/main\0report-status side-band-64k\n"
        )),
        pkt(&format!("{ZERO} {NEW} refs/heads/new\n")),
    );
    let pack = vec![b'P'; 200_000];
    let input = [commands.as_bytes(), &pack].concat();
    let (out, result) = session(&mut host, &command(GitService::Receive, None), &input).await;
    result.unwrap();
    assert!(out.starts_with("003f1111"), "{out}");
    assert!(out.ends_with("ok refs/heads/main\n00000000"), "{out}");
    assert_eq!(host.seen[1].body, input, "the whole input, in order");
    assert_eq!(
        host.targets(),
        [
            "GET /acme/web.git/info/refs?service=git-receive-pack",
            "POST /acme/web.git/git-receive-pack"
        ]
    );
    assert_eq!(
        host.seen[1].header("content-type"),
        Some("application/x-git-receive-pack-request")
    );
}

#[tokio::test]
async fn a_push_that_only_deletes_goes_up_without_waiting_for_the_end_of_input() {
    let mut host = Host2::answering([Reply::Ok(ADVERT_PUSH), Reply::Ok(b"report")]);
    let commands = format!(
        "{}0000",
        pkt(&format!("{OLD} {ZERO} refs/heads/gone\0report-status\n"))
    );
    let (mut guest, mut ours) = tokio::io::duplex(1 << 16);
    guest.write_all(commands.as_bytes()).await.unwrap();
    // The guest keeps its side open for the report; a bridge that waited for its end would never
    // return, and the bound fails the test instead.
    let result = tokio::time::timeout(
        Duration::from_secs(30),
        carry(&mut host, &command(GitService::Receive, None), &mut ours),
    )
    .await
    .expect("the bridge waited for an end of input that never comes");
    result.unwrap();
    assert_eq!(host.bodies()[1], commands);
}

#[tokio::test]
async fn push_options_are_read_as_a_section_of_their_own() {
    let mut host = Host2::answering([Reply::Ok(ADVERT_PUSH), Reply::Ok(b"report")]);
    let input = format!(
        "{}0000{}0000",
        pkt(&format!(
            "{OLD} {ZERO} refs/heads/gone\0report-status push-options\n"
        )),
        pkt("ci.skip\n"),
    );
    let (mut guest, mut ours) = tokio::io::duplex(1 << 16);
    guest.write_all(input.as_bytes()).await.unwrap();
    let result = tokio::time::timeout(
        Duration::from_secs(30),
        carry(&mut host, &command(GitService::Receive, None), &mut ours),
    )
    .await
    .expect("the bridge waited for an end of input that never comes");
    result.unwrap();
    assert_eq!(host.bodies()[1], input);
}

#[tokio::test]
async fn a_push_with_nothing_to_update_asks_nothing() {
    for input in [
        String::new(),
        "0000".to_owned(),
        pkt(&format!("{OLD} {NEW} refs/heads/main\0report-status\n")),
        format!(
            "{}0000",
            pkt(&format!("{OLD} {ZERO} refs/heads/gone\0push-options\n"))
        ),
    ] {
        let mut host = Host2::answering([Reply::Ok(ADVERT_PUSH)]);
        let (_, result) = session(
            &mut host,
            &command(GitService::Receive, None),
            input.as_bytes(),
        )
        .await;
        result.unwrap();
        assert_eq!(host.seen.len(), 1, "{input:?}");
    }
}

#[tokio::test]
async fn a_push_command_git_does_not_write_is_refused_and_nothing_goes_up() {
    for (line, said) in [
        (format!("{OLD} {NEW}\n"), "not Git's protocol"),
        (
            format!("{OLD} {NEW} refs/heads/a extra\n"),
            "not Git's protocol",
        ),
        (format!("{OLD} {NEW} \n"), "not Git's protocol"),
        (format!("{OLD} 22 refs/heads/a\n"), "not Git's protocol"),
        (
            format!("{} {NEW} refs/heads/a\n", "A".repeat(40)),
            "not Git's protocol",
        ),
        ("push-cert\0report-status\n".to_owned(), "signed push"),
    ] {
        let mut host = Host2::answering([Reply::Ok(ADVERT_PUSH)]);
        let input = format!("{}0000", pkt(&line));
        let (_, result) = session(
            &mut host,
            &command(GitService::Receive, None),
            input.as_bytes(),
        )
        .await;
        let failure = result.unwrap_err();
        assert!(failure.message.contains(said), "{line:?}: {failure:?}");
        assert_eq!(host.seen.len(), 1, "{line:?}");
    }
    let mut host = Host2::answering([Reply::Ok(ADVERT_PUSH)]);
    let (_, result) = session(&mut host, &command(GitService::Receive, None), b"0001").await;
    assert!(result.unwrap_err().message.contains("not Git's protocol"));
}

#[test]
fn a_command_line_says_how_many_refs_whether_a_pack_follows_and_whether_options_do() {
    let mut commands = Commands::default();
    commands
        .read(format!("shallow {OLD}\n").as_bytes())
        .unwrap();
    assert_eq!(commands, Commands::default());
    commands
        .read(format!("{OLD} {ZERO} refs/heads/a\0report-status\n").as_bytes())
        .unwrap();
    assert_eq!(
        commands,
        Commands {
            count: 1,
            pack: false,
            options: false
        }
    );
    let sha256_new = "3".repeat(64);
    commands
        .read(format!("{} {sha256_new} refs/heads/b", "0".repeat(64)).as_bytes())
        .unwrap();
    assert_eq!(
        commands,
        Commands {
            count: 2,
            pack: true,
            options: false
        }
    );
    let mut options = Commands::default();
    options
        .read(format!("{OLD} {ZERO} refs/heads/a\0push-options atomic\n").as_bytes())
        .unwrap();
    assert!(options.options && !options.pack);
    let mut plain = Commands::default();
    plain
        .read(format!("{OLD} {ZERO} refs/heads/push-options\n").as_bytes())
        .unwrap();
    assert!(
        !plain.options,
        "a ref named push-options is not the capability"
    );
}

#[test]
fn an_object_id_is_forty_or_sixty_four_lower_case_hex_digits() {
    assert!(is_id(OLD.as_bytes()));
    assert!(is_id("a".repeat(64).as_bytes()));
    assert!(is_id(b"0123456789abcdef0123456789abcdef01234567"));
    for bad in [
        "1".repeat(39),
        "1".repeat(41),
        "1".repeat(63),
        "A".repeat(40),
        "g".repeat(40),
        String::new(),
    ] {
        assert!(!is_id(bad.as_bytes()), "{bad}");
    }
}
