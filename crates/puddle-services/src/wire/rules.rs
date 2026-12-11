// SPDX-License-Identifier: AGPL-3.0-or-later
//! Rules and pending requests on the wire (docs/spec/rules.md).

use std::time::Duration;

use puddle_store as store;
use puddle_types::{UserSetId, WorkspaceId};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::error::ApiError;

// ---------------------------------------------------------------------------------------------
// Rules and pending requests (docs/spec/rules.md)

/// Allow or deny.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// Let the connection through.
    Allow,
    /// Refuse it.
    Deny,
}

impl From<store::Effect> for Effect {
    fn from(effect: store::Effect) -> Self {
        match effect {
            store::Effect::Allow => Self::Allow,
            store::Effect::Deny => Self::Deny,
        }
    }
}

impl From<Effect> for store::Effect {
    fn from(effect: Effect) -> Self {
        match effect {
            Effect::Allow => Self::Allow,
            Effect::Deny => Self::Deny,
        }
    }
}

/// Who made a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Actor {
    /// The `puddle` command line.
    Cli,
    /// The desktop UI.
    Ui,
    /// The HTTP API.
    Api,
    /// Puddle itself (expiry, workspace deletion).
    System,
    /// A workspace create, or adding a repository: it allows the host of the repository.
    WorkspaceCreate,
}

impl Actor {
    /// Builds the wire form from the store.
    ///
    /// # Errors
    /// An invalid-request or internal [`ApiError`].
    pub fn from_store(actor: store::Actor) -> Result<Self, ApiError> {
        Ok(match actor {
            store::Actor::Cli => Self::Cli,
            store::Actor::Ui => Self::Ui,
            store::Actor::Api => Self::Api,
            store::Actor::System => Self::System,
            store::Actor::WorkspaceCreate => Self::WorkspaceCreate,
            other => {
                return Err(ApiError::internal(&format_args!(
                    "unmapped actor {other:?}"
                )));
            }
        })
    }
}

/// Where a pending request is in its life (R-12).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PendingState {
    /// Waiting for the user.
    Requested,
    /// Approved.
    Allowed,
    /// Denied.
    Denied,
    /// Closed without a decision.
    Expired,
}

impl From<store::PendingState> for PendingState {
    fn from(state: store::PendingState) -> Self {
        match state {
            store::PendingState::Requested => Self::Requested,
            store::PendingState::Allowed => Self::Allowed,
            store::PendingState::Denied => Self::Denied,
            store::PendingState::Expired => Self::Expired,
        }
    }
}

