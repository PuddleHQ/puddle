// SPDX-License-Identifier: AGPL-3.0-or-later
//! The rules a rule covers, and removing the ones it makes redundant (docs/spec/rules.md R-72).

use puddle_store as store;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::rules::Rule;
use crate::error::ApiError;

/// What a covered rule does next to the rule that covers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CoverOutcome {
    /// Same effect, and removing it changes no answer.
    Redundant,
    /// Same effect, but removing it would change an answer: it outlives the covering rule, or a
    /// rule of the other effect ranks between the two.
    Needed,
    /// The other effect, and it ranks above the covering rule: it keeps deciding its hosts.
    Stays,
    /// The other effect, and the covering rule ranks above it: its hosts now go the covering
    /// rule's way.
    Overridden,
}

impl From<store::Cover> for CoverOutcome {
    fn from(cover: store::Cover) -> Self {
        match cover {
            store::Cover::Redundant => Self::Redundant,
            store::Cover::Needed => Self::Needed,
            store::Cover::Stays => Self::Stays,
            store::Cover::Overridden => Self::Overridden,
        }
    }
}

/// A rule the rule covers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CoveredRule {
    /// The covered rule.
    pub rule: Rule,
    /// What it does next to the covering rule.
    pub cover: CoverOutcome,
}

/// The switched-on, unexpired rules of the same scope whose every host the rule matches too.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RuleCovers {
    /// The covered rules, oldest first. Empty for a rule that is off or expired.
    pub covers: Vec<CoveredRule>,
}

impl RuleCovers {
    /// Builds the wire form from the store.
    ///
    /// # Errors
    /// An internal [`ApiError`] when a stored value does not map.
    pub fn from_store(covered: Vec<store::Covered>) -> Result<Self, ApiError> {
        Ok(Self {
            covers: covered
                .into_iter()
                .map(|c| {
                    Ok(CoveredRule {
                        rule: Rule::from_store(c.rule)?,
                        cover: c.cover.into(),
                    })
                })
                .collect::<Result<_, ApiError>>()?,
        })
    }
}

/// `POST /api/rules/{id}/absorb`: the covered rules to remove.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AbsorbRequest {
    /// Ids of rules the rule makes redundant (`cover` is `redundant`), at most 64.
    #[schema(max_items = 64)]
    pub ids: Vec<i64>,
}

/// What an absorb removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct AbsorbOutcome {
    /// The covering rule.
    pub rule: Rule,
    /// The rules removed.
    pub removed: Vec<Rule>,
}
