// SPDX-License-Identifier: AGPL-3.0-or-later
//! Workspace disks the workspace list does not name: listing them and restoring one.
//!
//! Puddle keeps such a disk (a lost or outdated workspace list is the usual cause) and never
//! removes it. A restore adds the list entry back; there is no route that deletes a disk.

use crate::authz::Principal;
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use puddle_services::owned::OwnedWorkspace;
use puddle_types::WorkspaceId;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use crate::extract::Path;
use crate::routes::AppState;
use crate::routes::workspaces::{StoreGitSetup, view};
use puddle_services::error::ApiErrorBody;
use puddle_services::error::{ApiError, blocking};
use puddle_services::wire::{OrphanVolumeList, OrphanVolumeView, RestoreOrphanRequest, Workspace};
use puddle_services::workspaces::{GitSetup as _, RepoUrl};

/// The workspace disks Puddle keeps that no workspace in its list claims, read fresh from the
/// runtime on every call. Puddle cannot tell from outside whether such a disk holds any files.
/// A client refetches on `problems_changed` and when the workspace list changes.
#[utoipa::path(
    get,
    path = "/api/orphan-volumes",
    tag = "orphan-volumes",
    responses(
        (status = OK, description = "the unclaimed workspace disks", body = OrphanVolumeList),
        (status = SERVICE_UNAVAILABLE, description = "the runtime cannot list its disks", body = ApiErrorBody)
    )
)]
pub(crate) async fn list_orphan_volumes(
    State(state): State<AppState>,
) -> Result<Json<OrphanVolumeList>, ApiError> {
    let ids = state.workspaces.orphan_volumes().await?;
    Ok(Json(OrphanVolumeList {
        volumes: ids
            .into_iter()
            .map(|id| OrphanVolumeView {
                volume: id.volume_name().to_string(),
                id: id.to_string(),
            })
            .collect(),
    }))
}

/// Adds a list entry for an unclaimed workspace disk, named after the disk. Its repositories are
/// the checkouts on the disk that have a readable remote address (read in a short-lived
/// maintenance sandbox with no route out); when there is none, `repository` is used. Nothing is
/// written to the disk and an existing list entry is never replaced. The workspace is stopped:
/// start it to use it.
#[utoipa::path(
    post,
    path = "/api/orphan-volumes/{id}/restore",
    tag = "orphan-volumes",
    params(("id" = String, Path, description = "the disk's workspace id")),
    request_body = RestoreOrphanRequest,
    responses(
        (status = CREATED, description = "the workspace, now in the list", body = Workspace),
        (status = NOT_FOUND, description = "no such workspace disk", body = ApiErrorBody),
        (status = CONFLICT, description = "the list already names the workspace, or something holds the disk", body = ApiErrorBody),
        (status = UNPROCESSABLE_ENTITY, description = "no address could be read from the disk and none was given, or the address is refused", body = ApiErrorBody),
        (status = SERVICE_UNAVAILABLE, description = "the list cannot be saved, or the disk cannot be read", body = ApiErrorBody)
    )
)]
pub(crate) async fn restore_orphan_volume(
    State(state): State<AppState>,
    principal: Principal,
    Path(id): Path<String>,
    crate::extract::Json(body): crate::extract::Json<RestoreOrphanRequest>,
) -> Result<(StatusCode, Json<Workspace>), ApiError> {
    let id = WorkspaceId::new(&id)
        .map_err(|_| ApiError::not_found(format!("no workspace disk {id:?}")))?;
    let repository = body
        .repository
        .as_deref()
        .map(|url| RepoUrl::parse(url).map_err(ApiError::invalid))
        .transpose()?;
    let restoring = state.restores.enter(&id);
    let store = state.store.clone();
    let restored = id.clone();
    let (owner, recorded_here) = blocking(move || {
        // The disk of a workspace a user had stays theirs; any other becomes the restorer's (only
        // the owner restores disks). Recorded first, so the workspace is never listed as nobody's.
        let before = store.workspace_owner(&restored)?;
        let owner = before.unwrap_or(principal.user);
        StoreGitSetup::new(store).claim(&restored, owner)?;
        Ok((owner, before.is_none()))
    })
    .await?;
    if recorded_here {
        restoring.note_recorded();
    }
    let git = StoreGitSetup::new(state.store.clone());
    let record = match state
        .workspaces
        .restore_orphan(&id, owner, repository, &git)
        .await
    {
        Ok(record) => record,
        Err(err) => {
            release_unlisted(&state, restoring, owner).await;
            return Err(err.into());
        }
    };
    crate::system_managed::refresh(&state).await;
    // The handle is for the disk's owner, who is the restorer unless the disk was another user's.
    let (store, restored) = (state.store.clone(), record.id.clone());
    let workspace = blocking(move || {
        OwnedWorkspace::resolve(&*store, owner, &restored)
            .map_err(puddle_services::workspaces::WorkspaceError::from)
            .map_err(ApiError::from)
    })
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(
            view(&state, &workspace, record)
                .await
                .with_identities(git.take()),
        ),
    ))
}

