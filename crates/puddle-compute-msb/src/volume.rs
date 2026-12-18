// SPDX-License-Identifier: AGPL-3.0-or-later
//! Named volumes: who holds one, and the catalog view as [`VolumeInfo`].
//!
//! msb's own refusal of a second attach doesn't name the holder, so Puddle works it out:
//! the holder is the sandbox that is not down (starting, running, draining or paused: msb keeps
//! a VM process for each) whose configuration mounts the volume (ADR 0006 point 8).

use std::collections::BTreeMap;
use std::path::PathBuf;

use microsandbox::sandbox::{SandboxConfig, VolumeMount};
use microsandbox::volume::Volume;
use puddle_compute::{ComputeError, DiskSize, VolumeInfo};
use puddle_types::{GuestPath, WorkspaceStatus};

/// One sandbox as the holder lookup needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Mounter {
    /// The sandbox.
    pub name: String,
    /// Its state.
    pub status: WorkspaceStatus,
    /// The named volumes its configuration mounts.
    pub volumes: Vec<String>,
}

/// The named volumes a sandbox configuration mounts.
pub(crate) fn named_volumes(config: &SandboxConfig) -> Vec<String> {
    config
        .spec
        .mounts
        .iter()
        .filter_map(|m| match m {
            VolumeMount::Named { name, .. } => Some(name.clone()),
            _ => None,
        })
        .collect()
}

/// Where `config` mounts its named volumes in the guest; none when the configuration cannot be
/// read, and a path that is not a valid guest path is left out.
pub(crate) fn named_mount_points<E>(config: Result<SandboxConfig, E>) -> Vec<GuestPath> {
    let Ok(config) = config else {
        return Vec::new();
    };
    config
        .spec
        .mounts
        .iter()
        .filter_map(|m| match m {
            VolumeMount::Named { guest, .. } => GuestPath::new(guest).ok(),
            _ => None,
        })
        .collect()
}

/// The named volumes of the sandbox `name`, from its stored configuration. A configuration that
/// cannot be read is an error: reading it as "no volumes" would let a second writer attach a
/// volume that is in use.
pub(crate) fn mounted_volumes<E: std::fmt::Display>(
    name: &str,
    config: Result<SandboxConfig, E>,
) -> Result<Vec<String>, ComputeError> {
    match config {
        Ok(c) => Ok(named_volumes(&c)),
        Err(e) => Err(crate::error::runtime(
            "read the sandbox configuration",
            &format!(
                "the configuration stored for sandbox `{name}` in msb's database cannot be read ({e}), \
                 so its volumes are unknown and the single-writer check cannot run; remove the \
                 sandbox (its volumes are kept) and create it again"
            ),
        )),
    }
}

/// `name` as a [`Mounter`]. A sandbox that is down holds nothing, so an unreadable configuration
/// only matters (and fails) for one that is up or coming up.
pub(crate) fn mounter<E: std::fmt::Display>(
    name: &str,
    status: WorkspaceStatus,
    config: Result<SandboxConfig, E>,
) -> Result<Mounter, ComputeError> {
    let volumes = if status.is_down() {
        config.map_or_else(
            |e| {
                tracing::warn!(sandbox = name, error = %e, "the stored configuration of a stopped sandbox cannot be read; starting it will refuse");
                Vec::new()
            },
            |c| named_volumes(&c),
        )
    } else {
        mounted_volumes(name, config)?
    };
    Ok(Mounter {
        name: name.to_owned(),
        status,
        volumes,
    })
}

/// Volume name → the sandbox that holds it: one that is not down, so a VM that is still booting,
/// draining or paused counts as much as a running one. With two holders (which msb shouldn't
/// allow), the first in name order is reported.
pub(crate) fn holders(mounters: &[Mounter]) -> BTreeMap<String, String> {
    let mut sorted: Vec<&Mounter> = mounters.iter().filter(|m| !m.status.is_down()).collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    let mut out = BTreeMap::new();
    for m in sorted {
        for v in &m.volumes {
            out.entry(v.clone()).or_insert_with(|| m.name.clone());
        }
    }
    out
}

/// Capacity in MiB from the catalog: the disk size, else the directory quota, else 0.
pub(crate) fn size_mib(capacity_bytes: Option<u64>, quota_mib: Option<u32>) -> DiskSize {
    let mib = capacity_bytes
        .map(|b| u32::try_from(b / (1024 * 1024)).unwrap_or(u32::MAX))
        .or(quota_mib)
        .unwrap_or(0);
    DiskSize::mib(mib)
}

/// The capacity of `volume` as the catalog row it was read from has it (see [`size_mib`]). The
/// adapter only uses a local context, whose volumes always carry their local state.
pub(crate) fn capacity(volume: &Volume) -> DiskSize {
    let local = volume.local_state();
    size_mib(
        local.and_then(|l| l.capacity_bytes),
        local.and_then(|l| l.quota_mib),
    )
}

/// Whole MiB in `bytes`, rounded up so a volume holding anything never reads as empty.
pub(crate) fn used_mib(bytes: u64) -> DiskSize {
    DiskSize::mib(u32::try_from(bytes.div_ceil(1024 * 1024)).unwrap_or(u32::MAX))
}

/// What the volume `name` takes on the host: the allocated part of its disk `image`. msb's own
/// catalog field for it is never updated after the volume is made, so the file is read. `None`
/// for a volume with no image of its own, or an image that cannot be looked at (logged, because
/// the workspace card then shows no use).
pub(crate) fn used_of(name: &str, image: Option<PathBuf>) -> Option<DiskSize> {
    let image = image?;
    match puddle_fs::allocated_bytes(&image) {
        Ok(bytes) => Some(used_mib(bytes)),
        Err(e) => {
            tracing::warn!(volume = name, image = %image.display(), error = %e, "the volume's use of the disk is unknown");
            None
        }
    }
}

/// The catalog entry as a [`VolumeInfo`], with `used` as [`used_of`] read it.
pub(crate) fn info(
    handle: &Volume,
    holders: &BTreeMap<String, String>,
    used: Option<DiskSize>,
) -> VolumeInfo {
    VolumeInfo {
        name: handle.name().to_owned(),
        size: capacity(handle),
        used,
        holder: holders.get(handle.name()).cloned(),
    }
}

/// What each of `images` (a volume's name and its disk image) takes on the host, read on the
/// blocking pool: opening the image of a volume whose guest is flushing it can take seconds (seen
/// on Windows), which must not hold an async worker.
pub(crate) async fn used_of_each(
    images: Vec<(String, Option<PathBuf>)>,
) -> Result<Vec<Option<DiskSize>>, ComputeError> {
    tokio::task::spawn_blocking(move || {
        images
            .into_iter()
            .map(|(name, image)| used_of(&name, image))
            .collect()
    })
    .await
    .map_err(|e| crate::error::runtime("read the volumes' use of the disk", &e))
}

#[cfg(test)]
mod tests;
