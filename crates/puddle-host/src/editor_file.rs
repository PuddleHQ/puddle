// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the editor opens in a workspace: its start folder, or the volume root. Never a generated
//! multi-root file. An earlier version wrote `.puddle/editor/<id>.code-workspace`; the
//! path stays so the server still opens such a file while it lists a folder, and a plan with no
//! provider for it takes Puddle's keys out.

use puddle_services::{workspaces::StartFolder, workspaces::WorkspaceRecord};
use puddle_types::{GuestPath, WorkspaceId};

/// Where the multi-root file lives, below the volume root.
const EDITOR_DIR: &str = ".puddle/editor";

/// The folder new terminals land in, below the volume root: the start folder, or with none set
/// the one repository of a workspace that lists exactly one. `None` is the volume root.
pub(crate) fn terminal_folder(record: &WorkspaceRecord) -> Option<StartFolder> {
    match (&record.start_folder, record.repositories.as_slice()) {
        (Some(folder), _) => Some(folder.clone()),
        (None, [only]) => StartFolder::parse(only.directory.as_str()).ok(),
        (None, _) => None,
    }
}

/// Where a new terminal lands: the start folder below `root`, or `root` itself.
pub(crate) fn start_path(root: &GuestPath, start: Option<&StartFolder>) -> GuestPath {
    match start {
        // A start folder is a checked relative path, so the join is a valid guest path.
        Some(folder) => {
            GuestPath::new(&format!("{}/{folder}", root.as_str())).unwrap_or_else(|_| root.clone())
        }
        None => root.clone(),
    }
}

/// Where the multi-root file of workspace `id` is, below the volume root `root`.
pub(crate) fn workspace_file_path(root: &GuestPath, id: &WorkspaceId) -> Option<GuestPath> {
    GuestPath::new(&format!(
        "{}/{EDITOR_DIR}/{id}.code-workspace",
        root.as_str()
    ))
    .ok()
}

#[cfg(test)]
mod tests;
