// SPDX-License-Identifier: AGPL-3.0-or-later
//! The audit log's wire format (`docs/spec/rules.md` §5, ADR 0002).
//!
//! Every record is one variant of [`AuditRecord`], serialised by `serde_json` only (R-23), with
//! control characters escaped and the size caps of R-26 applied in [`AuditRecord::to_line`], the
//! one place a record becomes text. Nothing secret is representable: there are no header, body,
//! query-string or credential fields (R-25).

mod connection;
mod line;
use line::{cap_strings, encode, longest_string};
mod window;

pub use connection::ConnectionRecord;
pub(crate) use window::ConnectionWindow;

use puddle_types::{ConnectionDecision, ConnectionOrigin, UserSetId, request_path};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::pattern::Pattern;
use crate::pending::{PendingRow, PendingState};
use crate::rule::{Actor, Effect, Rule, Scope};

/// Longest audit line, in bytes (R-26).
pub const MAX_LINE_BYTES: usize = 4096;
/// Longest string field, in bytes, before the line cap applies (R-26).
pub const MAX_FIELD_BYTES: usize = 1024;

/// A record could not be turned into a line.
#[derive(Debug, thiserror::Error)]
pub enum AuditError {
    /// `serde_json` failed (it can't for these types; kept rather than panicking).
    #[error("audit record did not serialise: {0}")]
    Serialise(#[from] serde_json::Error),
    /// The record is over the line cap with every string already empty.
    #[error("audit record exceeds {MAX_LINE_BYTES} bytes without its strings")]
    TooLarge,
}

/// Which workspaces a rule in the audit applies to. Records written before the rename read
/// `sandbox` as `workspace`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleWireScope {
    /// Every workspace.
    Global,
    /// One workspace.
    #[serde(alias = "sandbox")]
    Workspace,
    /// An entry of a rule set the user made.
    Set,
}

impl From<&Scope> for RuleWireScope {
    fn from(scope: &Scope) -> Self {
        match scope {
            Scope::Global => Self::Global,
            Scope::Workspace(_) => Self::Workspace,
            Scope::Set(_) => Self::Set,
        }
    }
}

/// Who made a change, as the audit shows it. Its own enum, not the store `Actor`: that one is
/// `non_exhaustive`, so a reader outside this crate could not match it without a fallback, and
/// the conversion here is checked by the compiler.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActorWire {
    /// The `puddle` command line.
    Cli,
    /// The desktop UI.
    Ui,
    /// The HTTP API.
    Api,
    /// Puddle itself.
    System,
    /// A workspace create, or adding a repository.
    WorkspaceCreate,
}

impl From<Actor> for ActorWire {
    fn from(actor: Actor) -> Self {
        match actor {
            Actor::Cli => Self::Cli,
            Actor::Ui => Self::Ui,
            Actor::Api => Self::Api,
            Actor::System => Self::System,
            Actor::WorkspaceCreate => Self::WorkspaceCreate,
        }
    }
}

/// How a rule's pattern in the audit matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleWirePatternKind {
    /// The identical host.
    Exact,
    /// Every name below the host, never the host itself.
    Suffix,
}

/// Which workspaces a rule on method and path in the audit applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestRuleWireScope {
    /// Every workspace.
    Global,
    /// One workspace.
    Workspace,
}

/// A rule an absorb removed, in the `rules_absorbed` record (R-72).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbsorbedRuleWire {
    /// Row id.
    pub id: i64,
    /// `example.com` or `.example.com`.
    pub pattern: String,
}

