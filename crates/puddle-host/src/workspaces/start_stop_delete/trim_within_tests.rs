// SPDX-License-Identifier: AGPL-3.0-or-later
use std::time::Duration;

use puddle_types::WorkspaceId;
use puddle_workspace::{TrimReport, WorkspaceError};

use super::trim_within;

fn id() -> WorkspaceId {
    WorkspaceId::new("acme").unwrap()
}

#[tokio::test(start_paused = true)]
async fn a_guest_that_never_answers_the_trim_gives_the_trim_error_naming_the_wait() {
    let started = tokio::time::Instant::now();
    let never = std::future::pending::<Result<TrimReport, WorkspaceError>>();

    let result = trim_within(Duration::from_secs(20), &id(), never).await;

    match result {
        Err(WorkspaceError::Trim { workspace, reason }) => {
            assert_eq!(workspace, "acme");
            assert_eq!(reason, "the guest did not answer within 20 s");
        }
        other => panic!("expected the trim error, got {other:?}"),
    }
    assert_eq!(started.elapsed(), Duration::from_secs(20));
}

#[tokio::test(start_paused = true)]
async fn a_trim_that_answers_in_time_is_returned_as_it_is() {
    let report = TrimReport {
        workspace: id(),
        trimmed_bytes: Some(4096),
    };
    let answer = async {
        tokio::time::sleep(Duration::from_secs(19)).await;
        Ok(report.clone())
    };

    let result = trim_within(Duration::from_secs(20), &id(), answer).await;

    assert_eq!(result.unwrap(), report);
}
