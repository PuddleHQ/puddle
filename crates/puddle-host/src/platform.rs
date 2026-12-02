// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the host asks of the machine before the runtime opens, behind a trait so the start-up
//! order can be tested without touching the process environment or the runtime folder.

use puddle_certs::{CorporateRoots, read_host_stores};
use puddle_runtime::{
    BundledRuntime, DevOverride, DigestStatus, RuntimeLayout, RuntimeVersion, VersionStatus,
};

use crate::HostError;

/// The machine-level steps of [`crate::prepare`], in the order it calls them.
pub trait Platform: Send + Sync {
    /// Checks the bundled runtime: files present, exactly the version this build expects.
    ///
    /// # Errors
    ///
    /// [`HostError::Runtime`].
    fn check_runtime(
        &self,
        layout: &RuntimeLayout,
        expected: &RuntimeVersion,
    ) -> Result<(), HostError>;

    /// The host's corporate root certificates (admin- and user-added, minus distrusted).
    ///
    /// # Errors
    ///
    /// [`HostError::Roots`] when a store that must be read cannot be.
    fn corporate_roots(&self) -> Result<CorporateRoots, HostError>;
}

/// The real machine.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemPlatform {
    dev: DevOverrideChoice,
}

#[derive(Debug, Clone, Copy, Default)]
enum DevOverrideChoice {
    #[default]
    None,
    FromEnv,
}

impl SystemPlatform {
    /// The real machine; a runtime of another version is always refused.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The real machine, honouring `PUDDLE_DEV_ANY_RUNTIME` in builds that have the
    /// `dev-override` feature of `puddle-runtime`.
    #[must_use]
    pub fn with_dev_override_from_env(mut self) -> Self {
        self.dev = DevOverrideChoice::FromEnv;
        self
    }

    fn dev_override(self) -> DevOverride {
        match self.dev {
            DevOverrideChoice::None => DevOverride::none(),
            DevOverrideChoice::FromEnv => DevOverride::from_env(),
        }
    }
}

impl Platform for SystemPlatform {
    fn check_runtime(
        &self,
        layout: &RuntimeLayout,
        expected: &RuntimeVersion,
    ) -> Result<(), HostError> {
        let runtime = BundledRuntime::open(layout.clone(), expected, self.dev_override())?;
        log_runtime_checks(runtime.status(), runtime.digest_status());
        Ok(())
    }

    fn corporate_roots(&self) -> Result<CorporateRoots, HostError> {
        let snapshot = read_host_stores().map_err(HostError::Roots)?;
        Ok(CorporateRoots::select(
            &snapshot,
            std::time::SystemTime::now(),
        ))
    }
}

/// Logs a runtime that opened only because of the dev override, or with no hashes to check: both
/// are the cases where the runtime in use is not the one this build pins.
fn log_runtime_checks(version: &VersionStatus, digests: &DigestStatus) {
    if let VersionStatus::Overridden { found } = version {
        tracing::warn!(
            found = found.as_deref().unwrap_or("none"),
            "the bundled runtime is not the version this build expects; the dev override accepted it"
        );
    }
    match digests {
        DigestStatus::Verified => {}
        DigestStatus::Unpinned => {
            tracing::warn!(
                "no runtime hashes are pinned for this target; the runtime files were not checked"
            );
        }
        DigestStatus::Overridden { files } => {
            tracing::warn!(
                files = ?files,
                "runtime files differ from their pinned hashes; the dev override accepted them"
            );
        }
    }
}

#[cfg(all(test, not(windows)))]
mod tests;
