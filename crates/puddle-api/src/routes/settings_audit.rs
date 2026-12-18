// SPDX-License-Identifier: AGPL-3.0-or-later
//! The audit record of a saved settings change: one `settings_changed` record per save that
//! changed something, naming each setting with its new and old value.
//!
//! The settings documents are compared whole, so a setting added later is covered without code
//! here. A value that could be a secret, a path or free text is never copied: the record says
//! only that the setting changed. No settings field holds a secret (credentials live in the
//! credential store), and the rule here is stricter than that: only a bool, a number or a short
//! plain string is ever shown.

use std::collections::BTreeMap;

use puddle_store::{Store, UserId, WorkspaceOpKind};
use puddle_types::WorkspaceId;
use serde_json::Value;

use crate::routes::record_op;

/// A string longer than this is not copied into the record.
const MAX_SHOWN: usize = 64;

/// How many names of a changed list the record spells out, per direction.
const MAX_NAMES: usize = 5;

/// Keys the window or the first-run flow write for its own upkeep: not a choice of the user.
const BOOKKEEPING: &[&str] = &["ui.last_seen_version", "ui.workspace_sort"];

/// Keys whose value is never copied: a path or socket under the user's home, and free-form
/// editor content.
const HIDDEN: &[&str] = &[
    "ui.ssh_agent_pipe",
    ".editor.settings",
    ".editor.keybindings",
    ".editor.extensions",
];

/// The words for the settings a reader looks for. A key not listed is named by its own path.
const LABELS: &[(&str, &str)] = &[
    ("local_toggles.loopback", "This computer (loopback)"),
    ("local_toggles.private", "Private networks"),
    ("local_toggles.link_local", "Link-local"),
    ("local_toggles.metadata", "Cloud metadata"),
    ("local_toggles.special", "Other special ranges"),
    ("local_toggles.company_network", "Company network"),
    (
        "wildcards_reach_local",
        "Suffix rules reach local addresses",
    ),
    ("direct_ssh", "Direct SSH"),
    ("capture_logins", "Capture logins"),
    ("warn_foreign_credentials", "Warn about foreign credentials"),
    ("memory", "Memory"),
    ("cpus", "CPUs"),
    ("tools.mise", "Managed tools"),
    ("tools.repo_code", "Run repository code"),
    ("ports.auto_forward", "Forward ports"),
    ("vscode_server.server", "VS Code server"),
    ("vscode_server.telemetry", "VS Code server telemetry"),
    ("limits.max_cpus", "Most CPUs"),
    ("consents.telemetry.state", "Telemetry consent"),
    ("consents.crash_reports.state", "Crash report consent"),
    ("consents.vscode_server.state", "VS Code server consent"),
    ("ui.ssh_agent_pipe", "SSH agent"),
];

/// One changed setting: its label and what became of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Change {
    label: String,
    text: String,
}

/// A bool as the settings screen shows it.
pub(crate) fn on_off(value: bool) -> &'static str {
    if value { "on" } else { "off" }
}

impl Change {
    /// A value that went from `old` to `new`; `None` is the default.
    pub(crate) fn value(label: &str, old: Option<&str>, new: Option<&str>) -> Self {
        Self {
            label: label.to_owned(),
            text: format!(
                "{} (was {})",
                new.unwrap_or("default"),
                old.unwrap_or("default")
            ),
        }
    }

    /// A setting whose value the record must not hold.
    pub(crate) fn hidden(label: &str) -> Self {
        Self {
            label: label.to_owned(),
            text: "changed".to_owned(),
        }
    }

    /// A list of names, as the names that were added and removed; `None` when it is the same
    /// set.
    pub(crate) fn names(label: &str, before: &[String], after: &[String]) -> Option<Self> {
        let spell = |verb: &str, names: Vec<&String>| {
            if names.is_empty() {
                return None;
            }
            let shown: Vec<&str> = names.iter().take(MAX_NAMES).map(|n| n.as_str()).collect();
            let more = names.len().saturating_sub(MAX_NAMES);
            let tail = if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            };
            Some(format!("{verb} {}{tail}", shown.join(", ")))
        };
        let added = spell(
            "added",
            after.iter().filter(|n| !before.contains(n)).collect(),
        );
        let removed = spell(
            "removed",
            before.iter().filter(|n| !after.contains(n)).collect(),
        );
        let text = [added, removed]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("; ");
        (!text.is_empty()).then(|| Self {
            label: label.to_owned(),
            text,
        })
    }
}

