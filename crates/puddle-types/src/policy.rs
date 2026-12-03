// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the proxy asks the rules engine, and what it gets back (`docs/spec/rules.md` R-9, R-14).
//!
//! The proxy depends on [`Policy`]; the store implements it; the host program wires
//! them. Neither crate depends on the other.

use std::fmt;

use crate::{CompanySignal, Host, LocalCategory, Program, WorkspaceId};

/// Declares a row id: an `i64` the store handed out, held in a private field so a count, a
/// port or the id of another table cannot stand in for it.
macro_rules! row_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(i64);

        impl $name {
            /// The id as stored.
            #[must_use]
            pub fn get(self) -> i64 {
                self.0
            }

            /// An id read back from where it was handed out: a database row, a URL path, a
            /// stored entry's name.
            #[must_use]
            pub fn from_stored(id: i64) -> Self {
                Self(id)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }
    };
}

row_id! {
    /// A rule's row id. Never reused.
    ///
    /// The field is private: read an id back with [`RuleId::from_stored`].
    ///
    /// ```compile_fail
    /// let _ = puddle_types::RuleId(1);
    /// ```
    RuleId
}

row_id! {
    /// A pending request's row id. Never reused.
    ///
    /// ```compile_fail
    /// let _ = puddle_types::PendingId(1);
    /// ```
    PendingId
}

row_id! {
    /// The row id of a rule set the user made. Never reused.
    ///
    /// ```
    /// use puddle_types::{RuleSetId, UserSetId};
    /// assert_eq!(RuleSetId::User(UserSetId::from_stored(3)).to_string(), "user:3");
    /// ```
    UserSetId
}

row_id! {
    /// A request rule's row id. Never reused. Not a [`RuleId`]: request rules live in their own
    /// table, so the two never name the same row.
    RequestRuleId
}

/// A rule set: a named bundle of entries switched on or off as one (`docs/spec/rules.md` §7).
///
/// Written `system`, `builtin:<slug>` or `user:<id>` on the wire and in the audit.
///
/// ```
/// use puddle_types::RuleSetId;
/// assert_eq!(RuleSetId::System.to_string(), "system");
/// assert_eq!(RuleSetId::BuiltIn("github").to_string(), "builtin:github");
/// assert_eq!(RuleSetId::User(puddle_types::UserSetId::from_stored(3)).to_string(), "user:3");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum RuleSetId {
    /// "System managed": the hosts Puddle allows because of the user's own setup choices
    /// (the browser editor server, direct SSH). Never switched by hand, only derived.
    System,
    /// A set that ships with Puddle, by its stable slug.
    BuiltIn(&'static str),
    /// A set the user made, by its row id.
    User(UserSetId),
}

impl fmt::Display for RuleSetId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::System => f.write_str("system"),
            Self::BuiltIn(slug) => write!(f, "builtin:{slug}"),
            Self::User(id) => write!(f, "user:{id}"),
        }
    }
}

/// How a rule's pattern matched the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PatternKind {
    /// The identical normalised host or IP literal.
    Exact,
    /// A `.example.com` suffix.
    Suffix,
}

/// What became of a request that matched no rule (R-10, R-11, R-45).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingOutcome {
    /// A new pending row was written.
    New(PendingId),
    /// An open row for the same `(workspace, host, port)` already existed; it was updated.
    Repeat(PendingId),
    /// The workspace already holds as many waiting requests as the store keeps (R-45), so this
    /// new host got no row of its own. It is answered like any waiting request, never denied,
    /// and gets a row when it asks again with room made.
    Unlisted,
}

impl PendingOutcome {
    /// The pending row, if one exists.
    #[must_use]
    pub fn pending_id(self) -> Option<PendingId> {
        match self {
            Self::New(id) | Self::Repeat(id) => Some(id),
            Self::Unlisted => None,
        }
    }
}

