// SPDX-License-Identifier: AGPL-3.0-or-later
//! [`MsbRuntime`]: [`puddle_compute::Runtime`] over the msb SDK.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use microsandbox::sandbox::{SandboxListBuilder, SandboxRecord, SandboxStatus as SdkStatus};
use microsandbox::{Context, LocalContext, MicrosandboxError};
use puddle_compute::{
    Capabilities, ComputeError, DiskUse, ImageConfig, RootDiskGrowth, Runtime, SandboxInfo,
    SandboxSpec, SandboxUsage, VolumeInfo, VolumeSpec, VsockRoute,
};
use puddle_types::{
    CpuCount, GuestEnv, ImageRef, MemoryMib, SandboxName, VolumeName, WorkspaceStatus,
};

use crate::error::{map, runtime};
use crate::locks::{KeyedLocks, sandbox_key, volume_key};
use crate::sandbox::MsbSandbox;
use crate::volume::{Mounter, holders, info, mounted_volumes, mounter, used_of, used_of_each};
use crate::{MsbConfig, OWNER_LABEL, OWNER_LABEL_VALUE, grow_orphans, image, logs, root_disk};

struct Inner {
    config: MsbConfig,
    context: Arc<dyn Context>,
    local: LocalContext,
    sandboxes_dir: PathBuf,
    /// One lock per sandbox name and per volume name, held from a check to the act it guards.
    locks: KeyedLocks,
}

/// The msb SDK as a [`Runtime`]. Cloning gives another handle to the same runtime.
#[derive(Clone)]
pub struct MsbRuntime {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for MsbRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MsbRuntime")
            .field("config", &self.inner.config)
            .finish_non_exhaustive()
    }
}

/// msb's status as Puddle's.
pub(crate) fn status(s: SdkStatus) -> WorkspaceStatus {
    match s {
        SdkStatus::Created => WorkspaceStatus::Created,
        SdkStatus::Starting => WorkspaceStatus::Starting,
        SdkStatus::Running => WorkspaceStatus::Running,
        SdkStatus::Draining => WorkspaceStatus::Draining,
        SdkStatus::Paused => WorkspaceStatus::Paused,
        SdkStatus::Stopped => WorkspaceStatus::Stopped,
        SdkStatus::Crashed => WorkspaceStatus::Crashed,
    }
}

/// The error of a database that did not open, with what the evidence needs: how long the open
/// took (a timeout shows as the pool's wait) and what is in the database folder (a journal or
/// write-ahead log left by a process that did not close it, a migration lock still held).
fn open_failure(home: &Path, took: Duration, error: &dyn std::fmt::Display) -> ComputeError {
    let files = database_files(&home.join("db"), SystemTime::now());
    tracing::error!(home = %home.display(), took_ms = took.as_millis(), files = %files, error = %error,
        "msb's database did not open");
    runtime(
        "open",
        &format!(
            "{error} (after {:.1} s; database folder {}: {files})",
            took.as_secs_f32(),
            home.join("db").display()
        ),
    )
}

/// One line naming each file of the database folder with its size and age, or why the folder
/// cannot be listed.
fn database_files(dir: &Path, now: SystemTime) -> String {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => return format!("cannot be listed: {e}"),
    };
    let mut files: Vec<String> = entries
        .filter_map(Result::ok)
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            match entry.metadata() {
                Ok(m) => {
                    let age = m
                        .modified()
                        .ok()
                        .and_then(|t| now.duration_since(t).ok())
                        .map_or_else(
                            || "age unknown".to_owned(),
                            |d| format!("{} s old", d.as_secs()),
                        );
                    format!("{name} {} B, {age}", m.len())
                }
                Err(e) => format!("{name} unreadable: {e}"),
            }
        })
        .collect();
    files.sort();
    if files.is_empty() {
        "empty".to_owned()
    } else {
        files.join("; ")
    }
}

impl MsbRuntime {
    /// Every file mount of `spec` against the mount rules of [`MsbConfig::check_mount_source`].
    fn check_mounts(&self, spec: &SandboxSpec) -> Result<(), ComputeError> {
        spec.file_mounts
            .iter()
            .try_for_each(|m| self.inner.config.check_mount_source(&m.host, m.kind))
    }

