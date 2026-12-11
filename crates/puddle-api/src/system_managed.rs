// SPDX-License-Identifier: AGPL-3.0-or-later
//! System managed: which hosts Puddle allows because of the user's own setup (rules spec R-41).
//! Derived from the settings here and handed to the store, at start and after every settings
//! or consent change, so the allows follow the choices that justify them.

use puddle_settings::{GlobalSettings, MiseMode, WorkspaceSettings, mise_mode};
use puddle_store::{MISE_TOOLS_SLUG, SystemPlan, SystemReason};
use puddle_types::{Problem, WorkspaceId};

use crate::routes::AppState;
use crate::routes::settings::{load_global, load_workspace};
use puddle_services::error::blocking;

/// The System managed reasons for a setup.
///
/// - `mise`: the workspaces with mise on (the global switch and their own), which get the two
///   hosts of the pinned download and the version lists.
/// - the "mise tools" set is hidden while the global tools switch is off.
///
/// No editor or SSH client is derived (R-41): the browser editor's server choice and direct SSH
/// allow no host; the editor's downloads and extensions wait in the Inbox like any other request.
#[must_use]
pub(crate) fn plan(global: &GlobalSettings, mise: &[WorkspaceId]) -> SystemPlan {
    let mut plan = SystemPlan::default();
    // The managed tools layer's hosts are a built-in set only while the layer is on.
    if !global.tools.mise() {
        plan.hidden_sets.insert(MISE_TOOLS_SLUG);
    }
    for workspace in mise {
        plan.workspaces
            .entry(workspace.clone())
            .or_default()
            .insert(SystemReason::Mise);
    }
    plan
}

/// Derives the plan from the stored settings and the workspaces, and hands it to the store. Run
/// at start and after every change that can move it: global or workspace settings, a consent, a
/// workspace made or deleted. Takes the settings lock itself, so call it after releasing it.
///
/// A failure leaves the store's reasons as they were and raises the problem [`PROBLEM_KEY`], which
/// the next successful refresh ends. A workspace list that can't be read counts as no workspace
/// with mise on (an allow is only ever dropped then) and raises the same problem.
pub(crate) async fn refresh(state: &AppState) {
    let (names, list_error): (Vec<WorkspaceId>, Option<String>) =
        match crate::routes::every_user_workspaces(
            state.workspaces.as_ref(),
            state.all_users.as_deref(),
        )
        .await
        {
            Ok(records) => (records.into_iter().map(|w| w.id).collect(), None),
            Err(err) => (Vec::new(), Some(err.to_string())),
        };
    let (store, settings) = (state.store.clone(), state.settings.clone());
    let _lock = state.settings.lock().await;
    let result = blocking(move || {
        let repo = settings.as_ref();
        let global = load_global(repo)?;
        crate::routes::settings::apply_log_level(&global.settings);
        let mut mise = Vec::new();
        for name in names {
            // A workspace whose settings cannot be read gets neither: an allow is only ever dropped.
            let Ok(own) = load_workspace(repo, &name) else {
                continue;
            };
            if mise_on(&global.settings, &own.settings) {
                mise.push(name);
            }
        }
        Ok(store.set_system_managed(&plan(&global.settings, &mise))?)
    })
    .await;
    match (result, list_error) {
        (Ok(closed), None) => {
            state.problems.clear(PROBLEM_KEY);
            if !closed.is_empty() {
                let count = closed.len();
                tracing::info!(count, "System managed hosts decided waiting requests");
            }
        }
        (Ok(_), Some(reason)) => state.problems.raise(Problem::new(
            PROBLEM_KEY,
            "Puddle could not read the workspace list, so it allows no hosts for mise",
            format!(
                "{reason}. The mise download and version lists wait for approval in workspaces \
                 with mise on until the list can be read; change a setting or restart Puddle to \
                 try again."
            ),
        )),
        (Err(err), _) => state.problems.raise(Problem::new(
            PROBLEM_KEY,
            "Puddle could not update which hosts it allows for your setup",
            format!(
                "{}. The hosts it allowed before stay as they were, so a change you just made to \
                 mise may not apply yet; change the setting again to try again.",
                err.reason()
            ),
        )),
    }
}

fn mise_on(global: &GlobalSettings, own: &WorkspaceSettings) -> bool {
    matches!(mise_mode(global, Some(own)), MiseMode::On { .. })
}

/// The key of the problem a failed [`refresh`] raises.
const PROBLEM_KEY: &str = "system-managed";

#[cfg(test)]
mod tests;
