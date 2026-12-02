// SPDX-License-Identifier: AGPL-3.0-or-later
//! The secret key a Microsoft editor server is given, and the mint path of a code server.

use super::*;

const MINT: &str = "/_puddle/mint-key";

pub(super) fn cookie_value(answer: &Answer, name: &str) -> Option<String> {
    answer.header("set-cookie").into_iter().find_map(|c| {
        c.split(';')
            .next()?
            .strip_prefix(&format!("{name}="))
            .map(str::to_owned)
    })
}

async fn mint(rig: &Rig, host: &str, cookie: Option<&str>) -> Answer {
    let cookie = cookie.map_or(String::new(), |c| format!("Cookie: {c}\r\n"));
    ask(
        &rig.front,
        &format!("POST {MINT} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nContent-Length: 0\r\n{cookie}\r\n"),
    )
    .await
}

#[tokio::test]
async fn microsofts_server_gets_the_secret_key_cookie_and_a_key_that_holds_across_requests() {
    let rig = rig();
    let a = Server::start("alpha").await;
    rig.running.start("a", Some(a.addr), Flavour::Microsoft);
    let h = host(&rig, "a");

    // A page load sets both cookies, and the server never sees the client half.
    let page = ask(&rig.front, &get(&rig, &h, "/head", "")).await;
    assert_eq!(
        cookie_value(&page, "vscode-secret-key-path").as_deref(),
        Some(MINT)
    );
    let half = cookie_value(&page, "puddle-secret-half").expect("no client half cookie");
    assert!(
        page.header("set-cookie")
            .iter()
            .any(|c| c.contains("HttpOnly"))
    );
    let with_cookie = ask(
        &rig.front,
        &get(
            &rig,
            &h,
            "/head",
            &format!("Cookie: puddle-secret-half={half}; a=b\r\n"),
        ),
    )
    .await;
    let seen = with_cookie.text();
    assert!(seen.contains("cookie: a=b"), "{seen}");
    assert!(
        !seen.contains("puddle-secret-half"),
        "the half reached the server: {seen}"
    );

    // The mint answers the same 32 bytes for the same client half, other bytes for another half.
    let cookie = format!("puddle-secret-half={half}");
    let first = mint(&rig, &h, Some(&cookie)).await;
    let second = mint(&rig, &h, Some(&cookie)).await;
    assert_eq!((first.status, first.body.len()), (200, 32));
    assert_eq!(first.body, second.body);
    assert_eq!(
        cookie_value(&first, "puddle-secret-half"),
        Some(half.clone())
    );
    let stranger = mint(&rig, &h, None).await;
    assert_ne!(stranger.body, first.body);
    assert!(cookie_value(&stranger, "puddle-secret-half").is_some());
    // The mint never reaches the server.
    assert_eq!(a.seen.connections.load(Ordering::SeqCst), 2);
    assert_eq!(first.header("x-frame-options"), vec!["SAMEORIGIN"]);

    // Not by GET.
    let by_get = ask(&rig.front, &get(&rig, &h, MINT, "")).await;
    assert_eq!(by_get.status, 405);
}

#[tokio::test]
async fn the_key_survives_a_new_front_and_differs_between_workspaces() {
    let first = rig();
    let a = Server::start("alpha").await;
    first.running.start("a", Some(a.addr), Flavour::Microsoft);
    first.running.start("b", Some(a.addr), Flavour::Microsoft);
    let client = "puddle-secret-half=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    let key_a = mint(&first, &host(&first, "a"), Some(client)).await.body;
    let key_b = mint(&first, &host(&first, "b"), Some(client)).await.body;
    assert_ne!(key_a, key_b);

    // A new front over the same folder (Puddle restarted).
    let running = Arc::new(Running::default());
    running.start("a", Some(a.addr), Flavour::Microsoft);
    let halves: Arc<dyn ServerHalves> = Arc::new(FileHalves::new(first.dir.path().join("front")));
    let front = Front::bind(None, &PuddleEndpoints::new(), running, halves.clone()).unwrap();
    let h = format!("a.localhost:{}", front.local_addr().port());
    let again = ask(
        &front,
        &format!("POST {MINT} HTTP/1.1\r\nHost: {h}\r\nConnection: close\r\nContent-Length: 0\r\nCookie: {client}\r\n\r\n"),
    )
    .await;
    assert_eq!(again.body, key_a);

    // Forgetting the workspace gives the name a new key.
    halves.forget(&WorkspaceId::new("a").unwrap()).unwrap();
    let after = ask(
        &front,
        &format!("POST {MINT} HTTP/1.1\r\nHost: {h}\r\nConnection: close\r\nContent-Length: 0\r\nCookie: {client}\r\n\r\n"),
    )
    .await;
    assert_ne!(after.body, key_a);
}

#[tokio::test]
async fn code_servers_mint_path_is_the_servers_own_and_sets_no_cookie() {
    let rig = rig();
    let a = Server::start("alpha").await;
    rig.running.start("a", Some(a.addr), Flavour::CodeServer);
    let h = host(&rig, "a");
    let answer = mint(&rig, &h, None).await;
    assert_eq!(answer.text(), "alpha");
    assert!(cookie_value(&answer, "puddle-secret-half").is_none());
}
