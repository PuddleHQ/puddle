// SPDX-License-Identifier: AGPL-3.0-or-later
//! A file the editor window downloads: where it lands and what the user is told.
//!
//! The editor's "Download..." hands the webview a file. The webview saves it into the operating
//! system's Downloads folder by itself and, on Windows, hides its own download UI, so the person
//! saw nothing. This module chooses the name (an existing file is never replaced) and writes the
//! notices: one when the file starts, one with the saved path or the reason it failed. The pure
//! parts live here so unit tests call them; the window glue is in [`crate::sandbox_window`].

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use url::Url;

/// The longest file name a notice quotes.
const MAX_QUOTED_CHARS: usize = 80;

/// What to tell the user about a download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadNote {
    /// The first line.
    pub title: String,
    /// The text under it.
    pub body: String,
    /// The saved file a click on the notice shows in its folder; `None` for a notice about
    /// nothing saved.
    pub reveal: Option<PathBuf>,
}

/// Tells the user about a download. In the app this raises an operating-system notice; tests
/// pass a recorder.
pub type DownloadNotify = std::sync::Arc<dyn Fn(DownloadNote) + Send + Sync>;

/// A name for `wanted` that no file has yet: `wanted` itself, else `name (1).ext`, `name (2).ext`
/// and so on. `exists` says whether a path is taken.
pub fn free_path(wanted: &Path, exists: impl Fn(&Path) -> bool) -> PathBuf {
    if !exists(wanted) {
        return wanted.to_path_buf();
    }
    let name = wanted
        .file_name()
        .map_or_else(|| "download".into(), |n| n.to_string_lossy().into_owned());
    let (stem, extension) = split_extension(&name);
    (1..=u32::MAX)
        .map(|n| wanted.with_file_name(format!("{stem} ({n}){extension}")))
        .find(|candidate| !exists(candidate))
        .unwrap_or_else(|| wanted.to_path_buf())
}

/// Splits `archive.tar.gz` into `archive` and `.tar.gz`, `notes.txt` into `notes` and `.txt`, and
/// leaves a name with no extension (or only a leading dot) whole.
fn split_extension(name: &str) -> (&str, &str) {
    let Some(dot) = name.rfind('.').filter(|&dot| dot > 0) else {
        return (name, "");
    };
    let (stem, _) = name.split_at(dot);
    match stem.strip_suffix(".tar").filter(|s| !s.is_empty()) {
        Some(tar_stem) => name.split_at(tar_stem.len()),
        None => name.split_at(dot),
    }
}

/// The paths of the downloads that have started and not ended, so two files with one name that
/// start together get two names although neither is on disk yet.
#[derive(Debug, Default)]
pub struct Pending {
    paths: Mutex<HashSet<PathBuf>>,
}

impl Pending {
    /// The path to save a download to, and the path is reserved until [`Pending::release`].
    pub fn reserve(&self, wanted: &Path, on_disk: impl Fn(&Path) -> bool) -> PathBuf {
        let mut paths = self.paths.lock().unwrap_or_else(PoisonError::into_inner);
        let chosen = free_path(wanted, |p| paths.contains(p) || on_disk(p));
        paths.insert(chosen.clone());
        chosen
    }

    /// Ends the reservation of `path`.
    pub fn release(&self, path: &Path) {
        self.paths
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(path);
    }
}

/// The downloads of one editor window system: names each file as it starts and tells the user
/// how it started and ended.
pub struct Downloads {
    pending: Pending,
    chosen: Mutex<HashMap<Url, PathBuf>>,
    notify: DownloadNotify,
}

impl Downloads {
    /// A tracker that tells the user through `notify`.
    pub fn new(notify: DownloadNotify) -> Self {
        Self {
            pending: Pending::default(),
            chosen: Mutex::default(),
            notify,
        }
    }

    /// A download of `url` is about to start, to `destination` (the Downloads folder and the
    /// page's name). Moves `destination` to a free name, so no existing file is replaced.
    pub fn requested(&self, url: Url, destination: &mut PathBuf, on_disk: impl Fn(&Path) -> bool) {
        let path = self.pending.reserve(destination, on_disk);
        destination.clone_from(&path);
        (self.notify)(started(&path));
        self.chosen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(url, path);
    }

    /// The download of `url` ended. `path` is where the webview says it put the file, when it
    /// says; `folder_is_dir` says whether a folder exists, to word the reason for a failure.
    pub fn finished(
        &self,
        url: &Url,
        path: Option<PathBuf>,
        success: bool,
        folder_is_dir: impl Fn(&Path) -> bool,
    ) {
        let reserved = self
            .chosen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(url);
        if let Some(reserved) = &reserved {
            self.pending.release(reserved);
        }
        let Some(file) = path.or(reserved) else {
            return;
        };
        (self.notify)(if success {
            saved(&file)
        } else {
            let folder = file.parent().is_some_and(&folder_is_dir);
            failed(&file, failure_reason(folder))
        });
    }
}

/// A file name made safe to quote in a notice: its last component, cut short, with no control
/// characters.
fn shown(path: &Path) -> String {
    let name = path.file_name().map_or_else(
        || path.to_string_lossy().into_owned(),
        |n| n.to_string_lossy().into_owned(),
    );
    let clean: String = name.chars().filter(|c| !c.is_control()).collect();
    if clean.chars().count() > MAX_QUOTED_CHARS {
        let cut: String = clean.chars().take(MAX_QUOTED_CHARS).collect();
        format!("{cut}...")
    } else {
        clean
    }
}

/// The notice for a download that has started. The webview reports no byte counts, so this and
/// the end notice are the progress.
#[must_use]
pub fn started(path: &Path) -> DownloadNote {
    DownloadNote {
        title: format!("Downloading {}", shown(path)),
        body: "Saving to your Downloads folder. You will be told when it is done.".to_owned(),
        reveal: None,
    }
}

/// The notice for a file that was saved: the path, and a click shows it in its folder.
#[must_use]
pub fn saved(path: &Path) -> DownloadNote {
    DownloadNote {
        title: format!("Downloaded {}", shown(path)),
        body: format!(
            "Saved to {}. Click to show it in its folder.",
            path.display()
        ),
        reveal: Some(path.to_path_buf()),
    }
}

/// The notice for a download that failed, with `reason`.
#[must_use]
pub fn failed(path: &Path, reason: &str) -> DownloadNote {
    DownloadNote {
        title: format!("Could not download {}", shown(path)),
        body: reason.to_owned(),
        reveal: None,
    }
}

/// Why a download to `path` failed, as well as can be told: the webview reports only that it did.
/// `folder_is_dir` says whether the folder the file was to go in exists.
#[must_use]
pub const fn failure_reason(folder_is_dir: bool) -> &'static str {
    if folder_is_dir {
        "The transfer stopped before the file was complete: the workspace may have stopped or \
         the connection ended, or the disk is full. Nothing was kept under that name; try the \
         download again."
    } else {
        "The folder to save in does not exist or cannot be written to."
    }
}

#[cfg(test)]
mod tests;
