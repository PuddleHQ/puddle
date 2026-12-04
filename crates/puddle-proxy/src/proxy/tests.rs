// SPDX-License-Identifier: AGPL-3.0-or-later
//! Decision, address and refusal logic without a guest stream. The full path over a route is in
//! `tests/route.rs`.

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use puddle_agent_proto::host::HostConfig;
use puddle_netpolicy::LocalCategory;
use puddle_types::{
    NullSink, PatternKind, PendingId, PendingOutcome, RuleId, RuleSetId, UserSetId,
};
use tokio::net::{TcpListener, TcpStream};

use super::forward::abort;
use super::*;
use crate::destination::AddressVerdict;
use crate::testing::{AnyAddress, StaticPolicy, StaticResolver};
use crate::token_gate;

fn workspace() -> WorkspaceId {
    WorkspaceId::new("box").unwrap()
}

fn host(h: &str) -> Host {
    normalise_host(h).unwrap().into_host()
}

fn request(h: &str) -> EgressRequest {
    EgressRequest::new(workspace(), host(h), 443)
}

fn ip(s: &str) -> IpAddr {
    s.parse().unwrap()
}

fn proxy(policy: Arc<dyn Policy>, resolver: StaticResolver) -> Proxy {
    Proxy::new(policy, Arc::new(NullSink)).with_resolver(Arc::new(resolver))
}

/// The addresses or refusal of [`super::admit`], without its audit event.
async fn admit(proxy: &Proxy, request: &EgressRequest) -> Result<Vec<SocketAddr>, Refusal> {
    super::admit(proxy, request)
        .await
        .0
        .map(|admitted| admitted.addrs)
}

fn header<'a>(refusal: &'a Refusal, name: &str) -> Option<&'a str> {
    refusal
        .headers
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, v)| v.as_str())
}

/// A policy that answers from a closure and counts calls with each `SuffixAllows` mode.
struct FnPolicy<F> {
    f: F,
    ignore_calls: AtomicU32,
}

impl<F> FnPolicy<F> {
    fn new(f: F) -> Arc<Self> {
        Arc::new(Self {
            f,
            ignore_calls: AtomicU32::new(0),
        })
    }
}

impl<F> Policy for FnPolicy<F>
where
    F: Fn(SuffixAllows) -> Result<Decision, PolicyError> + Send + Sync,
{
    fn decide(&self, _: &EgressRequest, mode: SuffixAllows) -> Result<Decision, PolicyError> {
        if mode == SuffixAllows::Ignore {
            self.ignore_calls.fetch_add(1, Ordering::SeqCst);
        }
        (self.f)(mode)
    }

    fn lookup(&self, _: &EgressRequest, _: SuffixAllows) -> Result<Option<Decision>, PolicyError> {
        Ok(None)
    }
}

/// Exact-only for 10/8, block for 127/8, allow for the rest.
struct Toggles;

impl AddressCheck for Toggles {
    fn check(&self, _: &WorkspaceId, addr: SocketAddr) -> AddressVerdict {
        match addr.ip() {
            IpAddr::V4(a) if a.octets()[0] == 10 => {
                AddressVerdict::ExactOnly(LocalCategory::Private)
            }
            IpAddr::V4(a) if a.is_loopback() => AddressVerdict::Block(BlockReason::PuddleEndpoint),
            IpAddr::V4(_) | IpAddr::V6(_) => AddressVerdict::Allow,
        }
    }
}

#[tokio::test]
async fn an_allowed_name_is_resolved_and_its_public_addresses_returned() {
    let policy = Arc::new(StaticPolicy::new());
    policy.allow(&host("example.com"));
    let p = proxy(
        policy,
        StaticResolver::new().with("example.com", &[ip("93.184.215.14"), ip("2606:2800::1")]),
    );
    let addrs = admit(&p, &request("example.com")).await.unwrap();
    assert_eq!(
        addrs,
        vec![
            SocketAddr::new(ip("93.184.215.14"), 443),
            SocketAddr::new(ip("2606:2800::1"), 443)
        ]
    );
}

/// The status line of every "waiting for approval" refusal: the words a client that prints only the
/// reason phrase shows its user.
const WAITING_STATUS: &str = "403 Forbidden, waiting for approval in Puddle";

