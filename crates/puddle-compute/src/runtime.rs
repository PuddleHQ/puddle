// SPDX-License-Identifier: AGPL-3.0-or-later
//! The compute-plane traits: [`Runtime`] (sandboxes, volumes, images) and [`Sandbox`] (one
//! running VM).

use std::collections::BTreeMap;
use std::future::Future;

use puddle_types::{
    CpuCount, GuestEnv, GuestPath, ImageRef, MemoryMib, SandboxName, VolumeName, WorkspaceStatus,
};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::{ComputeError, DiskSize, ExecOutput, ExecRequest, SandboxSpec, VsockRoute};

/// What a runtime can do, from [`Runtime::probe`]. Code that works around a runtime bug checks
/// the matching flag instead of the version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capabilities {
    /// The runtime's version (`0.7.7`, `0.7.7-puddle.1`, `fake`).
    pub runtime_version: String,
}

/// What part of an image pull a [`PullProgress`] counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullPhase {
    /// Bytes coming from the registry.
    Downloading,
    /// Bytes of the downloaded layers being turned into disk images the sandbox boots from.
    Unpacking,
}

/// How far an image pull is, as [`Runtime::pull_image_reporting`] reports it. The counts cover the
/// whole image (every layer), and only grow within a phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PullProgress {
    /// What is being counted.
    pub phase: PullPhase,
    /// Bytes done so far.
    pub done: u64,
    /// Bytes in all, when the registry or the layers say.
    pub total: Option<u64>,
}

/// Where [`Runtime::pull_image_reporting`] sends its progress. Called from the pulling task, so it
/// must not block.
pub type PullReport<'a> = &'a (dyn Fn(PullProgress) + Send + Sync);

/// A sandbox as [`Runtime::list`] sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxInfo {
    /// The name as the runtime reports it; may be a name Puddle didn't create.
    pub name: String,
    /// Its state.
    pub status: WorkspaceStatus,
    /// Whether Puddle created it (msb: the sandbox carries Puddle's owner label). Shutdown and
    /// reconcile only ever touch sandboxes with this set and a valid [`SandboxName`].
    pub puddle_owned: bool,
    /// How full its root disk is, when the listing can tell without opening a disk file
    /// (msb's cannot: [`Runtime::disk_use`] reads it).
    pub root_disk: Option<RootDiskUse>,
    /// The vsock routes it was made with, which it starts with whatever the host serves now: a
    /// host can start it again only when it serves each of them. Empty when the runtime can't
    /// tell.
    pub routes: Vec<VsockRoute>,
    /// Where it mounts its named volumes in the guest, as it was made. Empty when the runtime
    /// can't tell.
    pub volume_mounts: Vec<GuestPath>,
}

/// The root disk of a sandbox (home directory, tool caches, installed packages): its capacity.
/// How full it is comes from the guest ([`Runtime::usage`]), not from the image on the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RootDiskUse {
    /// The most the root disk can hold.
    pub size: DiskSize,
}

/// What one sandbox's disks take on the host, from [`Runtime::disk_use`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DiskUse {
    /// Its root disk's capacity, when the runtime can tell (as [`SandboxInfo::root_disk`]).
    pub root_disk: Option<RootDiskUse>,
    /// What its named volume takes on the host, when the runtime can tell (as
    /// [`VolumeInfo::used`]).
    pub volume_used: Option<DiskSize>,
}

/// A figure of how much of something is in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InUse {
    /// What is used now, in bytes.
    pub used_bytes: u64,
    /// What there is, in bytes.
    pub total_bytes: u64,
}

/// How busy a running sandbox is, from the runtime's own sampling (what the guest sees, not what
/// the VM takes on the host). Each figure the runtime could not read yet is `None`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SandboxUsage {
    /// The guest's vCPU time over the last sample: 100 is one vCPU fully busy, so the most it
    /// reads is 100 times the vCPU count.
    pub cpu_percent: f32,
    /// Guest memory in use. `None` until the guest reports it (the first seconds after a boot, or
    /// a guest that stopped reporting).
    pub memory: Option<InUse>,
    /// The root disk as the guest sees it. `None` while the guest has not sampled it.
    pub root_disk: Option<InUse>,
}

