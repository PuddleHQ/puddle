// SPDX-License-Identifier: AGPL-3.0-or-later
//! Rule sets and System managed (docs/spec/rules.md §7).

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use puddle_store::{Actor, parse_rule_set};
use puddle_types::{RuleSetId, UserSetId};

use crate::authz::Principal;
use crate::extract::{Path, Query};
use crate::routes::AppState;
use puddle_services::error::ApiErrorBody;
use puddle_services::error::{ApiError, blocking};
use puddle_services::wire::{
    NewRuleSetRequest, RuleSetEntryPage, RuleSetEntrySwitchRequest, RuleSetList,
    RuleSetSwitchRequest, RuleSetSwitched, RuleSetUpdateRequest, RuleSetView, SystemManagedHost,
    checked_precedence,
};

/// The set a path names, or 404.
fn set_id(text: &str) -> Result<RuleSetId, ApiError> {
    parse_rule_set(text).ok_or_else(|| ApiError::not_found(format!("no rule set {text}")))
}

/// The number of a set you made, or 404 for anything else (built-in sets are read-only).
fn user_set(text: &str) -> Result<UserSetId, ApiError> {
    match set_id(text)? {
        RuleSetId::User(id) => Ok(id),
        _ => Err(ApiError::invalid(format!(
            "{text} ships with Puddle and can't be changed; switch it off instead"
        ))),
    }
}

/// The store's System managed hosts as the wire shows them. A host `convert` cannot describe is
/// left out with a warning; the count left out comes back with the hosts.
fn wire_system_hosts(
    hosts: Vec<puddle_store::SystemHost>,
    convert: impl Fn(puddle_store::SystemHost) -> Option<SystemManagedHost>,
) -> (Vec<SystemManagedHost>, usize) {
    let mut left_out = 0;
    let shown = hosts
        .into_iter()
        .filter_map(|host| {
            let (pattern, reason) = (host.pattern, host.reason);
            let shown = convert(host);
            if shown.is_none() {
                left_out += 1;
                tracing::warn!(
                    host = pattern,
                    reason = ?reason,
                    "System managed host left out: this Puddle does not know its reason"
                );
            }
            shown
        })
        .collect();
    (shown, left_out)
}

/// Every rule set (built-in first, then yours) and the System managed hosts with their reasons.
#[utoipa::path(
    get,
    path = "/api/rule-sets",
    tag = "rules",
    responses((status = OK, description = "the rule sets", body = RuleSetList))
)]
pub(crate) async fn list_rule_sets(
    State(state): State<AppState>,
    principal: Principal,
) -> Result<Json<RuleSetList>, ApiError> {
    let list = blocking(move || {
        let sets = state.store.rule_sets(principal.user)?;
        // The hosts allowed for every workspace (the install's own choices, which decide the
        // principal's requests too, so they may see them), and for the principal's own.
        let system = state.store.system_managed(principal.user)?;
        let (system_managed, _left_out) = wire_system_hosts(system, SystemManagedHost::from_store);
        Ok(RuleSetList {
            sets: sets.into_iter().map(RuleSetView::from_store).collect(),
            system_managed,
        })
    })
    .await?;
    Ok(Json(list))
}

/// Which entries of a built-in set to return.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EntriesQuery {
    /// Keep entries whose pattern or note contains this text, ignoring case.
    q: Option<String>,
    /// Skip this many matches (default 0).
    offset: Option<usize>,
    /// At most this many (default and most 200).
    limit: Option<usize>,
}

