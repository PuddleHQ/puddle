// SPDX-License-Identifier: AGPL-3.0-or-later
use std::time::Duration;

use super::Sockets;

/// The time `drain` is given before the test calls it hung; the clock is paused, so it passes the
/// moment nothing else can run.
const HUNG: Duration = Duration::from_secs(30);

#[tokio::test(start_paused = true)]
async fn aborting_ends_a_task_that_would_never_end_on_its_own() {
    let sockets = Sockets::default();
    sockets.spawn(std::future::pending());
    assert!(
        tokio::time::timeout(HUNG, sockets.drain()).await.is_err(),
        "control: without an abort the task never ends"
    );

    sockets.spawn(std::future::pending());
    sockets.abort_all();
    assert!(
        tokio::time::timeout(HUNG, sockets.drain()).await.is_ok(),
        "an aborted task is gone, so there is nothing to wait for"
    );
}