/// A rule as it appears in the audit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleWire {
    /// Row id.
    pub id: i64,
    /// Global, one workspace or a set.
    pub scope: RuleWireScope,
    /// The workspace, for a workspace rule.
    #[serde(alias = "sandbox_id")]
    pub workspace_id: Option<String>,
    /// The rule set the user made, for a set's entry. Absent in records written before rule
    /// sets existed.
    #[serde(default)]
    pub set_id: Option<i64>,
    /// Exact or suffix.
    pub pattern_kind: RuleWirePatternKind,
    /// `example.com` or `.example.com`.
    pub pattern: String,
    /// Allow or deny.
    pub effect: Effect,
    /// Epoch ms, or `null` for permanent.
    pub expires_at: Option<u64>,
    /// Epoch ms.
    pub created_at: u64,
    /// Who made it.
    pub created_by: ActorWire,
    /// The pending row it came from.
    pub source_pending_id: Option<i64>,
    /// How it ranks, 1 to 9 (R-59). Records written before precedence existed read as 5.
    #[serde(default = "default_precedence")]
    pub precedence: u8,
}

fn default_precedence() -> u8 {
    crate::rule::Precedence::DEFAULT.get()
}

impl From<&Rule> for RuleWire {
    fn from(rule: &Rule) -> Self {
        Self {
            id: rule.id.get(),
            scope: RuleWireScope::from(&rule.scope),
            workspace_id: rule.scope.workspace().map(ToString::to_string),
            set_id: rule.scope.set().map(UserSetId::get),
            pattern_kind: match rule.pattern {
                Pattern::Exact(_) => RuleWirePatternKind::Exact,
                Pattern::Suffix(_) => RuleWirePatternKind::Suffix,
            },
            pattern: rule.pattern.to_string(),
            effect: rule.effect,
            expires_at: rule.expires_at,
            created_at: rule.created_at,
            created_by: rule.created_by.into(),
            source_pending_id: rule.source_pending_id.map(puddle_types::PendingId::get),
            precedence: rule.precedence.get(),
        }
    }
}

/// A pending row as it appears in the audit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingWire {
    /// Row id.
    pub id: i64,
    /// The workspace.
    #[serde(alias = "sandbox_id")]
    pub workspace_id: String,
    /// The requested host.
    pub host: String,
    /// The requested port.
    pub port: u16,
    /// Epoch ms.
    pub first_seen: u64,
    /// Epoch ms.
    pub last_seen: u64,
    /// Requests the row stands for.
    pub attempts: u64,
    /// Where it is in its life.
    pub state: PendingState,
    /// Epoch ms.
    pub decided_at: Option<u64>,
    /// Who decided it.
    pub decided_by: Option<ActorWire>,
    /// The deciding rule.
    pub rule_id: Option<i64>,
    /// The rule set whose entry decided it. Absent in records written before rule sets existed.
    #[serde(default)]
    pub rule_set: Option<String>,
    /// The program that asked first, as the agent named it. Absent when none was named and in
    /// records written before the column existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
}

impl From<&PendingRow> for PendingWire {
    fn from(row: &PendingRow) -> Self {
        Self {
            id: row.id.get(),
            workspace_id: row.workspace.to_string(),
            host: row.host.to_string(),
            port: row.port,
            first_seen: row.first_seen,
            last_seen: row.last_seen,
            attempts: row.attempts,
            state: row.state,
            decided_at: row.decided_at,
            decided_by: row.decided_by.map(ActorWire::from),
            rule_id: row.rule_id.map(puddle_types::RuleId::get),
            rule_set: row.rule_set.clone(),
            program: row.program.as_ref().map(ToString::to_string),
        }
    }
}

/// Why a pending row expired.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PendingExpiryReason {
    /// No repeat for seven days. Earlier versions wrote this; requests no longer expire by age
    /// (R-49), so it only appears in old records.
    Stale,
    /// Its workspace was deleted (R-21).
    #[serde(alias = "sandbox_deleted")]
    WorkspaceDeleted,
}

/// Why a rule was deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleDeleteReason {
    /// A user deleted it.
    User,
    /// Its workspace was deleted (R-21).
    #[serde(alias = "sandbox_deleted")]
    WorkspaceDeleted,
    /// It was an entry of a rule set the user deleted (R-38).
    SetDeleted,
}

/// What a `rule_switched` record switched (R-65).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleSwitchKind {
    /// A rule on a host, one of the user's own or an entry of a group they made.
    Rule,
    /// A rule on method and path.
    RequestRule,
    /// One entry of a built-in group.
    BuiltinEntry,
}