    /// Opens msb's database in `config.home` (created if missing), after writing its
    /// `config.json` with the runtime pair. Also creates the guest-share root.
    ///
    /// # Errors
    ///
    /// [`ComputeError::Runtime`] when a directory or `config.json` can't be written or the
    /// database can't be opened.
    pub async fn open(config: MsbConfig) -> Result<Self, ComputeError> {
        for dir in [&config.home, &config.guest_share] {
            tokio::fs::create_dir_all(dir)
                .await
                .map_err(|e| runtime("open", &e))?;
        }
        tokio::fs::write(config.config_path(), config.config_json())
            .await
            .map_err(|e| runtime("open", &e))?;
        // The runtime pair and home are arguments and the environment is ignored, so a user's own
        // `MSB_*` variables never reach msb and Puddle never edits its own environment.
        let opening = Instant::now();
        let local = match Self::open_catalog(&config).await {
            Err(e) if catalog::is_half_created(&e.to_string()) => {
                let backup = catalog::backup_dir(&config.home, SystemTime::now());
                match catalog::move_aside(&config.home, &backup).await {
                    Ok(()) => {
                        tracing::warn!(error = %e, backup = %backup.display(),
                            "msb's database was left half-created by an earlier first start; \
                             moved it aside and created a new one");
                        Self::open_catalog(&config).await
                    }
                    Err(left) => Err(MicrosandboxError::Custom(format!("{e}; {left}"))),
                }
            }
            opened => opened,
        }
        .map_err(|e| open_failure(&config.home, opening.elapsed(), &e))?;
        let sandboxes_dir = local.sandboxes_dir();
        let context = local.clone_shared();
        Ok(Self {
            inner: Arc::new(Inner {
                config,
                context,
                local,
                sandboxes_dir,
                locks: KeyedLocks::default(),
            }),
        })
    }

    /// msb's context for `config`, with its catalog open. `build` only reads and checks the
    /// config and the catalog opens on first use, so it is opened here: a database that does not
    /// open fails [`Self::open`] (with the evidence), not the first call that needs it.
    async fn open_catalog(config: &MsbConfig) -> Result<LocalContext, MicrosandboxError> {
        let mut builder = LocalContext::builder()
            .home(&config.home)
            .config_path(config.config_path())
            .msb_path(&config.msb)
            .libkrunfw_path(&config.libkrunfw)
            .ignore_environment();
        if let Some(proxy) = &config.registry_proxy {
            builder = builder.registry_proxy(proxy.expose());
        }
        let local = builder.build()?;
        Box::pin(local.db()).await?;
        Ok(local)
    }

    /// The config this runtime was opened with.
    #[must_use]
    pub fn config(&self) -> &MsbConfig {
        &self.inner.config
    }

    /// Runs an SDK future, boxed: the SDK's futures are large. Every SDK call goes through this
    /// runtime's [`Context`] (or a handle that retains it), so other runtimes in the process are
    /// unaffected and the SDK's process-wide default context is never used.
    pub(crate) async fn sdk<F: Future>(&self, future: F) -> F::Output {
        Box::pin(future).await
    }

    /// This runtime's msb context.
    pub(crate) fn context(&self) -> &dyn Context {
        self.inner.context.as_ref()
    }

    /// The persisted record of `name`, or `None`. A record is the SDK's observation of the
    /// catalog row (status and stored config read without I/O), not a handle that prepares the VM.
    pub(crate) async fn record(&self, name: &str) -> Result<Option<SandboxRecord>, ComputeError> {
        let context = &self.inner.context;
        match self
            .sdk(context.sandbox_ops().get(Arc::clone(context), name))
            .await
        {
            Ok(handle) => Ok(Some(handle)),
            Err(MicrosandboxError::SandboxNotFound(_)) => Ok(None),
            Err(e) => Err(map("look up", name, e)),
        }
    }

    async fn existing(&self, name: &SandboxName) -> Result<SandboxRecord, ComputeError> {
        self.record(name.as_str())
            .await?
            .ok_or_else(|| ComputeError::NotFound {
                sandbox: name.to_string(),
            })
    }

