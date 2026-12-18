// SPDX-License-Identifier: AGPL-3.0-or-later
//! Image pulls for VM tests that survive a registry hiccup.

use std::time::Duration;

use puddle_compute::{ComputeError, ImageConfig, Runtime};
use puddle_types::ImageRef;

/// Pulls `image`, trying again after a failure: a VM test is about the VM, not about the public
/// registry, whose blob requests now and then end in an HTTP/2 stream reset on a hosted runner
/// (run 50195273607, `mcr.microsoft.com`: the client's own retries, about 8 s in all, all hit
/// it). A repeat pull starts from the layers already in the cache.
///
/// # Errors
///
/// The error of the third pull, when all three failed.
#[expect(
    clippy::print_stderr,
    reason = "VM test: a failed pull and the retry go to the log as evidence"
)]
pub async fn pull_with_retry<R: Runtime>(
    rt: &R,
    image: &ImageRef,
) -> Result<ImageConfig, ComputeError> {
    const TRIES: u32 = 3;
    // flake-ok: a bounded retry of a network pull, not a wait for a condition; the last try is returned below
    for attempt in 1..TRIES {
        match rt.pull_image(image).await {
            Ok(config) => return Ok(config),
            Err(err) => {
                eprintln!("pull {image} failed (try {attempt} of {TRIES}), again in 10 s: {err}");
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        }
    }
    rt.pull_image(image).await
}

#[cfg(test)]
mod tests;
