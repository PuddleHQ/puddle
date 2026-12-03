// SPDX-License-Identifier: AGPL-3.0-or-later
//! Pending requests: list, inbox, approve, deny (docs/spec/rules.md §3).

use axum::Json;
use axum::extract::State;
use std::collections::HashMap;

use puddle_netpolicy::{CompanySignals, Target, classify_with_signals};
use puddle_settings::resolve;
use puddle_store::{Actor, PendingRow, PendingState, ScopeChoice};
use puddle_types::{Host, LocalCategory, PendingId, WorkspaceId};
use serde::Deserialize;

use crate::authz::{self, Action, Principal, ResourceRef};
use crate::extract::{Path, Query};
use crate::routes::AppState;
use crate::routes::settings::{load_global, load_workspace};
use puddle_services::error::ApiErrorBody;
use puddle_services::error::{ApiError, blocking};
use puddle_services::wire::{
    DecisionOutcome, DecisionRequest, Effect, Inbox, InboxGroup, PendingList, PendingRequest,
};

/// Which open requests to list.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PendingQuery {
    /// Only this workspace's requests. All workspaces if left out.
    workspace: Option<WorkspaceId>,
}

/// The local category a destination is in by itself: an IP literal's class, or a name such as
/// `localhost` or the metadata names. Other names are classified by what they resolve to, which
/// Puddle only knows when the connection is made.
fn local_category(host: &Host, signals: &dyn CompanySignals) -> Option<LocalCategory> {
    match host {
        Host::Ip(ip) => classify_with_signals(*ip, None, signals).category(),
        Host::Name(_) => Target::from_host(host.clone()).named_category(),
    }
}

/// The signal that put an IP literal on the company network, as its audit code.
fn company_signal(host: &Host, signals: &dyn CompanySignals) -> Option<&'static str> {
    match host {
        Host::Ip(ip) => match classify_with_signals(*ip, None, signals) {
            puddle_netpolicy::AddressClass::Company(signal) => Some(signal.code()),
            _ => None,
        },
        Host::Name(_) => None,
    }
}

/// Whether some open row is to a local destination: the only case that reads settings.
fn any_open_local(rows: &[PendingRow], signals: &dyn CompanySignals) -> bool {
    rows.iter()
        .any(|r| r.state == PendingState::Requested && local_category(&r.host, signals).is_some())
}

/// Maps rows to wire requests, naming for each open one the local-destination toggle that blocks
/// its approval. Settings are read only if some open row is to a local destination; a workspace
/// whose settings can't be read counts as unblocked (the decision itself never depends on this).
pub(super) async fn present(
    state: &AppState,
    rows: Vec<PendingRow>,
) -> Result<Vec<PendingRequest>, ApiError> {
    let signals = state.company_signals.as_ref();
    let blocked: HashMap<PendingId, LocalCategory> = if any_open_local(&rows, signals) {
        let _lock = state.settings.lock().await;
        let settings = state.settings.clone();
        let candidates: Vec<(PendingId, WorkspaceId, LocalCategory)> = rows
            .iter()
            .filter(|r| r.state == PendingState::Requested)
            .filter_map(|r| Some((r.id, r.workspace.clone(), local_category(&r.host, signals)?)))
            .collect();
        blocking(move || {
            let repo = settings.as_ref();
            let Ok(global) = load_global(repo) else {
                tracing::warn!("global settings unreadable; no pending request is marked blocked");
                return Ok(HashMap::new());
            };
            let mut per_workspace = HashMap::new();
            let mut blocked = HashMap::new();
            for (id, workspace, category) in candidates {
                let loaded = per_workspace
                    .entry(workspace.clone())
                    .or_insert_with(|| load_workspace(repo, &workspace).ok());
                let Some(loaded) = loaded else { continue };
                let effective = resolve(&global.settings, Some(&loaded.settings));
                if !effective.local_toggles.get(category).value {
                    blocked.insert(id, category);
                }
            }
            Ok(blocked)
        })
        .await?
    } else {
        HashMap::new()
    };
    rows.into_iter()
        .map(|row| {
            let id = row.id;
            let host = row.host.clone();
            let mut request = PendingRequest::from_store(row)?;
            request.blocked_by = blocked.get(&id).copied();
            if request.state == puddle_services::wire::PendingState::Requested {
                request.company_signal = company_signal(&host, signals).map(str::to_owned);
            }
            Ok(request)
        })
        .collect()
}

