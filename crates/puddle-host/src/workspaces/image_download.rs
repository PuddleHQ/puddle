// SPDX-License-Identifier: AGPL-3.0-or-later
//! The default image's download a person starts ahead of the first create, and a create that
//! joins it.

use puddle_compute::{PullPhase, PullProgress, Runtime};
use puddle_services::workspaces::DEFAULT_IMAGE;
use puddle_types::{
    Event, EventSink, ImageDownload, ImageDownloadState, ImageRef, WorkspaceId, WorkspaceStep,
};
use tokio::sync::oneshot;

use super::HostWorkspaces;
use super::images::PullThrottle;

/// What a running download needs to end: the way to tell its task to stop.
pub(super) type Stop = oneshot::Sender<()>;

impl<R: Runtime + Clone> HostWorkspaces<R> {
    pub(crate) fn current_image_download(&self) -> ImageDownload {
        self.inner.image_download.borrow().clone()
    }

    /// Makes `next` the state and tells every client.
    fn set_image_download(&self, next: ImageDownload) {
        self.inner.image_download.send_replace(next.clone());
        self.inner
            .events
            .emit(Event::ImageDownloadChanged { download: next });
    }

    /// Starts the download on a task the service owns, unless one runs or the image is local.
    pub(crate) fn start_default_image_download(&self) -> ImageDownload {
        let (stop, stopped) = oneshot::channel();
        let started = self.inner.image_download.send_if_modified(|d| {
            let start = !d.is_running() && d.state != ImageDownloadState::Ready;
            if start {
                *d = ImageDownload {
                    bytes_done: Some(0),
                    ..ImageDownload::plain(ImageDownloadState::Downloading)
                };
            }
            start
        });
        if !started {
            return self.current_image_download();
        }
        *self
            .inner
            .image_download_stop
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(stop);
        let begun = self.current_image_download();
        self.inner.events.emit(Event::ImageDownloadChanged {
            download: begun.clone(),
        });
        let this = self.clone();
        self.spawn(async move {
            let ended = this.download_default_image(stopped).await;
            this.set_image_download(ended);
        });
        begun
    }

    /// Stops a running download; what was fetched stays for the next start.
    pub(crate) fn cancel_default_image_download(&self) -> ImageDownload {
        let stop = self
            .inner
            .image_download_stop
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(stop) = stop {
            // The task may have just ended; then there is nothing to stop.
            let _ended = stop.send(());
        }
        self.current_image_download()
    }

    /// The download itself: where it stands when it ends.
    async fn download_default_image(&self, stopped: oneshot::Receiver<()>) -> ImageDownload {
        let image = match ImageRef::new(DEFAULT_IMAGE) {
            Ok(image) => image,
            Err(e) => return failed(&e.to_string()),
        };
        let throttle = PullThrottle::default();
        let report = |pull: PullProgress| {
            if throttle.lets_through(pull) {
                self.set_image_download(counted(pull));
            }
        };
        let pull = self.inner.runtime.pull_image_reporting(&image, &report);
        tokio::select! {
            pulled = pull => match pulled {
                Ok(_) => ImageDownload::plain(ImageDownloadState::Ready),
                Err(e) => {
                    tracing::warn!(image = %image, error = %e, "the image download a person started failed");
                    failed(&e.to_string())
                }
            },
            // A dropped sender (the service is closing) ends it the same way.
            _ = stopped => ImageDownload::plain(ImageDownloadState::Idle),
        }
    }

    /// For a create of `image`: while the download of the default image runs, follows it and
    /// shows its counts as the create's own progress; returns whether the image is local when it
    /// ends, so the create has no pull to announce. `false` when there was nothing to join or
    /// the download did not finish (the create then pulls the image itself).
    pub(super) async fn join_image_download(&self, workspace: &WorkspaceId, image: &str) -> bool {
        if image != DEFAULT_IMAGE {
            return false;
        }
        let mut seen = self.inner.image_download.subscribe();
        if seen.borrow().is_running() {
            self.progress(
                workspace,
                WorkspaceStep::PullingImage,
                Some(image.to_owned()),
            );
        }
        loop {
            let now = seen.borrow_and_update().clone();
            if !now.is_running() {
                return now.state == ImageDownloadState::Ready;
            }
            let step = match now.state {
                ImageDownloadState::Unpacking => WorkspaceStep::UnpackingImage,
                _ => WorkspaceStep::PullingImage,
            };
            self.inner.events.emit(Event::WorkspaceProgress {
                workspace: workspace.clone(),
                step,
                detail: None,
                repository: None,
                bytes_done: now.bytes_done,
                bytes_total: now.bytes_total,
            });
            if seen.changed().await.is_err() {
                return false;
            }
        }
    }
}

fn counted(pull: PullProgress) -> ImageDownload {
    ImageDownload {
        state: match pull.phase {
            PullPhase::Downloading => ImageDownloadState::Downloading,
            PullPhase::Unpacking => ImageDownloadState::Unpacking,
        },
        bytes_done: Some(pull.done),
        bytes_total: pull.total,
        reason: None,
    }
}

fn failed(reason: &str) -> ImageDownload {
    ImageDownload {
        reason: Some(reason.to_owned()),
        ..ImageDownload::plain(ImageDownloadState::Failed)
    }
}