/// A page of the entries of a built-in set, optionally filtered by a search. The set list carries
/// only the first 200 entries of a built-in set, because such a set can hold tens of thousands.
#[utoipa::path(
    get,
    path = "/api/rule-sets/{id}/entries",
    tag = "rules",
    params(
        ("id" = String, Path, description = "`builtin:<slug>`"),
        ("q" = Option<String>, Query, description = "keep entries whose pattern or note contains this text, ignoring case"),
        ("offset" = Option<usize>, Query, description = "skip this many matches (default 0)"),
        ("limit" = Option<usize>, Query, description = "at most this many (default and most 200)")
    ),
    responses(
        (status = OK, description = "the entries and how many match", body = RuleSetEntryPage),
        (status = NOT_FOUND, description = "no such built-in set", body = ApiErrorBody)
    )
)]
pub(crate) async fn list_builtin_entries(
    State(state): State<AppState>,
    principal: Principal,
    Path(id): Path<String>,
    Query(query): Query<EntriesQuery>,
) -> Result<Json<RuleSetEntryPage>, ApiError> {
    let id = set_id(&id)?;
    let page = blocking(move || {
        Ok(state.store.built_in_entries(
            principal.user,
            id,
            query.q.as_deref().unwrap_or(""),
            query.offset.unwrap_or(0),
            query.limit.unwrap_or(puddle_store::ENTRY_PAGE),
        )?)
    })
    .await?;
    Ok(Json(RuleSetEntryPage::from_store(page)))
}

/// Makes a rule set of your own, empty and on everywhere. Add entries with `POST /api/rules`
/// (scope `set`) or by approving a request into it.
#[utoipa::path(
    post,
    path = "/api/rule-sets",
    tag = "rules",
    request_body = NewRuleSetRequest,
    responses(
        (status = CREATED, description = "the new set", body = RuleSetView),
        (status = UNPROCESSABLE_ENTITY, description = "name empty, too long or taken", body = ApiErrorBody)
    )
)]
pub(crate) async fn create_rule_set(
    State(state): State<AppState>,
    principal: Principal,
    crate::extract::Json(body): crate::extract::Json<NewRuleSetRequest>,
) -> Result<(StatusCode, Json<RuleSetView>), ApiError> {
    let default = checked_precedence(body.default_precedence)?;
    let set = blocking(move || {
        let set = state.store.create_rule_set(
            principal.user,
            &body.name,
            &body.description,
            body.fill,
            Actor::Api,
        )?;
        match default {
            Some(default) => state
                .store
                .set_rule_set_default_precedence(
                    principal.user,
                    user_set(&set.id.to_string())?,
                    Some(default),
                    Actor::Api,
                )
                .map_err(ApiError::from),
            None => Ok(set),
        }
    })
    .await?;
    Ok((StatusCode::CREATED, Json(RuleSetView::from_store(set))))
}

/// Renames a rule set of yours or changes its description or colour.
#[utoipa::path(
    put,
    path = "/api/rule-sets/{id}",
    tag = "rules",
    params(("id" = String, Path, description = "`user:<id>`")),
    request_body = RuleSetUpdateRequest,
    responses(
        (status = OK, description = "the set", body = RuleSetView),
        (status = NOT_FOUND, description = "no such set", body = ApiErrorBody),
        (status = UNPROCESSABLE_ENTITY, description = "a built-in set, or name empty, too long or taken", body = ApiErrorBody)
    )
)]
pub(crate) async fn update_rule_set(
    State(state): State<AppState>,
    principal: Principal,
    Path(id): Path<String>,
    crate::extract::Json(body): crate::extract::Json<RuleSetUpdateRequest>,
) -> Result<Json<RuleSetView>, ApiError> {
    let id = user_set(&id)?;
    let default = checked_precedence(body.default_precedence)?;
    let set = blocking(move || {
        let set = state.store.update_rule_set(
            principal.user,
            id,
            &body.name,
            &body.description,
            body.fill,
            Actor::Api,
        )?;
        match default {
            Some(default) => Ok(state.store.set_rule_set_default_precedence(
                principal.user,
                id,
                Some(default),
                Actor::Api,
            )?),
            None => Ok(set),
        }
    })
    .await?;
    Ok(Json(RuleSetView::from_store(set)))
}