/// A rule on method and path as it appears in the audit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestRuleWire {
    /// Row id, numbered apart from the rules on hosts.
    pub id: i64,
    /// Global or one workspace.
    pub scope: RequestRuleWireScope,
    /// The workspace, for a workspace rule.
    pub workspace_id: Option<String>,
    /// The host pattern (`example.com` or `*.example.com`).
    pub host: String,
    /// The methods it names, upper case; empty for every method.
    pub methods: Vec<String>,
    /// The path pattern, in canonical form.
    pub path: String,
    /// Epoch ms.
    pub created_at: u64,
    /// Who made it.
    pub created_by: ActorWire,
    /// How it ranks, 1 to 9 (R-59). Records written before precedence existed read as 5.
    #[serde(default = "default_precedence")]
    pub precedence: u8,
}

/// A rule set the user made, as it appears in the audit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleSetWire {
    /// Row id; the set's wire id is `user:<id>`.
    pub id: i64,
    /// Display name.
    pub name: String,
    /// What it is for.
    pub description: String,
    /// Epoch ms.
    pub created_at: u64,
    /// Who made it.
    pub created_by: ActorWire,
    /// The colour the user chose; `None` when the set has the default of its number (and in
    /// records written before sets had a colour).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<puddle_types::Fill>,
    /// The precedence a new rule in the set takes when none is named (R-59); `None` means 5.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_precedence: Option<u8>,
}

/// What a `workspace_op` record is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceOpKind {
    /// A workspace made.
    Create,
    /// A workspace deleted, with its volume (or, when the volume was already gone, without it).
    Delete,
    /// A workspace's display name changed.
    Rename,
    /// A workspace started. Only a failed start is recorded.
    Start,
    /// A workspace stopped. Only a failed stop is recorded.
    Stop,
    /// An identity made.
    IdentityCreated,
    /// An identity's label, author or credentials replaced.
    IdentityUpdated,
    /// An identity deleted.
    IdentityDeleted,
    /// The default identity changed.
    IdentityDefaultSet,
    /// A workspace's identity list changed (one attached, one taken off, or a new order).
    IdentitiesChanged,
    /// The user's order of the identities changed.
    IdentitiesReordered,
    /// A repository added to a workspace's list.
    RepoAdded,
    /// A repository's pull or push switch changed.
    RepoSwitched,
    /// A repository removed from a workspace's list.
    RepoRemoved,
    /// A workspace's "only listed repositories" switch for push or pull changed.
    GitSwitchesChanged,
    /// A zero-filled or corrupt git file (`HEAD`, the index) of a checkout rebuilt at boot.
    GitRepaired,
    /// A workspace's root disk made bigger, or the attempt failed; `detail` says from what size
    /// to what size and how it took effect.
    RootDiskGrown,
    /// The filtered SSH agent signed a login for the workspace; `detail` names the host and key.
    SshAgentSigned,
    /// The filtered SSH agent refused a request of the workspace; `detail` says why.
    SshAgentRefused,
    /// The user answered the first-use question of the filtered SSH agent; `detail` says how.
    SshAgentAnswered,
    /// The days the activity log is kept were changed; `detail` says from how many to how many.
    AuditRetentionChanged,
    /// Records older than the retention were deleted on request (`puddle audit prune`); `detail`
    /// says for how many days the log was kept and how many records went.
    AuditPruned,
    /// A saved settings change; `detail` names each setting that changed with its new and old
    /// value (never a secret, a path or free text: those say only `changed`).
    SettingsChanged,
}

/// How a workspace operation ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceOpOutcome {
    /// It went through.
    Succeeded,
    /// It did not; `detail` says why.
    Failed,
}

