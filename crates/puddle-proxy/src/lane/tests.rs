// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

#[tokio::test]
async fn a_job_runs_off_the_calling_thread_and_returns() {
    let lane = Lane::new();
    let caller = std::thread::current().id();
    let ran_on = lane.run(|| std::thread::current().id()).await.unwrap();
    assert_ne!(ran_on, caller);
}

#[tokio::test]
async fn a_panicking_job_is_reported_and_the_lane_keeps_working() {
    let lane = Lane::new();
    assert!(lane.run(|| panic!("boom")).await.is_err());
    assert_eq!(lane.run(|| 7).await.unwrap(), 7);
}

#[tokio::test]
async fn a_lane_runs_as_many_jobs_at_once_as_it_has_threads() {
    let lane = Lane::with_threads("test-lane", 3);
    let meet = Arc::new(std::sync::Barrier::new(3));
    let jobs = (0..3).map(|_| {
        let meet = Arc::clone(&meet);
        lane.run(move || meet.wait().is_leader())
    });
    // Each job waits for the other two, so this finishes only if all three run together.
    let results = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        futures_util::future::join_all(jobs),
    )
    .await
    .expect("three jobs on three threads");
    assert_eq!(results.iter().filter(|r| matches!(r, Ok(true))).count(), 1);
}