/// Open (`requested`) requests, most recent first.
#[utoipa::path(
    get,
    path = "/api/pending",
    tag = "pending",
    params(("workspace" = Option<WorkspaceId>, Query, description = "only this workspace's requests")),
    responses(
        (status = OK, description = "open requests", body = PendingList),
        (status = BAD_REQUEST, description = "invalid workspace name", body = ApiErrorBody)
    )
)]
pub(crate) async fn list_pending(
    State(state): State<AppState>,
    principal: Principal,
    Query(query): Query<PendingQuery>,
) -> Result<Json<PendingList>, ApiError> {
    let store = state.store.clone();
    let rows =
        blocking(move || Ok(store.open_pending(principal.user, query.workspace.as_ref())?)).await?;
    Ok(Json(PendingList {
        requests: present(&state, rows).await?,
    }))
}

/// Open requests grouped by registrable domain, most recent group first (R-18).
#[utoipa::path(
    get,
    path = "/api/inbox",
    tag = "pending",
    responses((status = OK, description = "the inbox", body = Inbox))
)]
pub(crate) async fn inbox(
    State(state): State<AppState>,
    principal: Principal,
) -> Result<Json<Inbox>, ApiError> {
    let store = state.store.clone();
    let groups = blocking(move || Ok(store.inbox(principal.user)?)).await?;
    let mut out = Vec::with_capacity(groups.len());
    for group in groups {
        out.push(InboxGroup {
            registrable_domain: group.registrable_domain,
            requests: present(&state, group.rows).await?,
        });
    }
    let (allowed_today, since) = state.store.allowed_today(principal.user);
    Ok(Json(Inbox {
        groups: out,
        open_limit: state.store.max_open_rows(),
        allowed_today,
        since,
    }))
}

/// One pending request, in any state.
#[utoipa::path(
    get,
    path = "/api/pending/{id}",
    tag = "pending",
    params(("id" = i64, Path, description = "pending request id")),
    responses(
        (status = OK, description = "the request", body = PendingRequest),
        (status = NOT_FOUND, description = "no such request", body = ApiErrorBody)
    )
)]
pub(crate) async fn get_pending(
    State(state): State<AppState>,
    principal: Principal,
    Path(id): Path<i64>,
) -> Result<Json<PendingRequest>, ApiError> {
    let store = state.store.clone();
    let row = blocking(move || {
        Ok(store
            .as_user(principal.user)
            .pending(PendingId::from_stored(id))?)
    })
    .await?;
    Ok(Json(present(&state, vec![row]).await?.remove(0)))
}

/// Approves an open request: creates an allow rule (this workspace, exact host, permanent unless
/// the body says otherwise) and closes the other open requests it now decides.
#[utoipa::path(
    post,
    path = "/api/pending/{id}/approve",
    tag = "pending",
    params(("id" = i64, Path, description = "pending request id")),
    request_body = DecisionRequest,
    responses(
        (status = OK, description = "approved", body = DecisionOutcome),
        (status = NOT_FOUND, description = "no such request", body = ApiErrorBody),
        (status = CONFLICT, description = "already decided or expired", body = ApiErrorBody),
        (status = UNPROCESSABLE_ENTITY, description = "invalid suffix or expiry", body = ApiErrorBody)
    )
)]
pub(crate) async fn approve(
    state: State<AppState>,
    principal: Principal,
    id: Path<i64>,
    body: crate::extract::Json<DecisionRequest>,
) -> Result<Json<DecisionOutcome>, ApiError> {
    decide(state, principal, id, body, Effect::Allow).await
}