/// When a root disk's new size takes effect, from [`Runtime::grow_root_disk`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootDiskGrowth {
    /// The running guest has the room now.
    Live,
    /// The room arrives with the next start of the sandbox.
    NextStart,
}

impl SandboxInfo {
    /// The name as a [`SandboxName`], or `None` if it isn't a valid Puddle name.
    #[must_use]
    pub fn sandbox_name(&self) -> Option<SandboxName> {
        SandboxName::new(&self.name).ok()
    }
}

/// A new named disk volume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeSpec {
    /// Its name.
    pub name: VolumeName,
    /// Its capacity.
    pub size: DiskSize,
}

/// A named volume as the runtime reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeInfo {
    /// The name as the runtime reports it; may be a name Puddle didn't create.
    pub name: String,
    /// Its capacity, read back from the runtime's catalog.
    pub size: DiskSize,
    /// What the volume takes on the host now, when the runtime can tell: the part of its disk
    /// image that holds data, not its capacity.
    pub used: Option<DiskSize>,
    /// The running sandbox it is attached to, if any (ADR 0006 point 8: single writer).
    pub holder: Option<String>,
}

impl VolumeInfo {
    /// The name as a [`VolumeName`], or `None` if it isn't a valid Puddle name.
    #[must_use]
    pub fn volume_name(&self) -> Option<VolumeName> {
        VolumeName::new(&self.name).ok()
    }
}

/// An image's OCI config, as far as Puddle needs it (the boot hook chains `entrypoint` and uses
/// the image `PATH`; `user` and `labels` carry the image's `USER` and `devcontainer.metadata`).
/// All values come from the image and are untrusted. Build it with
/// `..ImageConfig::default()` so new fields don't break callers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImageConfig {
    /// `ENTRYPOINT`; empty if the image declares none.
    pub entrypoint: Vec<String>,
    /// `CMD`.
    pub cmd: Vec<String>,
    /// `ENV`, as `(name, value)` in image order.
    pub env: Vec<(String, String)>,
    /// `WORKDIR`, if set.
    pub working_dir: Option<String>,
    /// `USER`, if set (`uid`, `uid:gid`, `name` or `name:group`).
    pub user: Option<String>,
    /// `LABEL`s, sorted by key.
    pub labels: BTreeMap<String, String>,
}