#[tokio::test]
async fn an_unmatched_name_is_pending_and_never_resolved() {
    let policy = Arc::new(StaticPolicy::new());
    // The resolver knows nothing: if the proxy resolved, the refusal would be a 502.
    let p = proxy(policy.clone(), StaticResolver::new());
    let first = admit(&p, &request("unknown.example")).await.unwrap_err();
    // The reason phrase carries the meaning too: curl shows neither the body nor the headers of a
    // refused `CONNECT`, but Python, npm, Go and apt print the phrase.
    assert_eq!(first.status, WAITING_STATUS);
    assert_eq!(header(&first, "x-puddle-decision"), Some("pending"));
    assert_eq!(header(&first, "x-puddle-pending"), Some("1"));
    assert!(
        first.message.contains("waiting for approval in Puddle"),
        "{}",
        first.message
    );
    let again = admit(&p, &request("unknown.example")).await.unwrap_err();
    assert_eq!(header(&again, "x-puddle-pending"), Some("1"));
    let items = policy.pending();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].attempts, 2);
    assert_eq!(items[0].workspace, workspace());
}

/// A tool that calls its own vendor's API unprompted (an installed Claude Code reaches
/// `api.anthropic.com` on its first run) raises a pending row like any other tool: a login
/// profile names the hosts whose stand-ins Puddle swaps, it is no allow rule for them.
#[tokio::test]
async fn a_login_profile_host_with_no_rule_is_pending_like_any_other() {
    let claude = puddle_logins::builtin()
        .iter()
        .find(|profile| profile.id == "claude")
        .unwrap();
    let api = host("api.anthropic.com");
    assert!(
        claude.hosts().contains(&api),
        "the profile no longer names the API host"
    );
    let policy = Arc::new(StaticPolicy::new());
    let p = proxy(policy.clone(), StaticResolver::new());
    let refusal = admit(&p, &request("api.anthropic.com")).await.unwrap_err();
    assert_eq!(refusal.status, WAITING_STATUS);
    assert_eq!(header(&refusal, "x-puddle-decision"), Some("pending"));
    assert_eq!(policy.pending().len(), 1);
    assert_eq!(policy.pending()[0].host, api);
}

#[tokio::test]
async fn an_unlisted_request_still_says_it_is_waiting() {
    let p = proxy(
        FnPolicy::new(|_| Ok(Decision::Pending(PendingOutcome::Unlisted))),
        StaticResolver::new(),
    );
    let refusal = admit(&p, &request("a.example")).await.unwrap_err();
    assert_eq!(refusal.status, WAITING_STATUS);
    assert_eq!(header(&refusal, "x-puddle-decision"), Some("pending"));
    assert_eq!(header(&refusal, "x-puddle-pending"), None);
    assert!(
        refusal
            .message
            .contains("not listed for approval in Puddle yet")
            && refusal.message.contains("retry")
            && !refusal.message.contains("denied"),
        "{}",
        refusal.message
    );
}

#[tokio::test]
async fn a_deny_rule_is_a_403_that_names_the_rule() {
    let policy = Arc::new(StaticPolicy::new());
    let rule = policy.deny_host(&host("bad.example"));
    let p = proxy(policy.clone(), StaticResolver::new());
    let refusal = admit(&p, &request("bad.example")).await.unwrap_err();
    assert_eq!(refusal.status, "403 Forbidden");
    assert_eq!(header(&refusal, "x-puddle-decision"), Some("deny"));
    assert_eq!(
        header(&refusal, "x-puddle-rule"),
        Some(rule.to_string().as_str())
    );
    assert_eq!(policy.pending().len(), 0);
}

#[tokio::test]
async fn a_policy_error_fails_closed_with_503() {
    let policy = Arc::new(StaticPolicy::new());
    policy.allow(&host("example.com"));
    policy.set_unavailable(true);
    let p = proxy(
        policy,
        StaticResolver::new().with("example.com", &[ip("1.1.1.1")]),
    );
    let refusal = admit(&p, &request("example.com")).await.unwrap_err();
    assert_eq!(refusal.status, "503 Service Unavailable");
}