/// Denies an open request: creates a deny rule (this workspace, exact host, permanent unless the
/// body says otherwise) and closes the other open requests it now decides.
#[utoipa::path(
    post,
    path = "/api/pending/{id}/deny",
    tag = "pending",
    params(("id" = i64, Path, description = "pending request id")),
    request_body = DecisionRequest,
    responses(
        (status = OK, description = "denied", body = DecisionOutcome),
        (status = NOT_FOUND, description = "no such request", body = ApiErrorBody),
        (status = CONFLICT, description = "already decided or expired", body = ApiErrorBody),
        (status = UNPROCESSABLE_ENTITY, description = "invalid suffix or expiry", body = ApiErrorBody)
    )
)]
pub(crate) async fn deny(
    state: State<AppState>,
    principal: Principal,
    id: Path<i64>,
    body: crate::extract::Json<DecisionRequest>,
) -> Result<Json<DecisionOutcome>, ApiError> {
    decide(state, principal, id, body, Effect::Deny).await
}

/// What a decision needs beyond the route's own check. The request is the principal's (checked on
/// the route). A rule beyond its workspace is a global rule or a set entry of the workspace's user,
/// which the store makes it; changing those is an action of its own.
fn beyond_the_workspace(scope: ScopeChoice) -> Option<(Action, ResourceRef)> {
    match scope {
        ScopeChoice::Workspace => None,
        ScopeChoice::Global | ScopeChoice::Set(_) => {
            Some((Action::ChangeGlobalRules, ResourceRef::Own))
        }
    }
}

async fn decide(
    State(state): State<AppState>,
    principal: Principal,
    Path(id): Path<i64>,
    crate::extract::Json(body): crate::extract::Json<DecisionRequest>,
    effect: Effect,
) -> Result<Json<DecisionOutcome>, ApiError> {
    let resolution = body.into_resolution(effect)?;
    if let Some((action, resource)) = beyond_the_workspace(resolution.scope) {
        authz::check(&state, principal, action, resource).await?;
    }
    let decided = blocking(move || {
        Ok(state.store.as_user(principal.user).resolve_pending(
            PendingId::from_stored(id),
            &resolution,
            Actor::Api,
        )?)
    })
    .await?;
    Ok(Json(DecisionOutcome::from_store(decided)?))
}

#[cfg(test)]
mod tests {
    use puddle_netpolicy::NoSignals;
    use puddle_types::UserSetId;

    use super::*;

    fn row(host: &str, state: PendingState) -> PendingRow {
        PendingRow {
            id: PendingId::from_stored(1),
            workspace: WorkspaceId::new("box").unwrap(),
            host: Host::parse_normalised(host).unwrap(),
            port: 443,
            first_seen: 1,
            last_seen: 1,
            attempts: 1,
            state,
            decided_at: None,
            decided_by: None,
            rule_id: None,
            rule_set: None,
            program: None,
            exact_only: false,
        }
    }

    #[test]
    fn settings_are_read_only_for_an_open_request_to_a_local_destination() {
        let open_local = row("192.168.1.5", PendingState::Requested);
        let open_public = row("example.com", PendingState::Requested);
        let closed_local = row("192.168.1.5", PendingState::Allowed);
        assert!(any_open_local(
            &[open_public.clone(), open_local.clone()],
            &NoSignals
        ));
        assert!(!any_open_local(&[open_public.clone()], &NoSignals));
        assert!(!any_open_local(&[closed_local.clone()], &NoSignals));
        assert!(!any_open_local(&[open_public, closed_local], &NoSignals));
        assert!(!any_open_local(&[], &NoSignals));
        assert!(any_open_local(&[open_local], &NoSignals));
    }

    #[test]
    fn a_rule_beyond_the_requests_workspace_needs_the_global_rules_action() {
        assert_eq!(beyond_the_workspace(ScopeChoice::Workspace), None);
        for scope in [
            ScopeChoice::Global,
            ScopeChoice::Set(UserSetId::from_stored(3)),
        ] {
            assert_eq!(
                beyond_the_workspace(scope),
                Some((Action::ChangeGlobalRules, ResourceRef::Own)),
                "{scope:?}"
            );
        }
    }
}
