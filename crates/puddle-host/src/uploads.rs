// SPDX-License-Identifier: AGPL-3.0-or-later
//! The service the API stores a user's file in a workspace with: the host checks the request and
//! streams the bytes to the guest agent ([`puddle_agent_proto::upload`]).

use std::time::Duration;

use futures_util::future::BoxFuture;
use puddle_agent_proto::upload::{UploadError, UploadRequest};
use puddle_ports::{NoLink, Ports};
use puddle_services::owned::OwnedWorkspace;
use puddle_services::uploads::{UploadService, UploadServiceError, UploadStream, UploadedFile};

/// How long a request waits for the agent's hello when the workspace runs and the agent has not
/// said it yet.
const AGENT_WAIT: Duration = Duration::from_secs(15);

/// [`Ports`]' guest links as the API's upload service.
pub(crate) struct HostUploads {
    ports: Ports,
}

impl HostUploads {
    pub(crate) fn new(ports: Ports) -> Self {
        Self { ports }
    }
}

/// The refusal for what the agent link said, in words for the user.
fn refusal(err: UploadError) -> UploadServiceError {
    match err {
        UploadError::Disconnected => {
            UploadServiceError::NotRunning("the workspace's agent is not connected".into())
        }
        UploadError::SizeMismatch { .. } | UploadError::Source(_) => {
            UploadServiceError::Invalid(err.to_string())
        }
        // The agent's own words come back as they are (the link cleaned them).
        UploadError::Refused(reason) => UploadServiceError::Failed(reason),
        other => UploadServiceError::Failed(other.to_string()),
    }
}

impl UploadService for HostUploads {
    fn upload(
        &self,
        workspace: &OwnedWorkspace,
        folder: String,
        name: String,
        size: u64,
        body: UploadStream,
    ) -> BoxFuture<'_, Result<UploadedFile, UploadServiceError>> {
        let workspace = workspace.id().clone();
        Box::pin(async move {
            // The host checks what it can before the guest is asked, so the user's mistakes are
            // 422s and never depend on a running workspace.
            let request = UploadRequest::new(folder, name, size)
                .checked()
                .map_err(|r| {
                    if size > puddle_agent_proto::upload::MAX_FILE_BYTES {
                        UploadServiceError::TooLarge(r.0)
                    } else {
                        UploadServiceError::Invalid(r.0)
                    }
                })?;
            let link = self
                .ports
                .guest_link_within(&workspace, AGENT_WAIT)
                .await
                .map_err(|no| match no {
                    NoLink::NotRunning => {
                        UploadServiceError::NotRunning("the workspace is not running".into())
                    }
                    NoLink::NotConnected => UploadServiceError::NotRunning(
                        "the workspace has not finished starting; try again in a moment".into(),
                    ),
                })?;
            let path = link.upload(&request, body).await.map_err(refusal)?;
            Ok(UploadedFile { path })
        })
    }
}

#[cfg(test)]
mod tests;
