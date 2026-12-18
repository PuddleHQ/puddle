// SPDX-License-Identifier: AGPL-3.0-or-later
//! Which rules a rule covers, and whether removing each would change an answer (rules spec R-72).
//! Pure: no I/O, no clock.

use crate::pattern::Pattern;
use crate::rule::{Effect, Rule, Scope};

/// The most rules one absorb may remove: its one audit record names each of them.
pub const MAX_ABSORBED: usize = 64;

/// What a covered rule does once the covering rule is in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cover {
    /// Same effect, and removing it changes no answer: it can go.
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

/// A rule another rule covers, and what it does now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Covered {
    /// The covered rule.
    pub rule: Rule,
    /// What it does next to the covering rule.
    pub cover: Cover,
}

/// The live rules of `rules` that `by` covers: same scope, every host they match `by` matches
/// too. `rules` are the rules of `by`'s user. A rule that is off or expired covers nothing and
/// is never covered.
pub(crate) fn covered(by: &Rule, rules: &[Rule], now: u64) -> Vec<Covered> {
    let live = |rule: &Rule| rule.enabled && !rule.is_expired(now);
    if !live(by) {
        return Vec::new();
    }
    rules
        .iter()
        .filter(|rule| {
            rule.id != by.id
                && live(rule)
                && rule.scope == by.scope
                && contains(&by.pattern, &rule.pattern)
        })
        .map(|rule| {
            let cover = if rule.effect != by.effect {
                // Ranks of rules of different effects never tie (the deny bit differs).
                if rank(rule).cmp(&rank(by)).is_gt() {
                    Cover::Stays
                } else {
                    Cover::Overridden
                }
            } else if outlives(rule, by)
                || rules.iter().any(|other| {
                    other.id != rule.id
                        && other.id != by.id
                        && live(other)
                        && other.effect != rule.effect
                        && may_meet(&other.scope, &rule.scope)
                        && overlaps(&other.pattern, &rule.pattern)
                        && rank(other).cmp(&rank(by)).is_gt()
                        && rank(other).cmp(&rank(rule)).is_lt()
                })
            {
                Cover::Needed
            } else {
                Cover::Redundant
            };
            Covered {
                rule: rule.clone(),
                cover,
            }
        })
        .collect()
}

/// The engine's order without its stable tie-break (R-60): precedence, specificity, scope rank,
/// deny over allow.
fn rank(rule: &Rule) -> (u8, (u8, usize), u8, bool) {
    (
        rule.precedence.get(),
        rule.pattern.specificity(),
        rule.scope.rank(),
        rule.effect == Effect::Deny,
    )
}

/// Whether `rule` still matches after `by` has expired.
fn outlives(rule: &Rule, by: &Rule) -> bool {
    match (by.expires_at, rule.expires_at) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(end), Some(own)) => own > end,
    }
}

/// Whether two scopes can apply to one request: only two different workspaces never can.
fn may_meet(a: &Scope, b: &Scope) -> bool {
    match (a.workspace(), b.workspace()) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    }
}

/// Whether every host `inner` matches, `outer` matches too.
fn contains(outer: &Pattern, inner: &Pattern) -> bool {
    match (outer, inner) {
        (Pattern::Exact(a), Pattern::Exact(b)) => a.folded() == b.folded(),
        (Pattern::Exact(_), Pattern::Suffix(_)) => false,
        (Pattern::Suffix(_), Pattern::Exact(host)) => outer.matches(host),
        (Pattern::Suffix(a), Pattern::Suffix(b)) => {
            let (a, b) = (a.base().as_str(), b.base().as_str());
            b == a || b.strip_suffix(a).is_some_and(|head| head.ends_with('.'))
        }
    }
}

/// Whether some host matches both. Two suffixes share a host only when one holds the other.
fn overlaps(a: &Pattern, b: &Pattern) -> bool {
    contains(a, b) || contains(b, a)
}

#[cfg(test)]
mod tests;