#[tokio::test]
async fn a_rule_set_deny_names_the_rule_and_the_set() {
    let p = proxy(
        FnPolicy::new(|_| {
            Ok(Decision::SetDeny {
                set: RuleSetId::User(UserSetId::from_stored(2)),
                rule_id: Some(RuleId::from_stored(8)),
                pattern: PatternKind::Exact,
            })
        }),
        StaticResolver::new(),
    );
    let refusal = admit(&p, &request("ads.example")).await.unwrap_err();
    assert_eq!(refusal.status, "403 Forbidden");
    assert_eq!(header(&refusal, "x-puddle-decision"), Some("deny"));
    assert_eq!(header(&refusal, "x-puddle-rule"), Some("8"));
    assert_eq!(header(&refusal, "x-puddle-rule-set"), Some("user:2"));
    assert!(
        refusal.message.contains("rule set user:2"),
        "{}",
        refusal.message
    );
}

#[tokio::test]
async fn a_built_in_deny_set_names_the_set_and_has_no_rule_to_name() {
    let p = proxy(
        FnPolicy::new(|_| {
            Ok(Decision::SetDeny {
                set: RuleSetId::BuiltIn("trackers"),
                rule_id: None,
                pattern: PatternKind::Suffix,
            })
        }),
        StaticResolver::new(),
    );
    let refusal = admit(&p, &request("ads.example")).await.unwrap_err();
    assert_eq!(refusal.status, "403 Forbidden");
    assert_eq!(header(&refusal, "x-puddle-decision"), Some("deny"));
    assert_eq!(header(&refusal, "x-puddle-rule"), None);
    assert_eq!(
        header(&refusal, "x-puddle-rule-set"),
        Some("builtin:trackers")
    );
    assert!(
        refusal
            .message
            .contains("built-in rule set builtin:trackers"),
        "{}",
        refusal.message
    );
}

/// A policy that allows a name through a set and denies its address through a set entry.
struct SetAllowsNameDeniesIp;

impl Policy for SetAllowsNameDeniesIp {
    fn decide(&self, _: &EgressRequest, _: SuffixAllows) -> Result<Decision, PolicyError> {
        Ok(Decision::SetAllow {
            set: RuleSetId::System,
            rule_id: None,
            pattern: PatternKind::Exact,
        })
    }

    fn lookup(&self, _: &EgressRequest, _: SuffixAllows) -> Result<Option<Decision>, PolicyError> {
        Ok(Some(Decision::SetDeny {
            set: RuleSetId::User(UserSetId::from_stored(3)),
            rule_id: Some(RuleId::from_stored(5)),
            pattern: PatternKind::Exact,
        }))
    }
}

#[tokio::test]
async fn a_set_deny_of_every_address_refuses_the_allowed_name() {
    let p = proxy(
        Arc::new(SetAllowsNameDeniesIp),
        StaticResolver::new().with("example.com", &[ip("1.1.1.1")]),
    );
    let refusal = admit(&p, &request("example.com")).await.unwrap_err();
    assert_eq!(refusal.status, "403 Forbidden");
    assert_eq!(header(&refusal, "x-puddle-rule"), Some("5"));
    assert!(
        refusal.message.contains("denied by a rule"),
        "{}",
        refusal.message
    );
}

