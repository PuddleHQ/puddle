// SPDX-License-Identifier: AGPL-3.0-or-later
use std::time::Duration;

use super::*;

async fn blocked<T>(future: impl Future<Output = T>) -> bool {
    tokio::time::timeout(Duration::from_millis(100), future)
        .await
        .is_err()
}

#[tokio::test]
async fn a_key_is_held_until_its_guard_drops_and_other_keys_are_free() {
    let locks = KeyedLocks::default();
    let held = locks.lock([sandbox_key("a")]).await;
    assert!(blocked(locks.lock([sandbox_key("a")])).await);
    drop(locks.lock([sandbox_key("b"), volume_key("a")]).await);
    drop(held);
    drop(locks.lock([sandbox_key("a")]).await);
}

#[tokio::test]
async fn calls_with_overlapping_keys_in_opposite_order_do_not_deadlock() {
    let locks = Arc::new(KeyedLocks::default());
    // Every task queues behind this one, so they all contend once it is released.
    let gate = locks
        .lock([sandbox_key("s"), volume_key("x"), volume_key("y")])
        .await;
    let tasks: Vec<_> = (0..50)
        .map(|i| {
            let locks = Arc::clone(&locks);
            tokio::spawn(async move {
                let keys = if i % 2 == 0 {
                    [volume_key("x"), volume_key("y"), sandbox_key("s")]
                } else {
                    [sandbox_key("s"), volume_key("y"), volume_key("x")]
                };
                drop(locks.lock(keys).await);
            })
        })
        .collect();
    drop(gate);
    let all = async {
        for t in tasks {
            t.await.unwrap();
        }
    };
    assert!(!blocked(all).await);
}

#[tokio::test]
async fn a_key_nobody_holds_is_forgotten() {
    let locks = KeyedLocks::default();
    drop(locks.lock([sandbox_key("a"), volume_key("v")]).await);
    drop(locks.lock([sandbox_key("b")]).await);
    assert_eq!(locks.len(), 1);
}
