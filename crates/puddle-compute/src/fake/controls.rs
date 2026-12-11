// SPDX-License-Identifier: AGPL-3.0-or-later
use super::{
    Arc, Call, CallHold, ComputeError, DiskSize, DiskUse, ExecHandler, FakeRuntime, Fault, Files,
    GuestPath, HOLD_CAP, HeldCall, ImageConfig, ImageRef, Op, PullProgress, RootDiskUse,
    SandboxName, VolumeName, VolumeRecord, WorkspaceStatus,
};

impl FakeRuntime {
    /// [`crate::Runtime::disk_use`]: the figures set for this sandbox and this volume.
    pub(super) async fn read_disk_use(
        &self,
        sandbox: &SandboxName,
        volume: &VolumeName,
    ) -> Result<DiskUse, ComputeError> {
        self.turn(Op::DiskUse).await;
        let mut state = self.lock();
        state.enter(Op::DiskUse, Some(sandbox.as_str()), None)?;
        let root_disk = state
            .sandboxes
            .get(sandbox.as_str())
            .and_then(|r| r.root_disk);
        let volume_used = state.volumes.get(volume.as_str()).and_then(|v| v.used);
        Ok(DiskUse {
            root_disk,
            volume_used,
        })
    }

    /// Makes every [`crate::Runtime::pull_image_reporting`] report `steps`, in order, before it answers,
    /// as a pull that downloads would.
    pub fn script_pull(&self, steps: Vec<PullProgress>) {
        self.lock().pull_script = steps;
    }

    /// Makes `image` pullable with `config`.
    pub fn add_image(&self, image: &ImageRef, config: ImageConfig) {
        self.lock().images.insert(image.to_string(), config);
    }

    /// Adds `user` to the accounts `image` has. Every image has `root` and the account its `USER`
    /// names; an exec as any other user fails like the real guest's ("guest user not found").
    pub fn add_guest_user(&self, image: &ImageRef, user: &str) {
        self.lock()
            .guest_users
            .entry(image.to_string())
            .or_default()
            .insert(user.to_owned());
    }

    /// Arms `fault` for calls of `op`. Faults are checked in the order they were added; the
    /// first one that matches the call decides.
    pub fn inject(&self, op: Op, fault: Fault) {
        self.lock().faults.push((op, fault));
    }

    /// Disarms every fault.
    pub fn clear_faults(&self) {
        self.lock().faults.clear();
    }

    /// Every call so far, in order (including failed ones).
    #[must_use]
    pub fn calls(&self) -> Vec<Call> {
        self.lock().calls.clone()
    }

    /// Makes every call wait once (its future is pending one time) before it answers, the way a
    /// real runtime's calls wait for msb. A test can then drop the caller at each of its awaits.
    pub fn wait_in_every_call(&self, on: bool) {
        self.lock().waits = on;
    }

    /// The wait [`FakeRuntime::wait_in_every_call`] turns on, and the hold
    /// [`FakeRuntime::hold_next_call`] sets: both come before the call does anything.
    pub(super) async fn turn(&self, op: Op) {
        let (waits, held) = {
            let mut state = self.lock();
            let held = match state.call_hold {
                Some((held_op, _)) if held_op == op => state.call_hold.take().map(|(_, h)| h),
                _ => None,
            };
            (state.waits, held)
        };
        if waits {
            WaitOnce(false).await;
        }
        let Some(held) = held else { return };
        // The test may have dropped its side already; then nothing waits for the call.
        let _ignored = held.reached.send(());
        // flake-ok: a fake call that waits for the test's word, not a test waiting for a
        // condition; the cap is below nextest's kill.
        let died = tokio::time::timeout(HOLD_CAP, held.died).await;
        if matches!(died, Ok(Ok(()))) {
            // Unwinds the host task that made the call only; the test's own task goes on.
            std::panic::resume_unwind(Box::new("the host process died at this runtime call"));
        }
    }