#[tokio::test]
async fn a_rule_set_allow_reaches_public_addresses_but_counts_as_a_wildcard_for_local_ones() {
    let policy = FnPolicy::new(|mode| {
        Ok(match mode {
            SuffixAllows::Count => Decision::SetAllow {
                set: RuleSetId::System,
                rule_id: None,
                pattern: PatternKind::Exact,
            },
            // Asked again for a local address, the engine drops every set allow (R-42).
            SuffixAllows::Ignore => {
                Decision::Pending(PendingOutcome::New(PendingId::from_stored(1)))
            }
        })
    });
    let resolver = || {
        StaticResolver::new()
            .with("pub.example", &[ip("8.8.8.8")])
            .with("lan.example", &[ip("10.0.0.5")])
    };
    let p = proxy(policy.clone(), resolver()).with_address_check(Arc::new(Toggles));
    assert_eq!(
        admit(&p, &request("pub.example")).await.unwrap(),
        vec![SocketAddr::new(ip("8.8.8.8"), 443)]
    );
    let refusal = admit(&p, &request("lan.example")).await.unwrap_err();
    assert_eq!(header(&refusal, "x-puddle-decision"), Some("pending"));
    assert_eq!(policy.ignore_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_panicking_policy_fails_closed_with_503() {
    let p = proxy(
        // Unwinds without the panic hook: a backtrace written to a slow captured stderr would stall the task.
        FnPolicy::new(|_| std::panic::resume_unwind(Box::new("policy bug"))),
        StaticResolver::new(),
    );
    let refusal = admit(&p, &request("example.com")).await.unwrap_err();
    assert_eq!(refusal.status, "503 Service Unavailable");
}

#[tokio::test]
async fn ssh_is_blocked_before_the_policy_is_asked() {
    let policy = Arc::new(StaticPolicy::new());
    policy.allow(&host("github.com"));
    let p = proxy(policy.clone(), StaticResolver::new());
    let req = request("github.com").with_protocol(ProtocolHint::Ssh);
    let head = Head {
        method: "CONNECT".into(),
        uri: "github.com:443".into(),
        version: "HTTP/1.1".into(),
        headers: vec![],
    };
    let plan = plan::ConnectionPlan::new(
        &p,
        &p.seen(&req.workspace),
        &req,
        &head,
        plan::GuestHints::of(&req, &head),
    );
    assert!(matches!(plan, plan::ConnectionPlan::SshRefused));
    let (refusal, _) = admit::refuse_ssh(&p, &req).await;
    assert_eq!(header(&refusal, "x-puddle-decision"), Some("blocked"));
    assert_eq!(
        header(&refusal, "x-puddle-blocked"),
        Some("ssh_unsupported")
    );
    assert!(refusal.message.contains("use HTTPS"));
    assert_eq!(policy.decisions(), 0);
    assert_eq!(policy.pending().len(), 0);
}

#[tokio::test]
async fn ssh_to_a_name_that_is_not_a_git_host_is_decided_by_the_rules() {
    let policy = Arc::new(StaticPolicy::new());
    policy.allow(&host("nas.example"));
    policy.deny_host(&host("denied.example"));
    let p = proxy(
        policy.clone(),
        StaticResolver::new()
            .with("nas.example", &[ip("93.184.216.34")])
            .with("denied.example", &[ip("93.184.216.35")]),
    );
    let ssh = |name| request(name).with_protocol(ProtocolHint::Ssh);
    assert!(admit(&p, &ssh("nas.example")).await.is_ok());
    let refusal = admit(&p, &ssh("denied.example")).await.unwrap_err();
    assert_eq!(header(&refusal, "x-puddle-decision"), Some("deny"));
    let refusal = admit(&p, &ssh("new.example")).await.unwrap_err();
    assert_eq!(header(&refusal, "x-puddle-decision"), Some("pending"));
    assert_eq!(policy.decisions(), 3);
    assert_eq!(policy.pending().len(), 1);
}

#[tokio::test]
async fn a_blocked_decision_from_the_policy_is_never_pending() {
    let p = proxy(
        FnPolicy::new(|_| {
            Ok(Decision::Blocked {
                reason: BlockReason::PuddleEndpoint,
            })
        }),
        StaticResolver::new(),
    );
    let refusal = admit(&p, &request("a.example")).await.unwrap_err();
    assert_eq!(
        header(&refusal, "x-puddle-blocked"),
        Some("puddle_endpoint")
    );
    assert_eq!(header(&refusal, "x-puddle-pending"), None);
    assert!(refusal.message.contains("Puddle's own endpoints"));
}

#[tokio::test]
async fn local_addresses_of_an_allowed_name_are_blocked_by_default() {
    let policy = Arc::new(StaticPolicy::new());
    policy.allow(&host("rebind.example"));
    let p = proxy(
        policy,
        StaticResolver::new().with("rebind.example", &[ip("127.0.0.1"), ip("169.254.169.254")]),
    );
    let refusal = admit(&p, &request("rebind.example")).await.unwrap_err();
    assert_eq!(refusal.status, "403 Forbidden");
    assert_eq!(
        header(&refusal, "x-puddle-blocked"),
        Some("toggle:loopback")
    );
    assert!(
        refusal
            .message
            .contains("turn on 'This computer (loopback)' or 'Cloud metadata'"),
        "{}",
        refusal.message
    );
}

#[tokio::test]
async fn an_allowed_ip_literal_is_checked_without_resolving() {
    let policy = Arc::new(StaticPolicy::new());
    policy.allow(&host("10.1.2.3"));
    policy.allow(&host("1.1.1.1"));
    let p = proxy(policy, StaticResolver::new());
    let refusal = admit(&p, &request("10.1.2.3")).await.unwrap_err();
    assert_eq!(header(&refusal, "x-puddle-blocked"), Some("toggle:private"));
    let addrs = admit(&p, &request("1.1.1.1")).await.unwrap();
    assert_eq!(addrs, vec![SocketAddr::new(ip("1.1.1.1"), 443)]);
}

#[tokio::test]
async fn local_addresses_are_dropped_when_public_ones_remain() {
    let policy = Arc::new(StaticPolicy::new());
    policy.allow(&host("mixed.example"));
    let p = proxy(
        policy,
        StaticResolver::new().with("mixed.example", &[ip("10.0.0.1"), ip("8.8.8.8")]),
    );
    let addrs = admit(&p, &request("mixed.example")).await.unwrap();
    assert_eq!(addrs, vec![SocketAddr::new(ip("8.8.8.8"), 443)]);
}

#[tokio::test]
async fn a_block_reason_from_the_address_check_is_passed_on() {
    let policy = Arc::new(StaticPolicy::new());
    policy.allow(&host("self.example"));
    let p = proxy(
        policy,
        StaticResolver::new().with("self.example", &[ip("127.0.0.1")]),
    )
    .with_address_check(Arc::new(Toggles));
    let refusal = admit(&p, &request("self.example")).await.unwrap_err();
    assert_eq!(
        header(&refusal, "x-puddle-blocked"),
        Some("puddle_endpoint")
    );
}

#[tokio::test]
async fn a_toggled_local_address_needs_an_exact_allow() {
    let resolver = || StaticResolver::new().with("nas.example", &[ip("10.0.0.5")]);
    // Exact allow: connects.
    let policy = Arc::new(StaticPolicy::new());
    policy.allow(&host("nas.example"));
    let p = proxy(policy, resolver()).with_address_check(Arc::new(Toggles));
    assert_eq!(
        admit(&p, &request("nas.example")).await.unwrap(),
        vec![SocketAddr::new(ip("10.0.0.5"), 443)]
    );
    // Suffix allow: asked again with suffix allows ignored, and goes pending for the exact name.
    let policy = Arc::new(StaticPolicy::new());
    policy.allow_as_suffix(&host("nas.example"));
    let p = proxy(policy.clone(), resolver()).with_address_check(Arc::new(Toggles));
    let refusal = admit(&p, &request("nas.example")).await.unwrap_err();
    assert_eq!(header(&refusal, "x-puddle-decision"), Some("pending"));
    assert_eq!(policy.pending().len(), 1);
}

#[tokio::test]
async fn a_suffix_allow_reasked_without_suffixes_follows_the_second_answer() {
    let resolver = || StaticResolver::new().with("nas.example", &[ip("10.0.0.5")]);
    let suffix = Decision::Allow {
        rule_id: RuleId::from_stored(1),
        pattern: PatternKind::Suffix,
    };
    // The second answer is an exact allow: connect.
    let policy = FnPolicy::new(move |mode| {
        Ok(match mode {
            SuffixAllows::Count => suffix,
            SuffixAllows::Ignore => Decision::Allow {
                rule_id: RuleId::from_stored(2),
                pattern: PatternKind::Exact,
            },
        })
    });
    let p = proxy(policy.clone(), resolver()).with_address_check(Arc::new(Toggles));
    assert_eq!(admit(&p, &request("nas.example")).await.unwrap().len(), 1);
    assert_eq!(policy.ignore_calls.load(Ordering::SeqCst), 1);
    // A (misbehaving) policy answering with a suffix allow again: blocked, not connected.
    let policy = FnPolicy::new(move |_| Ok(suffix));
    let p = proxy(policy, resolver()).with_address_check(Arc::new(Toggles));
    let refusal = admit(&p, &request("nas.example")).await.unwrap_err();
    assert_eq!(header(&refusal, "x-puddle-blocked"), Some("local_address"));
}

/// The audit event follows the last decision `admit` took (R-24).
#[tokio::test]
async fn the_audit_event_follows_each_admit_path() {
    let resolver = || StaticResolver::new().with("nas.example", &[ip("10.0.0.5")]);
    let kind = |e: &ConnectionEvent| (e.decision, e.reason, e.rule_id, e.pending_id);

    // Name stage: SSH to a Git host's name never reaches the rules.
    let p = proxy(Arc::new(StaticPolicy::new()), resolver());
    let req = request("gitlab.com").with_protocol(ProtocolHint::Ssh);
    let (_, e) = admit::refuse_ssh(&p, &req).await;
    assert_eq!(
        kind(&e),
        (
            ConnectionDecision::Blocked,
            ConnectionReason::Blocked(BlockReason::SshUnsupported),
            None,
            None
        )
    );
    // SSH to any other name is decided like any connection: no rule, so pending.
    let policy = Arc::new(StaticPolicy::new());
    let p = proxy(policy.clone(), resolver());
    let req = request("nas.example").with_protocol(ProtocolHint::Ssh);
    let (_, e) = super::admit(&p, &req).await;
    assert_eq!(
        kind(&e),
        (
            ConnectionDecision::Pending,
            ConnectionReason::NoRule,
            None,
            Some(policy.pending()[0].id)
        )
    );
    // Name stage: a literal blocked by the address check.
    let p = proxy(Arc::new(StaticPolicy::new()), resolver());
    let (_, e) = super::admit(&p, &request("127.0.0.1")).await;
    assert_eq!(e.decision, ConnectionDecision::Blocked);
    assert_eq!(e.reason.to_string(), "toggle:loopback");

    // Suffix allow, local address, re-asked: pending for the exact name.
    let policy = Arc::new(StaticPolicy::new());
    policy.allow_as_suffix(&host("nas.example"));
    let p = proxy(policy.clone(), resolver()).with_address_check(Arc::new(Toggles));
    let (_, e) = super::admit(&p, &request("nas.example")).await;
    assert_eq!(
        kind(&e),
        (
            ConnectionDecision::Pending,
            ConnectionReason::NoRule,
            None,
            Some(policy.pending()[0].id)
        )
    );
    // Re-asked and a suffix allow again: blocked, keeping the rule.
    let suffix = Decision::Allow {
        rule_id: RuleId::from_stored(1),
        pattern: PatternKind::Suffix,
    };
    let p =
        proxy(FnPolicy::new(move |_| Ok(suffix)), resolver()).with_address_check(Arc::new(Toggles));
    let (_, e) = super::admit(&p, &request("nas.example")).await;
    assert_eq!(
        kind(&e),
        (
            ConnectionDecision::Blocked,
            ConnectionReason::Blocked(BlockReason::LocalAddress),
            Some(RuleId::from_stored(1)),
            None
        )
    );
    // Allowed, then every address blocked by the address check: blocked, keeping the rule.
    let policy = Arc::new(StaticPolicy::new());
    let rule = policy.allow(&host("self.example"));
    let p = proxy(
        policy,
        StaticResolver::new().with("self.example", &[ip("127.0.0.1")]),
    )
    .with_address_check(Arc::new(Toggles));
    let (_, e) = super::admit(&p, &request("self.example")).await;
    assert_eq!(
        kind(&e),
        (
            ConnectionDecision::Blocked,
            ConnectionReason::Blocked(BlockReason::PuddleEndpoint),
            Some(rule),
            None
        )
    );
    // Allowed and admitted: the allow.
    let policy = Arc::new(StaticPolicy::new());
    let rule = policy.allow(&host("nas.example"));
    let p = proxy(policy, resolver()).with_address_check(Arc::new(Toggles));
    let (admitted, e) = super::admit(&p, &request("nas.example")).await;
    assert!(admitted.is_ok());
    assert_eq!(
        kind(&e),
        (
            ConnectionDecision::Allow,
            ConnectionReason::Rule,
            Some(rule),
            None
        )
    );
}

struct Broken;
impl Resolver for Broken {
    fn resolve<'a>(
        &'a self,
        _: &'a puddle_types::DomainName,
        _: u16,
    ) -> crate::BoxFuture<'a, io::Result<Vec<SocketAddr>>> {
        Box::pin(async { Err(io::Error::other("no resolver answered")) })
    }
}