/// A connection that matched no rule and waits for the user (R-10).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PendingRequest {
    /// Row id, never reused.
    pub id: i64,
    /// The requesting workspace.
    pub workspace: WorkspaceId,
    /// The requested host: a normalised name (punycode, lower case) or an IP literal. Untrusted
    /// (it comes from the guest): escape it when rendering.
    pub host: String,
    /// The requested port.
    pub port: u16,
    /// Epoch ms of the first request.
    pub first_seen: u64,
    /// Epoch ms of the latest request.
    pub last_seen: u64,
    /// How many requests the row stands for.
    pub attempts: u64,
    /// Where the row is in its life.
    pub state: PendingState,
    /// Epoch ms it was decided or expired.
    #[schema(required = true)]
    pub decided_at: Option<u64>,
    /// Who closed it.
    #[schema(required = true)]
    pub decided_by: Option<Actor>,
    /// The rule that decided it.
    #[schema(required = true)]
    pub rule_id: Option<i64>,
    /// The rule set whose entry decided it (`system`, `builtin:<slug>`, `user:<id>`), when one
    /// did.
    #[schema(required = true)]
    pub rule_set: Option<String>,
    /// The program in the guest that asked first, as the guest agent named it (`pip`, `node`,
    /// `curl`). A display hint a guest can fake, never used by a rule; escape it when
    /// rendering. `null` when the agent named none, and for a request from before Puddle
    /// recorded it.
    #[schema(required = true)]
    pub program: Option<String>,
    /// For an open request to a local destination (host loopback, private network, link-local,
    /// metadata, special) whose toggle is off in this workspace: the toggle that blocks approval.
    /// An allow rule would not let the connection through until the toggle is on. `null`
    /// otherwise, and always for a closed request.
    #[schema(required = true)]
    pub blocked_by: Option<puddle_types::LocalCategory>,
    /// For an open request to an IP literal on the company network, whether or not its toggle is
    /// on: what put the address there (`pac_direct`, `dns_suffix`, `private_access_cgnat` or
    /// `vpn_route`). `null` otherwise. A client that reads the address ranges itself needs it to
    /// tell a company address from the plain range it also falls in.
    #[schema(required = true, value_type = Option<puddle_types::CompanySignal>)]
    pub company_signal: Option<String>,
    /// Whether the name resolved to a local address: only an exact allow decides
    /// it, so approving with a suffix or into a rule set is refused (rules spec R-16). A client
    /// offers only the exact choice for an open one.
    pub exact_only: bool,
    /// Whether the suffix rule `*.<registrable domain>` would be accepted. `false` when that
    /// suffix covers names anyone can register (`*.amazonaws.com`) or the host is an IP literal:
    /// approving with it is refused (422), so a client offers only the exact choice.
    pub suffix_offer_accepted: bool,
    /// What the request is for, when the host is one an editor or SSH client is known to use
    /// (`VS Code server download` for `update.code.visualstudio.com`). Puddle allows none of these
    /// hosts by itself (rules spec R-41), so the first use of an editor waits here. `null` for
    /// any other host.
    #[schema(required = true)]
    pub purpose: Option<String>,
}

impl PendingRequest {
    /// Builds the wire form from the store.
    ///
    /// # Errors
    /// An invalid-request [`ApiError`] (422) when a value is not valid.
    pub fn from_store(row: store::PendingRow) -> Result<Self, ApiError> {
        let store::PendingRow {
            id,
            workspace,
            host,
            port,
            first_seen,
            last_seen,
            attempts,
            state,
            decided_at,
            decided_by,
            rule_id,
            rule_set,
            program,
            exact_only,
        } = row;
        let suffix_offer_accepted = store::suffix_offer_accepted(&host);
        let purpose = store::host_purpose(&host).map(str::to_owned);
        Ok(Self {
            id: id.get(),
            workspace,
            host: host.to_string(),
            port,
            first_seen,
            last_seen,
            attempts,
            state: state.into(),
            decided_at,
            decided_by: decided_by.map(Actor::from_store).transpose()?,
            rule_id: rule_id.map(puddle_types::RuleId::get),
            rule_set,
            program: program.map(|p| p.to_string()),
            blocked_by: None,
            company_signal: None,
            exact_only,
            suffix_offer_accepted,
            purpose,
        })
    }
}

/// Pending requests, most recent first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PendingList {
    /// The requests.
    pub requests: Vec<PendingRequest>,
}

/// Recorded requests of one pending request that share a method and path (R-24, R-26).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PendingRequestGroup {
    /// The HTTP method, where Puddle read a request line (plain HTTP). `null` for a connection
    /// whose request Puddle did not read, such as HTTPS before an approval. Untrusted (it comes
    /// from the guest): escape it when rendering.
    #[schema(required = true)]
    pub method: Option<String>,
    /// The path, cut to 1 KiB, without query string. `null` where `method` is. Untrusted: escape
    /// it when rendering, and treat a long segment as possibly secret.
    #[schema(required = true)]
    pub path: Option<String>,
    /// Whether `path` was cut to fit.
    pub path_truncated: bool,
    /// How many recorded requests this group stands for.
    pub count: u64,
    /// Epoch ms of the latest one.
    pub last_ts: u64,
}

/// The requests behind a pending request, as far as they were recorded: no header, query string or
/// body is ever recorded. A request the per-second record limit dropped, or the sweep merged, is
/// not in it, so the counts can be lower than the request's `attempts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PendingRequestList {
    /// At most 50 groups, newest first.
    pub groups: Vec<PendingRequestGroup>,
    /// How many more groups there were.
    pub more: u64,
}