/// The engine's answer for one request (R-9).
///
/// `Pending` means the connection is refused now (R-10) and the request waits in the inbox.
///
/// `Allow` and `Deny` are the user's own rules; `SetAllow` and `SetDeny` are entries of a rule
/// set (R-36 to R-43).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Decision {
    /// An allow rule decided.
    Allow {
        /// The deciding rule.
        rule_id: RuleId,
        /// How it matched; the proxy needs this for local destinations (R-14).
        pattern: PatternKind,
    },
    /// A deny rule decided.
    Deny {
        /// The deciding rule.
        rule_id: RuleId,
        /// How it matched.
        pattern: PatternKind,
    },
    /// A rule set's allow decided: none of the user's own rules matched (R-39). For local
    /// destinations it counts like a wildcard allow, whatever its pattern (R-42).
    SetAllow {
        /// The set.
        set: RuleSetId,
        /// The entry's rule row, for a set the user made; built-in and system entries have none.
        rule_id: Option<RuleId>,
        /// How it matched.
        pattern: PatternKind,
    },
    /// A rule set's deny decided (R-39).
    SetDeny {
        /// The set.
        set: RuleSetId,
        /// The entry's rule row, for a set the user made; a built-in deny set's entries have none.
        rule_id: Option<RuleId>,
        /// How it matched.
        pattern: PatternKind,
    },
    /// No rule decided.
    Pending(PendingOutcome),
    /// Refused whatever the rules say (R-14, F-8). Never approvable: no pending row is
    /// written and nothing in the inbox can change it; the reason names what would.
    Blocked {
        /// Why.
        reason: BlockReason,
    },
}

impl Decision {
    /// Whether the connection may go ahead.
    #[must_use]
    pub fn is_allow(&self) -> bool {
        matches!(self, Self::Allow { .. } | Self::SetAllow { .. })
    }

    /// The rule set that decided, if a set's entry did.
    #[must_use]
    pub fn rule_set(&self) -> Option<RuleSetId> {
        match self {
            Self::SetAllow { set, .. } | Self::SetDeny { set, .. } => Some(*set),
            _ => None,
        }
    }
}

/// Why a request was [`Decision::Blocked`]. Each has its audit `reason` code ([`Self::code`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BlockReason {
    /// SSH to a Git host's name that the proxy does not serve (audit reason `ssh_unsupported`).
    SshUnsupported,
    /// UDP other than DNS is not supported: the workspace's capture rules refused the datagram
    /// at once and the agent reported where it was going (audit reason `udp_unsupported`).
    UdpUnsupported,
    /// IPv6 is not supported: the workspace's capture rules refused the connection at once and
    /// the agent reported where it was going (audit reason `ipv6_unsupported`). Never pending,
    /// never approvable.
    Ipv6Unsupported,
    /// The destination is one of Puddle's own endpoints (`puddle_endpoint`).
    PuddleEndpoint,
    /// Every address of the destination is local and the checker has no toggles to offer
    /// (`local_address`): the fail-closed fallback of a proxy without a toggle-aware address
    /// check. With toggles, the reason is [`Self::LocalToggle`].
    LocalAddress,
    /// The destination is in a local category whose toggle is off (R-14;
    /// `toggle:<category>`). When several categories are off, this names the first one in
    /// [`LocalCategory::ALL`] order; the block message lists them all.
    LocalToggle(LocalCategory),
    /// The destination is local and Puddle could not read the settings that say whether it may
    /// be reached, so every local destination stays blocked (`settings_unreadable`). Fixing the
    /// settings lifts it; no toggle does.
    SettingsUnreadable,
    /// The destination is on the company network (found by the named signal) and its toggle is
    /// off (`toggle:company_network`).
    CompanyNetwork(CompanySignal),
}

impl BlockReason {
    /// The audit `reason` code (R-24).
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::SshUnsupported => "ssh_unsupported",
            Self::UdpUnsupported => "udp_unsupported",
            Self::Ipv6Unsupported => "ipv6_unsupported",
            Self::PuddleEndpoint => "puddle_endpoint",
            Self::LocalAddress => "local_address",
            Self::LocalToggle(category) => category.audit_reason(),
            Self::SettingsUnreadable => "settings_unreadable",
            Self::CompanyNetwork(_) => LocalCategory::CompanyNetwork.audit_reason(),
        }
    }
}

impl fmt::Display for BlockReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

/// What the guest said it is about to speak, when the proxy knows (F-8). A plain `CONNECT`
/// carries no hint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ProtocolHint {
    /// A plain-HTTP request in absolute form.
    Http,
    /// SSH, from the agent's `connect` stream (`ProxyCommand`).
    Ssh,
}

