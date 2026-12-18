// SPDX-License-Identifier: AGPL-3.0-or-later
//! Rules: list, create, edit, delete, change expiry, switch on or off (docs/spec/rules.md §1–2, R-65).

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use puddle_store::{Actor, Store, UserId};
use puddle_types::{
    BlockReason, Decision, Host, PatternKind as StorePatternKind, RuleId, WorkspaceId,
};

use crate::authz::{self, Principal};
use crate::extract::Path;
use crate::routes::workspaces::{owned, workspace_id};
use crate::routes::{AppState, pending};
use puddle_services::block_check::BlockCheck;
use puddle_services::error::ApiErrorBody;
use puddle_services::error::{ApiError, blocking};
use puddle_services::wire::{
    AbsorbOutcome, AbsorbRequest, NewRuleRequest, PatternKind, Rule, RuleBlock, RuleCheck,
    RuleCheckRequest, RuleCovers, RuleDecider, RuleEnabledRequest, RuleExpiryRequest, RuleList,
    RuleVerdict, UndoOutcome, UpdateRuleRequest,
};

/// The host and the port, if any, a typed address names: a URL, or a host with a port.
///
/// # Errors
/// An invalid-request [`ApiError`] (422) when no host can be read from `target`.
fn parse_target(target: &str) -> Result<(Host, Option<u16>), ApiError> {
    let bad = || ApiError::invalid("enter a URL or a host such as example.com or example.com:443");
    let rest = target.trim();
    let rest = rest.split_once("://").map_or(rest, |(_, after)| after);
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let authority = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let (host, port) = if let Some(inner) = authority.strip_prefix('[') {
        let (host, after) = inner.split_once(']').ok_or_else(bad)?;
        match after {
            "" => (host, None),
            _ => (
                host,
                Some(after.strip_prefix(':').ok_or_else(bad)?.to_owned()),
            ),
        }
    } else if authority.matches(':').count() == 1 {
        let (host, port) = authority.split_once(':').ok_or_else(bad)?;
        (host, Some(port.to_owned()))
    } else {
        (authority, None)
    };
    let port = port
        .map(|text| match text.parse::<u16>() {
            Ok(port) if port > 0 => Ok(port),
            _ => Err(bad()),
        })
        .transpose()?;
    let host = host.to_ascii_lowercase();
    let host =
        Host::parse_normalised(host.strip_suffix('.').unwrap_or(&host)).map_err(|_| bad())?;
    Ok((host, port))
}

fn wire_kind(kind: StorePatternKind) -> PatternKind {
    match kind {
        StorePatternKind::Exact => PatternKind::Exact,
        StorePatternKind::Suffix => PatternKind::Suffix,
    }
}

/// The deciding rule or set of a decision that came from the rules, in the check's words.
fn decider(store: &Store, user: UserId, decision: Decision) -> Option<RuleDecider> {
    let (rule_id, set, pattern) = match decision {
        Decision::Allow { rule_id, pattern } | Decision::Deny { rule_id, pattern } => {
            (Some(rule_id), None, pattern)
        }
        Decision::SetAllow {
            set,
            rule_id,
            pattern,
        }
        | Decision::SetDeny {
            set,
            rule_id,
            pattern,
        } => (rule_id, Some(set), pattern),
        _ => return None,
    };
    let text = rule_id.and_then(|id| {
        let rule = store.rules(user).into_iter().find(|rule| rule.id == id)?;
        Rule::from_store(rule).ok().map(|rule| rule.pattern)
    });
    let set = set.map(|id| {
        store
            .rule_set(user, id)
            .map_or_else(|_| id.to_string(), |info| info.name)
    });
    Some(RuleDecider {
        rule_id: rule_id.map(RuleId::get),
        pattern: text,
        pattern_kind: wire_kind(pattern),
        set,
    })
}

