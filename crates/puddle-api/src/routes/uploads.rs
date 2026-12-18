// SPDX-License-Identifier: AGPL-3.0-or-later
//! Files the user puts into a running workspace: one request, one file, streamed into the guest.
//! The workspace page's paste handler uses it, and so can any later drop zone.

use std::io;
use std::time::Duration;

use axum::Json;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use futures_util::StreamExt as _;
use serde::Deserialize;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::authz::Principal;
use crate::extract::{Path, Query};
use crate::routes::AppState;
use crate::routes::workspaces::owned;
use puddle_services::error::{ApiError, ApiErrorBody, ErrorCode};
use puddle_services::uploads::{DEFAULT_FOLDER, UploadedFile};

/// How long the upload may go without a byte before it is given up on. The upload has no limit on
/// its total time, so a client that stalls is what this ends.
pub(crate) const UPLOAD_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

/// The folder a file goes to.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UploadQuery {
    /// An absolute folder in the workspace. Missing parts are created. Default
    /// `/workspace/uploads`.
    folder: Option<String>,
}

/// Stores the request body as the file `name` in a folder of the running workspace and answers
/// the path it got. The body is the file's bytes and is passed on as it arrives, so a large file
/// does not sit in memory and the request has no total time limit (it ends when no byte arrives for
/// a minute). `Content-Length` is required. Nothing is overwritten: a taken name becomes
/// `name (1).ext`, `name (2).ext`, and the answer says which.
#[utoipa::path(
    post,
    path = "/api/workspaces/{id}/uploads/{name}",
    tag = "uploads",
    params(
        ("id" = String, Path, description = "workspace id"),
        ("name" = String, Path, description = "the file's name: one path part, at most 255 bytes"),
        ("folder" = Option<String>, Query, description = "an absolute folder in the workspace; missing parts are created (default /workspace/uploads)")
    ),
    request_body(content = Vec<u8>, content_type = "application/octet-stream", description = "the file"),
    responses(
        (status = CREATED, description = "the file is stored", body = UploadedFile),
        (status = NOT_FOUND, description = "no such workspace", body = ApiErrorBody),
        (status = CONFLICT, description = "the workspace is not running", body = ApiErrorBody),
        (status = LENGTH_REQUIRED, description = "no Content-Length", body = ApiErrorBody),
        (status = REQUEST_TIMEOUT, description = "no part of the file arrived for a minute; nothing is stored", body = ApiErrorBody),
        (status = PAYLOAD_TOO_LARGE, description = "the file is larger than 4 GiB", body = ApiErrorBody),
        (status = UNPROCESSABLE_ENTITY, description = "the name or folder is refused, or the body is not as long as Content-Length says; the message says why", body = ApiErrorBody),
        (status = SERVICE_UNAVAILABLE, description = "uploads are not available, or the workspace could not store the file (its disk is full, a folder is not writable); the message says why", body = ApiErrorBody)
    )
)]
pub(crate) async fn upload_file(
    State(state): State<AppState>,
    principal: Principal,
    Path((id, name)): Path<(String, String)>,
    Query(query): Query<UploadQuery>,
    headers: HeaderMap,
    body: Body,
) -> Result<(StatusCode, Json<UploadedFile>), ApiError> {
    let workspace = owned(&state, principal, &id).await?;
    let size = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::LENGTH_REQUIRED,
                ErrorCode::BadRequest,
                "send the file's size in Content-Length",
            )
        })?;
    let stalled = Arc::new(AtomicBool::new(false));
    let flag = stalled.clone();
    let stream = futures_util::stream::unfold(body.into_data_stream(), move |mut pieces| {
        let stalled = flag.clone();
        async move {
            match tokio::time::timeout(UPLOAD_IDLE_TIMEOUT, pieces.next()).await {
                Ok(Some(piece)) => {
                    Some((piece.map(|b| b.to_vec()).map_err(io::Error::other), pieces))
                }
                Ok(None) => None,
                Err(_) => {
                    stalled.store(true, Ordering::Release);
                    Some((Err(io::Error::other("the upload stalled")), pieces))
                }
            }
        }
    })
    .boxed();
    let folder = query.folder.unwrap_or_else(|| DEFAULT_FOLDER.to_owned());
    let stored = state
        .uploads
        .upload(&workspace, folder, name, size, stream)
        .await;
    if stalled.load(Ordering::Acquire) {
        return Err(ApiError::new(
            StatusCode::REQUEST_TIMEOUT,
            ErrorCode::Unavailable,
            "the upload stopped arriving; send the file again",
        ));
    }
    Ok((StatusCode::CREATED, Json(stored?)))
}