/// One audit record (R-24). Internally tagged: `{"type": "rule_created", ...}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AuditRecord {
    /// A connection the proxy handled (written by the proxy).
    Connection(Box<ConnectionRecord>),
    /// A new pending row.
    PendingCreated {
        /// Epoch ms.
        ts: u64,
        /// The row.
        pending: PendingWire,
    },
    /// A pending row approved or denied, by the user or by a rule that now covers it (R-16).
    PendingDecided {
        /// Epoch ms.
        ts: u64,
        /// The row as decided.
        pending: PendingWire,
    },
    /// A pending row expired.
    PendingExpired {
        /// Epoch ms.
        ts: u64,
        /// The row as expired.
        pending: PendingWire,
        /// Workspace deleted (or, in old records, stale).
        reason: PendingExpiryReason,
    },
    /// Requests an earlier version held back over a workspace's limit and wrote no row for.
    /// Nothing writes this any more (R-44); it stays so old records still read.
    PendingSuppressed {
        /// Epoch ms.
        ts: u64,
        /// The workspace.
        #[serde(alias = "sandbox_id")]
        workspace_id: String,
        /// Requests suppressed since the previous record.
        count: u64,
    },
    /// A rule created.
    RuleCreated {
        /// Epoch ms.
        ts: u64,
        /// The rule.
        rule: RuleWire,
    },
    /// A rule changed.
    RuleUpdated {
        /// Epoch ms.
        ts: u64,
        /// The rule before.
        before: RuleWire,
        /// The rule after.
        rule: RuleWire,
        /// Who changed it.
        actor: ActorWire,
    },
    /// A rule, a rule on method and path, or a built-in entry switched on or off (R-65).
    RuleSwitched {
        /// Epoch ms.
        ts: u64,
        /// What was switched.
        kind: RuleSwitchKind,
        /// The row id, for a rule or a rule on method and path; `None` for a built-in entry.
        id: Option<i64>,
        /// `builtin:<slug>` for a built-in entry, `user:<id>` for an entry of a group the user
        /// made, `None` for a rule outside a group.
        set_id: Option<String>,
        /// The host pattern.
        pattern: String,
        /// The workspace the rule is for; `None` for every workspace.
        workspace_id: Option<String>,
        /// The new state.
        enabled: bool,
        /// Who switched it.
        actor: ActorWire,
    },
    /// A rule deleted.
    RuleDeleted {
        /// Epoch ms.
        ts: u64,
        /// The rule as it was.
        rule: RuleWire,
        /// User or workspace deletion.
        reason: RuleDeleteReason,
        /// Who deleted it.
        actor: ActorWire,
    },
    /// Rules removed because a rule covers them and makes them redundant (R-72): one record for
    /// all of them.
    RulesAbsorbed {
        /// Epoch ms.
        ts: u64,
        /// The covering rule.
        rule: RuleWire,
        /// The rules removed; each had the covering rule's scope and effect.
        removed: Vec<AbsorbedRuleWire>,
        /// Who removed them.
        actor: ActorWire,
    },
    /// A rule removed by the sweeper after it expired (R-19).
    RuleExpired {
        /// Epoch ms.
        ts: u64,
        /// The whole rule.
        rule: RuleWire,
    },
    /// A rule on method and path created (R-49).
    RequestRuleCreated {
        /// Epoch ms.
        ts: u64,
        /// The rule.
        rule: RequestRuleWire,
    },
    /// A rule on method and path deleted.
    RequestRuleDeleted {
        /// Epoch ms.
        ts: u64,
        /// The rule as it was.
        rule: RequestRuleWire,
        /// User or workspace deletion.
        reason: RuleDeleteReason,
        /// Who deleted it.
        actor: ActorWire,
    },
    /// A rule set made by the user (R-43).
    RuleSetCreated {
        /// Epoch ms.
        ts: u64,
        /// The set.
        rule_set: RuleSetWire,
        /// Who made it.
        actor: ActorWire,
    },
    /// A rule set renamed or described anew.
    RuleSetUpdated {
        /// Epoch ms.
        ts: u64,
        /// The set before.
        before: RuleSetWire,
        /// The set after.
        rule_set: RuleSetWire,
        /// Who changed it.
        actor: ActorWire,
    },
    /// A rule set deleted, with its entries (each also gets a `rule_deleted`).
    RuleSetDeleted {
        /// Epoch ms.
        ts: u64,
        /// The set as it was.
        rule_set: RuleSetWire,
        /// Who deleted it.
        actor: ActorWire,
    },
    /// A rule set switched on or off, or back to following the next level (R-37).
    RuleSetSwitched {
        /// Epoch ms.
        ts: u64,
        /// `builtin:<slug>` or `user:<id>`.
        set_id: String,
        /// The workspace whose override changed, or `null` for every workspace.
        #[serde(alias = "sandbox_id")]
        workspace_id: Option<String>,
        /// On, off, or `null` to follow the next level.
        enabled: Option<bool>,
        /// Who switched it.
        actor: ActorWire,
    },
    /// A Puddle update changed a built-in set's entries (R-36).
    RuleSetChanged {
        /// Epoch ms.
        ts: u64,
        /// `builtin:<slug>`.
        set_id: String,
        /// Patterns the update added.
        added: Vec<String>,
        /// Patterns the update removed.
        removed: Vec<String>,
    },
    /// The reasons Puddle allows System managed hosts changed, because the user's setup did
    /// (R-41).
    SystemManagedChanged {
        /// Epoch ms.
        ts: u64,
        /// The workspace, or `null` for every workspace.
        #[serde(alias = "sandbox_id")]
        workspace_id: Option<String>,
        /// Reasons that now apply (`mise`; before Puddle stopped allowing editor hosts also
        /// `microsoft_server`, `code_server`, `direct_ssh`, `direct_ssh_cursor`,
        /// `direct_ssh_jetbrains`, `direct_ssh_zed`).
        added: Vec<String>,
        /// Reasons that no longer apply.
        removed: Vec<String>,
    },
    /// A workspace operation, or a change to the identities and repository lists a workspace
    /// uses: who asked, which workspace and how it ended.
    WorkspaceOp {
        /// Epoch ms.
        ts: u64,
        /// What was done.
        op: WorkspaceOpKind,
        /// The workspace; `null` for a change that belongs to no workspace (an identity).
        workspace_id: Option<String>,
        /// How it ended.
        outcome: WorkspaceOpOutcome,
        /// Who asked: `cli`, `ui`, `api` or `system`.
        actor: ActorWire,
        /// A short plain sentence: why it failed, or what the operation touched (the new name,
        /// the repository, the identity's label). Never a secret. Absent when there is nothing
        /// to add.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// Records older than the retention period deleted (R-26).
    AuditTrimmed {
        /// Epoch ms.
        ts: u64,
        /// Records deleted.
        deleted_records: u64,
        /// `ts` of the oldest record left, `null` if none.
        oldest_ts_kept: Option<u64>,
    },
}

