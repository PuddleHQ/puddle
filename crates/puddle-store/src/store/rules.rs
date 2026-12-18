// SPDX-License-Identifier: AGPL-3.0-or-later
//! Changing rules: add, edit, switch, expire, delete and undo a decision.

use puddle_types::{Decision, Event, Host, RuleId, SuffixAllows, UserSetId, WorkspaceId};
use rusqlite::{Transaction, params};

use crate::audit::{AbsorbedRuleWire, ActorWire, AuditRecord, RuleSwitchKind, RuleWire};
use crate::covers::{self, Cover, Covered, MAX_ABSORBED};
use crate::engine::Hit;
use crate::error::StoreError;
use crate::pattern::Pattern;
use crate::pending::PendingRow;
use crate::rule::{Actor, Effect, NewRule, Precedence, Rule, RuleEdit, Scope};
use crate::users::UserId;

use super::rows::{
    close_decided_rows, closed_by_rule, delete_rule_row, insert_rule, load_rule, reopen_rows,
};
use super::{Store, append_for, sets, sql_ts, users};

impl Store {
    /// Creates a rule of `user` and closes the open rows it now decides (R-16): a global rule
    /// becomes theirs, and a workspace or set it names must be theirs. Reached through
    /// [`Store::as_user`].
    ///
    /// # Errors
    /// [`StoreError::SystemActor`], [`StoreError::ExpiryNotInFuture`],
    /// [`StoreError::UnknownWorkspace`] or [`StoreError::UnknownRuleSet`] for another user's
    /// workspace or set, or a database error.
    pub(super) fn add_rule_by(
        &self,
        user: UserId,
        new: &NewRule,
        precedence: Option<Precedence>,
    ) -> Result<Rule, StoreError> {
        if new.created_by == Actor::System {
            return Err(StoreError::SystemActor);
        }
        let rule =
            self.change(|tx, now, fx| insert_and_close(tx, user, new, now, precedence, fx))?;
        tracing::info!(rule = %rule.id, pattern = %rule.pattern, effect = rule.effect.as_str(), "rule created");
        Ok(rule)
    }

    /// Allows each of `hosts` for `workspace` that no rule of `user` decides yet, in one
    /// transaction: the check and the rule it leads to cannot be split by another writer, so a
    /// create never overrides a block that lands in between. A host listed twice gets one rule.
    /// Reached through [`Store::as_user`].
    ///
    /// # Errors
    /// [`StoreError::UnknownWorkspace`] for a workspace that is not `user`'s, or a database
    /// error; nothing is made then.
    pub(super) fn allow_hosts_by(
        &self,
        user: UserId,
        workspace: &WorkspaceId,
        hosts: &[Host],
    ) -> Result<Vec<Rule>, StoreError> {
        let made = self.change(|tx, now, fx| {
            // The index changes only inside `change`, which this closure runs in, so it is the
            // committed rules as of this transaction.
            let index = self.snapshot();
            let mut made: Vec<Rule> = Vec::new();
            for host in hosts {
                let decided = index
                    .decide_as(user, workspace, host, now, SuffixAllows::Count)
                    .is_some();
                if decided
                    || made
                        .iter()
                        .any(|rule| rule.pattern == Pattern::Exact(host.clone()))
                {
                    continue;
                }
                let new = NewRule {
                    scope: Scope::Workspace(workspace.clone()),
                    pattern: Pattern::Exact(host.clone()),
                    effect: Effect::Allow,
                    expires_at: None,
                    created_by: Actor::WorkspaceCreate,
                };
                made.push(insert_and_close(tx, user, &new, now, None, fx)?);
            }
            Ok(made)
        })?;
        for rule in &made {
            tracing::info!(rule = %rule.id, pattern = %rule.pattern, effect = rule.effect.as_str(), "rule created");
        }
        Ok(made)
    }

    /// What `user`'s rules say about `host` for `workspace` right now, without recording
    /// anything: the answer [`Store::decide`] gives, but `None` where that would open a pending
    /// row. `workspace` may be a name no workspace has yet (a create not made yet): `user`'s
    /// global rules and sets then decide. Reached through [`Store::as_user`].
    pub(super) fn peek_by(
        &self,
        user: UserId,
        workspace: &WorkspaceId,
        host: &Host,
    ) -> Option<Decision> {
        self.snapshot()
            .decide_as(
                user,
                workspace,
                host,
                self.clock.now_ms(),
                SuffixAllows::Count,
            )
            .map(Hit::decision)
    }

