// SPDX-License-Identifier: AGPL-3.0-or-later
//! Signing in with the Windows identity is not offered to a proxy the network announced: a proxy
//! from WPAD that is not inside the machine's DNS suffix gets no token and no credential until
//! the user has answered once; a proxy from the settings is signed in to as before.
#![expect(
    clippy::unwrap_used,
    reason = "helpers outside #[test] functions fail the test by panicking"
)]

use std::sync::Arc;
use std::time::Duration;

use puddle_types::fixture;
use puddle_upstream::{
    AuthError, AuthList, AuthSession, AuthStep, BasicAuth, Behaviour, Chain, ChainConfig,
    ChainError, Config, Credentials, Discovery, FakeNetwork, FakeOs, FakeProxy, Form, Hop,
    NetworkSnapshot, ProxyAddr, ProxyAuth, ProxyConfig, Request,
};

use crate::chain::https;

/// Signs in with Negotiate before any challenge, like Kerberos does.
#[derive(Debug)]
struct PreemptiveNegotiate;

#[derive(Debug)]
struct NegotiateSession;

impl AuthSession for NegotiateSession {
    fn step(&mut self, _challenge: Option<&str>) -> Result<AuthStep, AuthError> {
        Ok(AuthStep::Authorization("Negotiate tok".into()))
    }
}

impl ProxyAuth for PreemptiveNegotiate {
    fn begin(
        &self,
        _proxy: &ProxyAddr,
        offered: &[&str],
    ) -> Result<Option<Box<dyn AuthSession>>, AuthError> {
        Ok(
            (offered.is_empty() || offered.iter().any(|s| s.eq_ignore_ascii_case("negotiate")))
                .then(|| -> Box<dyn AuthSession> { Box::new(NegotiateSession) }),
        )
    }
}

/// How the proxy list reached the machine.
enum Found {
    /// The address of a PAC script in the settings.
    Settings,
    /// "Automatically detect settings": WPAD, whatever the network announces.
    Wpad,
}

fn chain_over(found: &Found, proxy: &FakeProxy, auth: Arc<dyn ProxyAuth>) -> Arc<Chain> {
    let hops = vec![Hop::Proxy(proxy.proxy_addr())];
    let os = FakeOs::new(match found {
        Found::Settings => ProxyConfig {
            pac_url: Some("http://pac.corp/p.pac".into()),
            ..ProxyConfig::default()
        },
        Found::Wpad => ProxyConfig {
            auto_detect: true,
            ..ProxyConfig::default()
        },
    });
    os.set_pac(move |_| Ok(hops.clone()));
    Chain::with_network(
        Discovery::new(os, Config::default()),
        auth,
        ChainConfig::default()
            .with_timeouts(Duration::from_millis(500), Duration::from_millis(400)),
        FakeNetwork::new(NetworkSnapshot::default()),
    )
}

async fn connect(chain: &Chain, proxy: &FakeProxy) -> Result<(), ChainError> {
    let target = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    proxy.resolve_name("a.test", target.local_addr().unwrap());
    let dest = https("a.test");
    chain
        .connect(&Request::new(&dest, Form::Tunnel, &[]).name_ok(true))
        .await
        .map(drop)
}

fn tokens(proxy: &FakeProxy) -> Vec<Option<String>> {
    proxy
        .seen()
        .into_iter()
        .map(|s| s.proxy_authorization)
        .collect()
}

#[tokio::test]
async fn a_proxy_from_the_settings_is_signed_in_to_without_asking() {
    let proxy = FakeProxy::start(Behaviour::Open).await;
    let chain = chain_over(&Found::Settings, &proxy, Arc::new(PreemptiveNegotiate));
    connect(&chain, &proxy).await.unwrap();
    assert_eq!(tokens(&proxy), [Some("Negotiate tok".to_owned())]);
}

#[tokio::test]
async fn a_discovered_proxy_outside_the_dns_suffix_gets_no_token_before_the_answer() {
    let proxy = FakeProxy::start(Behaviour::Open).await;
    let chain = chain_over(&Found::Wpad, &proxy, Arc::new(PreemptiveNegotiate));
    connect(&chain, &proxy).await.unwrap();
    assert_eq!(tokens(&proxy), [None], "no token went out unasked");
    assert_eq!(
        chain.sign_in_questions(),
        Vec::<ProxyAddr>::new(),
        "a proxy that asked for nothing is not asked about"
    );
}

