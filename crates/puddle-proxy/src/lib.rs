// SPDX-License-Identifier: AGPL-3.0-or-later
//! Egress proxy: the only way out of a workspace.
//!
//! Every guest connection reaches the host as a yamux stream on the workspace's route (a per-workspace
//! named pipe or Unix socket, `puddle-ipc`), carried by the guest agent (`puddle-agent-proto`).
//! [`Proxy::serve_route`] accepts the agent's sessions on that route; each proxied stream goes
//! through these steps:
//!
//! 1. **Head**: at most 64 KiB (`431` over it) within [`ProxyConfig::head_timeout`] (`408`).
//! 2. **Target**: `CONNECT host:port` or an absolute-form `http://` request; the host is
//!    normalised into a [`puddle_types::Host`] (`puddle_netpolicy::normalise_host`: IDNA, LDH,
//!    canonical IPs); anything else is a `400`. A literal address or a name that is blocked by
//!    itself (toggle off, Puddle's own endpoint) is refused here, before the rules.
//! 3. **Decision**: the [`puddle_types::Policy`] decides on the name before it is resolved
//!    (R-10). Deny, pending and blocked are a `403` that says which, with an
//!    `x-puddle-decision` header (and `x-puddle-pending: <id>` / `x-puddle-blocked: <reason>`);
//!    a policy error is a `503`: the proxy fails closed.
//! 4. **Addresses**: an allowed name is resolved once; every address goes through the
//!    [`AddressCheck`] (`puddle_netpolicy::NetPolicy`: address classes, local toggles, Puddle's
//!    own endpoints) and only an address that passed is connected to. A local address needs its
//!    toggle on and an exact allow of the name or of the address itself, unless "wildcards
//!    reach local addresses" is on (R-14); a block names the toggle that would allow it.
//! 5. **Relay**: `CONNECT` is spliced both ways, an abort on either side reaching the other as a
//!    reset. A plain-HTTP request is rebuilt from its parsed parts (`Host` set to the checked
//!    target, its body framed exactly) and sent on an upstream connection to that host. A guest
//!    connection may carry more plain-HTTP requests after it (keep-alive): each one goes through
//!    steps 2 to 6 on its own, and reuses the upstream connection only for the same host and port
//!    and an address its own checks let through, so nothing unchecked rides along.
//!    A tunnel that carries plain HTTP (Node `fetch` and Yarn Berry send `http://` as
//!    `CONNECT host:80`) is decided and relayed like any tunnel; only its first request line is
//!    read, for the audit.
//!    A `CONNECT` to a name a workspace has a [`Termination`] for, on port 443, is different: the
//!    proxy answers the guest's TLS handshake itself with a leaf from the workspace's CA, parses
//!    each request, asks the [`Injector`] what to do, swaps the workspace's [`StandIns`] for their
//!    real values in the headers, and sends it over its own verified TLS connection to the real
//!    server ([`Proxy::with_termination`], [`terminate`]).
//! 6. **Audit**: every connection, and every plain-HTTP request, that got as far as a destination
//!    ends as one
//!    [`puddle_types::ConnectionEvent`] (decision, reason, rule or pending row, address connected
//!    to, method and path of a plain-HTTP request or of a tunnel's first HTTP request, bytes each
//!    way) handed to the
//!    [`puddle_types::ConnectionLog`] set with [`Proxy::with_connection_log`] (the store, R-24).
//!
//! The same route also carries the `resolve` lookups of the guest's stub DNS (tools that ignore
//! the proxy settings): the rules decide the name, a name nothing allows is never looked up
//! anywhere, and nothing is recorded (`docs/spec/rules.md` §6).
//!
//! The workspace is the route's, never anything the guest says. Each workspace has a cap on
//! open connections and each route on agent sessions ([`ProxyConfig`]), far above what real tools
//! open.
//!
//! [`PullProxy`] is the other way out: the loopback listener for Puddle's own image pulls
//!, with a per-run token instead of a route, and the address guard without the rules.
//!
//! # Features
//!
//! - `testing`: in-memory doubles ([`testing::StaticPolicy`], [`testing::AnyAddress`],
//!   [`testing::StaticResolver`], [`testing::CollectingConnectionLog`]) for tests. Never use
//!   them in product code.
//! - `fuzzing`: the parsers a guest's first bytes reach, behind entry points that check their own
//!   invariants (`fuzzing`), for the cargo-fuzz targets. Never use it in product code.
#![forbid(unsafe_code)]
#![warn(clippy::wildcard_enum_match_arm)]

mod coalesce;
mod counted;
mod destination;
#[cfg(feature = "fuzzing")]
pub mod fuzzing;
mod http;
mod lane;
mod lookahead;
mod opened;
mod plain;
mod probe;
mod proxy;
mod pull;
mod records;
mod request_target;
mod resolve;
mod route;
mod ssh;
pub mod ssh_agent;
mod ssh_git;
mod tap;
pub mod terminate;
#[cfg(feature = "testing")]
pub mod testing;
mod token_gate;
mod upstream;

pub use coalesce::Coalescing;
pub use destination::{AddressCheck, AddressVerdict, BoxFuture, Resolver, SystemResolver};
pub use probe::{PortProbe, TcpPortProbe};
pub use proxy::{Proxy, ProxyConfig, WorkspaceHandler};
pub use pull::{ProxyUrl, PullProxy, PullRoute, PullToken, default_pull_access};
pub use records::{RecordError, RecordResolver, Records, SystemRecords};
pub use route::Route;
pub use ssh_git::{
    GitService, GitSsh, GitSshAccount, GitSshAccounts, GitSshCommand, GitSshContext, GitSshFailure,
    GitSshGreeting, GitSshHostKey, GitSshHostKeys, GitSshHttps, GitSshKeyError, GitSshLimits,
    GitSshStream, GitSshUpstream, git_ssh_built_in_hosts,
};
pub use terminate::{
    AnswerHead, AnswerRewriter, BodyField, BodyFormat, DEFAULT_TERMINATED_HOSTS, Exchange,
    ExchangeRewriter, FieldKind, ForeignCredentialWarning, HeaderError, InjectContext,
    InjectDecision, InjectRefusal, InjectedHeader, Injection, Injector, Interception, LEARNED_CAP,
    LEARNED_TTL, MAX_EXCHANGE_BODY, NoInjection, PassThrough, PatternError, Placement, RequestRule,
    RequestRules, RequestView, Rewrite, SecretValue, StandIn, StandInError, StandInOrigin,
    StandIns, Termination, TerminationSet, TerminationSource, Terminations, TokenBody,
    TokenBodyError, Unauthorized, Want, secret_stand_in,
};
pub use upstream::Upstream;