    /// Holds the next call of `op` before it does anything, until the test kills the host there
    /// ([`CallHold::kill`]) or [`HOLD_CAP`] passes and the call goes on. For a kill at a runtime
    /// call that runs no guest command (a guest command can be held from its handler).
    #[must_use = "the hold is released when this is dropped"]
    pub fn hold_next_call(&self, op: Op) -> CallHold {
        let (reached_tx, reached) = tokio::sync::oneshot::channel();
        let (died, died_rx) = tokio::sync::oneshot::channel();
        self.lock().call_hold = Some((
            op,
            HeldCall {
                reached: reached_tx,
                died: died_rx,
            },
        ));
        CallHold { reached, died }
    }

    /// Makes every sandbox's `serve_ssh` an SSH server with a pseudo-terminal stand-in (see
    /// [`super::pty`]) instead of the banner-only fake.
    pub fn serve_terminals(&self) {
        self.lock().terminals = true;
    }

    /// Adds a command handler, tried before earlier handlers and before the built-ins.
    pub fn on_exec(&self, handler: impl ExecHandler) {
        self.lock().handlers.insert(0, Arc::new(handler));
    }

    /// The vsock routes `name` was made with, so a test can speak to the host as its guest would.
    /// Empty when there is no such sandbox.
    #[must_use]
    pub fn routes(&self, name: &SandboxName) -> Vec<crate::VsockRoute> {
        self.lock()
            .sandboxes
            .get(name.as_str())
            .map(|r| r.spec.routes.clone())
            .unwrap_or_default()
    }

    /// The owned disks `name` was made with. Empty when there is no such sandbox.
    #[must_use]
    pub fn owned_disks(&self, name: &SandboxName) -> Vec<crate::OwnedDisk> {
        self.lock()
            .sandboxes
            .get(name.as_str())
            .map(|r| r.spec.owned_disks.clone())
            .unwrap_or_default()
    }

    /// The root disk size `name` was made with: `None` when there is no such sandbox or its spec
    /// named none (the runtime's default).
    #[must_use]
    pub fn root_disk_size(&self, name: &SandboxName) -> Option<DiskSize> {
        self.lock()
            .sandboxes
            .get(name.as_str())
            .and_then(|r| r.spec.root_disk)
    }

    /// The named volumes `name` was made with. Empty when there is no such sandbox.
    #[must_use]
    pub fn volume_mounts(&self, name: &SandboxName) -> Vec<crate::VolumeMount> {
        self.lock()
            .sandboxes
            .get(name.as_str())
            .map(|r| r.spec.volumes.clone())
            .unwrap_or_default()
    }

    /// Moves every named volume of the sandbox `name` to `guest`, as in a sandbox an earlier
    /// version made with another folder. Returns whether there is such a sandbox.
    #[must_use = "false means there is no such sandbox"]
    pub fn move_volume_mounts(&self, name: &SandboxName, guest: &GuestPath) -> bool {
        let mut state = self.lock();
        let Some(record) = state.sandboxes.get_mut(name.as_str()) else {
            return false;
        };
        for volume in &mut record.spec.volumes {
            volume.guest = guest.clone();
        }
        true
    }

    /// Simulates the VM dying: a running sandbox becomes `Crashed`. Returns whether it was
    /// running.
    #[must_use = "false means the sandbox wasn't running"]
    pub fn crash(&self, name: &SandboxName) -> bool {
        let mut state = self.lock();
        match state.sandboxes.get_mut(name.as_str()) {
            Some(r) if r.status == WorkspaceStatus::Running => {
                r.status = WorkspaceStatus::Crashed;
                true
            }
            _ => false,
        }
    }

    /// Holds an existing sandbox in `status`, for the states the fake never enters by itself: a
    /// VM that is still booting (`Starting`), stopping (`Draining`) or `Paused`. The VM keeps its
    /// volumes, so it holds them like a running one; exec and `get` refuse until it runs again
    /// ([`FakeRuntime::outlive_owner`]). Returns whether the sandbox exists.
    #[must_use = "false means there is no such sandbox"]
    pub fn set_status(&self, name: &SandboxName, status: WorkspaceStatus) -> bool {
        let mut state = self.lock();
        match state.sandboxes.get_mut(name.as_str()) {
            Some(r) => {
                r.status = status;
                true
            }
            None => false,
        }
    }

