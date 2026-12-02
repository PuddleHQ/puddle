// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

const DEVICE_POLL: &str = "client_id=178c&device_code=d&grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code";

/// A proxy in front of GitHub's three host groups, with logins on.
struct GithubRig {
    github: FakeServer,
    git_and_api: FakeServer,
    copilot: FakeServer,
    rig: Rig,
    notices: Arc<Notices>,
    _registry: Arc<StandIns>,
}

async fn github_rig() -> GithubRig {
    let pki = Pki::new();
    // The server answers in the format the request's `Accept` asks for, as GitHub does, and says
    // the user has not approved yet for the first poll of each.
    let polls = Arc::new(Mutex::new(0_usize));
    let handler: Handler = {
        let polls = Arc::clone(&polls);
        Arc::new(move |request: &Recorded| {
            let wants_json = request.header("accept").is_some_and(|a| a.contains("json"));
            let mut n = polls.lock().unwrap();
            *n += 1;
            let pending = *n % 2 == 1;
            match (pending, wants_json) {
                (true, true) => json_reply(&json!({"error": "authorization_pending"})),
                (true, false) => form_reply("error=authorization_pending&interval=5"),
                (false, true) => json_reply(
                    &json!({"access_token": GH_TOKEN, "token_type": "bearer", "scope": "repo,gist"}),
                ),
                (false, false) => form_reply(&format!(
                    "access_token={GH_TOKEN}&scope=repo%2Cgist&token_type=bearer"
                )),
            }
        })
    };
    let github = server(&pki, "github.com", handler).await;
    let git_and_api = server(&pki, "api.github.com", Arc::new(|_| Reply::ok("ok"))).await;
    let copilot = server(
        &pki,
        "api.individual.githubcopilot.com",
        Arc::new(|_| Reply::ok("ok")),
    )
    .await;
    let registry = Arc::new(StandIns::new());
    let (logins, notices) = logins_on(&registry, &Arc::new(MemoryStore::new()), true);
    let hosts = vec![
        "github.com",
        "api.github.com",
        "api.individual.githubcopilot.com",
    ];
    let rig = RigBuilder::new(&pki)
        .bound(hosts.clone())
        .allow(hosts)
        .name("github.com", github.addr)
        .name("api.github.com", git_and_api.addr)
        .name("api.individual.githubcopilot.com", copilot.addr)
        .injector(TestInjector::new(|_| InjectDecision::PassThrough))
        .stand_ins(&registry)
        .exchanges(Arc::new(logins))
        .build();
    GithubRig {
        github,
        git_and_api,
        copilot,
        rig,
        notices,
        _registry: registry,
    }
}

impl GithubRig {
    /// gh: no `Accept`, a form answer; the first poll is "pending" and says nothing. Returns the
    /// stand-in the workspace was given.
    async fn gh_form_login(&self, client: &mut Client) -> String {
        for _ in 0..2 {
            client
                .send(&request(
                    "POST",
                    "github.com",
                    "/login/oauth/access_token",
                    "Content-Type: application/x-www-form-urlencoded\r\n",
                    DEVICE_POLL,
                ))
                .await;
        }
        let pending = client.response("POST").await;
        assert_eq!(pending.text(), "error=authorization_pending&interval=5");
        assert!(self.notices.0.lock().unwrap().is_empty());
        let done = client.response("POST").await;
        let text = done.text();
        assert_no_real_token(&text);
        let (first, rest) = text.split_once('&').unwrap();
        assert_eq!(rest, "scope=repo%2Cgist&token_type=bearer");
        let stand_in = first.strip_prefix("access_token=").unwrap().to_owned();
        assert!(stand_in.starts_with("gho_") && stand_in.len() == GH_TOKEN.len());
        assert!(
            done.header("content-type")
                .unwrap()
                .starts_with("application/x-www-form-urlencoded")
        );
        stand_in
    }
}

#[tokio::test]
async fn a_github_login_in_the_form_format_for_gh_is_captured() {
    let g = github_rig().await;
    let mut guest = g.rig.guest();
    let mut client = guest.tls("github.com:443", None).await.unwrap();

    g.gh_form_login(&mut client).await;

    assert_no_real_token(&captured_logs());
}

