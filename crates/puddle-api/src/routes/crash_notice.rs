// SPDX-License-Identifier: AGPL-3.0-or-later
//! The notice after a crash or a failed start: the newest report the user was not told about, and
//! the dismiss that records it. The owner alone may read it, like the log bundle that carries the
//! same files (see [`crate::authz::Action::ExportLogs`]).

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use puddle_log::CrashKind;

use crate::routes::AppState;
use puddle_services::error::{ApiError, ApiErrorBody, ErrorCode, blocking};
use puddle_services::wire::{CrashNotice, CrashNoticeKind, CrashNoticeState, DismissCrashNotice};

/// The newest crash or failed start in the data folder that the user has not dismissed, or `null`.
/// A crash file this run wrote itself is not announced: the notice is for the launch after one.
#[utoipa::path(
    get,
    path = "/api/crash-notice",
    tag = "logs",
    responses(
        (status = OK, description = "the notice to show, or none", body = CrashNoticeState),
        (status = FORBIDDEN, description = "only the owner may read it", body = ApiErrorBody)
    )
)]
pub(crate) async fn get_crash_notice(
    State(state): State<AppState>,
) -> Result<Json<CrashNoticeState>, ApiError> {
    let folder = state.data_folder.clone();
    let notice = blocking(move || {
        Ok(folder.and_then(|data| puddle_log::pending_crash_notice(&data, std::process::id())))
    })
    .await?;
    Ok(Json(CrashNoticeState {
        notice: notice.map(|n| CrashNotice {
            kind: match n.kind {
                CrashKind::Crash => CrashNoticeKind::Crash,
                CrashKind::StartupError => CrashNoticeKind::StartupError,
            },
            at_ms: n.at_ms,
            detail: n.detail,
        }),
    }))
}

/// Records that the user has seen the notice, so the same crash or failed start is not announced
/// again; one that happens after it is.
#[utoipa::path(
    post,
    path = "/api/crash-notice/dismiss",
    tag = "logs",
    request_body = DismissCrashNotice,
    responses(
        (status = NO_CONTENT, description = "recorded"),
        (status = FORBIDDEN, description = "only the owner may dismiss it", body = ApiErrorBody),
        (status = SERVICE_UNAVAILABLE, description = "the record could not be written", body = ApiErrorBody)
    )
)]
pub(crate) async fn dismiss_crash_notice(
    State(state): State<AppState>,
    crate::extract::Json(body): crate::extract::Json<DismissCrashNotice>,
) -> Result<StatusCode, ApiError> {
    let folder = state.data_folder.clone();
    blocking(move || {
        if let Some(data) = folder {
            puddle_log::dismiss_crash_notice(&data, body.at_ms).map_err(|e| {
                ApiError::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    ErrorCode::Unavailable,
                    e.to_string(),
                )
            })?;
        }
        Ok(())
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