#[tokio::test]
async fn resolve_failures_are_502_and_504() {
    struct Never;
    impl Resolver for Never {
        fn resolve<'a>(
            &'a self,
            _: &'a puddle_types::DomainName,
            _: u16,
        ) -> crate::BoxFuture<'a, io::Result<Vec<SocketAddr>>> {
            Box::pin(std::future::pending())
        }
    }
    let policy = Arc::new(StaticPolicy::new());
    policy.allow(&host("gone.example"));
    policy.allow(&host("empty.example"));
    policy.allow(&host("slow.example"));
    let p = proxy(policy, StaticResolver::new().with("empty.example", &[]));
    let refusal = admit(&p, &request("gone.example")).await.unwrap_err();
    assert_eq!(refusal.status, "502 Bad Gateway");
    assert!(refusal.message.contains("no such name"), "{refusal:?}");
    let refusal = admit(&p, &request("empty.example")).await.unwrap_err();
    assert_eq!(refusal.status, "502 Bad Gateway");
    assert!(refusal.message.contains("no addresses"));
    // A lookup that failed says nothing about the name, and the answer must not say it is missing.
    let p = Proxy::new(
        {
            let policy = Arc::new(StaticPolicy::new());
            policy.allow(&host("flaky.example"));
            policy
        },
        Arc::new(NullSink),
    )
    .with_resolver(Arc::new(Broken));
    let refusal = admit(&p, &request("flaky.example")).await.unwrap_err();
    assert_eq!(refusal.status, "502 Bad Gateway");
    assert!(refusal.message.contains("lookup for flaky.example failed"));
    assert!(!refusal.message.contains("no such name"));

    let policy = Arc::new(StaticPolicy::new());
    policy.allow(&host("slow.example"));
    let p = Proxy::new(policy, Arc::new(NullSink))
        .with_resolver(Arc::new(Never))
        .with_config(
            ProxyConfig::default()
                .with_network_timeouts(Duration::from_millis(20), Duration::from_secs(1)),
        );
    let refusal = admit(&p, &request("slow.example")).await.unwrap_err();
    assert_eq!(refusal.status, "504 Gateway Timeout");
}

