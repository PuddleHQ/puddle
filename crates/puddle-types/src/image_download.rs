// SPDX-License-Identifier: AGPL-3.0-or-later
//! The download of the default workspace image that a person starts ahead of the first create.

use serde::{Deserialize, Serialize};

/// Where the image download stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub enum ImageDownloadState {
    /// Nothing runs and nothing was fetched since Puddle started (or the last one was cancelled).
    Idle,
    /// The image is downloading; `bytes_done` and `bytes_total` count it.
    Downloading,
    /// The download is done and the image is being turned into the disk workspaces boot from.
    Unpacking,
    /// The image is local: a create does not wait for it.
    Ready,
    /// The download ended with an error (`reason`); a new start continues where it stopped.
    Failed,
}

/// The image download as `GET /api/image-download` and the `image_download_changed` event give it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ImageDownload {
    /// Where it stands.
    pub state: ImageDownloadState,
    /// Bytes done so far while `state` is `downloading` or `unpacking`; `null` otherwise.
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(required = true))]
    pub bytes_done: Option<u64>,
    /// Bytes in all, when known (it is not before the registry has answered); `null` otherwise.
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(required = true))]
    pub bytes_total: Option<u64>,
    /// Why it failed, when `state` is `failed`; `null` otherwise. It can quote tool output:
    /// escape it when rendering.
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(required = true))]
    pub reason: Option<String>,
}

impl ImageDownload {
    /// A state that carries no counts and no reason.
    #[must_use]
    pub const fn plain(state: ImageDownloadState) -> Self {
        Self {
            state,
            bytes_done: None,
            bytes_total: None,
            reason: None,
        }
    }

    /// Whether the transfer is running (a create then joins it).
    ///
    /// ```
    /// use puddle_types::{ImageDownload, ImageDownloadState};
    /// assert!(ImageDownload::plain(ImageDownloadState::Unpacking).is_running());
    /// assert!(!ImageDownload::plain(ImageDownloadState::Ready).is_running());
    /// ```
    #[must_use]
    pub const fn is_running(&self) -> bool {
        matches!(
            self.state,
            ImageDownloadState::Downloading | ImageDownloadState::Unpacking
        )
    }
}

#[cfg(test)]
mod tests;
