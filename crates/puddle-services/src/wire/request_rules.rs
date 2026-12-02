// SPDX-License-Identifier: AGPL-3.0-or-later
//! Rules on the method and path of a request on the wire.

use puddle_types::WorkspaceId;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::Actor;
use crate::error::ApiError;

/// A rule on method and path. It only refuses: the requests it names to a host Puddle decrypts
/// are answered with a 403 and never leave the computer. The host is always decrypted for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RequestRule {
    /// Row id, never reused. Numbered apart from the rules on hosts.
    pub id: i64,
    /// The workspace it applies to; `null` for every workspace.
    #[schema(required = true)]
    pub workspace: Option<WorkspaceId>,
    /// The host pattern: `example.com` or `*.example.com`.
    pub host: String,
    /// The methods it names, upper case; empty for every method.
    pub methods: Vec<String>,
    /// The path pattern in canonical form: `/a/b`, with `*` for one segment and a closing `/**`
    /// for everything below.
    pub path: String,
    /// Epoch ms.
    pub created_at: u64,
    /// Who made it.
    pub created_by: Actor,
    /// Whether the rule refuses anything. A rule that is off is kept and checks nothing.
    pub enabled: bool,
    /// Set when the rule's host is on a never-decrypt list the rule applies under (the global
    /// one, and the workspace's own or, for a global rule, any workspace's): the rule decrypts the
    /// host anyway, so a tool there that does not trust Puddle's certificate fails on it. Names
    /// the names it overrides; `null` when it overrides none.
    #[schema(required = true)]
    pub warning: Option<String>,
}

impl RequestRule {
    /// `rule` on the wire; `never` is every never-decrypt name as (workspace, name), the global
    /// ones with no workspace.
    ///
    /// # Errors
    /// An internal [`ApiError`] when the rule's author has no wire form.
    pub fn new(
        rule: puddle_store::RequestRule,
        never: &[(Option<String>, puddle_types::HostPattern)],
    ) -> Result<Self, ApiError> {
        let warning = overridden_warning(&rule, never);
        Ok(Self {
            id: rule.id.get(),
            workspace: rule.workspace,
            host: rule.host.to_string(),
            methods: rule.methods.names().to_vec(),
            path: rule.path.to_string(),
            created_at: rule.created_at,
            created_by: Actor::from_store(rule.created_by)?,
            enabled: rule.enabled,
            warning,
        })
    }
}

/// Whether two host patterns in stored form (`example.com`, `*.example.com`) name a host in
/// common. `*.example.com` names the names below `example.com`, not `example.com` itself.
fn overlap(a: &str, b: &str) -> bool {
    let below = |name: &str, domain: &str| {
        name.strip_suffix(domain)
            .is_some_and(|label| label.ends_with('.'))
    };
    match (a.strip_prefix("*."), b.strip_prefix("*.")) {
        (None, None) => a == b,
        (Some(domain), None) => below(b, domain),
        (None, Some(domain)) => below(a, domain),
        (Some(x), Some(y)) => x == y || below(x, y) || below(y, x),
    }
}

/// The warning for `rule` when it overrides some of the names in `never` that it applies under.
fn overridden_warning(
    rule: &puddle_store::RequestRule,
    never: &[(Option<String>, puddle_types::HostPattern)],
) -> Option<String> {
    let scope = rule.workspace.as_ref().map(WorkspaceId::as_str);
    let rule_host = rule.host.to_string();
    let names: Vec<String> = never
        .iter()
        .filter(|(workspace, name)| {
            (workspace.is_none() || scope.is_none() || workspace.as_deref() == scope)
                && overlap(&rule_host, &name.to_string())
        })
        .map(|(workspace, name)| match workspace {
            None => format!("{name} (every workspace)"),
            Some(workspace) => format!("{name} (workspace {workspace})"),
        })
        .collect();
    (!names.is_empty()).then(|| {
        format!(
            "{} is decrypted for this rule although the never-decrypt list names it: {}. A tool there that does not trust Puddle's certificate will fail on it.",
            rule_host,
            names.join(", ")
        )
    })
}

#[cfg(test)]
mod tests;

/// Rules on method and path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RequestRuleList {
    /// In id order.
    pub rules: Vec<RequestRule>,
}

/// A rule on method and path to make.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewRequestRuleRequest {
    /// The workspace the rule applies to; `null` for every workspace. Required, so a body that
    /// leaves it out never makes a rule for every workspace.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    pub workspace: Option<WorkspaceId>,
    /// A host name or `*.` followed by a domain with at least two labels; no IP address.
    pub host: String,
    /// HTTP methods (letters and digits, case does not matter); left out or empty for every
    /// method. At most 16.
    #[serde(default)]
    #[schema(max_items = 16)]
    pub methods: Vec<String>,
    /// The path: `/` followed by segments, where `*` is one whole segment and a closing `/**` is
    /// everything below. No query string. It is compared after percent-decoding, with `.` and
    /// `..` resolved and case ignored.
    pub path: String,
}