/// The record's detail: `Private networks on (was off); Direct SSH off (was default)`.
fn detail(changes: &[Change]) -> String {
    changes
        .iter()
        .map(|c| format!("{} {}", c.label, c.text))
        .collect::<Vec<_>>()
        .join("; ")
}

/// Writes the one record of a save, or nothing when nothing changed. `workspace` is the workspace
/// the settings belong to, `None` for the install's.
pub(crate) fn record_changes(
    store: &Store,
    user: UserId,
    workspace: Option<&WorkspaceId>,
    changes: &[Change],
) {
    if changes.is_empty() {
        return;
    }
    record_op(
        store,
        user,
        WorkspaceOpKind::SettingsChanged,
        workspace,
        Some(detail(changes)),
    );
}

/// Whether the value at `path` is never copied into a record.
fn is_hidden(path: &str) -> bool {
    HIDDEN.iter().any(|hidden| path.ends_with(hidden))
}

/// The leaves of a settings document by dotted path. A hidden key is one leaf whatever it holds;
/// an array is a leaf too.
fn leaves(path: &str, value: &Value, out: &mut BTreeMap<String, Value>) {
    match value {
        Value::Object(map) if !is_hidden(path) => {
            for (key, inner) in map {
                let inner_path = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                leaves(&inner_path, inner, out);
            }
        }
        // A stored null is an unset setting, the same as a missing key.
        Value::Null => {}
        _ => {
            out.insert(path.to_owned(), value.clone());
        }
    }
}

/// What a leaf shows as, or `None` when its value must not be copied.
fn shown(value: &Value) -> Option<String> {
    match value {
        Value::Bool(b) => Some(on_off(*b).to_owned()),
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) if s.len() <= MAX_SHOWN && !s.chars().any(char::is_control) => {
            Some(s.clone())
        }
        _ => None,
    }
}

/// A setting nobody chose: the window's upkeep, the first-run flow and the time of a consent.
fn bookkeeping(path: &str) -> bool {
    path == "schema_version"
        || path.starts_with("first_run")
        || BOOKKEEPING.contains(&path)
        || (path.starts_with("consents.") && path.rsplit('.').next() == Some("at"))
}

/// The label of a settings path: the words above, with the scope the path names in front.
fn label(path: &str) -> String {
    let (scope, rest) = match path.strip_prefix("workspace_defaults.") {
        Some(rest) => ("All workspaces, ", rest),
        None => ("", path.strip_prefix("overrides.").unwrap_or(path)),
    };
    let name = LABELS
        .iter()
        .find(|(key, _)| *key == rest)
        .map_or(rest, |(_, words)| *words);
    format!("{scope}{name}")
}

/// The settings that differ between two documents of one kind, in path order.
pub(crate) fn document_changes(before: &Value, after: &Value) -> Vec<Change> {
    let (mut old, mut new) = (BTreeMap::new(), BTreeMap::new());
    leaves("", before, &mut old);
    leaves("", after, &mut new);
    let mut paths: Vec<&String> = old.keys().chain(new.keys()).collect();
    paths.sort();
    paths.dedup();
    paths
        .into_iter()
        .filter(|path| !bookkeeping(path) && old.get(*path) != new.get(*path))
        .map(|path| {
            let (was, now) = (old.get(path), new.get(path));
            let text = |v: Option<&Value>| v.map(shown);
            match (text(was), text(now)) {
                _ if is_hidden(path) => Change::hidden(&label(path)),
                (Some(None), _) | (_, Some(None)) => Change::hidden(&label(path)),
                (was, now) => Change::value(
                    &label(path),
                    was.flatten().as_deref(),
                    now.flatten().as_deref(),
                ),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests;