    /// Every sandbox record, across all pages.
    async fn records(&self) -> Result<Vec<SandboxRecord>, ComputeError> {
        let context = &self.inner.context;
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let query =
                SandboxListBuilder::default().limit(microsandbox::sandbox::MAX_SANDBOX_LIST_LIMIT);
            let query = match cursor.take() {
                Some(c) => query.cursor(c),
                None => query,
            };
            let page = self
                .sdk(context.sandbox_ops().list(Arc::clone(context), query))
                .await
                .map_err(|e| map("list", "", e))?;
            out.extend(page.sandboxes);
            match page.next_cursor {
                Some(c) => cursor = Some(c),
                None => return Ok(out),
            }
        }
    }

    /// Volume name → the sandbox that holds it (see [`holders`]).
    async fn volume_holders(&self) -> Result<BTreeMap<String, String>, ComputeError> {
        let mounters = self
            .records()
            .await?
            .iter()
            .map(|h| mounter(h.name(), status(h.status_snapshot()), h.config()))
            .collect::<Result<Vec<Mounter>, ComputeError>>()?;
        Ok(holders(&mounters))
    }

    /// The checks msb does at boot, done first so the error names the volume, the sizes and the
    /// holder (and a refused attach leaves no record behind).
    async fn check_volumes(
        &self,
        sandbox: &str,
        mounts: &[(String, Option<u32>)],
    ) -> Result<(), ComputeError> {
        if mounts.is_empty() {
            return Ok(());
        }
        let held = self.volume_holders().await?;
        for (volume, ensure_mib) in mounts {
            match self.sdk(self.context().volumes().get(volume)).await {
                Ok(handle) => {
                    let existing = crate::volume::capacity(&handle);
                    if let Some(want) = ensure_mib
                        && existing.as_mib() != *want
                    {
                        return Err(ComputeError::VolumeSizeMismatch {
                            volume: volume.clone(),
                            existing_mib: existing.as_mib(),
                            requested_mib: *want,
                        });
                    }
                }
                Err(MicrosandboxError::VolumeNotFound(_)) if ensure_mib.is_none() => {
                    return Err(ComputeError::VolumeNotFound {
                        volume: volume.clone(),
                    });
                }
                Err(MicrosandboxError::VolumeNotFound(_)) => {}
                Err(e) => return Err(map("look up volume", volume, e)),
            }
            if let Some(holder) = held.get(volume)
                && holder != sandbox
            {
                return Err(ComputeError::VolumeInUse {
                    volume: volume.clone(),
                    holder: holder.clone(),
                });
            }
        }
        Ok(())
    }

    fn sandbox_dir(&self, name: &str) -> PathBuf {
        self.inner.sandboxes_dir.join(name)
    }

    /// Deletes the root images that grows of this stopped sandbox left behind (see [`grow_orphans`]).
    /// Only `start` calls it, before it boots the sandbox, so a grow leaves its orphans in place
    /// until the next start. A failure is logged and never fails the caller, since the sandbox
    /// works with the orphans in place.
    pub(crate) fn prune_grow_orphans(&self, name: &str) {
        grow_orphans::prune_logged(name, &self.sandbox_dir(name));
    }

    /// Copies the sandbox's msb logs to [`MsbConfig::keep_logs_dir`], when one is set.
    fn keep_logs(&self, name: &str) {
        if let Some(dir) = &self.inner.config.keep_logs_dir {
            logs::keep(
                &self.sandbox_dir(name).join("logs"),
                &dir.join(name).join("logs"),
            );
        }
    }

    /// Logs a lost boot race with the tail of msb's logs for the sandbox. Every known cause is fixed
    /// in the fork (`-puddle.6`, `-puddle.8` and `-puddle.9`), so seeing this means a regression or
    /// a new cause: the logs are the evidence.
    fn log_boot_race(&self, op: &str, name: &SandboxName, error: &MicrosandboxError) {
        self.keep_logs(name.as_str());
        let logs = log_tail(
            &self.sandbox_dir(name.as_str()).join("logs"),
            LOG_TAIL_BYTES,
        );
        tracing::error!(sandbox = %name, op, error = %error, logs = %logs,
            "msb's VM exited before its agent relay was up (known causes fixed in the fork by -puddle.9)");
    }
}

/// Undoes a boot whose handle cannot be handed out: `stop`, then `remove` (a create only). A
/// failed stop skips the removal, which msb refuses for a VM that is not down; the record stays for
/// the next reconcile. Failures are logged, since the caller returns the error that caused this.
async fn unwind_boot<S, R>(name: &str, stop: S, remove: Option<R>)
where
    S: Future<Output = Result<(), ComputeError>>,
    R: Future<Output = Result<(), ComputeError>>,
{
    if let Err(e) = stop.await {
        tracing::error!(sandbox = name, error = %e, "could not stop the VM of a boot that failed after it started");
        return;
    }
    if let Some(remove) = remove
        && let Err(e) = remove.await
    {
        tracing::error!(sandbox = name, error = %e, "could not remove the sandbox of a boot that failed after it started");
    }
}