#[tokio::test]
async fn connect_first_skips_addresses_that_refuse() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let good = listener.local_addr().unwrap();
    // A port held without listening: connecting to it is refused and no other test can take it.
    let held = puddle_test_kit::ReservedPort::new();
    let closed = SocketAddr::from(([127, 0, 0, 1], held.port()));
    let (_, addr) = connect_first(&[closed, good], Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(addr, good);
    assert!(
        connect_first(&[closed], Duration::from_secs(5))
            .await
            .is_err()
    );
    assert_eq!(
        connect_first(&[], Duration::from_secs(5))
            .await
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );
}

#[test]
fn a_refusal_is_a_complete_response_that_closes() {
    let bytes = Refusal::new("403 Forbidden", "x is not allowed")
        .header("x-puddle-decision", "deny")
        .bytes();
    let text = String::from_utf8(bytes).unwrap();
    assert_eq!(
        text,
        "HTTP/1.1 403 Forbidden\r\ncontent-type: text/plain; charset=utf-8\r\ncontent-length: 25\r\nx-puddle-decision: deny\r\nconnection: close\r\n\r\npuddle: x is not allowed\n"
    );
}

#[tokio::test]
async fn a_refusal_to_a_guest_that_already_left_is_dropped_without_a_panic() {
    let (mut guest, gone) = tokio::io::duplex(8);
    drop(gone);
    tokio::time::timeout(
        Duration::from_secs(5),
        super::refusal::refuse(
            &mut guest,
            &Refusal::new("403 Forbidden", "x is not allowed"),
        ),
    )
    .await
    .expect("the refusal returned");
}

