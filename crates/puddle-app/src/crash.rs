// SPDX-License-Identifier: AGPL-3.0-or-later
//! The crash file: a panic anywhere in the shell writes what happened to a file in the data
//! folder. Nothing is sent anywhere; the file is there for the user to attach to a bug report if
//! they choose to.

use std::backtrace::Backtrace;
use std::fs::{self, File};
use std::io::{self, Write};
use std::panic::{AssertUnwindSafe, PanicHookInfo};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

/// The folder of crash files inside the data folder.
pub const FOLDER: &str = puddle_log::CRASH_FOLDER;

/// What every crash file's name ends with.
const CRASH_EXTENSION: &str = ".txt";

/// How many crash files are kept; the oldest go first, so a crash loop cannot fill the disk.
pub const KEEP: usize = 10;

/// What a crash file says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The program's version.
    pub version: String,
    /// Operating system and architecture, as `std::env::consts` names them.
    pub platform: String,
    /// The thread that panicked, by name (`<unnamed>` when it has none).
    pub thread: String,
    /// Where in the source it panicked.
    pub location: String,
    /// The panic message.
    pub message: String,
    /// The backtrace, as text.
    pub backtrace: String,
}

impl Report {
    /// The report of `info`, with the backtrace as it is now.
    #[must_use]
    pub fn of(info: &PanicHookInfo<'_>) -> Self {
        let payload = info.payload();
        let message = payload
            .downcast_ref::<&str>()
            .map(|s| (*s).to_owned())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "(no message)".to_owned());
        Self {
            version: puddle_types::VERSION.to_owned(),
            platform: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
            thread: std::thread::current()
                .name()
                .unwrap_or("<unnamed>")
                .to_owned(),
            location: info
                .location()
                .map_or_else(|| "(unknown)".to_owned(), ToString::to_string),
            message,
            backtrace: Backtrace::force_capture().to_string(),
        }
    }

    /// The file's text.
    #[must_use]
    pub fn render(&self) -> String {
        format!(
            "Puddle crashed. This file stays on this computer; nothing was sent anywhere.\n\
             Attach it to a bug report if you want to.\n\n\
             version:  {}\nplatform: {}\nthread:   {}\nat:       {}\nmessage:  {}\n\n\
             backtrace:\n{}\n",
            self.version, self.platform, self.thread, self.location, self.message, self.backtrace,
        )
    }
}

/// Writes `report` as a new file in `dir` (created if needed) named after `now` and this
/// process, then deletes the oldest files beyond [`KEEP`]. Returns the new file's path.
///
/// # Errors
///
/// Whatever the file system reports; a failed prune is not an error.
pub fn write(dir: &Path, report: &Report, now: SystemTime) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let millis = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let path = dir.join(format!(
        "crash-{millis:017}-{}{CRASH_EXTENSION}",
        std::process::id()
    ));
    let mut file = File::create_new(&path)?;
    file.write_all(report.render().as_bytes())?;
    file.sync_all()?;
    prune(dir, KEEP);
    Ok(path)
}

/// The file a failed start-up leaves in the data folder (one file, replaced by the next failure).
pub const STARTUP_ERROR_FILE: &str = puddle_log::STARTUP_ERROR_FILE;

/// Writes why the program did not start into `dir` (created if needed) as [`STARTUP_ERROR_FILE`].
/// A release build on Windows has no console, so this file and the message box are where the
/// reason shows.
///
/// # Errors
///
/// Whatever the file system reports.
pub fn write_startup_error(dir: &Path, reason: &str) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let path = dir.join(STARTUP_ERROR_FILE);
    let text = format!(
        "Puddle did not start. This file stays on this computer; nothing was sent anywhere.\n\n\
         version:  {}\nplatform: {} {}\nreason:   {reason}\n",
        puddle_types::VERSION,
        std::env::consts::OS,
        std::env::consts::ARCH,
    );
    fs::write(&path, text)?;
    Ok(path)
}

