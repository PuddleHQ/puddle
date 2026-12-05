// SPDX-License-Identifier: AGPL-3.0-or-later
//! The shared request and answer steps, run one at a time against a context with no network.

use futures_util::future::BoxFuture;
use puddle_types::{Methods, PathPattern, ReasonCode, RequestRuleId};

use super::*;
use crate::terminate::inject::{InjectContext, InjectDecision, InjectRefusal, Injector};
use crate::terminate::request_rules::{RequestRule, RequestRules};
use crate::terminate::test_context::{context, with_termination};

fn lines(host: &str) -> Vec<String> {
    vec![format!("host: {host}")]
}

fn request<'a>(
    method: &'a str,
    target: &'a str,
    lines: &'a [String],
    headers: &'a HeaderMap,
    extended_connect: bool,
) -> GuestRequest<'a> {
    GuestRequest {
        method,
        target,
        lines,
        headers: GuestHeaders::Map(headers),
        extended_connect,
    }
}

fn deny(method: &str, path: &str) -> RequestRules {
    RequestRules::new(vec![
        RequestRule::new(
            RequestRuleId::from_stored(7),
            "bound.test",
            Methods::parse([method]).unwrap(),
            PathPattern::parse(path).unwrap(),
        )
        .unwrap(),
    ])
}

/// A wire that fails the test if the pipeline reads a body it did not ask for.
struct NoBody;

impl Wire for NoBody {
    type Stop = Refusal;

    async fn read_body(&mut self, _limit: usize) -> Result<Bytes, Refusal> {
        panic!("the pipeline read a body nobody wanted");
    }
}

#[derive(Debug)]
struct Refusing;

impl Injector for Refusing {
    fn decide<'a>(
        &'a self,
        _context: &'a InjectContext<'a>,
        _request: &'a RequestView<'a>,
    ) -> BoxFuture<'a, InjectDecision> {
        Box::pin(std::future::ready(InjectDecision::Refuse(
            InjectRefusal::new(403, ReasonCode::ConnectionLimit, "not this one"),
        )))
    }
}

#[test]
fn a_request_no_rule_names_is_noted_and_admitted() {
    let cx = context(8);
    let (lines, headers) = (lines("bound.test"), HeaderMap::new());
    let mut audit = RequestAudit::default();
    admit(
        &cx,
        &request("GET", "/ok", &lines, &headers, false),
        &mut audit,
    )
    .unwrap();
    assert!(audit.http.is_some(), "the request line is in the record");
    assert!(audit.refused_by_rule.is_none());
}

#[test]
fn a_rule_on_method_and_path_refuses_before_anything_is_sent() {
    let cx = with_termination(8, |t| t.with_request_rules(deny("DELETE", "/repos/**")));
    let (lines, headers) = (lines("bound.test"), HeaderMap::new());
    let mut audit = RequestAudit::default();
    let refusal = admit(
        &cx,
        &request("DELETE", "/repos/x", &lines, &headers, false),
        &mut audit,
    )
    .unwrap_err();
    assert_eq!(refusal.status, "403 Forbidden");
    assert!(
        refusal.message.contains("request rule 7"),
        "{}",
        refusal.message
    );
    assert_eq!(audit.refused_by_rule.unwrap().rule.get(), 7);
    let mut other = RequestAudit::default();
    admit(
        &cx,
        &request("GET", "/repos/x", &lines, &headers, false),
        &mut other,
    )
    .unwrap();
}

#[test]
fn an_extended_connect_is_judged_as_the_get_it_stands_for() {
    let cx = with_termination(8, |t| t.with_request_rules(deny("GET", "/socket")));
    let (lines, headers) = (lines("bound.test"), HeaderMap::new());
    let mut audit = RequestAudit::default();
    let refused = admit(
        &cx,
        &request("CONNECT", "/socket", &lines, &headers, true),
        &mut audit,
    );
    assert_eq!(refused.unwrap_err().status, "403 Forbidden");
    let mut plain = RequestAudit::default();
    admit(
        &cx,
        &request("CONNECT", "/socket", &lines, &headers, false),
        &mut plain,
    )
    .unwrap();
}

#[tokio::test]
async fn a_plain_request_is_prepared_without_reading_its_body() {
    let cx = context(8);
    let (lines, headers) = (lines("bound.test"), HeaderMap::new());
    let mut audit = RequestAudit::default();
    let prepared = prepare(
        &cx,
        &mut NoBody,
        &request("GET", "/ok", &lines, &headers, false),
        UpstreamVersion::H1,
        &mut audit,
    )
    .await
    .unwrap();
    assert!(prepared.body.is_none());
    assert!(prepared.exchange.is_none());
    assert!(prepared.injection.is_none());
    assert!(audit.binding.is_none());
}

#[tokio::test]
async fn a_refusal_by_the_injector_stops_the_request_with_its_status() {
    let cx = with_termination(8, |mut t| {
        t.injector = Arc::new(Refusing);
        t
    });
    let (lines, headers) = (lines("bound.test"), HeaderMap::new());
    let mut audit = RequestAudit::default();
    let stop = prepare(
        &cx,
        &mut NoBody,
        &request("GET", "/ok", &lines, &headers, false),
        UpstreamVersion::H1,
        &mut audit,
    )
    .await
    .err()
    .expect("the injector refused");
    assert_eq!(stop.status, "403 Forbidden");
    assert!(audit.binding.is_none(), "nothing was injected");
}

#[test]
fn only_a_401_for_a_credential_puddle_chose_is_replaced() {
    let cx = context(8);
    let replace = Unauthorized::new(|| {
        InjectRefusal::new(403, ReasonCode::ConnectionLimit, "the token was refused")
    });
    assert!(replaced_401(&cx, StatusCode::OK, Some(&replace)).is_none());
    assert!(replaced_401(&cx, StatusCode::UNAUTHORIZED, None).is_none());
    let replaced = replaced_401(&cx, StatusCode::UNAUTHORIZED, Some(&replace)).unwrap();
    assert_eq!(replaced.status, "403 Forbidden");

    let noted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = Arc::clone(&noted);
    let noting = Unauthorized::noting(move || {
        seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });
    assert!(replaced_401(&cx, StatusCode::UNAUTHORIZED, Some(&noting)).is_none());
    assert_eq!(
        noted.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the note ran"
    );
}

#[test]
fn the_connection_record_keeps_the_first_request_line_and_the_first_rule() {
    let cx = context(8);
    let mut outcome = Outcome::default();
    let audit = |target: &str, rule: i64| RequestAudit {
        http: Some(HttpRequestLine::new("GET", target)),
        refused_by_rule: Some(Refused {
            rule: RequestRuleId::from_stored(rule),
            line: HttpRequestLine::new("GET", target),
        }),
        binding: Some(format!("binding-{rule}")),
        ..RequestAudit::default()
    };
    outcome.absorb(&cx, audit("/first", 1));
    outcome.absorb(&cx, audit("/second", 2));
    assert_eq!(outcome.http, Some(HttpRequestLine::new("GET", "/first")));
    assert_eq!(outcome.refused_by_rule.unwrap().rule.get(), 1);
    assert!(outcome.injected);
    assert_eq!(outcome.binding_id.as_deref(), Some("binding-1"));
}