#[tokio::test]
async fn a_github_login_in_the_json_format_for_copilot_cli_is_captured_behind_the_same_stand_in() {
    let g = github_rig().await;
    let mut guest = g.rig.guest();
    let mut client = guest.tls("github.com:443", None).await.unwrap();
    let stand_in = g.gh_form_login(&mut client).await;

    // Copilot CLI: asks for JSON and gets JSON, behind the same stand-in.
    for _ in 0..2 {
        client
            .send(&request(
                "POST",
                "github.com",
                "/login/oauth/access_token",
                "Content-Type: application/x-www-form-urlencoded\r\nAccept: application/json\r\n",
                DEVICE_POLL,
            ))
            .await;
    }
    let _pending = client.response("POST").await;
    let json_done: Value = serde_json::from_slice(&client.response("POST").await.body).unwrap();
    assert_eq!(json_done["access_token"], stand_in.as_str());
    assert_eq!(json_done["scope"], "repo,gist");

    assert_no_real_token(&captured_logs());
}

#[tokio::test]
async fn a_captured_github_stand_in_is_swapped_for_the_api_bearer() {
    let g = github_rig().await;
    let mut guest = g.rig.guest();
    let mut client = guest.tls("github.com:443", None).await.unwrap();
    let stand_in = g.gh_form_login(&mut client).await;

    // The stand-in as the API's token.
    let mut api = guest.tls("api.github.com:443", None).await.unwrap();
    api.send(&request(
        "GET",
        "api.github.com",
        "/user",
        &format!("Authorization: token {stand_in}\r\n"),
        "",
    ))
    .await;
    assert_eq!(api.response("GET").await.status, 200);
    assert_eq!(
        g.git_and_api.recorded()[0].header("authorization"),
        Some(format!("token {GH_TOKEN}").as_str())
    );

    assert_no_real_token(&captured_logs());
}

#[tokio::test]
async fn a_captured_github_stand_in_is_swapped_for_gits_basic_password() {
    let g = github_rig().await;
    let mut guest = g.rig.guest();
    let mut client = guest.tls("github.com:443", None).await.unwrap();
    let stand_in = g.gh_form_login(&mut client).await;

    // The stand-in as Git's Basic password.
    let mut gh = guest.tls("github.com:443", None).await.unwrap();
    let basic = {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{stand_in}"))
    };
    gh.send(&request(
        "GET",
        "github.com",
        "/acme/web.git/info/refs?service=git-upload-pack",
        &format!("Authorization: Basic {basic}\r\n"),
        "",
    ))
    .await;
    assert_eq!(gh.response("GET").await.status, 200);
    let sent = g
        .github
        .recorded()
        .last()
        .unwrap()
        .header("authorization")
        .unwrap()
        .to_owned();
    let decoded = {
        use base64::Engine as _;
        String::from_utf8(
            base64::engine::general_purpose::STANDARD
                .decode(sent.strip_prefix("Basic ").unwrap())
                .unwrap(),
        )
        .unwrap()
    };
    assert_eq!(decoded, format!("x-access-token:{GH_TOKEN}"));

    assert_no_real_token(&captured_logs());
}

#[tokio::test]
async fn a_captured_github_stand_in_is_swapped_on_a_copilot_host() {
    let g = github_rig().await;
    let mut guest = g.rig.guest();
    let mut client = guest.tls("github.com:443", None).await.unwrap();
    let stand_in = g.gh_form_login(&mut client).await;

    // The stand-in on a Copilot host.
    let mut cp = guest
        .tls("api.individual.githubcopilot.com:443", None)
        .await
        .unwrap();
    cp.send(&request(
        "GET",
        "api.individual.githubcopilot.com",
        "/models",
        &format!("Authorization: Bearer {stand_in}\r\n"),
        "",
    ))
    .await;
    assert_eq!(cp.response("GET").await.status, 200);
    assert_eq!(
        g.copilot.recorded()[0].header("authorization"),
        Some(format!("Bearer {GH_TOKEN}").as_str())
    );

    assert_no_real_token(&captured_logs());
}

// ------------------------------------------------------------------------------------------
// HTTP/2: the same login.
