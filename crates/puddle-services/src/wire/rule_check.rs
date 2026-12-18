// SPDX-License-Identifier: AGPL-3.0-or-later
//! The "would this be allowed?" check of the Rules page (docs/spec/rules.md).

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::rules::PatternKind;

/// `POST /api/rules/check`: one address and the workspace that would ask for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RuleCheckRequest {
    /// A URL (`https://api.example.com/v1`) or a host with an optional port (`example.com:443`).
    /// Only the host decides: rules do not look at the port or the path.
    pub target: String,
    /// The workspace whose rules and switched-on sets answer.
    pub workspace: String,
}

/// What the rules say now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RuleVerdict {
    /// A rule or a rule set lets the connection through.
    Allowed,
    /// A rule or a rule set refuses it.
    Denied,
    /// No rule decides: the request would wait in the Inbox.
    Asks,
}

/// What decided: a rule of the user's, or an entry of a rule set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RuleDecider {
    /// The rule row, when one decided; `null` for an entry of a built-in or System managed set.
    #[schema(required = true)]
    pub rule_id: Option<i64>,
    /// The rule's host pattern (`example.com` or `*.example.com`); `null` when `rule_id` is.
    #[schema(required = true)]
    pub pattern: Option<String>,
    /// How the pattern matched the host.
    pub pattern_kind: PatternKind,
    /// The rule set's name, when a set decided; `null` for one of the user's own rules.
    #[schema(required = true)]
    pub set: Option<String>,
}

/// Why the proxy refuses the address before it asks the rules, so no rule can let it through.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RuleBlock {
    /// The audit reason code of the block (`toggle:private`, `puddle_endpoint`, ...).
    pub reason: String,
    /// What the block means and what would change it, in words for the page.
    pub message: String,
}

/// The answer: nothing was requested and nothing was recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RuleCheck {
    /// The host the target names, lower case.
    pub host: String,
    /// The port the target names, if any.
    #[schema(required = true)]
    pub port: Option<u16>,
    /// What the rules say.
    pub verdict: RuleVerdict,
    /// What decided; `null` for `asks`.
    #[schema(required = true)]
    pub decided_by: Option<RuleDecider>,
    /// Set when the proxy refuses the address whatever `verdict` says: before it asks the rules
    /// (a local address whose toggle is off, one of Puddle's own endpoints), or, for a name the
    /// rules allow, because the name resolves from this computer only to addresses it blocks
    /// (looked up now, within 2 seconds; a failed or slow lookup leaves it `null`). `null` when
    /// the rules decide.
    #[schema(required = true)]
    pub blocked_by: Option<RuleBlock>,
}