/// What a record says happened, for filtering (`GET /api/audit?outcome=`). Only records that
/// are about a decision have one: connections, and pending requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditOutcome {
    /// A connection let through, or a pending request approved.
    Allow,
    /// A connection refused by a deny rule, or a pending request denied.
    Deny,
    /// A connection refused while waiting for the user, or a pending request opened.
    Pending,
    /// A connection refused regardless of rules.
    Blocked,
    /// A pending request that expired without a decision.
    Expired,
    /// A workspace operation that went through.
    Succeeded,
    /// A workspace operation that failed.
    Failed,
}

impl AuditOutcome {
    /// Every outcome.
    pub const ALL: [Self; 7] = [
        Self::Allow,
        Self::Deny,
        Self::Pending,
        Self::Blocked,
        Self::Expired,
        Self::Succeeded,
        Self::Failed,
    ];

    /// The `snake_case` name stored in the `audit.outcome` column and used on the wire.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Deny => "deny",
            Self::Pending => "pending",
            Self::Blocked => "blocked",
            Self::Expired => "expired",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
        }
    }
}

impl AuditRecord {
    /// A connection the proxy handled. The record is boxed so a pending or rule record, which
    /// is far smaller, does not pay for it.
    #[must_use]
    pub fn connection(record: ConnectionRecord) -> Self {
        Self::Connection(Box::new(record))
    }

