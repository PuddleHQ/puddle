// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

#[test]
fn a_download_or_an_unpack_in_flight_is_running() {
    assert!(ImageDownload::plain(ImageDownloadState::Downloading).is_running());
    assert!(ImageDownload::plain(ImageDownloadState::Unpacking).is_running());
}

#[test]
fn an_idle_finished_or_failed_download_is_not_running() {
    for state in [
        ImageDownloadState::Idle,
        ImageDownloadState::Ready,
        ImageDownloadState::Failed,
    ] {
        assert!(!ImageDownload::plain(state).is_running(), "{state:?}");
    }
}
