// SPDX-License-Identifier: AGPL-3.0-or-later
//! Files the user puts into a workspace: the [`UploadService`] trait the upload route calls,
//! [`NoUploads`] for a build without it, and [`FakeUploads`] for tests and the UI fixture.

#[cfg(any(test, feature = "testing"))]
use std::sync::{Mutex, PoisonError};

#[cfg(any(test, feature = "testing"))]
use futures_util::StreamExt as _;
use futures_util::future::BoxFuture;
use serde::Serialize;
use utoipa::ToSchema;

use crate::owned::OwnedWorkspace;
pub use crate::restore::UploadStream;

/// The folder a file goes to when the request names none.
pub const DEFAULT_FOLDER: &str = "/workspace/uploads";

/// Where a stored file is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct UploadedFile {
    /// The file's full path in the workspace. It differs from the name asked for when that name
    /// was taken (`a (1).txt`): nothing is overwritten.
    pub path: String,
}

/// Why a file was not stored.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum UploadServiceError {
    /// Not wired in this build or state (503).
    #[error("{0}")]
    Unavailable(String),
    /// The workspace is not running, or its agent is not connected yet (409).
    #[error("{0}")]
    NotRunning(String),
    /// The name, folder or size is refused (422).
    #[error("{0}")]
    Invalid(String),
    /// The file is larger than an upload may be (413).
    #[error("{0}")]
    TooLarge(String),
    /// The workspace could not store it: its disk is full, a folder is not writable, the transfer
    /// broke (503, with the reason).
    #[error("{0}")]
    Failed(String),
}

/// What the upload route asks the host.
pub trait UploadService: Send + Sync {
    /// Stores `size` bytes of `body` as `name` in `folder` of the running workspace. The bytes are
    /// passed on as they arrive. Nothing is overwritten: a taken name gets a number.
    fn upload(
        &self,
        workspace: &OwnedWorkspace,
        folder: String,
        name: String,
        size: u64,
        body: UploadStream,
    ) -> BoxFuture<'_, Result<UploadedFile, UploadServiceError>>;
}

/// The service when none is wired in.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoUploads;

impl UploadService for NoUploads {
    fn upload(
        &self,
        _: &OwnedWorkspace,
        _: String,
        _: String,
        _: u64,
        _: UploadStream,
    ) -> BoxFuture<'_, Result<UploadedFile, UploadServiceError>> {
        Box::pin(async {
            Err(UploadServiceError::Unavailable(
                "uploads are not available in this build".into(),
            ))
        })
    }
}

/// An in-memory service for tests and the UI fixture: every workspace runs except those named in
/// [`FakeUploads::stop`], and a file is a row of its path and bytes.
#[cfg(any(test, feature = "testing"))]
#[derive(Debug, Default)]
pub struct FakeUploads {
    state: Mutex<FakeState>,
}

#[cfg(any(test, feature = "testing"))]
#[derive(Debug, Default)]
struct FakeState {
    stopped: Vec<puddle_types::WorkspaceId>,
    files: Vec<(puddle_types::WorkspaceId, String, Vec<u8>)>,
}

#[cfg(any(test, feature = "testing"))]
impl FakeUploads {
    /// A fake where every workspace runs and no file exists.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Makes `workspace` stopped: an upload to it is refused.
    pub fn stop(&self, workspace: &puddle_types::WorkspaceId) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .stopped
            .push(workspace.clone());
    }

    /// The files stored so far: workspace, path, bytes.
    #[must_use]
    pub fn files(&self) -> Vec<(puddle_types::WorkspaceId, String, Vec<u8>)> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .files
            .clone()
    }
}

#[cfg(any(test, feature = "testing"))]
impl UploadService for FakeUploads {
    fn upload(
        &self,
        workspace: &OwnedWorkspace,
        folder: String,
        name: String,
        size: u64,
        mut body: UploadStream,
    ) -> BoxFuture<'_, Result<UploadedFile, UploadServiceError>> {
        let id = workspace.id().clone();
        Box::pin(async move {
            if self
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .stopped
                .contains(&id)
            {
                return Err(UploadServiceError::NotRunning(
                    "the workspace is not running".into(),
                ));
            }
            if name.is_empty() || name.contains('/') || !folder.starts_with('/') {
                return Err(UploadServiceError::Invalid("a bad name or folder".into()));
            }
            let mut bytes = Vec::new();
            while let Some(piece) = body.next().await {
                bytes.extend(piece.map_err(|e| UploadServiceError::Failed(e.to_string()))?);
            }
            if bytes.len() as u64 != size {
                return Err(UploadServiceError::Invalid(
                    "the body is not the announced size".into(),
                ));
            }
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let mut n = 0;
            let path = loop {
                let candidate = match (n, name.rfind('.')) {
                    (0, _) => name.clone(),
                    (n, Some(dot)) if dot > 0 => {
                        format!("{} ({n}){}", &name[..dot], &name[dot..])
                    }
                    (n, _) => format!("{name} ({n})"),
                };
                // flake-ok: a path inside the guest, always POSIX, never a path of this computer.
                let path = format!("{}/{candidate}", folder.trim_end_matches('/'));
                if !state.files.iter().any(|(w, p, _)| *w == id && *p == path) {
                    break path;
                }
                n += 1;
            };
            state.files.push((id, path.clone(), bytes));
            Ok(UploadedFile { path })
        })
    }
}

#[cfg(test)]
mod tests;