    /// Every `type` tag, in declaration order.
    pub const KINDS: [&'static str; 21] = [
        "connection",
        "pending_created",
        "pending_decided",
        "pending_expired",
        "pending_suppressed",
        "rule_created",
        "rule_updated",
        "rule_switched",
        "rule_deleted",
        "rules_absorbed",
        "rule_expired",
        "request_rule_created",
        "request_rule_deleted",
        "rule_set_created",
        "rule_set_updated",
        "rule_set_deleted",
        "rule_set_switched",
        "rule_set_changed",
        "system_managed_changed",
        "workspace_op",
        "audit_trimmed",
    ];

    /// The host the record is about, lower case: a connection's or pending request's host, or a
    /// rule's pattern (`.example.com` for a suffix). Stored in a column so `host_contains` needs
    /// no JSON parsing. The migration that added the column derives the same value in SQL
    /// (`schema.rs`); a test keeps the two equal.
    #[must_use]
    pub fn host(&self) -> Option<String> {
        let host = match self {
            Self::Connection(record) => record.host.as_deref()?,
            Self::PendingCreated { pending, .. }
            | Self::PendingDecided { pending, .. }
            | Self::PendingExpired { pending, .. } => &pending.host,
            Self::RuleCreated { rule, .. }
            | Self::RuleUpdated { rule, .. }
            | Self::RuleDeleted { rule, .. }
            | Self::RulesAbsorbed { rule, .. }
            | Self::RuleExpired { rule, .. } => &rule.pattern,
            Self::RuleSwitched { pattern, .. } => pattern,
            Self::RequestRuleCreated { rule, .. } | Self::RequestRuleDeleted { rule, .. } => {
                &rule.host
            }
            Self::PendingSuppressed { .. }
            | Self::RuleSetCreated { .. }
            | Self::RuleSetUpdated { .. }
            | Self::RuleSetDeleted { .. }
            | Self::RuleSetSwitched { .. }
            | Self::RuleSetChanged { .. }
            | Self::SystemManagedChanged { .. }
            | Self::WorkspaceOp { .. }
            | Self::AuditTrimmed { .. } => return None,
        };
        Some(host.to_ascii_lowercase())
    }

    /// The text the audit search box matches, lower case (ASCII), one part per line: a
    /// connection's host, method, path and reason; a rule on method and path's host and path;
    /// otherwise the record's [`host`](Self::host). Each part is cut to [`MAX_FIELD_BYTES`] and
    /// a path loses its query string, as in the line, so the column stays within what the line
    /// holds (the audit size counts it). Stored in a column so `q` needs no JSON parsing. The
    /// migration that added the column derives the same value in SQL (`schema.rs`); a test
    /// keeps the two equal.
    #[must_use]
    pub fn search_text(&self) -> Option<String> {
        let parts: Vec<Option<String>> = match self {
            Self::Connection(r) => vec![
                r.host.clone(),
                r.method.clone(),
                r.path.as_deref().map(|path| request_path(path).to_owned()),
                Some(r.reason.clone()),
                r.category.clone(),
            ],
            Self::RequestRuleCreated { rule, .. } | Self::RequestRuleDeleted { rule, .. } => {
                vec![Some(rule.host.clone()), Some(rule.path.clone())]
            }
            _ => vec![self.host()],
        };
        let text = parts
            .into_iter()
            .flatten()
            .map(capped_field)
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
            .to_ascii_lowercase();
        (!text.is_empty()).then_some(text)
    }

    /// The destination category of a `connection` record (`company_network`), cut to
    /// [`MAX_FIELD_BYTES`] as the line has it. Stored in a column of its own, so the category
    /// filter never matches a request method or a path that spells it.
    #[must_use]
    pub fn category(&self) -> Option<String> {
        match self {
            Self::Connection(record) => record.category.clone().map(capped_field),
            _ => None,
        }
    }

    /// Whose connection the record describes: `connection` records only (every other record
    /// has none). A Puddle connection is the one with no workspace, which is how the `origin`
    /// filter finds it without a column of its own.
    #[must_use]
    pub fn origin(&self) -> Option<ConnectionOrigin> {
        match self {
            Self::Connection(record) => Some(record.origin),
            _ => None,
        }
    }