/// Why the proxy refuses `host` before it asks the rules, when it does. Without a port the
/// default 443 is asked, so one of Puddle's own endpoints on another port is only seen when
/// the port is given.
fn blocked_by(
    blocks: &dyn BlockCheck,
    workspace: &WorkspaceId,
    host: &Host,
    port: Option<u16>,
) -> Option<RuleBlock> {
    let reason = blocks.blocked(workspace, host, port.unwrap_or(443))?;
    Some(block_answer(host, workspace, reason))
}

fn block_answer(host: &Host, workspace: &WorkspaceId, reason: BlockReason) -> RuleBlock {
    RuleBlock {
        reason: reason.code().to_owned(),
        message: puddle_netpolicy::block_message(host, workspace.as_str(), &[reason]),
    }
}

/// What the rules say about `host` for `workspace` of `user` now, recording nothing.
fn check_rules(
    store: &Store,
    user: UserId,
    blocks: &dyn BlockCheck,
    workspace: &WorkspaceId,
    host: &Host,
    port: Option<u16>,
) -> RuleCheck {
    let decision = store.as_user(user).peek(workspace, host);
    let verdict = match decision {
        Some(d) if d.is_allow() => RuleVerdict::Allowed,
        Some(_) => RuleVerdict::Denied,
        None => RuleVerdict::Asks,
    };
    RuleCheck {
        host: host.to_string(),
        port,
        verdict,
        decided_by: decision.and_then(|d| decider(store, user, d)),
        blocked_by: blocked_by(blocks, workspace, host, port),
    }
}

/// Says what the rules would do for a request to an address from a workspace, without making
/// the request or recording anything: allowed, denied, or asks (it would wait in the Inbox),
/// and the rule or set that decided.
#[utoipa::path(
    post,
    path = "/api/rules/check",
    tag = "rules",
    request_body = RuleCheckRequest,
    responses(
        (status = OK, description = "what the rules say", body = RuleCheck),
        (status = NOT_FOUND, description = "no such workspace", body = ApiErrorBody),
        (status = UNPROCESSABLE_ENTITY, description = "no host can be read from the address", body = ApiErrorBody)
    )
)]
pub(crate) async fn check_rule(
    State(state): State<AppState>,
    principal: Principal,
    crate::extract::Json(body): crate::extract::Json<RuleCheckRequest>,
) -> Result<Json<RuleCheck>, ApiError> {
    let (host, port) = parse_target(&body.target)?;
    let id = workspace_id(&body.workspace)?;
    owned(&state, principal, id.as_str()).await?;
    let store = state.store.clone();
    let blocks = state.block_check.clone();
    let user = principal.user;
    let (check_blocks, check_id, check_host) = (blocks.clone(), id.clone(), host.clone());
    let mut check = blocking(move || {
        Ok(check_rules(
            &store,
            user,
            check_blocks.as_ref(),
            &check_id,
            &check_host,
            port,
        ))
    })
    .await?;
    // The proxy resolves a name only after the rules allowed it, so the check looks one up only
    // then: it never resolves a name the proxy would not.
    if check.verdict == RuleVerdict::Allowed && check.blocked_by.is_none() {
        let port = port.unwrap_or(443);
        let reason = blocks.blocked_when_resolved(&id, &host, port).await;
        check.blocked_by = reason.map(|reason| block_answer(&host, &id, reason));
    }
    Ok(Json(check))
}

/// Every rule, including expired ones the sweeper hasn't removed yet.
#[utoipa::path(
    get,
    path = "/api/rules",
    tag = "rules",
    responses((status = OK, description = "the rules", body = RuleList))
)]
pub(crate) async fn list_rules(
    State(state): State<AppState>,
    principal: Principal,
) -> Result<Json<RuleList>, ApiError> {
    Ok(Json(RuleList {
        rules: state
            .store
            .rules(principal.user)
            .into_iter()
            .map(Rule::from_store)
            .collect::<Result<_, _>>()?,
    }))
}

