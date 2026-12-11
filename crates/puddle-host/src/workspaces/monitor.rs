// SPDX-License-Identifier: AGPL-3.0-or-later
//! Disk use, dead VMs and what a session end triggers.

use std::collections::HashMap;
use std::sync::PoisonError;
use std::time::Duration;

use puddle_compute::Runtime;
use puddle_services::workspaces::WorkspaceRecord;
use puddle_services::workspaces::phase::Move;
use puddle_types::{DiskKind, Event, EventSink, Problem, WorkspaceId, WorkspaceStatus};

use super::{HostWorkspaces, SESSION_END_GAP, SESSION_END_READS, disk_used};

/// Key prefix of the notice that the host drive is full, one per workspace.
const HOST_DISK_FULL: &str = "host-disk-full:";

/// How long one guest gets to answer its metrics read. A busy guest can answer after seconds and
/// a hung one never does; the read is dropped then and the record keeps its last figure and time,
/// so one guest never delays the list or the timer for the rest.
const GUEST_USAGE_READ_LIMIT: Duration = Duration::from_secs(2);

impl<R: Runtime + Clone> HostWorkspaces<R> {
    /// Reads what every workspace's volume and root disk take on the host into the records, so
    /// the list and the single-workspace answer both carry it, then warns about disks that
    /// reached the threshold. A runtime that cannot say leaves the earlier value; the card shows
    /// the size alone until it can.
    pub(crate) async fn refresh_disk_use(&self) {
        self.refresh_disk_use_of_all().await;
    }

    /// [`Self::refresh_disk_use`] for one workspace: only its record is updated, only its own
    /// disks are read on the host and only its guest is asked. A read of one workspace never waits
    /// on another workspace: its guest may be too busy to answer for seconds, and its disk image
    /// may take seconds to open while that guest flushes it.
    pub(super) async fn refresh_disk_use_of_one(&self, id: &WorkspaceId) {
        // Also while it stops: the read at a stop is the last one its guest can answer.
        let t0 = std::time::Instant::now();
        let up = self.status_of(id).is_some_and(|s| !s.is_down());
        let status_ms = t0.elapsed().as_millis() as u64;
        let (sandbox, volume) = (id.sandbox_name(), id.volume_name());
        let (disks, reading) =
            tokio::join!(
                async {
                    let t = std::time::Instant::now();
                    let r = self.inner.runtime.disk_use(&sandbox, &volume).await;
                    (r, t.elapsed().as_millis() as u64)
                },
                async {
                    let t = std::time::Instant::now();
                    let r = if up {
                        self.guest_root_disk_reading(id).await
                    } else {
                        None
                    };
                    (r, t.elapsed().as_millis() as u64)
                }
            );
        let ((disks, disk_ms), (reading, guest_ms)) = (disks, reading);
        let joined_ms = t0.elapsed().as_millis() as u64;
        let now = self.inner.clock.now_ms();
        let t1 = std::time::Instant::now();
        let slot_guard = self.state();
        let relock_ms = t1.elapsed().as_millis() as u64;
        drop(slot_guard);
        if joined_ms > 300 {
            tracing::warn!(workspace = %id, status_ms, disk_ms, guest_ms, joined_ms, relock_ms, "REPRO refresh_disk_use_of_one slow");
        }
        if let Some(slot) = self.state().slots.get_mut(id) {
            match disks {
                Ok(disks) => {
                    slot.record.disk_used_mib = disks.volume_used.map(|u| u64::from(u.as_mib()));
                    slot.record.root_disk_size_mib =
                        disks.root_disk.map(|r| u64::from(r.size.as_mib()));
                }
                Err(e) => {
                    tracing::debug!(workspace = %id, error = %e, "the disks' use of the disk is unknown");
                }
            }
            note_root_disk_reading(&mut slot.record, reading, now);
        }
        self.warn_about_full_disks();
    }

