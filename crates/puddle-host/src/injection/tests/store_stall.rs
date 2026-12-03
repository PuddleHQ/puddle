// SPDX-License-Identifier: AGPL-3.0-or-later
//! A slow store (a backup, a long write) holds up the one call that waits for it, never the async
//! threads: another task on a one-worker runtime still runs while the store is held.
use super::*;

use std::sync::atomic::{AtomicBool, Ordering};

const HELD_FOR: Duration = Duration::from_millis(300);

/// Holds the store's connection for `HELD_FOR`, runs `during` meanwhile and says whether a second
/// task on this one-worker runtime got to run before the store was let go.
async fn other_task_ran_while_store_is_held<F: Future>(store: &Arc<Store>, during: F) -> bool {
    let let_go = Arc::new(AtomicBool::new(false));
    let hold = puddle_store::testing::hold_connection(store);
    let flag = Arc::clone(&let_go);
    let release = std::thread::spawn(move || {
        // Simulated slow store: a backup or a long write that holds the connection for `HELD_FOR`.
        std::thread::sleep(HELD_FOR);
        flag.store(true, Ordering::SeqCst);
        drop(hold);
    });
    let other = async { !let_go.load(Ordering::SeqCst) };
    let (_, ran_while_held) = tokio::join!(during, other);
    release.join().unwrap();
    ran_while_held
}

#[tokio::test]
async fn a_resync_waiting_on_a_held_store_leaves_the_async_threads_free() {
    let store = store();
    let (injection, _) = injection(&store);
    let ws = workspace("alpha");
    injection.begin(&ws, false).await.unwrap();
    let free = other_task_ran_while_store_is_held(&store, async {
        injection.resync(&ws).await.unwrap();
    })
    .await;
    assert!(
        free,
        "the resync blocked the async thread until the store was let go"
    );
}

#[tokio::test]
async fn an_end_waiting_on_a_held_store_leaves_the_async_threads_free() {
    let store = store();
    let (injection, _) = injection(&store);
    let ws = workspace("alpha");
    injection.begin(&ws, false).await.unwrap();
    let free = other_task_ran_while_store_is_held(&store, async {
        injection.end(&ws).await;
    })
    .await;
    assert!(
        free,
        "the end blocked the async thread until the store was let go"
    );
}

#[tokio::test]
async fn reading_the_git_settings_from_a_held_store_leaves_the_async_threads_free() {
    let store = store();
    let (injection, _) = injection(&store);
    let ws = workspace("alpha");
    let free = other_task_ran_while_store_is_held(&store, async {
        injection.git(&ws).await.unwrap();
    })
    .await;
    assert!(
        free,
        "the Git read blocked the async thread until the store was let go"
    );
}