/// Creates a rule directly. Open requests it now decides are closed the same way.
#[utoipa::path(
    post,
    path = "/api/rules",
    tag = "rules",
    request_body = NewRuleRequest,
    responses(
        (status = CREATED, description = "the new rule", body = Rule),
        (status = UNPROCESSABLE_ENTITY, description = "invalid pattern or expiry", body = ApiErrorBody)
    )
)]
pub(crate) async fn create_rule(
    State(state): State<AppState>,
    principal: Principal,
    crate::extract::Json(body): crate::extract::Json<NewRuleRequest>,
) -> Result<(StatusCode, Json<Rule>), ApiError> {
    let (new, precedence) = body.into_new_rule()?;
    let (action, resource) = authz::rule_scope(new.scope.workspace());
    authz::check(&state, principal, action, resource).await?;
    let rule = blocking(move || {
        let user = state.store.as_user(principal.user);
        Ok(match precedence {
            Some(precedence) => user.add_rule_with_precedence(&new, precedence)?,
            None => user.add_rule(&new)?,
        })
    })
    .await?;
    Ok((StatusCode::CREATED, Json(Rule::from_store(rule)?)))
}

/// Edits a rule in place: its host pattern, effect, scope and expiry (and its precedence when the
/// body names one). The rule keeps its id, creator, creation time and switch. Open requests it
/// now decides are closed the same way as for a new rule.
#[utoipa::path(
    put,
    path = "/api/rules/{id}",
    tag = "rules",
    params(("id" = i64, Path, description = "rule id")),
    request_body = UpdateRuleRequest,
    responses(
        (status = OK, description = "the edited rule", body = Rule),
        (status = NOT_FOUND, description = "no such rule, workspace or rule set", body = ApiErrorBody),
        (status = UNPROCESSABLE_ENTITY, description = "invalid pattern, expiry or precedence", body = ApiErrorBody)
    )
)]
pub(crate) async fn update_rule(
    State(state): State<AppState>,
    principal: Principal,
    Path(id): Path<i64>,
    crate::extract::Json(body): crate::extract::Json<UpdateRuleRequest>,
) -> Result<Json<Rule>, ApiError> {
    let edit = body.into_edit()?;
    // The route's own check covered the rule as it is; the scope it moves to needs its own.
    let (action, resource) = authz::rule_scope(edit.scope.workspace());
    authz::check(&state, principal, action, resource).await?;
    let rule = blocking(move || {
        Ok(state
            .store
            .update_rule(RuleId::from_stored(id), &edit, Actor::Api)?)
    })
    .await?;
    Ok(Json(Rule::from_store(rule)?))
}

/// Deletes a rule.
#[utoipa::path(
    delete,
    path = "/api/rules/{id}",
    tag = "rules",
    params(("id" = i64, Path, description = "rule id")),
    responses(
        (status = OK, description = "the deleted rule", body = Rule),
        (status = NOT_FOUND, description = "no such rule", body = ApiErrorBody)
    )
)]
pub(crate) async fn delete_rule(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<Rule>, ApiError> {
    let rule = blocking(move || {
        Ok(state
            .store
            .delete_rule(RuleId::from_stored(id), Actor::Api)?)
    })
    .await?;
    Ok(Json(Rule::from_store(rule)?))
}

/// The rules this rule covers: switched on, unexpired, of the same scope, and every host they
/// match it matches too. Each says whether removing it would change an answer. Reads only.
#[utoipa::path(
    get,
    path = "/api/rules/{id}/covers",
    tag = "rules",
    params(("id" = i64, Path, description = "rule id")),
    responses(
        (status = OK, description = "the covered rules", body = RuleCovers),
        (status = NOT_FOUND, description = "no such rule", body = ApiErrorBody)
    )
)]
pub(crate) async fn rule_covers(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<RuleCovers>, ApiError> {
    let (_, covered) =
        blocking(move || Ok(state.store.rule_covers(RuleId::from_stored(id))?)).await?;
    Ok(Json(RuleCovers::from_store(covered)?))
}

/// Removes covered rules this rule makes redundant (`cover` is `redundant`), in one change with
/// one `rules_absorbed` record. Refused whole when any id is not such a rule now.
#[utoipa::path(
    post,
    path = "/api/rules/{id}/absorb",
    tag = "rules",
    params(("id" = i64, Path, description = "rule id")),
    request_body = AbsorbRequest,
    responses(
        (status = OK, description = "the rules removed", body = AbsorbOutcome),
        (status = NOT_FOUND, description = "no such rule", body = ApiErrorBody),
        (status = CONFLICT, description = "an id is not a rule this rule makes redundant", body = ApiErrorBody),
        (status = UNPROCESSABLE_ENTITY, description = "more than 64 ids", body = ApiErrorBody)
    )
)]
pub(crate) async fn absorb_rules(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    crate::extract::Json(body): crate::extract::Json<AbsorbRequest>,
) -> Result<Json<AbsorbOutcome>, ApiError> {
    let ids: Vec<RuleId> = body.ids.into_iter().map(RuleId::from_stored).collect();
    let (rule, removed) = blocking(move || {
        Ok(state
            .store
            .absorb_rules(RuleId::from_stored(id), &ids, Actor::Api)?)
    })
    .await?;
    Ok(Json(AbsorbOutcome {
        rule: Rule::from_store(rule)?,
        removed: removed
            .into_iter()
            .map(Rule::from_store)
            .collect::<Result<_, _>>()?,
    }))
}