    /// Deletes a rule.
    ///
    /// # Errors
    /// [`StoreError::UnknownRule`] or a database error.
    pub fn delete_rule(&self, id: RuleId, actor: Actor) -> Result<Rule, StoreError> {
        let rule = self.change(|tx, now, fx| {
            let rule = delete_rule_row(tx, id, now, actor)?;
            fx.push(Event::RulesChanged {});
            Ok(rule)
        })?;
        tracing::info!(rule = %id, "rule deleted");
        Ok(rule)
    }

    /// The live rules of its user that rule `id` covers, each with what it does next to it
    /// (R-72). Reads only.
    ///
    /// # Errors
    /// [`StoreError::UnknownRule`].
    pub fn rule_covers(&self, id: RuleId) -> Result<(Rule, Vec<Covered>), StoreError> {
        let index = self.snapshot();
        covers_of(index.rules(), id, self.clock.now_ms())
    }

    /// Deletes the rules `ids` that rule `id` makes redundant, in one transaction with one
    /// `rules_absorbed` record (R-72). Returns the covering rule and the removed rules; nothing
    /// is removed when `ids` is empty.
    ///
    /// # Errors
    /// [`StoreError::UnknownRule`] for `id`, [`StoreError::NotRedundant`] for an id that is not
    /// a redundant rule of it now (nothing is removed then), [`StoreError::TooManyAbsorbed`], or
    /// a database error.
    pub fn absorb_rules(
        &self,
        id: RuleId,
        ids: &[RuleId],
        actor: Actor,
    ) -> Result<(Rule, Vec<Rule>), StoreError> {
        if ids.len() > MAX_ABSORBED {
            return Err(StoreError::TooManyAbsorbed(ids.len()));
        }
        let (rule, removed) = self.change(|tx, now, fx| {
            // The index changes only inside `change`, so it is the committed rules as of this
            // transaction: the check and the delete cannot be split by another writer.
            let index = self.snapshot();
            let (rule, covered) = covers_of(index.rules(), id, now)?;
            let mut removed: Vec<Rule> = Vec::new();
            for wanted in ids {
                if removed.iter().any(|r| r.id == *wanted) {
                    continue;
                }
                let found = covered
                    .iter()
                    .find(|c| c.rule.id == *wanted && c.cover == Cover::Redundant)
                    .ok_or(StoreError::NotRedundant(*wanted))?;
                removed.push(found.rule.clone());
            }
            if removed.is_empty() {
                return Ok((rule, removed));
            }
            for gone in &removed {
                tx.execute("DELETE FROM rules WHERE id = ?1", [gone.id.get()])?;
            }
            let record = AuditRecord::RulesAbsorbed {
                ts: now,
                rule: RuleWire::from(&rule),
                removed: removed
                    .iter()
                    .map(|r| AbsorbedRuleWire {
                        id: r.id.get(),
                        pattern: r.pattern.to_string(),
                    })
                    .collect(),
                actor: ActorWire::from(actor),
            };
            append_for(tx, &record, rule.user)?;
            fx.push(Event::RulesChanged {});
            Ok((rule, removed))
        })?;
        tracing::info!(rule = %id, removed = removed.len(), "covered rules removed");
        Ok((rule, removed))
    }

    /// Takes back a decision made in the inbox: deletes the rule and puts the requests it closed
    /// back in the inbox (R-12 keeps the closed rows as they are, so each comes back as a new row
    /// with the same workspace, host, port, first and last time and attempt count, which puts it in
    /// its old place in the list). A request whose workspace asked for the host again meanwhile
    /// already has an open row and is not repeated. Returns the rule and the reopened rows.
    ///
    /// # Errors
    /// [`StoreError::UnknownRule`] or a database error.
    pub fn undo_decision(
        &self,
        id: RuleId,
        actor: Actor,
    ) -> Result<(Rule, Vec<PendingRow>), StoreError> {
        let (rule, reopened) = self.change(|tx, now, fx| {
            let closed = closed_by_rule(tx, id)?;
            let rule = delete_rule_row(tx, id, now, actor)?;
            let reopened = reopen_rows(tx, closed, now, fx)?;
            fx.push(Event::RulesChanged {});
            Ok((rule, reopened))
        })?;
        tracing::info!(rule = %id, reopened = reopened.len(), "decision undone");
        Ok((rule, reopened))
    }