    /// The record's [`AuditOutcome`], if it has one.
    #[must_use]
    pub fn outcome(&self) -> Option<AuditOutcome> {
        match self {
            Self::Connection(record) => record.decision.map(|d| match d {
                ConnectionDecision::Allow => AuditOutcome::Allow,
                ConnectionDecision::Deny => AuditOutcome::Deny,
                ConnectionDecision::Pending => AuditOutcome::Pending,
                // `ConnectionDecision` is non-exhaustive; a new decision is a refusal until
                // this match learns it.
                _ => AuditOutcome::Blocked,
            }),
            Self::PendingCreated { .. } => Some(AuditOutcome::Pending),
            Self::PendingDecided { pending, .. } => match pending.state.as_str() {
                "allowed" => Some(AuditOutcome::Allow),
                "denied" => Some(AuditOutcome::Deny),
                _ => None,
            },
            Self::PendingExpired { .. } => Some(AuditOutcome::Expired),
            Self::WorkspaceOp { outcome, .. } => Some(match outcome {
                WorkspaceOpOutcome::Succeeded => AuditOutcome::Succeeded,
                WorkspaceOpOutcome::Failed => AuditOutcome::Failed,
            }),
            Self::PendingSuppressed { .. }
            | Self::RuleCreated { .. }
            | Self::RuleUpdated { .. }
            | Self::RuleSwitched { .. }
            | Self::RuleDeleted { .. }
            | Self::RulesAbsorbed { .. }
            | Self::RuleExpired { .. }
            | Self::RequestRuleCreated { .. }
            | Self::RequestRuleDeleted { .. }
            | Self::RuleSetCreated { .. }
            | Self::RuleSetUpdated { .. }
            | Self::RuleSetDeleted { .. }
            | Self::RuleSetSwitched { .. }
            | Self::RuleSetChanged { .. }
            | Self::SystemManagedChanged { .. }
            | Self::AuditTrimmed { .. } => None,
        }
    }