#[tokio::test]
async fn a_discovered_proxy_gets_the_token_once_the_user_said_yes_and_never_after_no() {
    let proxy = FakeProxy::start(Behaviour::Open).await;
    let chain = chain_over(&Found::Wpad, &proxy, Arc::new(PreemptiveNegotiate));
    chain.answer_sign_in(proxy.proxy_addr().host(), true);
    connect(&chain, &proxy).await.unwrap();
    assert_eq!(tokens(&proxy), [Some("Negotiate tok".to_owned())]);
    assert_eq!(chain.sign_in_questions(), Vec::<ProxyAddr>::new());

    let other = FakeProxy::start(Behaviour::Open).await;
    let chain = chain_over(&Found::Wpad, &other, Arc::new(PreemptiveNegotiate));
    chain.answer_sign_in(other.proxy_addr().host(), false);
    connect(&chain, &other).await.unwrap();
    assert_eq!(tokens(&other), [None]);
}

#[tokio::test]
async fn a_discovered_proxy_that_asks_for_a_sign_in_waits_for_the_answer() {
    let secret = fixture::password("secret");
    let proxy = FakeProxy::start(Behaviour::Basic {
        user: "u".into(),
        password: secret.clone(),
    })
    .await;
    let auth: Arc<dyn ProxyAuth> = Arc::new(
        AuthList::new()
            .with(Arc::new(PreemptiveNegotiate))
            .with(Arc::new(
                BasicAuth::new().with_default(Credentials::new("u", &secret)),
            )),
    );
    let chain = chain_over(&Found::Wpad, &proxy, auth);
    match connect(&chain, &proxy).await.unwrap_err() {
        ChainError::SignInConsent {
            proxy: p,
            declined: false,
        } => assert_eq!(p, proxy.proxy_addr()),
        other => panic!("{other}"),
    }
    assert!(
        tokens(&proxy).iter().all(Option::is_none),
        "nothing was sent before the answer: {:?}",
        tokens(&proxy)
    );
    assert_eq!(chain.sign_in_questions(), [proxy.proxy_addr()]);

    chain.answer_sign_in(proxy.proxy_addr().host(), false);
    assert!(matches!(
        connect(&chain, &proxy).await.unwrap_err(),
        ChainError::SignInConsent { declined: true, .. }
    ));

    chain.answer_sign_in(proxy.proxy_addr().host(), true);
    connect(&chain, &proxy).await.unwrap();
}

#[tokio::test]
async fn a_proxy_that_begins_to_wait_is_announced_and_a_removed_answer_asks_again() {
    let secret = fixture::password("secret");
    let proxy = FakeProxy::start(Behaviour::Basic {
        user: "u".into(),
        password: secret.clone(),
    })
    .await;
    let auth: Arc<dyn ProxyAuth> = Arc::new(AuthList::new().with(Arc::new(
        BasicAuth::new().with_default(Credentials::new("u", &secret)),
    )));
    let chain = chain_over(&Found::Wpad, &proxy, auth);
    let mut asks = chain.sign_in_asks();
    connect(&chain, &proxy).await.unwrap_err();
    // flake-ok: connect announces the waiting proxy before it returns the refusal
    assert_eq!(asks.try_recv(), Ok(proxy.proxy_addr()));

    chain.answer_sign_in(proxy.proxy_addr().host(), true);
    connect(&chain, &proxy).await.unwrap();
    assert!(
        // flake-ok: connect announces the waiting proxy before it returns the refusal
        asks.try_recv().is_err(),
        "an answered proxy is not asked about"
    );

    chain.forget_sign_in(proxy.proxy_addr().host());
    assert!(matches!(
        connect(&chain, &proxy).await.unwrap_err(),
        ChainError::SignInConsent {
            declined: false,
            ..
        }
    ));
    // flake-ok: connect announces the waiting proxy before it returns the refusal
    assert_eq!(asks.try_recv(), Ok(proxy.proxy_addr()));
    assert_eq!(chain.sign_in_questions(), [proxy.proxy_addr()]);
}