/// Whether suffix allow rules count for this request (R-14).
///
/// After resolving an allowed name to a local address whose toggle is on, the proxy asks again
/// with [`SuffixAllows::Ignore`] unless "wildcards reach local addresses" is on or an exact rule
/// for the address allows it ([`Policy::lookup`]); the request then needs an exact allow, and
/// goes pending for the exact name otherwise. Suffix *deny* rules
/// always count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuffixAllows {
    /// Suffix allow rules decide as usual.
    Count,
    /// Suffix allow rules are treated as no match.
    Ignore,
}

/// One connection attempt as the proxy sees it: `(workspace, host, port)`, plus an optional
/// protocol hint. Non-exhaustive: build it with [`EgressRequest::new`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct EgressRequest {
    /// The workspace, from the route the connection arrived on.
    pub workspace: WorkspaceId,
    /// The normalised destination.
    pub host: Host,
    /// The destination port. Rules ignore it (R-2); pending rows and the audit record it.
    pub port: u16,
    /// What the guest said it will speak, if anything. Rules ignore it.
    pub protocol: Option<ProtocolHint>,
    /// The program in the guest that opened the connection, as the agent named it. A display
    /// hint the guest can fake: rules and decisions ignore it ([`Program`]).
    pub program: Option<Program>,
}

impl EgressRequest {
    /// A request with no protocol hint.
    #[must_use]
    pub fn new(workspace: WorkspaceId, host: Host, port: u16) -> Self {
        Self {
            workspace,
            host,
            port,
            protocol: None,
            program: None,
        }
    }

    /// The same request with a protocol hint.
    #[must_use]
    pub fn with_protocol(mut self, protocol: ProtocolHint) -> Self {
        self.protocol = Some(protocol);
        self
    }

    /// The same request with the program that opened it.
    #[must_use]
    pub fn with_program(mut self, program: Option<Program>) -> Self {
        self.program = program;
        self
    }
}

/// The engine could not decide. The proxy fails closed: it refuses the connection.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("policy unavailable: {reason}")]
pub struct PolicyError {
    /// What went wrong, without secret values.
    pub reason: String,
}

/// Decides egress requests. Implemented by the store, used by the proxy.
///
/// Calls may write to the database (pending rows), so async callers run them on a blocking
/// thread (`spawn_blocking`).
pub trait Policy: Send + Sync {
    /// Decides `request` at the current time.
    ///
    /// # Errors
    /// Returns [`PolicyError`] when the decision could not be made; treat it as a deny.
    fn decide(
        &self,
        request: &EgressRequest,
        suffix_allows: SuffixAllows,
    ) -> Result<Decision, PolicyError>;

    /// The rule that decides `request` now, without recording anything: `Some` allow or deny,
    /// or `None` when no rule matches. A miss never writes a pending row.
    ///
    /// The proxy asks it for every address an allowed name resolves to:
    /// - R-27: a deny for the address (an exact IP rule) excludes that address, whatever the
    ///   name's rules say, so a policy that holds IP rules must implement it;
    /// - R-14: after a wildcard allow, an exact allow of a resolved local address admits that
    ///   address.
    ///
    /// A policy with no IP rules answers `Ok(None)`; there is no default, so a wrapper that
    /// forwards only [`Self::decide`] does not compile and cannot drop the IP-deny rule.
    ///
    /// The proxy calls it on its runtime threads, once per resolved address, so it must answer
    /// from memory and never do I/O. A policy that needs I/O to decide belongs in [`Self::decide`],
    /// which the proxy calls on a blocking thread.
    ///
    /// # Errors
    /// Returns [`PolicyError`] when the rules could not be read; the proxy then refuses the
    /// connection (fails closed).
    fn lookup(
        &self,
        request: &EgressRequest,
        suffix_allows: SuffixAllows,
    ) -> Result<Option<Decision>, PolicyError>;

    /// The workspace's current name, for text shown to the user. The default knows none, and the
    /// caller then shows the id. It may read the database, like [`Self::decide`].
    fn workspace_name(&self, workspace: &WorkspaceId) -> Option<String> {
        let _ = workspace;
        None
    }
}

#[cfg(test)]
mod tests;