impl From<store::PendingRequests> for PendingRequestList {
    fn from(list: store::PendingRequests) -> Self {
        Self {
            groups: list
                .groups
                .into_iter()
                .map(|g| PendingRequestGroup {
                    method: g.method,
                    path: g.path,
                    path_truncated: g.path_truncated,
                    count: g.count,
                    last_ts: g.last_ts,
                })
                .collect(),
            more: list.more,
        }
    }
}

/// Open requests that share a registrable domain (R-18). Grouping is for display only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InboxGroup {
    /// `example.co.uk`, or the IP literal.
    pub registrable_domain: String,
    /// Open requests, most recent first.
    pub requests: Vec<PendingRequest>,
}

/// The inbox: open requests grouped by registrable domain, most recent group first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Inbox {
    /// The groups.
    pub groups: Vec<InboxGroup>,
    /// The most open requests Puddle lists for one workspace. A workspace with this many has a
    /// full list: a new host it asks about is answered as waiting but gets no row until the user
    /// answers some (rules spec R-45).
    pub open_limit: u64,
    /// Connections a rule allowed in the user's workspaces since `since`. Counted in memory, so
    /// it starts again at zero when Puddle restarts.
    pub allowed_today: u64,
    /// The start of the UTC day `allowed_today` counts, in milliseconds since the epoch.
    pub since: u64,
}

/// Which workspaces a rule applies to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RuleScope {
    /// Every workspace.
    Global,
    /// One workspace.
    Workspace {
        /// The workspace.
        workspace: WorkspaceId,
    },
    /// An entry of a rule set you made: it applies wherever the set is on, and your own global
    /// and workspace rules decide first.
    Set {
        /// The set's number (its id is `user:<set>`).
        set: i64,
    },
}

impl RuleScope {
    /// Builds the wire form from the store.
    ///
    /// # Errors
    /// An invalid-request or internal [`ApiError`].
    pub fn from_store(scope: store::Scope) -> Result<Self, ApiError> {
        Ok(match scope {
            store::Scope::Global => Self::Global,
            store::Scope::Workspace(workspace) => Self::Workspace { workspace },
            store::Scope::Set(set) => Self::Set { set: set.get() },
            other => {
                return Err(ApiError::internal(&format_args!(
                    "unmapped scope {other:?}"
                )));
            }
        })
    }
}

impl From<RuleScope> for store::Scope {
    fn from(scope: RuleScope) -> Self {
        match scope {
            RuleScope::Global => Self::Global,
            RuleScope::Workspace { workspace } => Self::Workspace(workspace),
            RuleScope::Set { set } => Self::Set(UserSetId::from_stored(set)),
        }
    }
}

/// How a rule's pattern matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PatternKind {
    /// The identical host.
    Exact,
    /// Every name below the host, never the host itself (`*.example.com`).
    Suffix,
}

/// A rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Rule {
    /// Row id, never reused.
    pub id: i64,
    /// Global or one workspace.
    pub scope: RuleScope,
    /// `example.com` (exact) or `*.example.com` (suffix).
    pub pattern: String,
    /// Exact or suffix.
    pub pattern_kind: PatternKind,
    /// Allow or deny.
    pub effect: Effect,
    /// Epoch ms from which the rule no longer matches; `null` is permanent.
    #[schema(required = true)]
    pub expires_at: Option<u64>,
    /// Epoch ms.
    pub created_at: u64,
    /// Who created it.
    pub created_by: Actor,
    /// The pending request it was decided from.
    #[schema(required = true)]
    pub source_pending_id: Option<i64>,
    /// Whether the rule takes part in decisions. A rule that is off is kept and never matches.
    pub enabled: bool,
    /// How the rule ranks against the others that match, 1 to 9: the highest precedence decides,
    /// even over a more specific rule.
    pub precedence: u8,
}