impl ImageConfig {
    /// The value of `name` in the image env (last one wins).
    #[must_use]
    pub fn env_var(&self, name: &str) -> Option<&str> {
        self.env
            .iter()
            .rev()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// A byte stream an SSH client is on (a named pipe or Unix socket connection, or an in-memory
/// duplex in tests). Implemented for every type with the listed bounds.
pub trait SshStream: AsyncRead + AsyncWrite + Unpin + Send + 'static {}

impl<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> SshStream for T {}

/// A microVM runtime: msb through its SDK (`puddle-compute-msb`), or `FakeRuntime` (feature `fake`).
///
/// Every method is a cancel-safe async call that may block on the runtime; callers put their own
/// timeouts around them where a hang would hurt. Behaviour that every implementation must share
/// is pinned by the `contract` module (feature `contract`); read its table for what is observed on msb and what is only
/// assumed until the SDK adapter runs it.
///
/// Sandbox lifecycle:
///
/// ```text
///  create ──► Running ──stop / owning handle dropped (msb 0.7.7)──► Stopped ──start──► Running
///                │                                                  │
///                │ VM died (owning handle dropped on msb 0.7.6)     └──remove──► (gone; owned
///                ▼                                                     disks gone, named volumes kept)
///             Crashed ──start──► Running        Crashed ──remove──► (gone)
/// ```
pub trait Runtime: Send + Sync + 'static {
    /// A handle to one sandbox.
    type Sandbox: Sandbox;

    /// Reports the runtime's version and the behaviours Puddle works around.
    ///
    /// # Errors
    ///
    /// [`ComputeError::Runtime`] when the runtime can't be reached.
    fn probe(&self) -> impl Future<Output = Result<Capabilities, ComputeError>> + Send;

    /// Checks `git_dir` against this runtime's rule for a [`crate::MountKind::Checkout`] mount
    /// now, so a caller can refuse it before anything is made (the runtime checks it again at
    /// create). By default the shape of a git directory ([`crate::check_checkout_dir`]); a
    /// runtime adds its own rules on where the path may be.
    ///
    /// # Errors
    ///
    /// [`ComputeError::InvalidSpec`] naming what is wrong.
    fn check_checkout(&self, git_dir: &std::path::Path) -> Result<(), ComputeError> {
        crate::check_checkout_dir(git_dir).map_err(|why| ComputeError::InvalidSpec {
            reason: format!("the checkout {} {why}", git_dir.display()),
        })
    }

    /// Makes sure `image` is in the local cache (pulling it if needed) and returns its config.
    ///
    /// # Errors
    ///
    /// [`ComputeError::ImagePull`] when it can't be pulled or has no config.
    fn pull_image(
        &self,
        image: &ImageRef,
    ) -> impl Future<Output = Result<ImageConfig, ComputeError>> + Send;

    /// [`Runtime::pull_image`] that also tells `report` how far the pull is while it downloads.
    /// An image that is already local reports nothing. A runtime that cannot measure a pull keeps
    /// this default, which reports nothing.
    ///
    /// # Errors
    ///
    /// As [`Runtime::pull_image`].
    fn pull_image_reporting<'a>(
        &'a self,
        image: &'a ImageRef,
        report: PullReport<'a>,
    ) -> impl Future<Output = Result<ImageConfig, ComputeError>> + Send + 'a {
        let _ = report;
        self.pull_image(image)
    }

    /// Creates a sandbox and boots it; returns an **owning** handle (`Running`). Dropping that
    /// handle without [`Sandbox::stop`] shuts the VM down: the record reads `Stopped` on msb 0.7.7
    /// and read `Crashed` on 0.7.6. Puddle still stops every sandbox itself at
    /// shutdown (`fstrim` first, ADR 0006). Pulls the image if needed. Named volumes with
    /// [`crate::VolumeMount::ensure_size`] are created if missing.
    ///
    /// On failure nothing is created: a refused volume attach leaves no record either.
    ///
    /// # Errors
    ///
    /// - [`ComputeError::InvalidSpec`]: [`SandboxSpec::validate`] failed;
    /// - [`ComputeError::AlreadyExists`], [`ComputeError::StaleDir`]: the name is taken;
    /// - [`ComputeError::ImagePull`];
    /// - [`ComputeError::VolumeNotFound`], [`ComputeError::VolumeSizeMismatch`],
    ///   [`ComputeError::VolumeInUse`] (names the holder).
    fn create(
        &self,
        spec: SandboxSpec,
    ) -> impl Future<Output = Result<Self::Sandbox, ComputeError>> + Send;

    /// Boots a `Stopped` or `Crashed` sandbox again with its create-time spec; returns an
    /// owning handle. Named volumes are attached again, so the holder check runs again.
    ///
    /// # Errors
    ///
    /// [`ComputeError::NotFound`]; [`ComputeError::InvalidState`] when it isn't down;
    /// [`ComputeError::VolumeInUse`].
    fn start(
        &self,
        name: &SandboxName,
    ) -> impl Future<Output = Result<Self::Sandbox, ComputeError>> + Send;

    /// Connects to a `Running` sandbox, e.g. one a previous Puddle left behind (re-adoption). The
    /// handle does **not** own the VM: dropping it does nothing.
    ///
    /// # Errors
    ///
    /// [`ComputeError::NotFound`]; [`ComputeError::InvalidState`] when it isn't running.
    fn get(
        &self,
        name: &SandboxName,
    ) -> impl Future<Output = Result<Self::Sandbox, ComputeError>> + Send;

    /// Sets the guest memory a sandbox boots with from its **next** start on (the memory setting,
    /// `--memory`). A running sandbox keeps its current size until it is stopped and started
    /// again; Puddle never sets a max-memory.
    ///
    /// # Errors
    ///
    /// [`ComputeError::NotFound`].
    fn set_memory(
        &self,
        name: &SandboxName,
        memory: MemoryMib,
    ) -> impl Future<Output = Result<(), ComputeError>> + Send;

    /// Sets the vCPUs a sandbox boots with from its **next** start on (the cpus setting,
    /// `--cpus`). A running sandbox keeps its current count until it is stopped and started
    /// again; Puddle never enables CPU hotplug, so the maximum equals the count.
    ///
    /// # Errors
    ///
    /// [`ComputeError::NotFound`].
    fn set_cpus(
        &self,
        name: &SandboxName,
        cpus: CpuCount,
    ) -> impl Future<Output = Result<(), ComputeError>> + Send;

    /// Replaces the environment a sandbox's processes start with, from its **next** start on:
    /// variables not in `env` are removed, the others set. The root disk and everything else of
    /// the sandbox stays, which is why a changed variable needs no new sandbox. A running sandbox
    /// keeps the environment of its processes until it is stopped and started again.
    ///
    /// # Errors
    ///
    /// [`ComputeError::NotFound`].
    fn set_env(
        &self,
        name: &SandboxName,
        env: &GuestEnv,
    ) -> impl Future<Output = Result<(), ComputeError>> + Send;

    /// Grows the root disk of a sandbox to `size`: now when it runs and the runtime can grow a
    /// disk under a running guest ([`RootDiskGrowth::Live`], the guest sees the room at once and
    /// nothing is lost), otherwise at its next start ([`RootDiskGrowth::NextStart`], a stopped
    /// sandbox always; a running one when the runtime cannot grow live, which the caller
    /// answers by restarting it). A root disk only grows: nothing here shrinks it.
    ///
    /// # Errors
    ///
    /// [`ComputeError::NotFound`]; [`ComputeError::InvalidSpec`] when `size` is not above the
    /// current size.
    fn grow_root_disk(
        &self,
        name: &SandboxName,
        size: DiskSize,
    ) -> impl Future<Output = Result<RootDiskGrowth, ComputeError>> + Send;

    /// How busy the running sandbox `name` is now: CPU, memory and root disk as the guest sees
    /// them, from the runtime's sampling (no call into the guest).
    ///
    /// # Errors
    ///
    /// [`ComputeError::NotFound`]; [`ComputeError::InvalidState`] when it isn't running;
    /// [`ComputeError::Runtime`] when the runtime has no sample.
    fn usage(
        &self,
        name: &SandboxName,
    ) -> impl Future<Output = Result<SandboxUsage, ComputeError>> + Send;

    /// Every sandbox the runtime knows, in name order, including ones Puddle didn't create.
    ///
    /// # Errors
    ///
    /// [`ComputeError::Runtime`].
    fn list(&self) -> impl Future<Output = Result<Vec<SandboxInfo>, ComputeError>> + Send;

    /// What the disks of the sandbox `sandbox` and of the volume `volume` take on the host: the
    /// figures [`Runtime::list`] and [`Runtime::list_volumes`] give for them. A runtime that reads
    /// them from files on the host reads only these two disks' files here, never another
    /// sandbox's: the image of a busy sandbox can take seconds to open while its guest flushes
    /// it (seen on Windows), and a read of one workspace must not wait on that. This default
    /// asks the two lists, for a runtime whose lists cost nothing more.
    ///
    /// # Errors
    ///
    /// [`ComputeError::Runtime`].
    fn disk_use(
        &self,
        sandbox: &SandboxName,
        volume: &VolumeName,
    ) -> impl Future<Output = Result<DiskUse, ComputeError>> + Send {
        async move {
            let volume_used = self
                .list_volumes()
                .await?
                .into_iter()
                .find(|v| v.name == volume.as_str())
                .and_then(|v| v.used);
            let root_disk = self
                .list()
                .await?
                .into_iter()
                .find(|s| s.name == sandbox.as_str())
                .and_then(|s| s.root_disk);
            Ok(DiskUse {
                root_disk,
                volume_used,
            })
        }
    }

    /// Deletes a sandbox that is down (`Created`, `Stopped`, `Crashed`), with its root disk and
    /// owned disks. Named volumes stay.
    ///
    /// # Errors
    ///
    /// [`ComputeError::NotFound`]; [`ComputeError::InvalidState`] when it is running.
    fn remove(&self, name: &SandboxName) -> impl Future<Output = Result<(), ComputeError>> + Send;

    /// Ends the VM of a sandbox by name, without connecting to it and without a graceful stop:
    /// the way out for a sandbox in a state [`Runtime::get`] refuses (`Starting`, `Draining`,
    /// `Paused`), such as one a dead Puddle left behind. Returns once the sandbox is down;
    /// a sandbox that is already down is not an error.
    ///
    /// # Errors
    ///
    /// [`ComputeError::NotFound`]; [`ComputeError::Runtime`] when the VM did not end.
    fn kill(&self, name: &SandboxName) -> impl Future<Output = Result<(), ComputeError>> + Send;

    /// Names whose sandbox directory exists without a sandbox record (left by a failed create
    /// while the upstream msb bug is unfixed), in name order. May include names Puddle didn't
    /// create.
    ///
    /// # Errors
    ///
    /// [`ComputeError::Runtime`].
    fn stale_dirs(&self) -> impl Future<Output = Result<Vec<String>, ComputeError>> + Send;

    /// Deletes the stale directory of `name`, unblocking the name.
    ///
    /// # Errors
    ///
    /// [`ComputeError::NotFound`] when there is no stale directory for `name` (a directory that
    /// belongs to a live sandbox is never touched).
    fn remove_stale_dir(
        &self,
        name: &SandboxName,
    ) -> impl Future<Output = Result<(), ComputeError>> + Send;

    /// Creates an empty named disk volume (ext4).
    ///
    /// # Errors
    ///
    /// [`ComputeError::VolumeExists`]; [`ComputeError::InvalidSpec`] for size 0.
    fn create_volume(
        &self,
        spec: VolumeSpec,
    ) -> impl Future<Output = Result<VolumeInfo, ComputeError>> + Send;

    /// One volume, or `None`.
    ///
    /// # Errors
    ///
    /// [`ComputeError::Runtime`].
    fn volume(
        &self,
        name: &VolumeName,
    ) -> impl Future<Output = Result<Option<VolumeInfo>, ComputeError>> + Send;

    /// Every volume, in name order, including ones Puddle didn't create.
    ///
    /// # Errors
    ///
    /// [`ComputeError::Runtime`].
    fn list_volumes(&self) -> impl Future<Output = Result<Vec<VolumeInfo>, ComputeError>> + Send;

    /// Deletes a volume and its data.
    ///
    /// # Errors
    ///
    /// [`ComputeError::VolumeNotFound`]; [`ComputeError::VolumeInUse`] while a running sandbox
    /// holds it.
    fn remove_volume(
        &self,
        name: &VolumeName,
    ) -> impl Future<Output = Result<(), ComputeError>> + Send;
}

