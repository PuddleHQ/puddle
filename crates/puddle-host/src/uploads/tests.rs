// SPDX-License-Identifier: AGPL-3.0-or-later
use std::sync::Arc;

use futures_util::StreamExt;
use puddle_netpolicy::PuddleEndpoints;
use puddle_ports::MemoryPins;
use puddle_store::UserId;
use puddle_types::{NullSink, WorkspaceId};

use super::*;

fn uploads() -> (HostUploads, Ports) {
    let ports = Ports::new(
        PuddleEndpoints::new(),
        Arc::new(MemoryPins::default()),
        Arc::new(NullSink),
    );
    (HostUploads::new(ports.clone()), ports)
}

fn workspace() -> OwnedWorkspace {
    OwnedWorkspace::for_test(UserId::OWNER, &WorkspaceId::new("shop").unwrap())
}

fn body() -> UploadStream {
    futures_util::stream::iter([Ok(b"hello".to_vec())]).boxed()
}

async fn upload(
    service: &HostUploads,
    folder: &str,
    name: &str,
    size: u64,
) -> Result<UploadedFile, UploadServiceError> {
    service
        .upload(&workspace(), folder.into(), name.into(), size, body())
        .await
}

#[test]
fn each_failure_of_the_agent_link_is_said_in_the_users_words() {
    assert!(matches!(
        refusal(UploadError::Disconnected),
        UploadServiceError::NotRunning(m) if m.contains("not connected")
    ));
    assert!(matches!(
        refusal(UploadError::SizeMismatch { announced: 5, got: 3 }),
        UploadServiceError::Invalid(m) if m.contains("3 bytes where 5")
    ));
    assert!(matches!(
        refusal(UploadError::Source("broken pipe".into())),
        UploadServiceError::Invalid(m) if m.contains("broken pipe")
    ));
    assert!(matches!(
        refusal(UploadError::Refused("no room left".into())),
        UploadServiceError::Failed(m) if m == "no room left"
    ));
    assert!(matches!(
        refusal(UploadError::Io("reset".into())),
        UploadServiceError::Failed(m) if m.contains("reset")
    ));
    assert!(matches!(
        refusal(UploadError::Timeout(Duration::from_secs(3))),
        UploadServiceError::Failed(m) if m.contains("did not answer")
    ));
}

#[tokio::test]
async fn a_name_or_size_the_host_refuses_is_a_422_before_any_guest_is_asked() {
    let (service, _) = uploads();
    let bad_name = upload(&service, "", "../x", 5).await;
    assert!(matches!(bad_name, Err(UploadServiceError::Invalid(_))));
    let too_big = upload(
        &service,
        "",
        "big.bin",
        puddle_agent_proto::upload::MAX_FILE_BYTES + 1,
    )
    .await;
    assert!(matches!(too_big, Err(UploadServiceError::TooLarge(_))));
}

#[tokio::test]
async fn a_workspace_that_does_not_run_is_refused_as_not_running() {
    let (service, _) = uploads();
    let refused = upload(&service, "/home/work", "a.txt", 5).await;
    assert!(matches!(
        refused,
        Err(UploadServiceError::NotRunning(m)) if m == "the workspace is not running"
    ));
}

#[tokio::test(start_paused = true)]
async fn a_running_workspace_whose_agent_has_not_spoken_is_told_to_try_again() {
    let (service, ports) = uploads();
    ports.started(&WorkspaceId::new("shop").unwrap()).await;
    let refused = upload(&service, "/home/work", "a.txt", 5).await;
    assert!(matches!(
        refused,
        Err(UploadServiceError::NotRunning(m)) if m.contains("try again")
    ));
}