impl Rule {
    /// Builds the wire form from the store.
    ///
    /// # Errors
    /// An invalid-request [`ApiError`] (422) when a value is not valid.
    pub fn from_store(rule: store::Rule) -> Result<Self, ApiError> {
        let store::Rule {
            id,
            user: _,
            scope,
            pattern,
            effect,
            expires_at,
            created_at,
            created_by,
            source_pending_id,
            enabled,
            precedence,
        } = rule;
        Ok(Self {
            id: id.get(),
            scope: RuleScope::from_store(scope)?,
            pattern_kind: match pattern.kind() {
                puddle_types::PatternKind::Exact => PatternKind::Exact,
                puddle_types::PatternKind::Suffix => PatternKind::Suffix,
            },
            pattern: wire_pattern(&pattern.to_string()),
            effect: effect.into(),
            expires_at,
            created_at,
            created_by: Actor::from_store(created_by)?,
            source_pending_id: source_pending_id.map(puddle_types::PendingId::get),
            enabled,
            precedence: precedence.get(),
        })
    }
}

/// Every rule, expired ones the sweeper hasn't removed yet included.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RuleList {
    /// The rules.
    pub rules: Vec<Rule>,
}

/// Whether an approval or denial covers only the request's workspace or every workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScopeChoice {
    /// Only the request's workspace (the default).
    #[default]
    Workspace,
    /// Every workspace.
    Global,
}

/// The choices of an approve or deny (R-15). Each one left out stays at its narrowest default:
/// this workspace, the exact host, permanent.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DecisionRequest {
    /// This workspace (default) or every workspace.
    #[serde(default)]
    pub scope: ScopeChoice,
    /// Put the rule into this rule set of yours (the number of `user:<id>`) instead: it then
    /// applies wherever the set is on. `scope` must be left at `workspace`. The set must be on
    /// for the request's workspace.
    #[serde(default)]
    pub rule_set: Option<i64>,
    /// A suffix of the host (`example.com` or `*.example.com`) to cover every
    /// name under it; left out or `null` means the exact host. A public suffix is refused.
    #[serde(default)]
    pub suffix: Option<String>,
    /// Seconds until the rule expires; left out or `null` is permanent.
    #[serde(default)]
    #[schema(minimum = 1)]
    pub expires_in_secs: Option<u64>,
}

impl DecisionRequest {
    /// Checks the request and converts it to its resolution.
    ///
    /// # Errors
    /// An invalid-request [`ApiError`] (422) when a value is not valid.
    pub fn into_resolution(self, effect: Effect) -> Result<store::Resolution, ApiError> {
        let Self {
            scope,
            rule_set,
            suffix,
            expires_in_secs,
        } = self;
        let mut resolution = match effect {
            Effect::Allow => store::Resolution::allow(),
            Effect::Deny => store::Resolution::deny(),
        };
        resolution.scope = match (scope, rule_set) {
            (ScopeChoice::Workspace, None) => store::ScopeChoice::Workspace,
            (ScopeChoice::Global, None) => store::ScopeChoice::Global,
            (ScopeChoice::Workspace, Some(set)) => {
                store::ScopeChoice::Set(UserSetId::from_stored(set))
            }
            (ScopeChoice::Global, Some(_)) => {
                return Err(ApiError::invalid(
                    "rule_set: a rule set's entry applies wherever the set is on; leave scope out",
                ));
            }
        };
        resolution.pattern = match suffix {
            None => store::PatternChoice::Exact,
            Some(text) => {
                let (_, base) = normalise_pattern("suffix", &text)?;
                store::PatternChoice::Suffix(base)
            }
        };
        resolution.expires_in = expires_in_secs.map(Duration::from_secs);
        Ok(resolution)
    }
}

/// What an approve or deny did (R-16, R-17).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct DecisionOutcome {
    /// The request, now decided.
    pub request: PendingRequest,
    /// The rule created.
    pub rule: Rule,
    /// Other open requests the new rule closed the same way.
    pub also_closed: Vec<i64>,
}

