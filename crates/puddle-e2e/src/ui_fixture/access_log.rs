// SPDX-License-Identifier: AGPL-3.0-or-later
//! The fixture's access log: one line a page file the API served, so a page load that never gets a
//! response head (a stall seen once in about 8500 browser runs) says whether the request reached the
//! API at all.
//!
//! The log wraps the API's app files ([`UiAssets`]) instead of adding a layer to the API's router:
//! the router is product code and a test log has no business there. A page load asks for its
//! document and then its scripts and styles, so a request that is missing here never got past the
//! API's front door. API calls are not logged.

use std::fmt::Debug;
use std::fs::{self, File, OpenOptions};
use std::io::Write as _;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use puddle_api::{UiAssets, UiFile};

/// The folder the fixture writes its log into when this names one. Each fixture process writes
/// `fixture-<pid>.log` there, so the ones of a Playwright run do not interleave.
pub(super) const ACCESS_LOG_DIR_ENV: &str = "PUDDLE_FIXTURE_ACCESS_LOG_DIR";

/// An open log file; cloned into every API the fixture binds.
#[derive(Debug, Clone)]
pub(super) struct AccessLog {
    file: Arc<Mutex<File>>,
}

impl AccessLog {
    /// Opens `<dir>/fixture-<pid>.log` for appending, making the folder if needed.
    ///
    /// # Errors
    ///
    /// A readable message if the folder or the file can't be made.
    pub(super) fn open(dir: &Path) -> Result<Self, String> {
        fs::create_dir_all(dir).map_err(|err| format!("cannot make {}: {err}", dir.display()))?;
        let path = dir.join(format!("fixture-{}.log", std::process::id()));
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|err| format!("cannot open {}: {err}", path.display()))?;
        Ok(Self {
            file: Arc::new(Mutex::new(file)),
        })
    }

    /// Writes `<unix ms> <what>`; a failed write is dropped, the log must not fail a test.
    pub(super) fn note(&self, what: &str) {
        let ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_millis());
        let line = format!("{ms} {what}\n");
        // flake-ok: the mutex is held only for one write of this log's own file, never across a wait.
        if let Ok(mut file) = self.file.lock() {
            let _ = file.write_all(line.as_bytes());
        }
    }

    /// `assets` with every lookup noted.
    #[must_use]
    pub(super) fn wrap(&self, assets: Arc<dyn UiAssets>) -> Arc<dyn UiAssets> {
        Arc::new(Logged {
            inner: assets,
            log: self.clone(),
        })
    }
}

#[derive(Debug)]
struct Logged {
    inner: Arc<dyn UiAssets>,
    log: AccessLog,
}

impl UiAssets for Logged {
    fn get(&self, path: &str) -> Option<UiFile> {
        let file = self.inner.get(path);
        let found = if file.is_some() { "found" } else { "missing" };
        self.log.note(&format!("GET /{path} {found}"));
        file
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    struct One;

    impl UiAssets for One {
        fn get(&self, path: &str) -> Option<UiFile> {
            (path == "index.html").then(|| UiFile::new(&b"<html>"[..], "text/html"))
        }
    }

    #[test]
    fn every_lookup_is_one_line_with_its_path_and_whether_it_was_found() {
        let dir = tempfile::tempdir().unwrap();
        let log = AccessLog::open(dir.path()).unwrap();
        let assets = log.wrap(Arc::new(One));
        assert!(assets.get("index.html").is_some());
        assert!(assets.get("admin").is_none());
        log.note("api bound");
        let text = fs::read_to_string(
            dir.path()
                .join(format!("fixture-{}.log", std::process::id())),
        )
        .unwrap();
        let lines: Vec<_> = text
            .lines()
            .map(|line| line.split_once(' ').unwrap().1)
            .collect();
        assert_eq!(
            lines,
            ["GET /index.html found", "GET /admin missing", "api bound"]
        );
        assert!(
            text.lines()
                .all(|line| line.split(' ').next().unwrap().parse::<u64>().is_ok())
        );
    }
}