/// Deletes a rule set of yours with its entries and switches.
#[utoipa::path(
    delete,
    path = "/api/rule-sets/{id}",
    tag = "rules",
    params(("id" = String, Path, description = "`user:<id>`")),
    responses(
        (status = OK, description = "the deleted set", body = RuleSetView),
        (status = NOT_FOUND, description = "no such set", body = ApiErrorBody),
        (status = UNPROCESSABLE_ENTITY, description = "a built-in set", body = ApiErrorBody)
    )
)]
pub(crate) async fn delete_rule_set(
    State(state): State<AppState>,
    principal: Principal,
    Path(id): Path<String>,
) -> Result<Json<RuleSetView>, ApiError> {
    let id = user_set(&id)?;
    let set = blocking(move || {
        Ok(state
            .store
            .delete_rule_set(principal.user, id, Actor::Api)?)
    })
    .await?;
    Ok(Json(RuleSetView::from_store(set)))
}

/// Switches a set on or off for every workspace or for one (`enabled: null` removes that switch),
/// and closes the open requests the set now decides.
#[utoipa::path(
    put,
    path = "/api/rule-sets/{id}/switch",
    tag = "rules",
    params(("id" = String, Path, description = "`builtin:<slug>` or `user:<id>`")),
    request_body = RuleSetSwitchRequest,
    responses(
        (status = OK, description = "the set and the requests it closed", body = RuleSetSwitched),
        (status = NOT_FOUND, description = "no such set", body = ApiErrorBody),
        (status = UNPROCESSABLE_ENTITY, description = "System managed has no switch", body = ApiErrorBody)
    )
)]
pub(crate) async fn switch_rule_set(
    State(state): State<AppState>,
    principal: Principal,
    Path(id): Path<String>,
    crate::extract::Json(body): crate::extract::Json<RuleSetSwitchRequest>,
) -> Result<Json<RuleSetSwitched>, ApiError> {
    let id = set_id(&id)?;
    let user = principal.user;
    let switched = blocking(move || {
        let closed = state.store.switch_rule_set(
            user,
            id,
            body.workspace.as_ref(),
            body.enabled,
            Actor::Api,
        )?;
        Ok(RuleSetSwitched {
            set: RuleSetView::from_store(state.store.rule_set(user, id)?),
            closed: closed
                .into_iter()
                .map(puddle_types::PendingId::get)
                .collect(),
        })
    })
    .await?;
    Ok(Json(switched))
}

/// Switches one entry of a built-in set on or off for every workspace, and closes the open
/// requests that now decides. The rest of the set is unchanged.
#[utoipa::path(
    put,
    path = "/api/rule-sets/{id}/entry-switch",
    tag = "rules",
    params(("id" = String, Path, description = "`builtin:<slug>`")),
    request_body = RuleSetEntrySwitchRequest,
    responses(
        (status = OK, description = "the set and the requests it closed", body = RuleSetSwitched),
        (status = NOT_FOUND, description = "no such set or entry", body = ApiErrorBody),
        (status = UNPROCESSABLE_ENTITY, description = "System managed or a set you made", body = ApiErrorBody)
    )
)]
pub(crate) async fn switch_builtin_entry(
    State(state): State<AppState>,
    principal: Principal,
    Path(id): Path<String>,
    crate::extract::Json(body): crate::extract::Json<RuleSetEntrySwitchRequest>,
) -> Result<Json<RuleSetSwitched>, ApiError> {
    let id = set_id(&id)?;
    let user = principal.user;
    let switched = blocking(move || {
        let closed =
            state
                .store
                .switch_builtin_entry(user, id, &body.pattern, body.enabled, Actor::Api)?;
        Ok(RuleSetSwitched {
            set: RuleSetView::from_store(state.store.rule_set(user, id)?),
            closed: closed
                .into_iter()
                .map(puddle_types::PendingId::get)
                .collect(),
        })
    })
    .await?;
    Ok(Json(switched))
}

#[cfg(test)]
mod tests;
