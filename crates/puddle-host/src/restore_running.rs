// SPDX-License-Identifier: AGPL-3.0-or-later
//! Starting the workspaces that were running when Puddle last quit, when the user asked for it
//! (`ui.restore_running`).
//!
//! The host runs this after its API serves. The workspaces start one after the other, each the way
//! the start API starts one. Before each start the system check runs (without its test boot, which
//! would start a machine of its own): the check also reads the free space of the drive that holds
//! the data, so a failed check or a full drive refuses the start, and every refused workspace gets
//! one problem line that says why. A workspace deleted since is skipped without a line.
//!
//! The ids not handled yet stay in a shared [`Pending`] set, so a quit in the middle of the restore
//! can write them into its own list and the start after it picks them up again.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use puddle_compute::Runtime;
use puddle_services::doctor::DoctorService;
use puddle_services::wire::{DoctorReport, DoctorStatus};
use puddle_services::workspaces::WorkspaceError;
use puddle_types::WorkspaceId;

use crate::HostWorkspaces;

/// How often the restore looks whether the workspace it started has finished starting.
const POLL: Duration = Duration::from_millis(200);

/// Why the system check refuses a start, or `None` when it allows it: a failed check, named with
/// what it found, or a check that could not run.
pub(crate) async fn refusal(doctor: &dyn DoctorService) -> Option<String> {
    match doctor.run(false).await {
        Ok(report) => failed(&report),
        Err(e) => Some(format!("the system check could not run: {e}")),
    }
}

/// The failed checks of `report` as one sentence; `None` when none failed.
fn failed(report: &DoctorReport) -> Option<String> {
    let found: Vec<String> = report
        .checks
        .iter()
        .filter(|c| c.status == DoctorStatus::Fail)
        .map(|c| format!("{}: {}", c.title, c.summary))
        .collect();
    (!found.is_empty()).then(|| format!("the system check fails ({})", found.join("; ")))
}

/// The workspaces the restore has not finished with: the quit keeps them for the next start.
#[derive(Debug, Clone, Default)]
pub(crate) struct Pending(Arc<Mutex<BTreeSet<WorkspaceId>>>);

impl Pending {
    pub(crate) fn new(ids: BTreeSet<WorkspaceId>) -> Self {
        Self(Arc::new(Mutex::new(ids)))
    }

    /// The ids still waiting, in order.
    pub(crate) fn snapshot(&self) -> BTreeSet<WorkspaceId> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn first(&self) -> Option<WorkspaceId> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .first()
            .cloned()
    }

    fn done(&self, id: &WorkspaceId) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
    }
}

/// Starts the `pending` ids one after the other, each once the one before has finished starting.
/// An id leaves `pending` when its workspace is handled, started or refused with a line; one cut
/// off by the quit stays.
pub(crate) async fn run<R: Runtime + Clone>(
    workspaces: HostWorkspaces<R>,
    doctor: Arc<dyn DoctorService>,
    pending: Pending,
) {
    while let Some(id) = pending.first() {
        if !restore_one(&workspaces, doctor.as_ref(), &id).await {
            return;
        }
        pending.done(&id);
    }
}

/// Starts `id`; `false` when the host is shutting down and nothing more should start.
async fn restore_one<R: Runtime + Clone>(
    workspaces: &HostWorkspaces<R>,
    doctor: &dyn DoctorService,
    id: &WorkspaceId,
) -> bool {
    if workspaces.status_of(id).is_none() {
        tracing::info!(workspace = %id, "not started again: it was deleted since the last quit");
        return true;
    }
    if let Some(why) = refusal(doctor).await {
        tracing::warn!(workspace = %id, %why, "not started again");
        workspaces.raise_restore_refused(id, &why);
        return true;
    }
    match workspaces.begin_start(id) {
        Ok(_) => {}
        Err(WorkspaceError::Unavailable(_)) => return false,
        Err(WorkspaceError::NotFound(_)) => return true,
        Err(e) => {
            tracing::warn!(workspace = %id, error = %e, "not started again");
            workspaces.raise_restore_refused(id, &e.to_string());
            return true;
        }
    }
    if !workspaces.started_within(id, POLL).await && workspaces.status_of(id).is_some() {
        workspaces.raise_restore_refused(id, "its start did not finish; its activity says why");
    }
    true
}

#[cfg(test)]
mod tests;