    /// Simulates a VM that outlives its dead owner: the sandbox runs, whatever its handle's
    /// drop did (dropping a handle stops the fake VM, as in the SDK, but a killed process never
    /// gets to drop it). Returns whether the sandbox exists.
    #[must_use = "false means there is no such sandbox"]
    pub fn outlive_owner(&self, name: &SandboxName) -> bool {
        let mut state = self.lock();
        match state.sandboxes.get_mut(name.as_str()) {
            Some(r) => {
                r.status = WorkspaceStatus::Running;
                true
            }
            None => false,
        }
    }

    /// Adds a sandbox Puddle didn't create (another tool's, or one without Puddle's owner label).
    /// [`crate::Runtime::list`] shows it with `puddle_owned: false`; no other operation sees it, so a
    /// test can check through [`FakeRuntime::calls`] that nothing touched it. `name` need not be
    /// a valid [`SandboxName`].
    pub fn add_foreign_sandbox(&self, name: &str, status: WorkspaceStatus) {
        self.lock().foreign.insert(name.to_owned(), status);
    }

    /// Adds a sandbox directory without a record, as a failed create leaves it or as
    /// another tool might; `name` need not be a valid [`SandboxName`].
    pub fn add_stale_dir(&self, name: &str) {
        self.lock().stale_dirs.insert(name.to_owned());
    }

    /// Adds an empty volume under any name, including names that aren't a valid [`VolumeName`]
    /// (another tool's volume).
    pub fn add_foreign_volume(&self, name: &str, size: DiskSize) {
        self.lock().volumes.insert(
            name.to_owned(),
            VolumeRecord {
                size,
                used: None,
                files: Files::new(),
            },
        );
    }

    /// Sets what the volume `name` "takes on the host" from now on; the runtime reports it in
    /// [`crate::VolumeInfo::used`]. A volume that does not exist is left alone.
    pub fn set_volume_used(&self, name: &VolumeName, used: DiskSize) {
        if let Some(volume) = self.lock().volumes.get_mut(name.as_str()) {
            volume.used = Some(used);
        }
    }

    /// Sets the capacity of the root disk of sandbox `name` from now on; the runtime reports it in
    /// [`crate::SandboxInfo::root_disk`]. A sandbox that does not exist is left alone.
    pub fn set_root_disk_use(&self, name: &SandboxName, size: DiskSize) {
        if let Some(record) = self.lock().sandboxes.get_mut(name.as_str()) {
            record.root_disk = Some(RootDiskUse { size });
        }
    }

    /// Sets what [`crate::Runtime::usage`] answers for sandbox `name` from now on. A sandbox that does
    /// not exist is left alone.
    pub fn set_usage(&self, name: &SandboxName, usage: crate::SandboxUsage) {
        if let Some(record) = self.lock().sandboxes.get_mut(name.as_str()) {
            record.usage = Some(usage);
        }
    }

    /// Whether a running sandbox grows its root disk live (the default). Off, it answers
    /// [`crate::RootDiskGrowth::NextStart`] and grows at its next boot, as msb does on Windows.
    pub fn set_live_root_grow(&self, live: bool) {
        self.lock().no_live_root_grow = !live;
    }

    /// Sets what [`crate::Sandbox::guest_boot`] answers for every handle from now on; `None` (the
    /// default) is a runtime that does not tell.
    pub fn set_guest_boot(&self, boot: Option<crate::GuestBoot>) {
        self.lock().guest_boot = boot;
    }

    /// Makes the next stop of `name` time out gracefully and end the VM by force, as msb does
    /// after 30 seconds: the stop returns `Ok` and [`crate::Sandbox::stopped_by_force`] says `true`.
    pub fn force_next_stop(&self, name: &SandboxName) {
        self.lock().force_stop.insert(name.to_string());
    }
}

/// A future that is pending once, asking to be polled again at once, then ready.
struct WaitOnce(bool);

impl Future for WaitOnce {
    type Output = ();

    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<()> {
        if self.0 {
            return std::task::Poll::Ready(());
        }
        self.0 = true;
        cx.waker().wake_by_ref();
        std::task::Poll::Pending
    }
}