/// Takes back the owner row a restore wrote when it failed, the workspace is still not in the
/// list and no other restore of the disk is running, so the disk is nobody's again; left behind,
/// the row would make another user's restore of the disk a conflict. A disk the list names, or
/// one that cannot be checked, keeps it. A restore that runs beside this one needs the row (it
/// resolves its answer by it), so the last of them to end decides.
async fn release_unlisted(state: &AppState, restoring: Restoring, owner: puddle_store::UserId) {
    let id = restoring.id.clone();
    let still_unclaimed = state
        .workspaces
        .orphan_volumes()
        .await
        .is_ok_and(|ids| ids.contains(&id));
    let store = state.store.clone();
    let released = blocking(move || {
        restoring.leave(|recorded_by_a_restore, last| {
            if takes_back_the_owner(still_unclaimed, recorded_by_a_restore, last) {
                store.release_workspace_owner(&id, owner)?;
            }
            Ok(())
        })
    })
    .await;
    if let Err(err) = released {
        tracing::warn!(error = ?err, "could not take back the owner of a disk whose restore failed");
    }
}

/// The owner row goes only when the disk is still unlisted, a restore wrote the row and no other
/// restore of the disk runs: each condition alone is not enough.
fn takes_back_the_owner(still_unlisted: bool, recorded_by_a_restore: bool, last: bool) -> bool {
    still_unlisted && recorded_by_a_restore && last
}

/// The restores running now, by disk, and whether one of them wrote the disk's owner row.
#[derive(Clone, Default)]
pub(crate) struct RestoresInFlight(Arc<Mutex<BTreeMap<WorkspaceId, InFlight>>>);

#[derive(Default)]
struct InFlight {
    running: usize,
    recorded: bool,
}

impl RestoresInFlight {
    /// Counts a restore of `id` until the returned handle is dropped or left. Call it before
    /// reading the disk's owner, so a restore that fails never takes back a row another one
    /// that began earlier or later is waiting on.
    fn enter(&self, id: &WorkspaceId) -> Restoring {
        lock(&self.0).entry(id.clone()).or_default().running += 1;
        Restoring {
            map: self.0.clone(),
            id: id.clone(),
            left: false,
        }
    }
}

/// One running restore of a disk.
pub(crate) struct Restoring {
    map: Arc<Mutex<BTreeMap<WorkspaceId, InFlight>>>,
    id: WorkspaceId,
    left: bool,
}

impl Restoring {
    /// This restore wrote the disk's owner row.
    fn note_recorded(&self) {
        if let Some(entry) = lock(&self.map).get_mut(&self.id) {
            entry.recorded = true;
        }
    }

    /// Ends this restore and runs `then` with whether any restore of the disk wrote the owner
    /// row and whether this was the last one running, all under the lock a new restore needs to
    /// begin, so none begins between the answer and what `then` does with it.
    fn leave<T>(mut self, then: impl FnOnce(bool, bool) -> T) -> T {
        let mut map = lock(&self.map);
        let (recorded, last) = Self::step_out(&mut map, &self.id);
        self.left = true;
        then(recorded, last)
    }

    fn step_out(map: &mut BTreeMap<WorkspaceId, InFlight>, id: &WorkspaceId) -> (bool, bool) {
        let entry = map.entry(id.clone()).or_default();
        entry.running = entry.running.saturating_sub(1);
        let state = (entry.recorded, entry.running == 0);
        if state.1 {
            map.remove(id);
        }
        state
    }
}

impl Drop for Restoring {
    fn drop(&mut self) {
        if !self.left {
            Self::step_out(&mut lock(&self.map), &self.id);
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests;