/// How much of each msb log file a lost boot race logs.
const LOG_TAIL_BYTES: usize = 4096;

/// msb on Windows used to lose the race between the guest's bootstrap and the host's agent
/// relay: the VM exited 0 before the relay was up, and the SDK reported a synthetic boot error.
/// Three causes, all fixed in the fork: the guest's timer check (`-puddle.6`), and PID 1 started
/// without a console on a root without `/dev`: an image's bootstrap root (`-puddle.8`) and a
/// host-directory root (`-puddle.9`). This only recognises it for the diagnostic.
pub(crate) fn is_boot_race(error: &MicrosandboxError) -> bool {
    matches!(error, MicrosandboxError::BootStart { err, .. }
        if err.message.contains("before agent relay became available"))
}

/// The last `max` bytes of every file in `dir`, each under its name; empty if there are none.
/// The files hold text the guest wrote, so control characters other than newline and tab are
/// escaped before it reaches the host log. Only the tail of each file is read.
pub(crate) fn log_tail(dir: &Path, max: usize) -> String {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return String::new();
    };
    let mut files: Vec<PathBuf> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
    files.sort();
    let mut out = String::new();
    for file in files.iter().filter(|f| f.is_file()) {
        let Ok(bytes) = read_tail(file, max) else {
            continue;
        };
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default();
        let text: String = String::from_utf8_lossy(&bytes)
            .chars()
            .flat_map(|c| {
                if c.is_control() && c != '\n' && c != '\t' {
                    c.escape_default().collect::<Vec<_>>()
                } else {
                    vec![c]
                }
            })
            .collect();
        // writing into a `String` cannot fail
        let _ = writeln!(out, "--- {name}\n{text}");
    }
    out
}

/// The last `max` bytes of `file`, read by seeking to them.
fn read_tail(file: &Path, max: usize) -> std::io::Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(file)?;
    let len = f.metadata()?.len();
    let want = u64::try_from(max).unwrap_or(u64::MAX).min(len);
    f.seek(SeekFrom::Start(len - want))?;
    let mut out = Vec::new();
    f.take(want).read_to_end(&mut out)?;
    Ok(out)
}

/// `(volume, ensure size)` for every named volume in `spec`.
fn spec_mounts(spec: &SandboxSpec) -> Vec<(String, Option<u32>)> {
    spec.volumes
        .iter()
        .map(|m| {
            (
                m.volume.to_string(),
                m.ensure_size.map(puddle_compute::DiskSize::as_mib),
            )
        })
        .collect()
}

// Every method boxes its future: the SDK's futures are large, and callers nest them (the
// contract suite overflowed a test thread's stack with them inline).
impl Runtime for MsbRuntime {
    type Sandbox = MsbSandbox;

    fn probe(&self) -> impl Future<Output = Result<Capabilities, ComputeError>> + Send {
        Box::pin(async move {
            let msb = &self.inner.config.msb;
            let version = puddle_runtime::read_embedded_version(msb)
                .map_err(|e| runtime("probe", &e))?
                .ok_or_else(|| ComputeError::Runtime {
                    op: "probe",
                    message: format!("{} has no embedded version", msb.display()),
                })?;
            Ok(Capabilities {
                runtime_version: version,
            })
        })
    }

    fn check_checkout(&self, git_dir: &Path) -> Result<(), ComputeError> {
        self.inner.config.check_checkout(git_dir)
    }

    fn pull_image(
        &self,
        image: &ImageRef,
    ) -> impl Future<Output = Result<ImageConfig, ComputeError>> + Send {
        Box::pin(async move {
            Box::pin(image::pull(
                &self.inner.local,
                &self.inner.config.registry_roots,
                image,
                None,
            ))
            .await
        })
    }

