// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings and consents (`puddle-settings`). Documents are read through their versioning rules:
//! an older one is migrated and written back, unknown fields are kept and logged, one from a
//! newer Puddle is refused with 409.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use puddle_settings::{
    GLOBAL_SCHEMA_VERSION, GlobalSettings, Loaded, SettingsError, WORKSPACE_SCHEMA_VERSION,
    WorkspaceSettings, host_cpu_count,
};
use puddle_store::Role;
use puddle_types::WorkspaceId;
use serde_json::{Value, json};

use crate::authz::Principal;
use crate::extract::Path;
use crate::routes::AppState;
use crate::routes::settings_audit::{document_changes, record_changes};
use crate::settings::SettingsRepo;
use puddle_services::error::ApiErrorBody;
use puddle_services::error::{ApiError, ErrorCode, blocking};
use puddle_services::wire::{
    ConsentKind, ConsentRequest, Consents, GlobalSettingsRequest, GlobalSettingsView,
    WorkspaceSettingsRequest, WorkspaceSettingsView,
};

/// The document of a kind that was never saved: current, so reading it migrates and writes nothing.
fn empty(version: u32) -> Value {
    json!({ "schema_version": version })
}

/// A document that did not parse: a newer Puddle's keeps its own refusal, anything else is damage.
fn unreadable(what: &str, err: SettingsError) -> ApiError {
    match err {
        SettingsError::NewerSchema { .. } => err.into(),
        _ => ApiError::settings_unreadable(what, &err),
    }
}

/// Puts the log at the level the settings ask for (unless the environment set one), from start-up
/// on and at every change.
pub(crate) fn apply_log_level(settings: &GlobalSettings) {
    use puddle_settings::LogLevelChoice as Level;
    use tracing::level_filters::LevelFilter;
    let level = settings.ui.log_level();
    let changed = puddle_log::apply_setting(match level {
        Level::Error => LevelFilter::ERROR,
        Level::Warn => LevelFilter::WARN,
        Level::Info => LevelFilter::INFO,
        Level::Debug => LevelFilter::DEBUG,
        Level::Trace => LevelFilter::TRACE,
    });
    if changed {
        tracing::info!(level = level.as_str(), "log level set from the settings");
    }
}

pub(crate) fn load_global(repo: &dyn SettingsRepo) -> Result<Loaded<GlobalSettings>, ApiError> {
    const WHAT: &str = "the global settings";
    let document = repo
        .load_global()
        .map_err(|e| ApiError::settings_unreadable(WHAT, &e))?
        .unwrap_or_else(|| empty(GLOBAL_SCHEMA_VERSION));
    let loaded = GlobalSettings::from_document(document).map_err(|e| unreadable(WHAT, e))?;
    if !loaded.unknown_fields.is_empty() {
        tracing::warn!(fields = ?loaded.unknown_fields, "global settings have fields this Puddle doesn't know; kept");
    }
    if let Some(from) = loaded.migrated_from {
        repo.save_global(loaded.settings.to_document()?)?;
        tracing::info!(from, "global settings migrated");
    }
    Ok(loaded)
}

pub(crate) fn load_workspace(
    repo: &dyn SettingsRepo,
    workspace: &WorkspaceId,
) -> Result<Loaded<WorkspaceSettings>, ApiError> {
    let what = format!("the settings of workspace {workspace}");
    let document = repo
        .load_workspace(workspace)
        .map_err(|e| ApiError::settings_unreadable(&what, &e))?
        .unwrap_or_else(|| empty(WORKSPACE_SCHEMA_VERSION));
    let loaded = WorkspaceSettings::from_document(document).map_err(|e| unreadable(&what, e))?;
    if !loaded.unknown_fields.is_empty() {
        tracing::warn!(%workspace, fields = ?loaded.unknown_fields, "workspace settings have fields this Puddle doesn't know; kept");
    }
    if let Some(from) = loaded.migrated_from {
        repo.save_workspace(workspace, loaded.settings.to_document()?)?;
        tracing::info!(%workspace, from, "workspace settings migrated");
    }
    Ok(loaded)
}