    /// The `type` tag.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Connection(_) => "connection",
            Self::PendingCreated { .. } => "pending_created",
            Self::PendingDecided { .. } => "pending_decided",
            Self::PendingExpired { .. } => "pending_expired",
            Self::PendingSuppressed { .. } => "pending_suppressed",
            Self::RuleCreated { .. } => "rule_created",
            Self::RuleUpdated { .. } => "rule_updated",
            Self::RuleSwitched { .. } => "rule_switched",
            Self::RuleDeleted { .. } => "rule_deleted",
            Self::RulesAbsorbed { .. } => "rules_absorbed",
            Self::RuleExpired { .. } => "rule_expired",
            Self::RequestRuleCreated { .. } => "request_rule_created",
            Self::RequestRuleDeleted { .. } => "request_rule_deleted",
            Self::RuleSetCreated { .. } => "rule_set_created",
            Self::RuleSetUpdated { .. } => "rule_set_updated",
            Self::RuleSetDeleted { .. } => "rule_set_deleted",
            Self::RuleSetSwitched { .. } => "rule_set_switched",
            Self::RuleSetChanged { .. } => "rule_set_changed",
            Self::SystemManagedChanged { .. } => "system_managed_changed",
            Self::WorkspaceOp { .. } => "workspace_op",
            Self::AuditTrimmed { .. } => "audit_trimmed",
        }
    }

    /// Epoch ms.
    #[must_use]
    pub fn ts(&self) -> u64 {
        match self {
            Self::Connection(record) => record.ts,
            Self::PendingCreated { ts, .. }
            | Self::PendingDecided { ts, .. }
            | Self::PendingExpired { ts, .. }
            | Self::PendingSuppressed { ts, .. }
            | Self::RuleCreated { ts, .. }
            | Self::RuleUpdated { ts, .. }
            | Self::RuleSwitched { ts, .. }
            | Self::RuleDeleted { ts, .. }
            | Self::RulesAbsorbed { ts, .. }
            | Self::RuleExpired { ts, .. }
            | Self::RequestRuleCreated { ts, .. }
            | Self::RequestRuleDeleted { ts, .. }
            | Self::RuleSetCreated { ts, .. }
            | Self::RuleSetUpdated { ts, .. }
            | Self::RuleSetDeleted { ts, .. }
            | Self::RuleSetSwitched { ts, .. }
            | Self::RuleSetChanged { ts, .. }
            | Self::SystemManagedChanged { ts, .. }
            | Self::WorkspaceOp { ts, .. }
            | Self::AuditTrimmed { ts, .. } => *ts,
        }
    }

    /// The workspace the record is about, if any (indexed for per-workspace reads).
    #[must_use]
    pub fn workspace_id(&self) -> Option<&str> {
        match self {
            Self::Connection(record) => record.workspace_id.as_deref(),
            Self::PendingCreated { pending, .. }
            | Self::PendingDecided { pending, .. }
            | Self::PendingExpired { pending, .. } => Some(&pending.workspace_id),
            Self::PendingSuppressed { workspace_id, .. } => Some(workspace_id),
            Self::RuleCreated { rule, .. }
            | Self::RuleUpdated { rule, .. }
            | Self::RuleDeleted { rule, .. }
            | Self::RulesAbsorbed { rule, .. }
            | Self::RuleExpired { rule, .. } => rule.workspace_id.as_deref(),
            Self::RequestRuleCreated { rule, .. } | Self::RequestRuleDeleted { rule, .. } => {
                rule.workspace_id.as_deref()
            }
            Self::RuleSwitched { workspace_id, .. }
            | Self::RuleSetSwitched { workspace_id, .. }
            | Self::SystemManagedChanged { workspace_id, .. }
            | Self::WorkspaceOp { workspace_id, .. } => workspace_id.as_deref(),
            Self::RuleSetCreated { .. }
            | Self::RuleSetUpdated { .. }
            | Self::RuleSetDeleted { .. }
            | Self::RuleSetChanged { .. }
            | Self::AuditTrimmed { .. } => None,
        }
    }

    /// The record as one JSONL line (no newline), at most [`MAX_LINE_BYTES`].
    ///
    /// Every string longer than [`MAX_FIELD_BYTES`] is cut to it; `path` is also stripped of any
    /// query string and marks `path_truncated`. If the line is still too long, the longest
    /// string is halved until it fits. Control characters (C0, DEL, C1) and U+2028/U+2029 come
    /// out as `\uXXXX`.
    ///
    /// # Errors
    /// [`AuditError`] if the record can't be serialised or can't fit.
    pub fn to_line(&self) -> Result<String, AuditError> {
        let mut value = serde_json::to_value(self)?;
        let path = value
            .get("path")
            .and_then(Value::as_str)
            .map(|p| request_path(p).to_owned());
        if let (Some(path), Some(slot)) = (path, value.get_mut("path")) {
            *slot = Value::String(path);
        }
        let mut cut = Vec::new();
        cap_strings(&mut value, MAX_FIELD_BYTES, "", &mut cut);
        let mut line = encode(&value)?;
        while line.len() > MAX_LINE_BYTES {
            let Some((_, pointer)) = longest_string(&value, "") else {
                return Err(AuditError::TooLarge);
            };
            if let Some(Value::String(s)) = value.pointer_mut(&pointer) {
                let keep = s.floor_char_boundary(s.len() / 2);
                s.truncate(keep);
            }
            cut.push(pointer);
            line = encode(&value)?;
        }
        if cut.iter().any(|p| p == "/path")
            && let Some(flag) = value.get_mut("path_truncated")
        {
            *flag = Value::Bool(true);
            line = encode(&value)?;
        }
        Ok(line)
    }
}

/// `text` cut to [`MAX_FIELD_BYTES`], at a character boundary.
fn capped_field(mut text: String) -> String {
    let keep = text.floor_char_boundary(MAX_FIELD_BYTES);
    text.truncate(keep);
    text
}

#[cfg(test)]
mod tests;