    fn pull_image_reporting<'a>(
        &'a self,
        image: &'a ImageRef,
        report: puddle_compute::PullReport<'a>,
    ) -> impl Future<Output = Result<ImageConfig, ComputeError>> + Send + 'a {
        Box::pin(async move {
            Box::pin(image::pull(
                &self.inner.local,
                &self.inner.config.registry_roots,
                image,
                Some(report),
            ))
            .await
        })
    }

    fn create(
        &self,
        spec: SandboxSpec,
    ) -> impl Future<Output = Result<MsbSandbox, ComputeError>> + Send {
        Box::pin(async move {
            spec.validate()?;
            self.check_mounts(&spec)?;
            let name = spec.name.clone();
            let mounts = spec_mounts(&spec);
            // Held to the end: the holder check below and the boot that takes the volume must not
            // interleave with another create, start or removal of the same name or volume, or the
            // loser gets msb's refusal instead of `VolumeInUse`.
            let _held = self
                .inner
                .locks
                .lock(
                    std::iter::once(sandbox_key(name.as_str()))
                        .chain(mounts.iter().map(|(v, _)| volume_key(v))),
                )
                .await;
            if self.record(name.as_str()).await?.is_some() {
                return Err(ComputeError::AlreadyExists {
                    sandbox: name.to_string(),
                });
            }
            if self.sandbox_dir(name.as_str()).exists() {
                return Err(ComputeError::StaleDir {
                    sandbox: name.to_string(),
                });
            }
            self.check_volumes(name.as_str(), &mounts).await?;
            self.pull_image(&spec.image).await?;
            Box::pin(self.boot_new(&spec, &mounts)).await
        })
    }

    fn start(
        &self,
        name: &SandboxName,
    ) -> impl Future<Output = Result<MsbSandbox, ComputeError>> + Send {
        Box::pin(async move {
            let _name_held = self.inner.locks.lock([sandbox_key(name.as_str())]).await;
            let record = self.existing(name).await?;
            let current = status(record.status_snapshot());
            if !current.is_down() {
                return Err(ComputeError::InvalidState {
                    sandbox: name.to_string(),
                    op: "start",
                    status: current,
                });
            }
            MsbConfig::check_restart(&self.inner.config, name.as_str(), record.config())?;
            let mounts: Vec<(String, Option<u32>)> =
                mounted_volumes(name.as_str(), record.config())?
                    .into_iter()
                    .map(|v| (v, None))
                    .collect();
            let _volumes_held = self
                .inner
                .locks
                .lock(mounts.iter().map(|(v, _)| volume_key(v)))
                .await;
            self.check_volumes(name.as_str(), &mounts).await?;
            self.prune_grow_orphans(name.as_str());
            Box::pin(self.boot_existing(name)).await
        })
    }

    fn get(
        &self,
        name: &SandboxName,
    ) -> impl Future<Output = Result<MsbSandbox, ComputeError>> + Send {
        Box::pin(async move {
            let record = self.existing(name).await?;
            let current = status(record.status_snapshot());
            if current != WorkspaceStatus::Running {
                return Err(ComputeError::InvalidState {
                    sandbox: name.to_string(),
                    op: "connect to",
                    status: current,
                });
            }
            self.connect(name, &record).await
        })
    }

    fn set_memory(
        &self,
        name: &SandboxName,
        memory: MemoryMib,
    ) -> impl Future<Output = Result<(), ComputeError>> + Send {
        Box::pin(async move {
            let record = self.existing(name).await?;
            let mib = memory.get();
            // The SDK keeps max-memory at least at memory, but a decrease would leave the old size
            // as a hotplug reserve; pinning it to the new size keeps "no max-memory" (max == memory).
            let change = record.modify().memory(mib).max_memory(mib).next_start();
            self.sdk(change.apply())
                .await
                .map_err(|e| map("set memory of", name.as_str(), e))?;
            Ok(())
        })
    }

    fn set_cpus(
        &self,
        name: &SandboxName,
        cpus: CpuCount,
    ) -> impl Future<Output = Result<(), ComputeError>> + Send {
        Box::pin(async move {
            let record = self.existing(name).await?;
            let count = cpus.get();
            // The SDK keeps max-cpus at least at cpus, but a decrease would leave the old count as
            // a hotplug reserve; pinning it to the new count keeps "no hotplug" (max == cpus).
            let change = record.modify().cpus(count).max_cpus(count).next_start();
            self.sdk(change.apply())
                .await
                .map_err(|e| map("set cpus of", name.as_str(), e))?;
            Ok(())
        })
    }

    // msb applies this change only in a real VM: the VM tests cover this fn.
    fn set_env(
        &self,
        name: &SandboxName,
        env: &GuestEnv,
    ) -> impl Future<Output = Result<(), ComputeError>> + Send {
        Box::pin(async move {
            let record = self.existing(name).await?;
            let stored: Vec<(String, String)> = record
                .config()
                .map_err(|e| map("read the environment of", name.as_str(), e))?
                .spec
                .env
                .into_iter()
                .map(|v| (v.key, v.value))
                .collect();
            let patch = EnvPatch::between(&stored, env);
            if !patch.is_empty() {
                let mut change = record.modify();
                for key in patch.remove {
                    change = change.remove_env(key);
                }
                for (key, value) in patch.set {
                    change = change.env(key, value);
                }
                self.sdk(change.next_start().apply())
                    .await
                    .map_err(|e| map("set the environment of", name.as_str(), e))?;
            }
            Ok(())
        })
    }

    // Msb answers these calls only in a real VM: the VM tests cover this fn.
    fn grow_root_disk(
        &self,
        name: &SandboxName,
        size: puddle_compute::DiskSize,
    ) -> impl Future<Output = Result<RootDiskGrowth, ComputeError>> + Send {
        Box::pin(async move {
            let record = self.existing(name).await?;
            Box::pin(self.grow(&record, name, size)).await
        })
    }

    // msb samples only in a real VM: the VM tests cover this fn.
    fn usage(
        &self,
        name: &SandboxName,
    ) -> impl Future<Output = Result<SandboxUsage, ComputeError>> + Send {
        Box::pin(async move {
            let t = std::time::Instant::now();
            let record = self.existing(name).await?;
            let record_ms = t.elapsed().as_millis() as u64;
            let sample = self
                .sdk(record.metrics())
                .await
                .map_err(|e| map("read the usage of", name.as_str(), e))?;
            let total_ms = t.elapsed().as_millis() as u64;
            if total_ms > 300 {
                tracing::warn!(sandbox = %name, record_ms, metrics_ms = total_ms - record_ms, total_ms, "REPRO msb usage slow");
            }
            Ok(crate::usage::usage_from(&(&sample).into()))
        })
    }

    fn list(&self) -> impl Future<Output = Result<Vec<SandboxInfo>, ComputeError>> + Send {
        Box::pin(async move {
            let records = self.records().await?;
            let dirs = records.iter().map(|h| self.sandbox_dir(h.name())).collect();
            let root_disks = root_disks_of(dirs).await?;
            let mut out: Vec<SandboxInfo> = records
                .iter()
                .zip(root_disks)
                .map(|(h, root_disk)| SandboxInfo {
                    name: h.name().to_owned(),
                    status: status(h.status_snapshot()),
                    root_disk,
                    routes: h.config().map_or_else(
                        |_| Vec::new(),
                        |c| {
                            c.spec
                                .vsock
                                .routes
                                .iter()
                                .map(|r| VsockRoute::new(r.port, &r.host_socket))
                                .collect()
                        },
                    ),
                    volume_mounts: crate::volume::named_mount_points(h.config()),
                    // A record whose stored config can't be read is not claimed as Puddle's.
                    puddle_owned: h.config().is_ok_and(|c| {
                        c.spec.labels.get(OWNER_LABEL).map(String::as_str)
                            == Some(OWNER_LABEL_VALUE)
                    }),
                })
                .collect();
            out.sort_by(|a, b| a.name.cmp(&b.name));
            Ok(out)
        })
    }

    // Reads only this sandbox's root-disk files and this volume's image (see the trait).
    fn disk_use(
        &self,
        sandbox: &SandboxName,
        volume: &VolumeName,
    ) -> impl Future<Output = Result<DiskUse, ComputeError>> + Send {
        Box::pin(async move {
            let t = std::time::Instant::now();
            let image = match self
                .sdk(self.context().volumes().get(volume.as_str()))
                .await
            {
                Ok(handle) => handle.disk_path(),
                Err(MicrosandboxError::VolumeNotFound(_)) => None,
                Err(e) => return Err(map("look up volume", volume.as_str(), e)),
            };
            let catalog_ms = t.elapsed().as_millis() as u64;
            let dir = self.sandbox_dir(sandbox.as_str());
            let name = volume.as_str().to_owned();
            let queued = std::time::Instant::now();
            let out = tokio::task::spawn_blocking(move || {
                let started = queued.elapsed().as_millis() as u64;
                let w = std::time::Instant::now();
                let root_disk = root_disk::usage(&dir);
                let root_ms = w.elapsed().as_millis() as u64;
                let volume_used = used_of(&name, image);
                let volume_ms = w.elapsed().as_millis() as u64 - root_ms;
                (DiskUse { root_disk, volume_used }, started, root_ms, volume_ms)
            })
            .await
            .map_err(|e| runtime("read the disk use of", &e))?;
            let (disks, pool_wait_ms, root_ms, volume_ms) = out;
            let total_ms = t.elapsed().as_millis() as u64;
            if total_ms > 300 {
                tracing::warn!(sandbox = %sandbox, catalog_ms, pool_wait_ms, root_ms, volume_ms, total_ms, "REPRO msb disk_use slow");
            }
            Ok(disks)
        })
    }

    fn remove(&self, name: &SandboxName) -> impl Future<Output = Result<(), ComputeError>> + Send {
        Box::pin(async move {
            let _held = self.inner.locks.lock([sandbox_key(name.as_str())]).await;
            let record = self.existing(name).await?;
            let current = status(record.status_snapshot());
            if !current.is_down() {
                return Err(ComputeError::InvalidState {
                    sandbox: name.to_string(),
                    op: "remove",
                    status: current,
                });
            }
            self.keep_logs(name.as_str());
            self.sdk(self.context().sandboxes().remove(name.as_str()))
                .await
                .map_err(|e| map("remove", name.as_str(), e))
        })
    }

    fn kill(&self, name: &SandboxName) -> impl Future<Output = Result<(), ComputeError>> + Send {
        Box::pin(async move {
            let record = self.existing(name).await?;
            // The SDK ends the VM by the sandbox's recorded identity, so a VM `get` refuses to
            // connect to (starting, draining, paused) is reachable; a down one returns at once.
            self.sdk(record.kill())
                .await
                .map_err(|e| map("kill", name.as_str(), e))
        })
    }

    fn stale_dirs(&self) -> impl Future<Output = Result<Vec<String>, ComputeError>> + Send {
        Box::pin(async move {
            let dirs = match std::fs::read_dir(&self.inner.sandboxes_dir) {
                Ok(entries) => dir_names(
                    entries.map(|e| e.map(|e| (e.file_name(), e.file_type().map(|t| t.is_dir())))),
                )?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeSet::new(),
                Err(e) => return Err(runtime("list stale dirs", &e)),
            };
            if dirs.is_empty() {
                return Ok(Vec::new());
            }
            let live: BTreeSet<String> = self
                .records()
                .await?
                .iter()
                .map(|h| h.name().to_owned())
                .collect();
            Ok(dirs.difference(&live).cloned().collect())
        })
    }

    fn remove_stale_dir(
        &self,
        name: &SandboxName,
    ) -> impl Future<Output = Result<(), ComputeError>> + Send {
        Box::pin(async move {
            let _held = self.inner.locks.lock([sandbox_key(name.as_str())]).await;
            let dir = self.sandbox_dir(name.as_str());
            let not_found = || ComputeError::NotFound {
                sandbox: name.to_string(),
            };
            if self.record(name.as_str()).await?.is_some() || !dir.is_dir() {
                return Err(not_found());
            }
            self.keep_logs(name.as_str());
            std::fs::remove_dir_all(&dir).map_err(|e| runtime("remove stale dir", &e))
        })
    }

    fn create_volume(
        &self,
        spec: VolumeSpec,
    ) -> impl Future<Output = Result<VolumeInfo, ComputeError>> + Send {
        Box::pin(async move {
            if spec.size.as_mib() == 0 {
                return Err(ComputeError::InvalidSpec {
                    reason: format!("volume {:?} has size 0", spec.name.as_str()),
                });
            }
            let name = spec.name.as_str();
            let created = self
                .sdk(
                    self.context()
                        .volumes()
                        .builder(name)
                        .disk()
                        .size(spec.size.as_mib())
                        .create(),
                )
                .await
                .map_err(|e| match e {
                    MicrosandboxError::VolumeAlreadyExists(_) => ComputeError::VolumeExists {
                        volume: name.to_owned(),
                    },
                    e => map("create volume", name, e),
                })?;
            Ok(VolumeInfo {
                name: created.name().to_owned(),
                size: crate::volume::size_mib(
                    created.local_state().and_then(|l| l.capacity_bytes),
                    None,
                ),
                used: None,
                holder: None,
            })
        })
    }

    fn volume(
        &self,
        name: &VolumeName,
    ) -> impl Future<Output = Result<Option<VolumeInfo>, ComputeError>> + Send {
        Box::pin(async move {
            match self.sdk(self.context().volumes().get(name.as_str())).await {
                Ok(handle) => {
                    let image = vec![(handle.name().to_owned(), handle.disk_path())];
                    let used = used_of_each(image).await?.pop().flatten();
                    Ok(Some(info(&handle, &self.volume_holders().await?, used)))
                }
                Err(MicrosandboxError::VolumeNotFound(_)) => Ok(None),
                Err(e) => Err(map("look up volume", name.as_str(), e)),
            }
        })
    }

    fn list_volumes(&self) -> impl Future<Output = Result<Vec<VolumeInfo>, ComputeError>> + Send {
        Box::pin(async move {
            let handles = self
                .sdk(self.context().volumes().list())
                .await
                .map_err(|e| map("list volumes", "", e))?;
            let held = self.volume_holders().await?;
            let images = handles
                .iter()
                .map(|h| (h.name().to_owned(), h.disk_path()))
                .collect();
            let used = used_of_each(images).await?;
            let mut out: Vec<VolumeInfo> = handles
                .iter()
                .zip(used)
                .map(|(h, used)| info(h, &held, used))
                .collect();
            out.sort_by(|a, b| a.name.cmp(&b.name));
            Ok(out)
        })
    }

    fn remove_volume(
        &self,
        name: &VolumeName,
    ) -> impl Future<Output = Result<(), ComputeError>> + Send {
        Box::pin(async move {
            let volume = name.as_str();
            let _held = self.inner.locks.lock([volume_key(volume)]).await;
            match self.sdk(self.context().volumes().get(volume)).await {
                Ok(_) => {}
                Err(MicrosandboxError::VolumeNotFound(_)) => {
                    return Err(ComputeError::VolumeNotFound {
                        volume: volume.to_owned(),
                    });
                }
                Err(e) => return Err(map("look up volume", volume, e)),
            }
            if let Some(holder) = self.volume_holders().await?.remove(volume) {
                return Err(ComputeError::VolumeInUse {
                    volume: volume.to_owned(),
                    holder,
                });
            }
            self.sdk(self.context().volumes().remove(volume))
                .await
                .map_err(|e| map("remove volume", volume, e))
        })
    }
}