    async fn refresh_disk_use_of_all(&self) {
        match self.inner.runtime.list_volumes().await {
            Ok(volumes) => {
                for slot in self.state().slots.values_mut() {
                    slot.record.disk_used_mib = disk_used(&volumes, &slot.record.id);
                }
            }
            Err(e) => tracing::debug!(error = %e, "the volumes' use of the disk is unknown"),
        }
        match self.inner.runtime.list().await {
            Ok(sandboxes) => {
                self.notice_dead_vms(&sandboxes).await;
                let guest = self.guest_root_disk_use(&sandboxes).await;
                let now = self.inner.clock.now_ms();
                for slot in self.state().slots.values_mut() {
                    let root = sandboxes
                        .iter()
                        .find(|s| s.name == slot.record.id.sandbox_name().as_str())
                        .and_then(|s| s.root_disk);
                    slot.record.root_disk_size_mib = root.map(|r| u64::from(r.size.as_mib()));
                    let reading = guest.get(&slot.record.id).copied();
                    note_root_disk_reading(&mut slot.record, reading, now);
                }
            }
            Err(e) => tracing::debug!(error = %e, "the root disks' use of the disk is unknown"),
        }
        self.warn_about_full_disks();
    }

    /// Reads the disks' use just before the workspace stops, while the guest still answers, and
    /// saves it with the book, so a stopped workspace keeps showing the last root disk reading
    /// across a host restart. A failed save is logged and never stops the stop.
    pub(super) async fn save_root_disk_at_stop(&self, id: &WorkspaceId) {
        self.refresh_disk_use_of_one(id).await;
        let state = self.state();
        if let Err(e) = self.persist(&state) {
            tracing::warn!(workspace = %id, error = %e, "the last root disk figure was not saved");
        }
    }

    /// What each running sandbox's guest says its root disk holds, in MiB (what `df /` reads in
    /// the guest). A sandbox the runtime has no sample of yet is left out.
    async fn guest_root_disk_use(
        &self,
        sandboxes: &[puddle_compute::SandboxInfo],
    ) -> HashMap<WorkspaceId, u64> {
        let running: Vec<WorkspaceId> = self
            .state()
            .slots
            .values()
            .filter(|slot| {
                sandboxes.iter().any(|s| {
                    s.name == slot.record.id.sandbox_name().as_str()
                        && s.status == WorkspaceStatus::Running
                })
            })
            .map(|slot| slot.record.id.clone())
            .collect();
        let reads = running
            .iter()
            .map(|id| async move { Some((id.clone(), self.guest_root_disk_reading(id).await?)) });
        futures_util::future::join_all(reads)
            .await
            .into_iter()
            .flatten()
            .collect()
    }

    /// What `id`'s guest says its root disk holds, in MiB, or `None` when it has no sample or
    /// does not answer within [`GUEST_USAGE_READ_LIMIT`].
    async fn guest_root_disk_reading(&self, id: &WorkspaceId) -> Option<u64> {
        let sandbox = id.sandbox_name();
        let read = self.inner.runtime.usage(&sandbox);
        let Ok(sample) = tokio::time::timeout(GUEST_USAGE_READ_LIMIT, read).await else {
            tracing::debug!(workspace = %id, "the guest was too slow to say its root disk use");
            return None;
        };
        Some(sample.ok()?.root_disk?.used_bytes / (1024 * 1024))
    }

    /// Tells the user, per running workspace, that the drive holding Puddle's data is full, and
    /// takes the notice back when space returns. A full drive makes a workspace's writes fail
    /// with an input/output error while it still shows Running, so the notice says why.
    pub(crate) fn note_host_disk(&self, level: puddle_types::DiskSpaceLevel) {
        if level != puddle_types::DiskSpaceLevel::Critical {
            self.inner.problems.clear_prefix(HOST_DISK_FULL);
            return;
        }
        let running: Vec<WorkspaceId> = self
            .state()
            .slots
            .values()
            .filter(|s| s.record.status == WorkspaceStatus::Running)
            .map(|s| s.record.id.clone())
            .collect();
        for id in running {
            self.inner.problems.raise(
                Problem::new(
                    format!("{HOST_DISK_FULL}{id}"),
                    format!(
                        "{name} cannot save files: the disk Puddle stores workspaces on is full",
                        name = self.label(&id)
                    ),
                    "Writes inside the workspace fail with an input/output error until space is \
                     freed on that drive. Delete files outside Puddle, or stop other workspaces \
                     and use Reclaim space. This notice ends when enough space is free again.",
                )
                .about(id),
            );
        }
    }

    /// Reads the sandboxes again for a while after `workspace`'s agent session ended, until the
    /// workspace stops showing Running. A VM that died takes a moment to be reported down; one
    /// that did not (the agent restarted) is simply still up after the last read.
    pub(crate) async fn check_after_session_end(&self, workspace: &WorkspaceId) {
        for _ in 0..SESSION_END_READS {
            tokio::time::sleep(SESSION_END_GAP).await;
            if self.status_of(workspace) != Some(WorkspaceStatus::Running) {
                return;
            }
            self.refresh_disk_use().await;
        }
    }

