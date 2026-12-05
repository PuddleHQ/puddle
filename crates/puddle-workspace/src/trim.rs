// SPDX-License-Identifier: AGPL-3.0-or-later
//! `fstrim` on a workspace volume (ADR 0006 point 7): msb mounts volumes without `discard`, so
//! space freed in the guest only returns to the host image when Puddle trims.

use std::time::Duration;

use puddle_compute::{ExecRequest, Sandbox};
use puddle_types::WorkspaceId;

use crate::{Layout, WorkspaceError};

/// How long one `fstrim` may take (a trim of a large, fragmented volume is slow).
pub const TRIM_TIMEOUT: Duration = Duration::from_secs(300);

/// How long the trim before a stop may take, all of it, for the caller to enforce (this crate
/// has no timer). A guest that does not answer (a frozen runner) holds the trim exec until
/// [`TRIM_TIMEOUT`] plus the adapter's slack, over five minutes, and the stop (graceful 30 s,
/// then a kill) only starts after it. The stop gives up on the trim at this bound and goes on:
/// the disk file stays larger until a later stop or Reclaim space trims it.
pub const STOP_TRIM_TIMEOUT: Duration = Duration::from_secs(20);

/// How much of a command's stderr goes into an error.
pub(crate) const STDERR_TAIL: usize = 512;

/// What a trim did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrimReport {
    /// The workspace.
    pub workspace: WorkspaceId,
    /// Bytes `fstrim -v` reported as trimmed, if its output said.
    pub trimmed_bytes: Option<u64>,
}

/// The trim command: `fstrim -v <mount>` as root.
pub(crate) fn request(layout: &Layout) -> ExecRequest {
    ExecRequest::new("fstrim", ["-v", layout.mount().as_str()])
        .as_user("root")
        .with_timeout(TRIM_TIMEOUT)
}

/// Runs `fstrim` on workspace `id`'s mount point in `sandbox`.
pub(crate) async fn run<S: Sandbox>(
    sandbox: &S,
    id: &WorkspaceId,
) -> Result<TrimReport, WorkspaceError> {
    let layout = Layout::new()?;
    let out = sandbox
        .exec(request(&layout))
        .await
        .map_err(|e| WorkspaceError::runtime("trim", id, e))?;
    if !out.status.success() {
        let reason = match out.status.code {
            127 => "fstrim is not installed in the image".to_owned(),
            code => format!("fstrim exited {code}: {}", tail(&out.stderr_text())),
        };
        return Err(WorkspaceError::Trim {
            workspace: id.to_string(),
            reason,
        });
    }
    Ok(TrimReport {
        workspace: id.clone(),
        trimmed_bytes: trimmed_bytes(&out.stdout_text()),
    })
}

/// The byte count from `fstrim -v`: util-linux prints `/m: 1 GiB (1073741824 bytes) trimmed`,
/// busybox `/m: 1073741824 bytes trimmed`.
fn trimmed_bytes(stdout: &str) -> Option<u64> {
    let line = stdout.lines().find(|l| l.ends_with("trimmed"))?;
    let before = line.rsplit_once(" bytes")?.0;
    let digits = before.rsplit([' ', '(']).next()?;
    digits.parse().ok()
}

/// The last [`STDERR_TAIL`] characters of guest output, cleaned by [`crate::guest_text::clean`].
pub(crate) fn tail(text: &str) -> String {
    let text = text.trim();
    let start = text
        .char_indices()
        .rev()
        .nth(STDERR_TAIL - 1)
        .map_or(0, |(i, _)| i);
    crate::guest_text::clean(text.get(start..).unwrap_or(text), STDERR_TAIL)
}

#[cfg(test)]
mod tests;