/// Refuses a new workspace's own CPU count above the global maximum (the settings routes do the
/// same for the counts they set).
pub(crate) fn check_new_workspace_cpus(
    repo: &dyn SettingsRepo,
    cpus: Option<puddle_types::CpuCount>,
) -> Result<(), ApiError> {
    // A create without a count reads no settings: it must not fail on a damaged file.
    if cpus.is_none() {
        return Ok(());
    }
    check_cpus_within(cpus, &load_global(repo)?.settings.limits, "cpus")
        .map_err(|e| e.at_field(puddle_services::error::ErrorField::Cpus))
}

/// A CPU count above the global maximum is refused where it is set, so the user hears it then
/// instead of finding the count silently lowered at the next start.
fn check_cpus_within(
    cpus: Option<puddle_types::CpuCount>,
    limits: &puddle_settings::Limits,
    field: &str,
) -> Result<(), ApiError> {
    let max = limits.max_cpus_on(host_cpu_count());
    match cpus {
        Some(count) if count > max => Err(ApiError::invalid(format!(
            "{field}: {count} is more than the most CPUs a workspace may have ({max})"
        ))),
        _ => Ok(()),
    }
}

/// The global settings and the effective values of a workspace without overrides.
#[utoipa::path(
    get,
    path = "/api/settings",
    tag = "settings",
    responses(
        (status = OK, description = "global settings", body = GlobalSettingsView),
        (status = CONFLICT, description = "written by a newer Puddle (newer_settings), or damaged (settings_unreadable)", body = ApiErrorBody)
    )
)]
pub(crate) async fn get_global(
    State(state): State<AppState>,
) -> Result<Json<GlobalSettingsView>, ApiError> {
    let _lock = state.settings.lock().await;
    let loaded = blocking(move || load_global(state.settings.as_ref())).await?;
    Ok(Json(GlobalSettingsView::new(&loaded)))
}

/// Replaces the global settings listed in the body; `null` falls back to Puddle's default.
/// With the `revision` of the read the save was made from, a save over settings that changed
/// since is refused. Consents are changed through `/api/consents`.
#[utoipa::path(
    put,
    path = "/api/settings",
    tag = "settings",
    request_body = GlobalSettingsRequest,
    responses(
        (status = OK, description = "the new global settings", body = GlobalSettingsView),
        (status = CONFLICT, description = "written by a newer Puddle (newer_settings), damaged (settings_unreadable), or changed since the read named by `revision` (settings_changed)", body = ApiErrorBody),
        (status = UNPROCESSABLE_ENTITY, description = "a value out of range, or Microsoft's server chosen without consent", body = ApiErrorBody)
    )
)]
pub(crate) async fn put_global(
    State(state): State<AppState>,
    principal: Principal,
    crate::extract::Json(body): crate::extract::Json<GlobalSettingsRequest>,
) -> Result<Json<GlobalSettingsView>, ApiError> {
    let workspaces = state.workspaces.clone();
    let after = state.clone();
    let lock = state.settings.lock().await;
    let loaded = blocking(move || {
        let repo = state.settings.as_ref();
        let mut loaded = load_global(repo)?;
        if !body.matches(&loaded.settings) {
            return Err(ApiError::settings_changed());
        }
        let before = loaded.settings.to_document()?;
        body.apply_to(&mut loaded.settings)?;
        check_cpus_within(
            loaded.settings.workspace_defaults.cpus,
            &loaded.settings.limits,
            "workspace_defaults.cpus",
        )?;
        // Consent fails closed: Microsoft's server is only chosen while the recorded consent
        // covers the terms the popup shows today, not on a grant of other terms or a decline.
        if loaded.settings.vscode_server.server() == puddle_settings::ServerChoice::Microsoft
            && !loaded.settings.microsoft_consented()
        {
            return Err(ApiError::invalid(
                "vscode_server.server: Microsoft's server needs the user's consent first",
            ));
        }
        // The icon is never chosen before there is an image to show.
        if loaded.settings.ui.app_icon() == puddle_settings::AppIconChoice::Custom
            && repo.load_app_icon()?.is_none()
        {
            return Err(ApiError::invalid(
                "ui.app_icon: give Puddle an image before choosing your own icon",
            ));
        }
        let after = loaded.settings.to_document()?;
        repo.save_global(after.clone())?;
        record_changes(
            &state.store,
            principal.user,
            None,
            &document_changes(&before, &after),
        );
        Ok(loaded)
    })
    .await?;
    tracing::info!("global settings changed");
    apply_log_level(&loaded.settings);
    workspaces.settings_changed().await;
    drop(lock);
    crate::system_managed::refresh(&after).await;
    Ok(Json(GlobalSettingsView::new(&loaded)))
}

