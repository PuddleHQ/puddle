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
mod tests {
    use puddle_compute::fake::{FakeRuntime, Fault, Op};

    use super::*;

    fn reset(image: &ImageRef) -> ComputeError {
        ComputeError::ImagePull {
            image: image.to_string(),
            reason: "stream reset".into(),
        }
    }

    fn debian() -> ImageRef {
        ImageRef::new(FakeRuntime::DEBIAN).unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn a_pull_that_failed_twice_is_returned_from_the_third_try() {
        let rt = FakeRuntime::new();
        let image = debian();
        rt.inject(Op::PullImage, Fault::once(reset(&image)).times(2));
        pull_with_retry(&rt, &image).await.unwrap();
        let pulls = rt
            .calls()
            .iter()
            .filter(|call| call.op == Op::PullImage)
            .count();
        assert_eq!(pulls, 3);
    }

    #[tokio::test(start_paused = true)]
    async fn a_pull_that_fails_three_times_is_an_error() {
        let rt = FakeRuntime::new();
        let image = debian();
        rt.inject(Op::PullImage, Fault::always(reset(&image)));
        let err = pull_with_retry(&rt, &image).await.unwrap_err();
        assert!(matches!(err, ComputeError::ImagePull { .. }), "{err}");
    }
}
