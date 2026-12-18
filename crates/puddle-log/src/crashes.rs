// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a crash or a failed start leaves in the data folder, and the notice the next launch shows.
//!
//! The shell writes the files (`puddle-app`'s `crash` module); this module reads them: the log
//! bundle carries them, and [`pending`] names the newest one the user was not told about yet.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// The folder of crash files inside the data folder.
pub const CRASH_FOLDER: &str = "crashes";

/// The file a failed start-up leaves in the data folder.
pub const STARTUP_ERROR_FILE: &str = "startup-error.txt";

/// What every crash file's name starts with; the milliseconds since 1970 and the process id follow.
const CRASH_PREFIX: &str = "crash-";

/// The file in the crash folder that holds the time of the newest report the user was told about.
const SEEN_FILE: &str = "notice-seen";

/// What went wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A panic wrote a crash file.
    Crash,
    /// The program did not start.
    StartupError,
}

/// The newest crash or failed start the user has not been told about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// Whether it was a crash or a start that failed.
    pub kind: Kind,
    /// When it happened, in milliseconds since 1970.
    pub at_ms: u64,
    /// For a failed start, the first line of the reason, with secrets cut out.
    pub detail: Option<String>,
}

/// Every crash file in `data`, oldest first, then the start-up error file when there is one.
#[must_use]
pub fn files(data: &Path) -> Vec<PathBuf> {
    let mut crashes: Vec<PathBuf> = fs::read_dir(data.join(CRASH_FOLDER))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| crash_millis(p).is_some())
        .collect();
    crashes.sort();
    let startup = data.join(STARTUP_ERROR_FILE);
    if startup.is_file() {
        crashes.push(startup);
    }
    crashes
}

/// The milliseconds in a crash file's name (`crash-<millis>-<pid>.txt`), `None` for any other name.
fn crash_millis(path: &Path) -> Option<u64> {
    let name = path.file_name()?.to_str()?;
    let rest = name.strip_prefix(CRASH_PREFIX)?.strip_suffix(".txt")?;
    rest.split_once('-')?.0.parse().ok()
}

/// The process id in a crash file's name.
fn crash_pid(path: &Path) -> Option<u32> {
    let name = path.file_name()?.to_str()?;
    name.strip_suffix(".txt")?.rsplit_once('-')?.1.parse().ok()
}

fn modified_ms(path: &Path) -> Option<u64> {
    let age = fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?;
    u64::try_from(age.as_millis()).ok()
}

fn seen(data: &Path) -> u64 {
    fs::read_to_string(data.join(CRASH_FOLDER).join(SEEN_FILE))
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(0)
}

/// The reason in a start-up error file: the first line after `reason:`.
fn startup_reason(text: &str) -> Option<String> {
    let line = text.lines().find_map(|l| l.strip_prefix("reason:"))?.trim();
    (!line.is_empty()).then(|| crate::redact(line))
}

/// The newest crash or failed start in `data` that is newer than the last one dismissed, or `None`.
/// A crash file written by the process `own_pid` is this run's own and is skipped: the notice is
/// for the launch after one.
#[must_use]
pub fn pending(data: &Path, own_pid: u32) -> Option<Notice> {
    let seen = seen(data);
    let startup = data.join(STARTUP_ERROR_FILE);
    let startup_notice = modified_ms(&startup).map(|at_ms| Notice {
        kind: Kind::StartupError,
        at_ms,
        detail: fs::read_to_string(&startup)
            .ok()
            .and_then(|text| startup_reason(&text)),
    });
    let crash_notice = files(data)
        .into_iter()
        .filter(|p| *p != startup && crash_pid(p) != Some(own_pid))
        .filter_map(|p| crash_millis(&p))
        .max()
        .map(|at_ms| Notice {
            kind: Kind::Crash,
            at_ms,
            detail: None,
        });
    [startup_notice, crash_notice]
        .into_iter()
        .flatten()
        .filter(|n| n.at_ms > seen)
        .max_by_key(|n| n.at_ms)
}

/// Records that the user has been told about everything up to `at_ms`, so the same report is not
/// announced again. An older value than the one recorded is ignored.
///
/// # Errors
///
/// Whatever the file system reports.
pub fn dismiss(data: &Path, at_ms: u64) -> io::Result<()> {
    if at_ms <= seen(data) {
        return Ok(());
    }
    let folder = data.join(CRASH_FOLDER);
    fs::create_dir_all(&folder)?;
    fs::write(folder.join(SEEN_FILE), at_ms.to_string())
}