/// Where a start-up error or crash file goes when the data folder cannot be written (a folder
/// that cannot be locked or created is the likeliest reason the program did not start).
///
/// Each call names a folder that does not exist yet, so nothing in the shared temp folder is ever
/// reused: `create_fallback` makes it owner-only and refuses one that is already there (a
/// folder or symlink another user planted would otherwise receive the file).
#[must_use]
#[expect(
    clippy::disallowed_methods,
    reason = "the data folder is unwritable, so the system temp folder is the only place left"
)]
pub fn fallback_dir() -> PathBuf {
    static SEQUENCE: AtomicU32 = AtomicU32::new(0);
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    std::env::temp_dir().join(format!(
        "puddle-crash-{}-{millis}-{}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ))
}

/// Creates `fallback` owner-only. Fails if the path already exists, as a folder, a file or a
/// symlink. The parent must exist.
fn create_fallback(fallback: &Path) -> io::Result<()> {
    puddle_fs::private::create_new_dir(fallback)
}

/// Writes the start-up error into `dir`, or into the new private folder `fallback` when `dir` is
/// missing or unwritable. `None` when neither could be written.
#[must_use]
pub fn write_startup_error_or_fallback(
    dir: Option<&Path>,
    fallback: &Path,
    reason: &str,
) -> Option<PathBuf> {
    dir.and_then(|dir| write_startup_error(dir, reason).ok())
        .or_else(|| {
            create_fallback(fallback).ok()?;
            write_startup_error(fallback, reason).ok()
        })
}

/// What the user is told when the program does not start: the reason and, when it was written,
/// the file that holds it.
#[must_use]
pub fn startup_message(reason: &str, file: Option<&Path>) -> String {
    match file {
        Some(file) => format!(
            "Puddle did not start: {reason}\n\nDetails: {}",
            file.display()
        ),
        None => format!("Puddle did not start: {reason}"),
    }
}

/// Deletes the oldest `crash-*.txt` files in `dir` until `keep` remain. Names sort by time.
fn prune(dir: &Path, keep: usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("crash-") && n.ends_with(CRASH_EXTENSION))
        })
        .collect();
    files.sort();
    let excess = files.len().saturating_sub(keep);
    for old in files.into_iter().take(excess) {
        // A file that cannot be deleted stays; the next crash tries again.
        let _ = fs::remove_file(old);
    }
}

/// [`write`] into `dir`, or into the new private folder `fallback` when that fails.
fn write_with_fallback(
    dir: &Path,
    fallback: &Path,
    report: &Report,
    now: SystemTime,
) -> io::Result<PathBuf> {
    write(dir, report, now).or_else(|_| {
        create_fallback(fallback)?;
        write(fallback, report, now)
    })
}

/// The crash file the last panic wrote, if it wrote one.
static LAST_CRASH_FILE: Mutex<Option<PathBuf>> = Mutex::new(None);

/// The crash file the last panic in this process wrote, `None` if none was written.
#[must_use]
pub fn last_crash_file() -> Option<PathBuf> {
    LAST_CRASH_FILE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// What the user is told when the main thread panicked: that Puddle crashed and, when one was
/// written, the crash file's path.
#[must_use]
pub fn panic_message(file: Option<&Path>) -> String {
    match file {
        Some(file) => format!("Puddle crashed.\n\nDetails: {}", file.display()),
        None => "Puddle crashed.".to_owned(),
    }
}

/// A panic on the calling thread, as the message to show the user.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Panicked(String);

/// Runs `body`; if it panics on this thread, returns [`panic_message`] for the crash file the
/// panic hook wrote (see [`install`]). A release build on Windows has no console, so without this
/// a panic on the main thread shows the user nothing.
///
/// # Errors
///
/// [`Panicked`], whose text is the message to show, when `body` panicked.
pub fn catch_panic<T>(body: impl FnOnce() -> T) -> Result<T, Panicked> {
    std::panic::catch_unwind(AssertUnwindSafe(body))
        .map_err(|_| Panicked(panic_message(last_crash_file().as_deref())))
}

/// Makes every panic write a crash file into `dir`, then run the hook that was there before (the
/// message on stderr). When `dir` cannot be written the file goes to a new private folder under
/// the temp folder.
pub fn install(dir: PathBuf) {
    install_hook(Some(dir));
}

/// [`install`] for a start with no data folder: every crash file goes to a new private folder
/// under the temp folder.
pub fn install_fallback_only() {
    install_hook(None);
}

fn install_hook(dir: Option<PathBuf>) {
    puddle_types::panic_hook::chain(move |info| {
        let report = Report::of(info);
        let now = SystemTime::now();
        let fallback = fallback_dir();
        let written = match &dir {
            Some(dir) => write_with_fallback(dir, &fallback, &report, now),
            None => create_fallback(&fallback).and_then(|()| write(&fallback, &report, now)),
        };
        match written {
            Ok(path) => {
                tracing::error!(file = %path.display(), "Puddle crashed; wrote a crash file");
                *LAST_CRASH_FILE
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = Some(path);
            }
            Err(err) => tracing::error!(%err, "Puddle crashed and could not write a crash file"),
        }
    });
}

#[cfg(test)]
mod tests;
