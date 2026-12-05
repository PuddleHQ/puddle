// SPDX-License-Identifier: AGPL-3.0-or-later
//! The open-file limit of a Puddle process.
//!
//! Every connection a process carries costs it one or two file descriptors (Puddle's relays hold
//! one per connection per side), and most systems start a process with a soft limit of 1024 while
//! the hard limit is far higher. A browser or a parallel `npm install` inside a workspace opens
//! hundreds of connections at once, so a process that stayed at 1024 would refuse connections
//! because of the sandbox. [`raise_open_file_limit`] lifts the soft limit to the hard limit once at
//! start and says what it got.
//!
//! On Windows there is nothing to raise: handles and sockets are not capped by a per-process
//! descriptor table the way POSIX file descriptors are, so every field is `None` (unlimited).
#![cfg_attr(
    unix,
    expect(
        unsafe_code,
        reason = "pre_exec runs in the forked child; one setrlimit system call"
    )
)]
#![cfg_attr(not(unix), forbid(unsafe_code))]

use std::fmt;

/// What the soft limit is lifted to when the hard limit is "unlimited", and the largest value that
/// macOS accepts as a soft limit no matter what the hard limit says (`OPEN_MAX`).
#[cfg(unix)]
const FALLBACK: [u64; 2] = [1_048_576, 10_240];

/// The open-file limit of the process, before and after [`raise_open_file_limit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenFileLimit {
    /// The soft limit the process started with; `None` when the system has no such limit.
    pub before: Option<u64>,
    /// The soft limit now; `None` when there is none.
    pub soft: Option<u64>,
    /// The hard limit; `None` when there is none.
    pub hard: Option<u64>,
}

impl OpenFileLimit {
    /// Whether the process can hold `descriptors` open files and sockets at once.
    #[must_use]
    pub fn allows(&self, descriptors: u64) -> bool {
        self.soft.is_none_or(|soft| soft >= descriptors)
    }

    /// Logs the limit at the start of a process: `info` when the process can hold `needed`
    /// descriptors at once, `warn` when it cannot (connections over the limit will fail).
    pub fn log(&self, needed: u64) {
        if self.allows(needed) {
            tracing::info!(limit = %self, "open-file limit");
        } else {
            tracing::warn!(
                limit = %self,
                needed,
                "open-file limit is below what a busy workspace needs: connections over it will fail; raise the hard limit (ulimit -Hn)"
            );
        }
    }
}

impl fmt::Display for OpenFileLimit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let show = |v: Option<u64>| v.map_or_else(|| "unlimited".to_owned(), |v| v.to_string());
        write!(
            f,
            "open files: soft {} (was {}), hard {}",
            show(self.soft),
            show(self.before),
            show(self.hard)
        )
    }
}

/// The soft limits to try, best first: the hard limit itself, then what a system that rejects
/// it (macOS caps a soft limit at `OPEN_MAX`) accepts. Never lower than `soft`.
#[cfg(unix)]
fn candidates(soft: u64, hard: Option<u64>) -> Vec<u64> {
    let mut tries: Vec<u64> = match hard {
        Some(hard) => std::iter::once(hard)
            .chain(FALLBACK.iter().map(|&f| f.min(hard)))
            .collect(),
        None => FALLBACK.to_vec(),
    };
    tries.retain(|&t| t > soft);
    tries.dedup();
    tries
}

/// How far to go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// Soft limit up to the hard limit: what any process may do.
    Soft,
    /// First try to lift the hard limit too (to a million), which needs the privilege to do so
    /// (root in a sandbox's guest, where a kernel's default hard limit of 4096 would cap the
    /// agent's connections); without it, the same as [`Reach::Soft`].
    HardToo,
}

/// Raises the soft open-file limit to the hard limit (or as far as the system lets it go) and
/// returns what the process has now. Never lowers a limit and never fails: when the system
/// refuses, the limit stays as it was and the result says so.
///
/// Call it once at start, before the first connection.
#[cfg(unix)]
#[must_use]
pub fn raise_open_file_limit(reach: Reach) -> OpenFileLimit {
    use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};

    let mut before = getrlimit(Resource::Nofile);
    let started = before;
    // The first call sees the limit the process was started with; a later call sees its own raise.
    let _ = STARTED_AT.set(started);
    if reach == Reach::HardToo && before.maximum.is_some_and(|hard| hard < FALLBACK[0]) {
        let wanted = Rlimit {
            current: before.current,
            maximum: Some(FALLBACK[0]),
        };
        // Refused without the privilege: the read below then shows the limit unchanged.
        let _ = setrlimit(Resource::Nofile, wanted);
        before = getrlimit(Resource::Nofile);
    }
    // The first target the system accepts; the limit is read back from the system either way.
    let raised = before.current.and_then(|soft| {
        candidates(soft, before.maximum)
            .into_iter()
            .find(|&target| {
                let wanted = Rlimit {
                    current: Some(target),
                    maximum: before.maximum,
                };
                setrlimit(Resource::Nofile, wanted).is_ok()
            })
    });
    let now = raised.map_or(before, |_| getrlimit(Resource::Nofile));
    OpenFileLimit {
        before: started.current,
        soft: now.current,
        hard: now.maximum,
    }
}

/// The limit the process started with, as the first [`raise_open_file_limit`] saw it.
#[cfg(unix)]
static STARTED_AT: std::sync::OnceLock<rustix::process::Rlimit> = std::sync::OnceLock::new();

/// Makes `command`'s child start with the soft open-file limit the process started with, not the
/// one [`raise_open_file_limit`] lifted it to: the raise is for the process's own connections, and
/// a very high soft limit slows or breaks programs that close or size things by the limit. The
/// hard limit stays, so a program that wants more can still ask. Does nothing when the limit was
/// never raised or the child cannot lower it.
#[cfg(unix)]
pub fn start_children_at_original_limit(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;

    let Some(started) = STARTED_AT.get().copied() else {
        return;
    };
    // SAFETY: the closure runs between fork and exec, so it may only make async-signal-safe calls:
    // it makes one system call on a value prepared before the fork and allocates nothing.
    unsafe {
        command.pre_exec(move || {
            use rustix::process::{Resource, getrlimit, setrlimit};
            let now = getrlimit(Resource::Nofile);
            let wanted = rustix::process::Rlimit {
                current: started.current,
                maximum: now.maximum,
            };
            // Best effort: a child that keeps the raised limit is what happened before.
            let _ = setrlimit(Resource::Nofile, wanted);
            Ok(())
        });
    }
}

/// Nothing to lower: see the crate docs.
#[cfg(not(unix))]
pub fn start_children_at_original_limit(_command: &mut std::process::Command) {}

/// Nothing to raise: see the crate docs.
#[cfg(not(unix))]
#[must_use]
pub fn raise_open_file_limit(_reach: Reach) -> OpenFileLimit {
    OpenFileLimit {
        before: None,
        soft: None,
        hard: None,
    }
}

#[cfg(test)]
mod tests;