/// One workspace's overrides and effective values. A workspace without stored settings has no
/// overrides.
#[utoipa::path(
    get,
    path = "/api/settings/workspaces/{workspace}",
    tag = "settings",
    params(("workspace" = WorkspaceId, Path, description = "workspace name")),
    responses(
        (status = OK, description = "the workspace's settings", body = WorkspaceSettingsView),
        (status = BAD_REQUEST, description = "invalid workspace name", body = ApiErrorBody),
        (status = NOT_FOUND, description = "no such workspace", body = ApiErrorBody),
        (status = CONFLICT, description = "written by a newer Puddle (newer_settings), or damaged (settings_unreadable)", body = ApiErrorBody)
    )
)]
pub(crate) async fn get_workspace_settings(
    State(state): State<AppState>,
    Path(workspace): Path<WorkspaceId>,
) -> Result<Json<WorkspaceSettingsView>, ApiError> {
    let _lock = state.settings.lock().await;
    let view = blocking(move || {
        let repo = state.settings.as_ref();
        let global = load_global(repo)?;
        let loaded = load_workspace(repo, &workspace)?;
        Ok(WorkspaceSettingsView::new(
            workspace,
            &global.settings,
            &loaded,
        ))
    })
    .await?;
    Ok(Json(view))
}

/// The overrides that open the computer Puddle runs on to a workspace: the local-destination
/// toggles, wildcards reaching local names and the direct SSH way in. Under `serve` a plain user
/// owns a workspace but not that computer, so only the install's owner may change them.
fn refuse_local_reach_change(
    principal: Principal,
    before: &puddle_settings::WorkspaceLayer,
    after: &puddle_settings::WorkspaceLayer,
) -> Result<(), ApiError> {
    let unchanged = before.local_toggles == after.local_toggles
        && before.wildcards_reach_local == after.wildcards_reach_local
        && before.direct_ssh == after.direct_ssh;
    if principal.role == Role::Owner || unchanged {
        return Ok(());
    }
    Err(ApiError::new(
        StatusCode::FORBIDDEN,
        ErrorCode::Forbidden,
        "the local-network toggles, wildcards reaching local names and direct SSH open the \
         computer Puddle runs on to a workspace, so only its owner can change them",
    ))
}

/// Replaces one workspace's overrides; `null` inherits the global value. With the `revision` of
/// the read the save was made from, a save over settings that changed since is refused.
#[utoipa::path(
    put,
    path = "/api/settings/workspaces/{workspace}",
    tag = "settings",
    params(("workspace" = WorkspaceId, Path, description = "workspace name")),
    request_body = WorkspaceSettingsRequest,
    responses(
        (status = OK, description = "the workspace's new settings", body = WorkspaceSettingsView),
        (status = BAD_REQUEST, description = "invalid workspace name", body = ApiErrorBody),
        (status = FORBIDDEN, description = "a signed-in user who is not the install's owner changed the local-destination toggles, wildcards-reach-local or direct SSH: those open the computer Puddle runs on to the workspace", body = ApiErrorBody),
        (status = NOT_FOUND, description = "no such workspace; settings are never stored ahead of a create", body = ApiErrorBody),
        (status = CONFLICT, description = "written by a newer Puddle (newer_settings), damaged (settings_unreadable), or changed since the read named by `revision` (settings_changed)", body = ApiErrorBody),
        (status = UNPROCESSABLE_ENTITY, description = "a value out of range", body = ApiErrorBody)
    )
)]
pub(crate) async fn put_workspace_settings(
    State(state): State<AppState>,
    principal: Principal,
    Path(workspace): Path<WorkspaceId>,
    crate::extract::Json(body): crate::extract::Json<WorkspaceSettingsRequest>,
) -> Result<Json<WorkspaceSettingsView>, ApiError> {
    let workspaces = state.workspaces.clone();
    let after = state.clone();
    let lock = state.settings.lock().await;
    let view = blocking(move || {
        let repo = state.settings.as_ref();
        let global = load_global(repo)?;
        let mut loaded = load_workspace(repo, &workspace)?;
        if !body.matches(&loaded.settings) {
            return Err(ApiError::settings_changed());
        }
        let before = loaded.settings.overrides.clone();
        let before_document = loaded.settings.to_document()?;
        body.overrides.apply_to(&mut loaded.settings.overrides)?;
        refuse_local_reach_change(principal, &before, &loaded.settings.overrides)?;
        check_cpus_within(
            loaded.settings.overrides.cpus,
            &global.settings.limits,
            "overrides.cpus",
        )?;
        loaded.settings.tools.mise = body.tools.mise;
        loaded.settings.tools.repo_code = body.tools.repo_code;
        loaded.settings.ports.auto_forward = body.ports.auto_forward;
        let after = loaded.settings.to_document()?;
        repo.save_workspace(&workspace, after.clone())?;
        record_changes(
            &state.store,
            principal.user,
            Some(&workspace),
            &document_changes(&before_document, &after),
        );
        tracing::info!(%workspace, "workspace settings changed");
        Ok(WorkspaceSettingsView::new(
            workspace,
            &global.settings,
            &loaded,
        ))
    })
    .await?;
    workspaces.settings_changed().await;
    drop(lock);
    crate::system_managed::refresh(&after).await;
    Ok(Json(view))
}