#[test]
fn config_builders_set_their_field() {
    let c = ProxyConfig::default()
        .with_head_timeout(Duration::from_secs(1))
        .with_max_streams_per_workspace(7)
        .with_max_sessions_per_route(3)
        .with_session(HostConfig {
            control_burst: 1,
            ..HostConfig::default()
        });
    assert_eq!(c.head_timeout, Duration::from_secs(1));
    assert_eq!(c.max_streams_per_workspace, 7);
    assert_eq!(c.max_sessions_per_route, 3);
    assert_eq!(c.session.control_burst, 1);
    let p = Proxy::new(Arc::new(StaticPolicy::new()), Arc::new(NullSink))
        .with_address_check(Arc::new(AnyAddress))
        .with_config(c);
    assert_eq!(p.config().max_streams_per_workspace, 7);
    assert!(format!("{p:?}").contains("max_streams_per_workspace: 7"));
    let handler = Arc::new(p).handler(workspace());
    assert_eq!(handler.workspace(), &workspace());
}

// The real guard (`puddle_netpolicy::NetPolicy`) in the proxy: the local-destination toggles,
// exact-only allows after a wildcard, and Puddle's own listeners.

mod guard;

mod termination;

#[tokio::test]
async fn a_udp_refusal_is_audited_as_blocked_for_an_ip_address_only() {
    let log = Arc::new(crate::testing::CollectingConnectionLog::new());
    let proxy = Arc::new(
        Proxy::new(Arc::new(StaticPolicy::new()), Arc::new(NullSink))
            .with_connection_log(log.clone()),
    );
    let handler = proxy.handler(workspace());
    let refusal = |address: &str| UdpRefusal {
        address: address.into(),
        port: 5353,
        count: 1,
    };
    handler.udp_refused(refusal("not-an-address.test")).await;
    assert!(
        log.events().is_empty(),
        "a name is the guest's claim, not an address"
    );
    handler.udp_refused(refusal("203.0.113.9")).await;
    let events = log.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].host, Host::Ip(ip("203.0.113.9")));
    assert_eq!(events[0].port, 5353);
    assert_eq!(events[0].workspace, Some(workspace()));
    assert_eq!(events[0].decision, ConnectionDecision::Blocked);
    assert_eq!(
        events[0].reason,
        ConnectionReason::Blocked(BlockReason::UdpUnsupported)
    );
}

