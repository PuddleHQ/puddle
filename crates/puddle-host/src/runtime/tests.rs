// SPDX-License-Identifier: AGPL-3.0-or-later
use super::build_runtime;

#[test]
fn the_host_runtime_runs_a_task_and_a_blocking_call() {
    let runtime = build_runtime().unwrap();
    let answer = runtime.block_on(async { tokio::task::spawn_blocking(|| 6 * 7).await.unwrap() });
    assert_eq!(answer, 42);
}