/// Every consent and its state.
#[utoipa::path(
    get,
    path = "/api/consents",
    tag = "consents",
    responses(
        (status = OK, description = "the consents", body = Consents),
        (status = CONFLICT, description = "written by a newer Puddle (newer_settings), or damaged (settings_unreadable)", body = ApiErrorBody)
    )
)]
pub(crate) async fn get_consents(
    State(state): State<AppState>,
) -> Result<Json<Consents>, ApiError> {
    let _lock = state.settings.lock().await;
    let loaded = blocking(move || load_global(state.settings.as_ref())).await?;
    Ok(Json(Consents::from(&loaded.settings.consents)))
}

/// Records the user's answer to a consent prompt, with the terms version shown. Puddle stamps
/// the time.
///
/// An answer that leaves Microsoft's server chosen without a consent covering today's terms (a
/// decline, which is how the user withdraws it, or a record for other terms) also takes the
/// server choice back to code-server, in the same save. The server's telemetry and update
/// options stay as the user set them.
#[utoipa::path(
    put,
    path = "/api/consents/{kind}",
    tag = "consents",
    params(("kind" = ConsentKind, Path, description = "which consent")),
    request_body = ConsentRequest,
    responses(
        (status = OK, description = "every consent, after the change", body = Consents),
        (status = BAD_REQUEST, description = "unknown consent kind", body = ApiErrorBody),
        (status = CONFLICT, description = "written by a newer Puddle (newer_settings), or damaged (settings_unreadable)", body = ApiErrorBody),
        (status = UNPROCESSABLE_ENTITY, description = "invalid terms version", body = ApiErrorBody)
    )
)]
pub(crate) async fn put_consent(
    State(state): State<AppState>,
    principal: Principal,
    Path(kind): Path<ConsentKind>,
    crate::extract::Json(body): crate::extract::Json<ConsentRequest>,
) -> Result<Json<Consents>, ApiError> {
    let consent = body.into_consent(state.clock.now_ms())?;
    let after = state.clone();
    let lock = state.settings.lock().await;
    let consents = blocking(move || {
        let repo = state.settings.as_ref();
        let mut loaded = load_global(repo)?;
        let before = loaded.settings.to_document()?;
        loaded.settings.consents.set(kind.into(), consent);
        if loaded.settings.vscode_server.server() == puddle_settings::ServerChoice::Microsoft
            && !loaded.settings.microsoft_consented()
        {
            loaded.settings.vscode_server.server = Some(puddle_settings::ServerChoice::CodeServer);
        }
        let after = loaded.settings.to_document()?;
        repo.save_global(after.clone())?;
        record_changes(
            &state.store,
            principal.user,
            None,
            &document_changes(&before, &after),
        );
        Ok(Consents::from(&loaded.settings.consents))
    })
    .await?;
    drop(lock);
    crate::system_managed::refresh(&after).await;
    tracing::info!(kind = ?kind, "consent recorded");
    Ok(Json(consents))
}

#[cfg(test)]
mod tests;
