// SPDX-License-Identifier: AGPL-3.0-or-later
//! [`MsbSandbox`]: one sandbox handle, bound to one boot.
//!
//! The handle itself is in [`live`]: every method of it needs a booted VM behind an SDK handle, so
//! only the VM tests run it. What it decides without a VM (the exec deadline, when a failed stop
//! means kill, how a spawn failure reads) is here, and unit tested.

use std::time::Duration;

use microsandbox::MicrosandboxError;
use puddle_compute::ExecOutput;

mod live;

pub use live::MsbSandbox;

/// How long [`puddle_compute::Sandbox::stop`] waits for a graceful shutdown before killing the VM.
pub(crate) const STOP_TIMEOUT: Duration = Duration::from_secs(30);

/// Slack on top of an exec's own timeout before the adapter gives up waiting for the SDK.
const EXEC_GRACE: Duration = Duration::from_secs(30);

/// How long an exec may take before the adapter gives up on the SDK's own timeout. `timeout` is a
/// public field of the request, so the sum saturates instead of panicking.
fn exec_deadline(timeout: Duration) -> Duration {
    timeout.saturating_add(EXEC_GRACE)
}

/// Whether a failed graceful stop means the VM did not answer, so killing it is the way to
/// finish the stop: the shutdown took longer than the timeout, or the request never reached the
/// guest (a VM that is hung or frozen does not complete the handshake with msb's relay).
fn stop_went_unanswered(error: &MicrosandboxError) -> bool {
    use microsandbox::agent::AgentClientError;
    matches!(
        error,
        MicrosandboxError::StopTimeout { .. }
            | MicrosandboxError::SandboxStopTimedOut { .. }
            | MicrosandboxError::AgentClient(
                AgentClientError::Handshake(_) | AgentClientError::Connect { .. }
            )
    )
}

/// An exec that couldn't start, as the shell would report it: 127 for a missing program, 126 for
/// one that can't run. Anything else stays an error.
fn spawn_failure(failure: &microsandbox::protocol::exec::ExecFailed) -> Option<ExecOutput> {
    use microsandbox::protocol::exec::ExecFailureKind;
    let code = match failure.kind {
        ExecFailureKind::NotFound => 127,
        ExecFailureKind::PermissionDenied | ExecFailureKind::NotExecutable => 126,
        _ => return None,
    };
    Some(ExecOutput::new(
        code,
        Vec::new(),
        format!("{}\n", failure.message).into_bytes(),
    ))
}

#[cfg(test)]
mod tests;