    pub(super) fn status_of(&self, workspace: &WorkspaceId) -> Option<WorkspaceStatus> {
        self.state().slots.get(workspace).map(|s| s.record.status)
    }

    /// Moves every workspace that shows Running while its sandbox is down to Crashed, and lets go
    /// of what the dead VM held (terminals, forwards, the CA, the SSH endpoint) so a start works.
    /// A workspace with an operation in progress is left to it; the operation's end decides.
    pub(crate) async fn notice_dead_vms(&self, sandboxes: &[puddle_compute::SandboxInfo]) {
        let dead: Vec<WorkspaceRecord> = {
            let mut state = self.state();
            state
                .slots
                .values_mut()
                .filter(|slot| {
                    slot.record.status == WorkspaceStatus::Running && slot.record.busy.is_none()
                })
                .filter(|slot| {
                    let name = slot.record.id.sandbox_name();
                    sandboxes
                        .iter()
                        .any(|s| s.name == name.as_str() && s.status.is_down())
                })
                .map(|slot| {
                    // Running, idle: the transition is to crashed. The teardown below holds the
                    // slot's mark meanwhile, so no operation begins in between.
                    let _ = slot.record.apply(Move::VmDied);
                    slot.tearing_down = true;
                    slot.record.clone()
                })
                .collect()
        };
        // Each on a task of the service's own, all started before any is waited for: a caller
        // dropped meanwhile (a list request that went away) must not leave a mark set.
        let teardowns = dead.into_iter().map(|record| {
            tracing::warn!(workspace = %record.id, "the VM ended while Puddle ran; the workspace is crashed");
            self.status_event(&record);
            let this = self.clone();
            let id = record.id;
            self.on_own_task(async move {
                // Like a stop, the teardown waits for a change that runs in the guest.
                let _guest = this.hold_guest(&id).await;
                this.quiesce(&id, false).await;
                this.inner.reports.end(&id);
                if let Some(slot) = this.state().slots.get_mut(&id) {
                    slot.tearing_down = false;
                }
            })
        });
        // An error is shutdown: no start follows it.
        let _ = futures_util::future::join_all(teardowns).await;
    }

    /// Says once, per disk, that it reached the warning threshold, and again only after it was
    /// below it. A threshold that cannot be read is Puddle's default.
    pub(super) fn warn_about_full_disks(&self) {
        let threshold = crate::settings_read::global(self.inner.settings.as_ref())
            .map(|g| g.ui.disk_warning_percent())
            .unwrap_or_default();
        let records: Vec<WorkspaceRecord> = self
            .state()
            .slots
            .values()
            .map(|s| s.record.clone())
            .collect();
        let mut warned = self
            .inner
            .disk_warned
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for record in records {
            let over = record.disk_warnings(threshold);
            for disk in [DiskKind::Root, DiskKind::Volume] {
                let key = (record.id.clone(), disk);
                if !over.contains(&disk) {
                    warned.remove(&key);
                } else if warned.insert(key)
                    && let Some(percent) = record.disk_percent(disk)
                {
                    self.inner.events.emit(Event::DiskNearlyFull {
                        workspace: record.id.clone(),
                        disk,
                        percent,
                    });
                }
            }
        }
    }
}

/// The root disk's use to record: what the guest reports now, else the last figure it reported
/// (a stopped or just booted workspace holds what it held), never more than the disk's size, and
/// nothing when the disk is not known. The image's allocation on the host is not used: it
/// includes the filesystem's own overhead and does not fall when the guest deletes files, so it
/// disagrees with the guest's `df`.
fn root_disk_used(size: Option<u64>, guest: Option<u64>, last: Option<u64>) -> Option<u64> {
    Some(guest.or(last)?.min(size?))
}

/// Records a root disk reading on `record`: the figure (see [`root_disk_used`]) and, when the
/// guest gave it just now, the time. No figure leaves no time.
fn note_root_disk_reading(record: &mut WorkspaceRecord, guest: Option<u64>, now: u64) {
    record.root_disk_used_mib =
        root_disk_used(record.root_disk_size_mib, guest, record.root_disk_used_mib);
    record.root_disk_read_at = match (record.root_disk_used_mib, guest) {
        (None, _) => None,
        (Some(_), Some(_)) => Some(now),
        (Some(_), None) => record.root_disk_read_at,
    };
}

#[cfg(test)]
mod tests;