impl DecisionOutcome {
    /// Builds the wire form from the store.
    ///
    /// # Errors
    /// An invalid-request [`ApiError`] (422) when a value is not valid.
    pub fn from_store(decided: store::Decided) -> Result<Self, ApiError> {
        let store::Decided {
            row,
            rule,
            also_closed,
        } = decided;
        Ok(Self {
            request: PendingRequest::from_store(row)?,
            rule: Rule::from_store(rule)?,
            also_closed: also_closed
                .into_iter()
                .map(puddle_types::PendingId::get)
                .collect(),
        })
    }
}

/// What taking back a decision did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct UndoOutcome {
    /// The rule that was deleted.
    pub rule: Rule,
    /// The requests that are open again, each as a new row in its old place.
    pub reopened: Vec<PendingRequest>,
}

/// A rule to create directly (not from a pending request).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewRuleRequest {
    /// Global or one workspace.
    pub scope: RuleScope,
    /// `example.com` (exact), or `*.example.com` (suffix; a public suffix is
    /// refused).
    pub pattern: String,
    /// Allow or deny.
    pub effect: Effect,
    /// Epoch ms from which the rule no longer matches; left out or `null` is permanent.
    #[serde(default)]
    pub expires_at: Option<u64>,
    /// 1 to 9, higher wins. Left out: the default of the group the rule goes into, else 5.
    #[serde(default)]
    pub precedence: Option<u8>,
    /// Confirms that a suffix on a provider's shared name (`*.blob.core.windows.net`) covers every
    /// account of that provider, including other people's. Needed for such a suffix, which only
    /// a rule for one workspace may hold. Left out: `false`.
    #[serde(default)]
    pub confirm_provider_suffix: bool,
}

/// A precedence a client sent, checked: 1 to 9.
///
/// # Errors
/// An invalid-request [`ApiError`] (422) when a value is not valid.
pub fn checked_precedence(value: Option<u8>) -> Result<Option<store::Precedence>, ApiError> {
    value
        .map(|value| {
            store::Precedence::new(value)
                .map_err(|err| ApiError::invalid(format!("precedence: {err}")))
        })
        .transpose()
}

impl NewRuleRequest {
    /// The rule and the precedence the client named, if it named one.
    ///
    /// # Errors
    /// An invalid-request [`ApiError`] (422) when a value is not valid.
    pub fn into_new_rule(self) -> Result<(store::NewRule, Option<store::Precedence>), ApiError> {
        let Self {
            scope,
            pattern,
            effect,
            expires_at,
            precedence,
            confirm_provider_suffix,
        } = self;
        let precedence = checked_precedence(precedence)?;
        let (suffix, base) = normalise_pattern("pattern", &pattern)?;
        let text = if suffix { format!(".{base}") } else { base };
        let new = store::NewRule {
            scope: scope.clone().into(),
            pattern: parse_rule_pattern(&text, &scope, confirm_provider_suffix)?,
            effect: effect.into(),
            expires_at,
            created_by: store::Actor::Api,
        };
        Ok((new, precedence))
    }
}

/// What a rule says after an edit: the whole of it, so a body that leaves a field out is refused
/// and never reads as a change. The rule keeps its id, creator, creation time and switch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateRuleRequest {
    /// Global, one workspace, or a rule set of yours.
    pub scope: RuleScope,
    /// `example.com` (exact), or `*.example.com` (suffix; a public suffix is
    /// refused).
    pub pattern: String,
    /// Allow or deny.
    pub effect: Effect,
    /// Epoch ms in the future from which the rule no longer matches; `null` is permanent.
    /// Required, so an empty body never makes a rule permanent.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    pub expires_at: Option<u64>,
    /// 1 to 9, higher wins. Left out: the rule keeps its precedence.
    #[serde(default)]
    pub precedence: Option<u8>,
    /// Confirms that a suffix on a provider's shared name (`*.blob.core.windows.net`) covers every
    /// account of that provider, including other people's. Needed for such a suffix, which only
    /// a rule for one workspace may hold. Left out: `false`.
    #[serde(default)]
    pub confirm_provider_suffix: bool,
}