    /// Changes a rule's expiry (`None` makes it permanent) and closes the open requests the
    /// rule now decides, like [`Store::update_rule`]. Writes one `rule_updated` record, and none
    /// when the expiry is unchanged.
    ///
    /// # Errors
    /// [`StoreError::UnknownRule`], [`StoreError::ExpiryNotInFuture`],
    /// [`StoreError::SystemActor`], or a database error.
    pub fn set_rule_expiry(
        &self,
        id: RuleId,
        expires_at: Option<u64>,
        actor: Actor,
    ) -> Result<Rule, StoreError> {
        if actor == Actor::System {
            return Err(StoreError::SystemActor);
        }
        self.change(|tx, now, fx| {
            if expires_at.is_some_and(|at| at <= now) {
                return Err(StoreError::ExpiryNotInFuture);
            }
            let before = load_rule(tx, id)?;
            tx.execute(
                "UPDATE rules SET expires_at = ?1 WHERE id = ?2",
                params![expires_at.map(sql_ts), id.get()],
            )?;
            let after = load_rule(tx, id)?;
            if after == before {
                return Ok(after);
            }
            append_for(
                tx,
                &AuditRecord::RuleUpdated {
                    ts: now,
                    before: RuleWire::from(&before),
                    rule: RuleWire::from(&after),
                    actor: ActorWire::from(actor),
                },
                after.user,
            )?;
            close_decided_rows(tx, &after, None, actor, now, fx)?;
            fx.push(Event::RulesChanged {});
            Ok(after)
        })
    }

    /// Changes what a rule says (its host pattern, effect, scope and expiry, and its precedence
    /// when `edit` names one) and closes the open requests it now decides, like a new rule
    /// (R-16). The rule keeps its id, creator, creation time and switch. Writes one
    /// `rule_updated` record, and none when nothing changes. A workspace or rule set the edit
    /// names must belong to the rule's user.
    ///
    /// # Errors
    /// [`StoreError::UnknownRule`], [`StoreError::SystemActor`],
    /// [`StoreError::ExpiryNotInFuture`], [`StoreError::UnknownWorkspace`] or
    /// [`StoreError::UnknownRuleSet`] for another user's workspace or set, or a database error.
    pub fn update_rule(
        &self,
        id: RuleId,
        edit: &RuleEdit,
        actor: Actor,
    ) -> Result<Rule, StoreError> {
        if actor == Actor::System {
            return Err(StoreError::SystemActor);
        }
        let rule = self.change(|tx, now, fx| {
            let before = load_rule(tx, id)?;
            if edit.expires_at.is_some_and(|at| at <= now) {
                return Err(StoreError::ExpiryNotInFuture);
            }
            edit.pattern
                .require_workspace_for_provider(matches!(edit.scope, Scope::Workspace(_)))?;
            match &edit.scope {
                Scope::Workspace(workspace) => {
                    users::require_owner(tx, workspace, before.user)?;
                }
                Scope::Set(set) => {
                    sets::require_user_set(tx, before.user, *set)?;
                }
                Scope::Global => {}
            }
            let (kind, precedence) = (
                match edit.pattern {
                    Pattern::Exact(_) => "exact",
                    Pattern::Suffix(_) => "suffix",
                },
                edit.precedence.unwrap_or(before.precedence),
            );
            tx.execute(
                "UPDATE rules SET scope = ?1, workspace_id = ?2, set_id = ?3, pattern_kind = ?4,
                                  pattern = ?5, effect = ?6, expires_at = ?7, precedence = ?8
                 WHERE id = ?9",
                params![
                    edit.scope.as_str(),
                    edit.scope.workspace().map(WorkspaceId::as_str),
                    edit.scope.set().map(UserSetId::get),
                    kind,
                    edit.pattern.to_string(),
                    edit.effect.as_str(),
                    edit.expires_at.map(sql_ts),
                    precedence.get(),
                    id.get(),
                ],
            )?;
            let rule = load_rule(tx, id)?;
            if rule == before {
                return Ok(rule);
            }
            append_for(
                tx,
                &AuditRecord::RuleUpdated {
                    ts: now,
                    before: RuleWire::from(&before),
                    rule: RuleWire::from(&rule),
                    actor: ActorWire::from(actor),
                },
                rule.user,
            )?;
            close_decided_rows(tx, &rule, None, actor, now, fx)?;
            fx.push(Event::RulesChanged {});
            Ok(rule)
        })?;
        tracing::info!(rule = %id, "rule edited");
        Ok(rule)
    }

