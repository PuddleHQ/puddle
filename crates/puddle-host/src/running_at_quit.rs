// SPDX-License-Identifier: AGPL-3.0-or-later
//! The workspaces that were running when Puddle quit, kept in a small file so the next start can
//! start them again when the user asked for that.
//!
//! Only a clean quit writes it, and every start takes it ([`RunningAtQuit::take`] deletes it), so a
//! crash, a power cut or a start that does nothing with it leaves no list for a later start.

use std::collections::BTreeSet;
use std::path::PathBuf;

use puddle_types::WorkspaceId;
use serde::{Deserialize, Serialize};

/// The file's format version; a file with another one was not written by this Puddle.
const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct File {
    version: u32,
    /// The ids of the workspaces that were running.
    running: BTreeSet<String>,
}

/// The file in the data folder.
#[derive(Debug, Clone)]
pub(crate) struct RunningAtQuit {
    path: PathBuf,
}

impl RunningAtQuit {
    pub(crate) fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Writes `running`; no entries removes the file. A failure is logged: the quit goes on, and
    /// the next start restores nothing.
    pub(crate) fn save(&self, running: &BTreeSet<WorkspaceId>) {
        let result = if running.is_empty() {
            match std::fs::remove_file(&self.path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            }
        } else {
            let file = File {
                version: VERSION,
                running: running.iter().map(ToString::to_string).collect(),
            };
            serde_json::to_vec_pretty(&file)
                .map_err(|e| e.to_string())
                .and_then(|body| {
                    puddle_fs::private::write_atomic(&self.path, &body).map_err(|e| e.to_string())
                })
        };
        if let Err(error) = result {
            tracing::warn!(path = %self.path.display(), %error, "the workspaces running at this quit were not saved");
        }
    }

    /// What the last clean quit saved, and deletes the file: whatever the caller does with the
    /// list, no later start sees it again. Nothing when there is no file; a file that is
    /// unreadable, not valid, of another version or naming an id that is no workspace id gives
    /// nothing (with a log line), since a start must never fail on it.
    pub(crate) fn take(&self) -> BTreeSet<WorkspaceId> {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return BTreeSet::new(),
            Err(e) => {
                tracing::warn!(path = %self.path.display(), error = %e, "the list of workspaces running at the last quit cannot be read and is ignored");
                return BTreeSet::new();
            }
        };
        if let Err(e) = std::fs::remove_file(&self.path) {
            tracing::warn!(path = %self.path.display(), error = %e, "the list of workspaces running at the last quit was not deleted");
        }
        let file: File = match serde_json::from_slice(&bytes) {
            Ok(file) => file,
            Err(e) => {
                tracing::warn!(path = %self.path.display(), error = %e, "the list of workspaces running at the last quit is not valid and is ignored");
                return BTreeSet::new();
            }
        };
        if file.version != VERSION {
            tracing::warn!(path = %self.path.display(), version = file.version, "the list of workspaces running at the last quit is of another version and is ignored");
            return BTreeSet::new();
        }
        file.running
            .into_iter()
            .filter_map(|id| match WorkspaceId::new(&id) {
                Ok(id) => Some(id),
                Err(e) => {
                    tracing::warn!(error = %e, "a running-at-quit entry names no workspace and is ignored");
                    None
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;
