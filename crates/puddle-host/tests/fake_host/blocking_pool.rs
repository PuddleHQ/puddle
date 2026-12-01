// SPDX-License-Identifier: AGPL-3.0-or-later
//! The API answers its liveness probe while every thread of the runtime's blocking pool is busy.

use super::*;

use std::sync::atomic::{AtomicU32, Ordering};

const POOL: u32 = 4;
const BAR: Duration = Duration::from_secs(2);

#[test]
fn the_health_probe_answers_while_the_blocking_pool_is_full() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(POOL as usize)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let rig = Rig::named_ids();
        let host = rig.start().await;
        let api = api(&host);
        assert_eq!(api.get("/api/health").await.status, 200);

        // Holds every pool thread until `release` is dropped, as a flood of slow callers would.
        let (release, held) = std::sync::mpsc::channel::<()>();
        let held = Arc::new(std::sync::Mutex::new(held));
        let started = Arc::new(AtomicU32::new(0));
        for _ in 0..POOL {
            let (held, started) = (Arc::clone(&held), Arc::clone(&started));
            drop(tokio::task::spawn_blocking(move || {
                started.fetch_add(1, Ordering::SeqCst);
                let _ = held.lock().unwrap().recv();
            }));
        }
        eventually("the pool holders start", Duration::from_secs(5), || {
            started.load(Ordering::SeqCst) >= POOL
        })
        .await;

        let began = std::time::Instant::now();
        let reply = tokio::time::timeout(BAR, api.get("/api/health")).await;
        drop(release);
        let reply = reply.unwrap_or_else(|_| panic!("no answer within {BAR:?} of a full pool"));
        assert_eq!(reply.status, 200, "{}", reply.body);
        assert!(began.elapsed() < BAR, "answered after {:?}", began.elapsed());
        host.shutdown().await;
    });
}
