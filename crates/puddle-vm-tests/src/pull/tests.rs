// SPDX-License-Identifier: AGPL-3.0-or-later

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

#[tokio::test(start_paused = true)]
async fn a_pull_that_fails_once_is_returned_from_the_second_try() {
    let rt = FakeRuntime::new();
    let image = debian();
    rt.inject(Op::PullImage, Fault::once(reset(&image)));
    pull_with_retry(&rt, &image).await.unwrap();
    let pulls = rt
        .calls()
        .iter()
        .filter(|call| call.op == Op::PullImage)
        .count();
    assert_eq!(pulls, 2);
}