/// Takes back a decision made from the inbox: deletes the rule and puts the requests it closed
/// back in the inbox, in their old place.
#[utoipa::path(
    post,
    path = "/api/rules/{id}/undo",
    tag = "rules",
    params(("id" = i64, Path, description = "rule id")),
    responses(
        (status = OK, description = "the deleted rule and the requests that are open again", body = UndoOutcome),
        (status = NOT_FOUND, description = "no such rule", body = ApiErrorBody)
    )
)]
pub(crate) async fn undo_decision(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<UndoOutcome>, ApiError> {
    let (rule, reopened) = {
        let state = state.clone();
        blocking(move || {
            Ok(state
                .store
                .undo_decision(RuleId::from_stored(id), Actor::Api)?)
        })
        .await?
    };
    Ok(Json(UndoOutcome {
        rule: Rule::from_store(rule)?,
        reopened: pending::present(&state, reopened).await?,
    }))
}

/// Changes a rule's expiry, or makes it permanent with `null`.
#[utoipa::path(
    put,
    path = "/api/rules/{id}/expiry",
    tag = "rules",
    params(("id" = i64, Path, description = "rule id")),
    request_body = RuleExpiryRequest,
    responses(
        (status = OK, description = "the changed rule", body = Rule),
        (status = NOT_FOUND, description = "no such rule", body = ApiErrorBody),
        (status = UNPROCESSABLE_ENTITY, description = "expiry not in the future", body = ApiErrorBody)
    )
)]
pub(crate) async fn set_rule_expiry(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    crate::extract::Json(body): crate::extract::Json<RuleExpiryRequest>,
) -> Result<Json<Rule>, ApiError> {
    let rule = blocking(move || {
        Ok(state
            .store
            .set_rule_expiry(RuleId::from_stored(id), body.expires_at, Actor::Api)?)
    })
    .await?;
    Ok(Json(Rule::from_store(rule)?))
}

/// Switches a rule on or off. A rule that is off is kept and never matches; switching one on
/// closes the open requests it now decides.
#[utoipa::path(
    put,
    path = "/api/rules/{id}/enabled",
    tag = "rules",
    params(("id" = i64, Path, description = "rule id")),
    request_body = RuleEnabledRequest,
    responses(
        (status = OK, description = "the changed rule", body = Rule),
        (status = NOT_FOUND, description = "no such rule", body = ApiErrorBody)
    )
)]
pub(crate) async fn set_rule_enabled(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    crate::extract::Json(body): crate::extract::Json<RuleEnabledRequest>,
) -> Result<Json<Rule>, ApiError> {
    let rule = blocking(move || {
        Ok(state
            .store
            .set_rule_enabled(RuleId::from_stored(id), body.enabled, Actor::Api)?)
    })
    .await?;
    Ok(Json(Rule::from_store(rule)?))
}

#[cfg(test)]
mod tests;