impl UpdateRuleRequest {
    /// Checks the request and converts it to its edit.
    ///
    /// # Errors
    /// An invalid-request [`ApiError`] (422) when a value is not valid.
    pub fn into_edit(self) -> Result<store::RuleEdit, ApiError> {
        let Self {
            scope,
            pattern,
            effect,
            expires_at,
            precedence,
            confirm_provider_suffix,
        } = self;
        let (suffix, base) = normalise_pattern("pattern", &pattern)?;
        let text = if suffix { format!(".{base}") } else { base };
        Ok(store::RuleEdit {
            pattern: parse_rule_pattern(&text, &scope, confirm_provider_suffix)?,
            scope: scope.into(),
            effect: effect.into(),
            expires_at,
            precedence: checked_precedence(precedence)?,
        })
    }
}

/// Parses a rule's pattern. A provider's shared suffix is accepted only for one workspace and
/// only when the client confirmed it (R-4); the refusal says what is accepted.
fn parse_rule_pattern(
    text: &str,
    scope: &RuleScope,
    confirmed: bool,
) -> Result<store::Pattern, ApiError> {
    match store::Pattern::parse(text) {
        Err(store::PatternError::ProviderSuffix(base)) => {
            if !matches!(scope, RuleScope::Workspace { .. }) {
                return Err(ApiError::invalid(format!(
                    "pattern: `*.{base}` covers every account of its provider, including other people's, so only a rule for one workspace may use it; pick a workspace, or allow your own account such as `*.myaccount.{base}`"
                )));
            }
            if !confirmed {
                return Err(ApiError::invalid(format!(
                    "pattern: `*.{base}` covers every account of its provider, including other people's; confirm it (confirm_provider_suffix) to allow it for this workspace, or allow your own account such as `*.myaccount.{base}`"
                ))
                .at_field(crate::error::ErrorField::ConfirmProviderSuffix));
            }
            store::Pattern::parse_provider(text)
        }
        other => other,
    }
    .map_err(|err| ApiError::invalid(format!("pattern: {err}")))
}

/// A pattern as the contract spells it: a suffix is `*.example.com`, never the store's
/// `.example.com`, so every endpoint, the audit and the request rules share one spelling.
pub(super) fn wire_pattern(stored: &str) -> String {
    match stored.strip_prefix('.') {
        Some(rest) => format!("*.{rest}"),
        None => stored.to_owned(),
    }
}

/// Normalises what a person typed as a rule pattern or suffix, with the proxy's own normaliser, so
/// a rule matches exactly what the proxy will look up. Returns whether it was written as a suffix
/// (`*.example.com`) and the normalised host: lower case, Unicode to punycode,
/// one trailing dot dropped, IPv6 in its canonical form. Surrounding whitespace is ignored.
///
/// URLs, ports and anything else that is not a host are refused with a message that starts with
/// `field`, so a client can show it next to that field.
pub(super) fn normalise_pattern(field: &str, input: &str) -> Result<(bool, String), ApiError> {
    let text = input.trim();
    let (suffix, rest) = match text.strip_prefix("*.") {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let refuse = |reason: &str| Err(ApiError::invalid(format!("{field}: {reason}")));
    if rest.starts_with('.') {
        return refuse("write a suffix as `*.example.com`");
    }
    if rest.contains('/') || rest.contains('@') || rest.contains('?') || rest.contains('#') {
        return refuse("give a host name, not a URL");
    }
    if let Some((host, port)) = rest.rsplit_once(':')
        && !host.contains(':')
        && !host.is_empty()
        && !port.is_empty()
        && port.bytes().all(|b| b.is_ascii_digit())
    {
        return refuse("a rule covers every port, leave the port out");
    }
    let target = puddle_netpolicy::normalise_host(rest)
        .map_err(|err| ApiError::invalid(format!("{field}: {err}")))?;
    Ok((suffix, target.host().to_string()))
}

/// Switch a rule on or off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RuleEnabledRequest {
    /// `true` to switch the rule on, `false` to switch it off. Off keeps the rule and its place.
    pub enabled: bool,
}

/// A rule's new expiry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RuleExpiryRequest {
    /// Epoch ms in the future, or `null` to make the rule permanent. Required, so an empty body
    /// never makes a rule permanent.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    pub expires_at: Option<u64>,
}