/// The directory names among `entries` (name, whether it is a directory). An entry that cannot
/// be read is an error, since leaving it out would hide a possible stale directory; one that
/// vanished meanwhile is skipped. A name that is not UTF-8 cannot be one of Puddle's: it is listed
/// lossily, so reconcile reports it as foreign instead of the whole listing failing.
fn dir_names(
    entries: impl Iterator<Item = std::io::Result<(std::ffi::OsString, std::io::Result<bool>)>>,
) -> Result<BTreeSet<String>, ComputeError> {
    let gone = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
    let mut out = BTreeSet::new();
    for entry in entries {
        let (name, is_dir) = match entry {
            Ok(entry) => entry,
            Err(e) if gone(&e) => continue,
            Err(e) => return Err(runtime("list stale dirs", &e)),
        };
        match is_dir {
            Ok(true) => {}
            Ok(false) => continue,
            Err(e) if gone(&e) => continue,
            Err(e) => return Err(runtime("list stale dirs", &e)),
        }
        out.insert(name.to_string_lossy().into_owned());
    }
    Ok(out)
}

mod catalog;
mod live;

/// The root disk of each sandbox folder in `dirs`, in order, read on the blocking pool: opening
/// the image of a sandbox whose guest is flushing it can take seconds (seen on Windows), which
/// must not hold an async worker.
async fn root_disks_of(
    dirs: Vec<PathBuf>,
) -> Result<Vec<Option<puddle_compute::RootDiskUse>>, ComputeError> {
    tokio::task::spawn_blocking(move || dirs.iter().map(|d| root_disk::usage(d)).collect())
        .await
        .map_err(|e| runtime("read the root disks of", &e))
}

#[cfg(test)]
mod tests;

/// What turns the variables a sandbox stores into the ones wanted: the names to drop and the
/// pairs to write (a changed or a new value). Empty when they already agree, so `set_env` leaves
/// the stored record alone.
#[derive(Debug, PartialEq, Eq)]
struct EnvPatch {
    remove: Vec<String>,
    set: Vec<(String, String)>,
}

impl EnvPatch {
    fn between(stored: &[(String, String)], wanted: &GuestEnv) -> Self {
        let remove = stored
            .iter()
            .filter(|(key, _)| wanted.get(key).is_none())
            .map(|(key, _)| key.clone())
            .collect();
        let set = wanted
            .iter()
            .filter(|(key, value)| !stored.iter().any(|(k, v)| k == key && v == value))
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .collect();
        Self { remove, set }
    }

    fn is_empty(&self) -> bool {
        self.remove.is_empty() && self.set.is_empty()
    }
}