    /// Switches a rule on or off (R-65). A rule that is off never matches and keeps its place,
    /// expiry and group. Switching one on closes the open requests it now decides, like a new
    /// rule (R-16). Writes one `rule_switched` record, and none when the rule is already in that
    /// state.
    ///
    /// # Errors
    /// [`StoreError::UnknownRule`], [`StoreError::SystemActor`], or a database error.
    pub fn set_rule_enabled(
        &self,
        id: RuleId,
        enabled: bool,
        actor: Actor,
    ) -> Result<Rule, StoreError> {
        if actor == Actor::System {
            return Err(StoreError::SystemActor);
        }
        let rule = self.change(|tx, now, fx| {
            let before = load_rule(tx, id)?;
            if before.enabled == enabled {
                return Ok(before);
            }
            tx.execute(
                "UPDATE rules SET enabled = ?1 WHERE id = ?2",
                params![i64::from(enabled), id.get()],
            )?;
            let rule = load_rule(tx, id)?;
            append_for(
                tx,
                &AuditRecord::RuleSwitched {
                    ts: now,
                    kind: RuleSwitchKind::Rule,
                    id: Some(id.get()),
                    set_id: rule.scope.set().map(|set| format!("user:{set}")),
                    pattern: rule.pattern.to_string(),
                    workspace_id: rule.scope.workspace().map(ToString::to_string),
                    enabled,
                    actor: ActorWire::from(actor),
                },
                rule.user,
            )?;
            if enabled {
                close_decided_rows(tx, &rule, None, actor, now, fx)?;
            }
            fx.push(Event::RulesChanged {});
            Ok(rule)
        })?;
        tracing::info!(rule = %id, enabled, "rule switched");
        Ok(rule)
    }
}

/// Inserts a rule of `user` and closes the open rows it now decides, inside `tx`.
fn insert_and_close(
    tx: &Transaction<'_>,
    user: UserId,
    new: &NewRule,
    now: u64,
    precedence: Option<Precedence>,
    fx: &mut Vec<Event>,
) -> Result<Rule, StoreError> {
    if new.expires_at.is_some_and(|at| at <= now) {
        return Err(StoreError::ExpiryNotInFuture);
    }
    new.pattern
        .require_workspace_for_provider(matches!(new.scope, Scope::Workspace(_)))?;
    let rule = insert_rule(tx, user, new, now, None, precedence)?;
    // A pending row's `decided_by` takes the people's actors and `system`, so a rule
    // made by a workspace create closes the rows it decides as Puddle itself.
    let decider = match new.created_by {
        Actor::WorkspaceCreate => Actor::System,
        actor => actor,
    };
    close_decided_rows(tx, &rule, None, decider, now, fx)?;
    fx.push(Event::RulesChanged {});
    Ok(rule)
}

/// Rule `id` among `rules` and what it covers among the rules of its user.
fn covers_of(rules: &[Rule], id: RuleId, now: u64) -> Result<(Rule, Vec<Covered>), StoreError> {
    let rule = rules
        .iter()
        .find(|r| r.id == id)
        .ok_or(StoreError::UnknownRule(id))?;
    let own: Vec<Rule> = rules
        .iter()
        .filter(|r| r.user == rule.user)
        .cloned()
        .collect();
    Ok((rule.clone(), covers::covered(rule, &own, now)))
}
