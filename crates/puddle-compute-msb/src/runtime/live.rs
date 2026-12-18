// SPDX-License-Identifier: AGPL-3.0-or-later
//! What [`MsbRuntime`] does only with a booted VM behind it: the boot of a create and of a start,
//! the handle of a running sandbox, and the root-disk grow through msb. msb answers these calls
//! only in a real VM, so the VM tests (`vm-linux`, `vm-windows`) run this file and the coverage gate
//! excuses it whole (`scripts/diff-coverage-exclusions/puddle-compute-msb.txt`). The checks before each
//! call, and the errors msb gives for a sandbox with no VM, stay in the parent and are unit tested.

use microsandbox::sandbox::SandboxRecord;
use microsandbox::{MicrosandboxError, Sandbox};
use puddle_compute::{ComputeError, RootDiskGrowth, SandboxSpec};
use puddle_types::SandboxName;

use super::{MsbRuntime, is_boot_race, unwind_boot};
use crate::error::{map, map_naming};
use crate::sandbox::{MsbSandbox, STOP_TIMEOUT};
use crate::{root_disk, spec};

impl MsbRuntime {
    /// The boot of a new sandbox, after the pull. The mounts and volumes are checked again right
    /// before msb opens them: a pull can take minutes, and a checkout is a folder the user's own
    /// programs may change meanwhile, and another sandbox may have taken a volume (msb would only
    /// refuse that at boot, without naming the holder).
    pub(super) async fn boot_new(
        &self,
        spec: &SandboxSpec,
        mounts: &[(String, Option<u32>)],
    ) -> Result<MsbSandbox, ComputeError> {
        let name = &spec.name;
        self.check_mounts(spec)?;
        self.check_volumes(name.as_str(), mounts).await?;
        let created = self.sdk(spec::builder(self.context(), spec).create()).await;
        match created {
            Ok(sdk) => Box::pin(self.hand_out(name, sdk, true)).await,
            Err(e) => {
                if is_boot_race(&e) {
                    self.log_boot_race("create", name, &e);
                }
                Err(match e {
                    e @ (MicrosandboxError::ImageNotFound(_) | MicrosandboxError::Image(_)) => {
                        map("create", spec.image.as_str(), e)
                    }
                    e => map("create", name.as_str(), e),
                })
            }
        }
    }

    /// The boot of an existing, stopped sandbox, after the checks of `start`.
    pub(super) async fn boot_existing(
        &self,
        name: &SandboxName,
    ) -> Result<MsbSandbox, ComputeError> {
        let started = self
            .sdk(self.context().sandboxes().start(name.as_str()))
            .await;
        match started {
            Ok(sdk) => Box::pin(self.hand_out(name, sdk, false)).await,
            Err(e) => {
                if is_boot_race(&e) {
                    self.log_boot_race("start", name, &e);
                }
                Err(map("start", name.as_str(), e))
            }
        }
    }

    /// The handle of a running sandbox's VM.
    pub(super) async fn connect(
        &self,
        name: &SandboxName,
        record: &SandboxRecord,
    ) -> Result<MsbSandbox, ComputeError> {
        let sdk = self
            .sdk(record.connect())
            .await
            .map_err(|e| map_naming("connect to", name.as_str(), e))?;
        // The host keeps this borrowed handle (the lifecycle manager owns the booting one), so it
        // is the one a start timings line asks for the guest's boot split.
        Ok(
            MsbSandbox::new(self.clone(), name.clone(), sdk, self.boot_id(record).await?)
                .with_guest_boot()
                .await,
        )
    }

    /// The root-disk grow of one sandbox record, through msb.
    pub(super) async fn grow(
        &self,
        record: &SandboxRecord,
        name: &SandboxName,
        size: puddle_compute::DiskSize,
    ) -> Result<RootDiskGrowth, ComputeError> {
        root_disk::grow(&MsbGrow {
            runtime: self,
            record,
            name: name.as_str(),
            mib: size.as_mib(),
        })
        .await
    }

    /// The handle of the VM `sdk` just booted. When the record cannot be read the VM is stopped (and
    /// a sandbox this call created is removed) before the error returns, so a failed call leaves
    /// neither a running VM nor a record behind.
    async fn hand_out(
        &self,
        name: &SandboxName,
        sdk: Sandbox,
        created: bool,
    ) -> Result<MsbSandbox, ComputeError> {
        match self.existing(name).await {
            Ok(record) => {
                let boot = self.boot_id(&record).await?;
                Ok(MsbSandbox::new(self.clone(), name.clone(), sdk, boot)
                    .with_guest_boot()
                    .await)
            }
            Err(e) => {
                let stop = async {
                    if let Err(stop_error) = self.sdk(sdk.stop_with_timeout(STOP_TIMEOUT)).await {
                        tracing::warn!(sandbox = %name, error = %stop_error, "graceful stop got no answer; killing the VM");
                        self.sdk(sdk.kill())
                            .await
                            .map_err(|e| map("kill", name.as_str(), e))?;
                    }
                    Ok(())
                };
                let remove = created.then_some(async {
                    self.sdk(self.context().sandboxes().remove(name.as_str()))
                        .await
                        .map_err(|e| map("remove", name.as_str(), e))
                });
                unwind_boot(name.as_str(), stop, remove).await;
                Err(e)
            }
        }
    }
}

/// The msb calls of a root-disk grow on one sandbox record.
struct MsbGrow<'a> {
    runtime: &'a MsbRuntime,
    record: &'a SandboxRecord,
    name: &'a str,
    mib: u32,
}

impl root_disk::GrowSdk for MsbGrow<'_> {
    async fn plan(&self) -> Result<root_disk::GrowPlan, ComputeError> {
        let plan = self
            .runtime
            .sdk(self.record.modify().root_disk_size(self.mib).dry_run())
            .await
            .map_err(|e| map("plan the root disk growth of", self.name, e))?;
        Ok(root_disk::grow_plan(&plan))
    }

    async fn apply_live(&self) -> Result<(), ComputeError> {
        self.runtime
            .sdk(self.record.modify().root_disk_size(self.mib).apply())
            .await
            .map_err(|e| map("grow the root disk of", self.name, e))?;
        Ok(())
    }

    async fn apply_next_start(&self) -> Result<(), ComputeError> {
        self.runtime
            .sdk(
                self.record
                    .modify()
                    .root_disk_size(self.mib)
                    .next_start()
                    .apply(),
            )
            .await
            .map_err(|e| map("grow the root disk of", self.name, e))?;
        Ok(())
    }
}
