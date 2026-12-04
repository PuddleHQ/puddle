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
        Duration::from_secs(10),
        futures_util::future::join_all(jobs),
    )
    .await
    .expect("three jobs on three threads");
    assert_eq!(results.iter().filter(|r| matches!(r, Ok(true))).count(), 1);
}

#[tokio::test]
async fn jobs_one_after_another_run_on_one_thread() {
    let lane = Lane::with_threads("test-lane", 8);
    let mut seen = std::collections::HashSet::new();
    for _ in 0..20 {
        seen.insert(lane.run(|| std::thread::current().id()).await.unwrap());
    }
    // A parked set of eight threads would have taken turns; each thread costs a malloc arena.
    assert_eq!(seen.len(), 1, "threads used: {seen:?}");
}

#[tokio::test]
async fn a_lane_never_runs_more_jobs_at_once_than_its_size() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let lane = Lane::with_threads("test-lane", 2);
    let running = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let jobs = (0..8).map(|_| {
        let (running, peak) = (Arc::clone(&running), Arc::clone(&peak));
        lane.run(move || {
            let now = running.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(now, Ordering::SeqCst);
            // Simulated latency: each job holds its thread long enough for the others to queue.
            std::thread::sleep(Duration::from_millis(20));
            running.fetch_sub(1, Ordering::SeqCst);
        })
    });
    let results = futures_util::future::join_all(jobs).await;
    assert!(results.iter().all(Result::is_ok));
    assert_eq!(peak.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn an_idle_lane_ends_its_threads_and_starts_one_for_the_next_job() {
    let lane = Lane::with_idle("test-lane", 3, Duration::from_millis(20));
    let first = lane.run(|| std::thread::current().id()).await.unwrap();
    puddle_test_kit::eventually(
        "the idle lane thread ended",
        Duration::from_secs(10),
        || lane.shared.lock().live == 0,
    )
    .await;
    let second = lane.run(|| std::thread::current().id()).await.unwrap();
    assert_ne!(first, second);
}

#[tokio::test]
async fn dropping_a_lane_ends_its_waiting_threads() {
    let lane = Lane::with_threads("test-lane", 2);
    lane.run(|| ()).await.unwrap();
    let shared = Arc::clone(&lane.shared);
    drop(lane);
    // The idle time is 10 s; this ends long before it unless the drop woke the thread.
    puddle_test_kit::eventually(
        "the dropped lane's thread ended",
        Duration::from_secs(5),
        || shared.lock().live == 0,
    )
    .await;
}

fn refuse_thread(_: String, _: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    Err(std::io::Error::other("no threads"))
}

#[test]
fn a_lane_that_cannot_start_a_thread_runs_the_job_on_the_caller() {
    let lane = Lane::with_spawn("test-lane", 2, IDLE, refuse_thread);
    let ran_on = Arc::new(Mutex::new(None));
    let slot = Arc::clone(&ran_on);
    lane.detach(move || *slot.lock().unwrap() = Some(std::thread::current().id()));
    assert_eq!(*ran_on.lock().unwrap(), Some(std::thread::current().id()));
    let state = lane.shared.lock();
    assert_eq!((state.live, state.free), (0, 0));
}

#[test]
fn a_failed_thread_start_leaves_queued_jobs_to_the_threads_that_run() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::channel;
    // The first start works, every later one fails.
    static STARTED: AtomicBool = AtomicBool::new(false);
    fn first_only(name: String, body: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
        if STARTED.swap(true, Ordering::SeqCst) {
            return refuse_thread(name, body);
        }
        spawn_thread(name, body)
    }
    let lane = Lane::with_spawn("test-lane", 2, IDLE, first_only);
    let (release, release_rx) = channel::<()>();
    let (busy, is_busy) = channel::<()>();
    lane.detach(move || {
        busy.send(()).unwrap();
        release_rx.recv().unwrap();
    });
    is_busy.recv().unwrap();
    let (done, finished) = channel();
    let caller = std::thread::current().id();
    // The second thread does not start, but the first is alive: the job waits for it.
    let ran = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&ran);
    lane.detach(move || {
        flag.store(true, Ordering::SeqCst);
        done.send(std::thread::current().id()).unwrap();
    });
    assert!(!ran.load(Ordering::SeqCst), "the job ran on the caller");
    {
        let state = lane.shared.lock();
        assert_eq!((state.live, state.free), (1, 0));
    }
    release.send(()).unwrap();
    let ran_on = finished.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_ne!(ran_on, caller);
}