/// What the guest agent measured about its own boot and sent in its ready message, all on the
/// guest's boot clock (`CLOCK_BOOTTIME`), so none of it includes the host's work before the VM
/// exists or after the agent answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GuestBoot {
    /// From the VM's power-on to the agent's first line of userspace code: the kernel.
    pub kernel: std::time::Duration,
    /// The agent's own setup (mounting the filesystems) before it listens.
    pub init: std::time::Duration,
    /// From power-on to the moment just before the agent sent its ready message: kernel, init and
    /// the rest of the agent's start in one number.
    pub ready: std::time::Duration,
}

impl GuestBoot {
    /// The timings of a ready message that carries them in nanoseconds. `None` when the ready
    /// time is zero: an agent that predates the timings sends zeros, and zeros are no measurement.
    #[must_use]
    pub fn from_nanos(kernel: u64, init: u64, ready: u64) -> Option<Self> {
        (ready > 0).then(|| Self {
            kernel: std::time::Duration::from_nanos(kernel),
            init: std::time::Duration::from_nanos(init),
            ready: std::time::Duration::from_nanos(ready),
        })
    }
}

/// A handle to one sandbox. Handles from [`Runtime::create`] and [`Runtime::start`] own the VM
/// (dropping them kills it); handles from [`Runtime::get`] don't. A handle belongs to one boot:
/// after a stop and start, use the new handle.
pub trait Sandbox: Send + Sync + 'static {
    /// The sandbox's name.
    fn name(&self) -> &SandboxName;

    /// Whether dropping this handle kills the VM.
    fn owns_lifecycle(&self) -> bool;

    /// Whether the last [`Sandbox::stop`] through this handle had to end the VM by force
    /// because it did not shut down in time. The stop still returned `Ok`: the VM is down, but
    /// what the guest had not yet written to disk may be lost. `false` when the runtime does
    /// not tell.
    fn stopped_by_force(&self) -> bool {
        false
    }

    /// The guest's own timings of the boot this handle belongs to, from the agent's ready message.
    /// `None` when the runtime does not tell (an agent or runtime that predates the timings, a
    /// handle that did not boot the VM): callers log without them, never fail.
    fn guest_boot(&self) -> Option<GuestBoot> {
        None
    }

    /// The sandbox's current state.
    ///
    /// # Errors
    ///
    /// [`ComputeError::NotFound`] if it was removed.
    fn status(&self) -> impl Future<Output = Result<WorkspaceStatus, ComputeError>> + Send;

    /// Stops the VM gracefully: every process in the guest gets SIGTERM and a grace period to
    /// exit, as on a machine that shuts down; the sandbox becomes `Stopped`. Stopping a sandbox
    /// that is already down is a no-op.
    ///
    /// # Errors
    ///
    /// [`ComputeError::NotFound`]; [`ComputeError::StaleHandle`] if the sandbox was restarted
    /// through another handle.
    fn stop(&self) -> impl Future<Output = Result<(), ComputeError>> + Send;

    /// Runs a command to completion and returns its exit status and output. Exit codes come
    /// through exactly; a signal-killed command reports a non-zero code (`-1` on msb).
    ///
    /// # Errors
    ///
    /// [`ComputeError::InvalidState`] when the sandbox isn't running;
    /// [`ComputeError::StaleHandle`]; [`ComputeError::ExecTimeout`].
    fn exec(
        &self,
        request: ExecRequest,
    ) -> impl Future<Output = Result<ExecOutput, ComputeError>> + Send;

    /// Serves one SSH connection on `stream` (msb's in-process SSH server,
    /// `serve_connection`), returning when the client disconnects. The server speaks first:
    /// its `SSH-2.0-` identification line.
    ///
    /// # Errors
    ///
    /// [`ComputeError::InvalidState`] when the sandbox isn't running; [`ComputeError::Runtime`]
    /// for protocol failures.
    fn serve_ssh<S: SshStream>(
        &self,
        stream: S,
    ) -> impl Future<Output = Result<(), ComputeError>> + Send;
}

#[cfg(test)]
mod tests;
