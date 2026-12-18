// SPDX-License-Identifier: AGPL-3.0-or-later
//! The editor server's own Machine settings (`<user data>/Machine/settings.json`, the "Remote"
//! scope a window shows beside the user's settings), merged before each start of the server.
//!
//! Puddle owns two keys there: `search.exclude` of `.puddle`, and `files.watcherExclude` of
//! `.puddle`'s whole tree (the server's file watcher would otherwise spend inotify watches and CPU
//! on its own cache folder). A window on the volume root sees
//! Puddle's own folder beside the checkouts, and it holds the editor server's data: caches of
//! every built-in extension's manifest, logs, installed extensions and, for Microsoft's server, a
//! whole server build. Without the key a search or a Quick Open lists those files with the user's
//! own, first, because `.puddle` sorts before the checkouts. VS Code anchors a pattern without `**/`
//! to the folder it opened, so a `.puddle` inside a checkout is still searched.
//!
//! Every other key and comment in the file is the user's and keeps its bytes; VS Code merges an
//! object setting across scopes, so the user's own `search.exclude` patterns still apply. A file
//! that does not parse is left as it is.

use std::io;
use std::path::{Path, PathBuf};

use puddle_agent_proto::editor::{EditorServer, ServerKind};
use puddle_types::{MergeEntry, MergeFormat, MergeSpec, Merged};
use serde_json::json;

use super::USER_DATA;
use crate::microsoft;

/// Puddle's own folder at the volume root (`puddle_workspace::layout::PUDDLE_DIR`; the guest agent
/// does not depend on that crate).
const PUDDLE_DIR: &str = ".puddle";

/// The watcher matches absolute paths, so the pattern needs the leading `**/`.
const WATCHER_PATTERN: &str = "**/.puddle/**";

/// The folder below the data folder that the server takes as its user data: code-server is given
/// it with `--user-data-dir`, Microsoft's server makes it below its `--server-data-dir`.
fn user_data(server: &EditorServer) -> PathBuf {
    let data = Path::new(&server.data);
    match server.kind {
        ServerKind::CodeServer => data.join(USER_DATA),
        ServerKind::Microsoft { .. } => data.join(microsoft::SERVER_DATA).join("data"),
    }
}

/// The folder the server reads its Machine settings from.
fn dir(server: &EditorServer) -> PathBuf {
    user_data(server).join("Machine")
}

/// Where the server reads its Machine settings.
pub(super) fn path(server: &EditorServer) -> PathBuf {
    dir(server).join("settings.json")
}

/// The keys Puddle owns in the file.
fn spec() -> io::Result<MergeSpec> {
    let exclude = MergeEntry::json(&["search.exclude", PUDDLE_DIR], &json!(true));
    let watcher = MergeEntry::json(&["files.watcherExclude", WATCHER_PATTERN], &json!(true));
    MergeSpec::new(MergeFormat::Jsonc, vec![exclude, watcher]).map_err(io::Error::other)
}

/// Sets Puddle's keys in the server's Machine settings. Returns the folders and the file it made,
/// for the caller to hand to the server's user (the file it changed keeps its owner).
pub(super) fn merge(server: &EditorServer) -> io::Result<Vec<PathBuf>> {
    let file = path(server);
    let existing = match std::fs::read(&file) {
        Ok(bytes) => Some(bytes),
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(err),
    };
    let bytes = match spec()?.apply(existing.as_deref(), &[]) {
        Ok(Merged::Write(bytes)) => bytes,
        Ok(Merged::Unchanged) => return Ok(Vec::new()),
        Err(refusal) => {
            tracing::warn!(file = %file.display(), %refusal, "the editor's Machine settings were left as they are");
            return Ok(Vec::new());
        }
    };
    let mut made = Vec::new();
    if existing.is_none() {
        let mut missing: Vec<PathBuf> = file
            .ancestors()
            .skip(1)
            .take_while(|dir| !dir.exists())
            .map(Path::to_path_buf)
            .collect();
        missing.reverse();
        std::fs::create_dir_all(dir(server))?;
        made.extend(missing);
        made.push(file.clone());
    }
    puddle_fs::private::write_atomic(&file, &bytes)?;
    Ok(made)
}

#[cfg(test)]
mod tests;
