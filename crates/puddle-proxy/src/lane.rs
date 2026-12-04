// SPDX-License-Identifier: AGPL-3.0-or-later
//! The proxy's own threads for calls that may block (store calls, DNS lookups, agent signing).
//!
//! The app's runtime has one blocking pool that every crate draws from (vault, backups, restore,
//! API calls). A decision that waited in that queue would stall a guest's connection behind work
//! that has nothing to do with it, and a flood of decisions would take the threads the API needs.
//! A [`Lane`] has threads of its own instead: its calls queue only behind each other, and the
//! ambient pool's size is nobody's concern here.
//!
//! A lane starts a thread when a job finds none free, up to its size, and a thread ends after
//! [`IDLE`] without a job. Parked threads are not free: glibc gives each thread that allocates a
//! malloc arena of its own, up to eight per core, and keeps it attached while the thread lives.
//! With every lane's threads parked for good (52 of them), each new blocking-pool thread of the
//! idle server was handed the next arena in turn, and its resident memory rose all night.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::oneshot;

/// A queued call: it runs, then hands back what tells its caller, which the thread runs only once
/// it counts itself free. A caller told first would queue its next job before that and start a
/// second thread for it.
type Job = Box<dyn FnOnce() -> Reply + Send>;

type Reply = Box<dyn FnOnce() + Send>;

type Spawn = fn(String, Box<dyn FnOnce() + Send>) -> std::io::Result<()>;

fn spawn_thread(name: String, body: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    std::thread::Builder::new().name(name).spawn(body).map(drop)
}

/// How many threads a lane runs. The store serializes its writes on one connection, so more
/// threads only let reads and rule lookups pass a waiting write.
const THREADS: usize = 4;

/// How long a lane thread waits for a job before it ends; the same as tokio's blocking pool.
const IDLE: Duration = Duration::from_secs(10);

/// Up to a fixed number of threads that run closures, for calls that may block.
pub(crate) struct Lane {
    shared: Arc<Shared>,
}

struct Shared {
    name: String,
    threads: usize,
    idle: Duration,
    /// Starts a lane thread; tests swap in one that fails.
    spawn: Spawn,
    state: Mutex<State>,
    work: Condvar,
}

#[derive(Default)]
struct State {
    queue: VecDeque<Job>,
    /// Threads alive, busy or free.
    live: usize,
    /// Threads not running a job: waiting for one, or about to look at the queue.
    free: usize,
    /// Threads started so far, for their names.
    started: usize,
    /// The lane was dropped: threads end once the queue is empty.
    closed: bool,
}

/// The job panicked, so its result is lost.
#[derive(Debug)]
pub(crate) struct Panicked;

impl Lane {
    /// A lane for store calls, with the default number of threads.
    pub(crate) fn new() -> Self {
        Self::with_threads("proxy-store", THREADS)
    }

    /// A lane of up to `threads` threads named `<name>-<n>`.
    pub(crate) fn with_threads(name: &str, threads: usize) -> Self {
        Self::with_idle(name, threads, IDLE)
    }

    fn with_idle(name: &str, threads: usize, idle: Duration) -> Self {
        Self::with_spawn(name, threads, idle, spawn_thread)
    }

    fn with_spawn(name: &str, threads: usize, idle: Duration, spawn: Spawn) -> Self {
        Self {
            shared: Arc::new(Shared {
                name: name.to_owned(),
                threads: threads.max(1),
                idle,
                spawn,
                state: Mutex::new(State::default()),
                work: Condvar::new(),
            }),
        }
    }

    /// Runs `job` on a lane thread and returns its result.
    pub(crate) async fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, Panicked> {
        let (answer, answered) = oneshot::channel();
        self.queue(Box::new(move || {
            let result = job();
            Box::new(move || drop(answer.send(result)))
        }));
        answered.await.map_err(|_| Panicked)
    }

    /// Queues `job` and returns at once. If no lane thread is left to take it, it runs here.
    pub(crate) fn detach(&self, job: impl FnOnce() + Send + 'static) {
        self.queue(Box::new(move || {
            job();
            Box::new(|| {})
        }));
    }

    fn queue(&self, job: Job) {
        let shared = &self.shared;
        let mut state = shared.lock();
        state.queue.push_back(job);
        if state.queue.len() <= state.free {
            shared.work.notify_one();
            return;
        }
        if state.live >= shared.threads {
            // Every thread is busy; one takes the job when it is done.
            return;
        }
        state.live += 1;
        state.free += 1;
        state.started += 1;
        let name = format!("{}-{}", shared.name, state.started - 1);
        drop(state);
        let worker = Arc::clone(shared);
        if let Err(err) = (shared.spawn)(name, Box::new(move || work(&worker))) {
            tracing::warn!(%err, lane = %shared.name, "a thread of the proxy did not start");
            let mut state = shared.lock();
            state.live -= 1;
            state.free -= 1;
            if state.live == 0 {
                let orphans = std::mem::take(&mut state.queue);
                drop(state);
                orphans
                    .into_iter()
                    .filter_map(run_one)
                    .for_each(|reply| reply());
            }
        }
    }
}

impl Drop for Lane {
    fn drop(&mut self) {
        self.shared.lock().closed = true;
        self.shared.work.notify_all();
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Runs `job` and returns its reply, or `None` when it panicked: a panicking job drops its answer
/// sender, which its caller reads as `Panicked`.
fn run_one(job: Job) -> Option<Reply> {
    catch_unwind(AssertUnwindSafe(job)).ok()
}

fn work(shared: &Shared) {
    let mut state = shared.lock();
    loop {
        if let Some(job) = state.queue.pop_front() {
            state.free -= 1;
            drop(state);
            let reply = run_one(job);
            shared.lock().free += 1;
            if let Some(reply) = reply {
                reply();
            }
            state = shared.lock();
            continue;
        }
        if state.closed {
            break;
        }
        let (guard, waited) = shared
            .work
            .wait_timeout_while(state, shared.idle, |s| s.queue.is_empty() && !s.closed)
            .unwrap_or_else(PoisonError::into_inner);
        state = guard;
        if waited.timed_out() {
            break;
        }
    }
    state.free -= 1;
    state.live -= 1;
}

#[cfg(test)]
mod tests;