#[tokio::test]
async fn a_refused_ipv6_connection_is_audited_as_blocked_ipv6_unsupported() {
    let log = Arc::new(crate::testing::CollectingConnectionLog::new());
    let proxy = Arc::new(
        Proxy::new(Arc::new(StaticPolicy::new()), Arc::new(NullSink))
            .with_connection_log(log.clone()),
    );
    let handler = proxy.handler(workspace());
    handler
        .udp_refused(UdpRefusal {
            address: "2606:4700:4700::1111".into(),
            port: 443,
            count: 1,
        })
        .await;
    let events = log.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].host, Host::Ip(ip("2606:4700:4700::1111")));
    assert_eq!(events[0].port, 443);
    assert_eq!(events[0].decision, ConnectionDecision::Blocked);
    assert_eq!(
        events[0].reason,
        ConnectionReason::Blocked(BlockReason::Ipv6Unsupported)
    );
}

#[test]
fn network_timeouts_replace_the_defaults() {
    let config = ProxyConfig::default()
        .with_network_timeouts(Duration::from_millis(11), Duration::from_millis(22));
    assert_eq!(config.resolve_timeout, Duration::from_millis(11));
    assert_eq!(config.connect_timeout, Duration::from_millis(22));
}

mod company_network;

mod tunnel_end;

/// Isolation rule (REV A-3): every blocking thread of the runtime is held by one workspace's
/// work, and another workspace's decision and its refusal label still
/// finish, and an async handler (the stand-in for `GET /api/health`) still answers. The proxy's
/// store calls run on their own threads, so a full ambient blocking pool does not reach them.
#[test]
fn a_full_blocking_pool_does_not_delay_another_workspaces_decision() {
    const POOL: u32 = 4;
    const BAR: Duration = Duration::from_secs(2);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(POOL as usize)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let (release, held) = std::sync::mpsc::channel::<()>();
        let held = Arc::new(std::sync::Mutex::new(held));
        let started = Arc::new(AtomicU32::new(0));
        for _ in 0..POOL {
            let (held, started) = (Arc::clone(&held), Arc::clone(&started));
            drop(tokio::task::spawn_blocking(move || {
                started.fetch_add(1, Ordering::SeqCst);
                // Holds the thread until the sender drops.
                let _ = held.lock().unwrap().recv();
            }));
        }
        puddle_test_kit::eventually("the pool holders start", Duration::from_secs(5), || {
            started.load(Ordering::SeqCst) >= POOL
        })
        .await;
        let policy = Arc::new(StaticPolicy::new());
        policy.allow(&host("b.example.com"));
        policy.set_workspace_name("workspace-b");
        let p = proxy(policy, StaticResolver::new());
        let b = EgressRequest::new(WorkspaceId::new("b").unwrap(), host("b.example.com"), 443);
        let began = std::time::Instant::now();
        let decided = tokio::time::timeout(BAR, p.decide(&b, SuffixAllows::Count)).await;
        let label = tokio::time::timeout(BAR, p.workspace_label(&b.workspace)).await;
        let health = tokio::time::timeout(BAR, async { "ok" }).await;
        drop(release);
        assert!(
            matches!(decided, Ok(Ok(Decision::Allow { .. }))),
            "B's decision after {:?}: {decided:?}",
            began.elapsed()
        );
        assert_eq!(label.as_deref(), Ok("workspace-b"));
        assert_eq!(health, Ok("ok"));
    });
}
