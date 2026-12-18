// SPDX-License-Identifier: AGPL-3.0-or-later
//! The fake's call log and fault types: [`Op`], [`Call`], [`Fault`] and [`FakeConfig`].

use crate::ComputeError;

/// Every operation of the [`crate::Runtime`] and [`crate::Sandbox`] traits, for [`super::FakeRuntime::inject`] and
/// [`super::FakeRuntime::calls`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Op {
    /// [`crate::Runtime::probe`].
    Probe,
    /// [`crate::Runtime::pull_image`].
    PullImage,
    /// [`crate::Runtime::create`].
    Create,
    /// [`crate::Runtime::start`].
    Start,
    /// [`crate::Runtime::get`].
    Get,
    /// [`crate::Runtime::set_memory`].
    SetMemory,
    /// [`crate::Runtime::set_cpus`].
    SetCpus,
    /// [`crate::Runtime::set_env`].
    SetEnv,
    /// [`crate::Runtime::grow_root_disk`].
    GrowRootDisk,
    /// [`crate::Runtime::usage`].
    Usage,
    /// [`crate::Runtime::list`].
    List,
    /// [`crate::Runtime::disk_use`].
    DiskUse,
    /// [`crate::Runtime::remove`].
    Remove,
    /// [`crate::Runtime::kill`].
    Kill,
    /// [`crate::Runtime::stale_dirs`].
    StaleDirs,
    /// [`crate::Runtime::remove_stale_dir`].
    RemoveStaleDir,
    /// [`crate::Runtime::create_volume`].
    CreateVolume,
    /// [`crate::Runtime::volume`].
    Volume,
    /// [`crate::Runtime::list_volumes`].
    ListVolumes,
    /// [`crate::Runtime::remove_volume`].
    RemoveVolume,
    /// [`crate::Sandbox::status`].
    Status,
    /// [`crate::Sandbox::stop`].
    Stop,
    /// [`crate::Sandbox::exec`].
    Exec,
    /// [`crate::Sandbox::serve_ssh`].
    ServeSsh,
}

/// One recorded call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    /// The operation.
    pub op: Op,
    /// The sandbox, volume or image it was about, if any.
    pub target: Option<String>,
    /// For [`Op::Exec`]: the program and its arguments, space-separated.
    pub detail: Option<String>,
}

/// A failure to inject: which error, for which target, how many calls to let through first and
/// how many to fail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fault {
    pub(super) error: ComputeError,
    pub(super) target: Option<String>,
    pub(super) skip: u32,
    pub(super) remaining: Option<u32>,
}

impl Fault {
    /// Fails the next matching call with `error`.
    #[must_use]
    pub fn once(error: ComputeError) -> Self {
        Self {
            error,
            target: None,
            skip: 0,
            remaining: Some(1),
        }
    }

    /// Fails every matching call with `error` until [`super::FakeRuntime::clear_faults`].
    #[must_use]
    pub fn always(error: ComputeError) -> Self {
        Self {
            remaining: None,
            ..Self::once(error)
        }
    }

    /// Lets `n` matching calls succeed first.
    #[must_use]
    pub fn after(mut self, n: u32) -> Self {
        self.skip = n;
        self
    }

    /// Fails `n` matching calls (instead of one).
    #[must_use]
    pub fn times(mut self, n: u32) -> Self {
        self.remaining = Some(n);
        self
    }

    /// Only matches calls about this sandbox, volume or image.
    #[must_use]
    pub fn only_for(mut self, target: impl Into<String>) -> Self {
        self.target = Some(target.into());
        self
    }
}

/// What a test can set about the fake itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeConfig {
    /// Reported by [`crate::Runtime::probe`].
    pub runtime_version: String,
}

impl Default for FakeConfig {
    fn default() -> Self {
        Self {
            runtime_version: "fake".into(),
        }
    }
}
