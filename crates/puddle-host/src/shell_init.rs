// SPDX-License-Identifier: AGPL-3.0-or-later
//! A workspace's shell init as the host applies it.
//!
//! The text the user saved lives in the database and nowhere else is the truth. At every start
//! Puddle writes it to a file in a folder of its own for that workspace, mounts the folder
//! read-only in the guest, and has a login shell source the file from a line in a file Puddle owns
//! (see [`loader`]). The guest cannot change the text: the mount is read-only, and the lines that
//! load it are written again by the boot hook at every start.
//!
//! If the mount were ever writable the guest would be writing to the host's disk, so the host
//! never trusts the folder: [`Copies::publish`] compares what it finds with the database, puts
//! the database's text back, removes anything else from the folder and reports that it had to.

use std::collections::BTreeSet;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use puddle_boot::SHELL_INIT_LOADED_SENTINEL;
use puddle_compute::{ExecOutput, ExecRequest, FileMount};
use puddle_store::Store;
use puddle_types::{GuestFile, SessionUser, WorkspaceId, guest_path};

/// Where a workspace's folder with its shell init is mounted.
pub(crate) const GUEST_DIR: &str = "/puddle/shell-init";

/// The file in the folder that login shells source.
const FILE_NAME: &str = "init.sh";

/// The name a text is written under before it is renamed to [`FILE_NAME`].
const PARTIAL_NAME: &str = ".init.sh.new";

/// The file Puddle owns in the guest that loads the shell init.
pub(crate) const LOADER_GUEST: &str = "/etc/profile.d/02-puddle-shell-init.sh";

/// How long the guest may take to run the user's script once (the check on save, and at start).
pub(crate) const CHECK_TIMEOUT: Duration = Duration::from_secs(5);

/// The file that makes a login shell source the shell init. A missing file does nothing, so a
/// workspace whose copy is not there yet starts all the same.
pub(crate) fn loader() -> GuestFile {
    let text = format!(
        "# Loads the shell init that Puddle keeps for this workspace. The copy it loads is read-only\n\
         # here: change it in puddle.\n\
         # A login bash that also read /etc/bash.bashrc has loaded it already.\n\
         if [ -z \"${{{SHELL_INIT_LOADED_SENTINEL}:-}}\" ] && [ -r {GUEST_DIR}/{FILE_NAME} ]; then\n    \
         {SHELL_INIT_LOADED_SENTINEL}=1\n    . {GUEST_DIR}/{FILE_NAME}\nfi\n"
    );
    GuestFile::new(guest_path!(LOADER_GUEST), text.into_bytes())
}

/// What [`Copies::publish`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Published {
    /// The folder held the database's text and nothing else (or nothing yet).
    Clean,
    /// It held something else and Puddle put the database's text back.
    Restored,
}

/// The folders that carry each workspace's shell init to its guest.
pub(crate) struct Copies {
    root: PathBuf,
    store: Arc<Store>,
    /// One writer at a time: a save and a start both publish, and one's cleanup of the folder
    /// would remove the other's half-written file. Holds the workspaces deleted since their
    /// last start, so a save that found a workspace just before its delete cannot make the
    /// folder again.
    writing: Mutex<BTreeSet<WorkspaceId>>,
}

impl Copies {
    /// Folders below `root` (which must be below the guest share), texts from `store`.
    pub(crate) fn new(root: PathBuf, store: Arc<Store>) -> Self {
        Self {
            root,
            store,
            writing: Mutex::new(BTreeSet::new()),
        }
    }

    fn dir(&self, id: &WorkspaceId) -> PathBuf {
        self.root.join(id.as_str())
    }

    /// The read-only mount that shows `id`'s folder at [`GUEST_DIR`].
    pub(crate) fn mount(&self, id: &WorkspaceId) -> FileMount {
        FileMount::read_only_dir(self.dir(id), guest_path!(GUEST_DIR))
    }

    /// Makes `id`'s folder hold exactly the text saved for `id` (an empty file when there is
    /// none) and nothing else. For a start: a workspace made again under a deleted id gets its
    /// folder from here.
    ///
    /// # Errors
    /// A message for the user when the database cannot be read or the folder cannot be written.
    pub(crate) fn publish(&self, id: &WorkspaceId) -> Result<Published, ShellInitError> {
        self.write(id, true)
    }

    /// Like [`Copies::publish`], for a save: nothing is written for a workspace that was deleted
    /// and not started since.
    ///
    /// # Errors
    /// A message for the user when the database cannot be read or the folder cannot be written.
    pub(crate) fn refresh(&self, id: &WorkspaceId) -> Result<Published, ShellInitError> {
        self.write(id, false)
    }

    fn write(&self, id: &WorkspaceId, revive: bool) -> Result<Published, ShellInitError> {
        // Held from the read of the text, so a later save is never overwritten by an older one.
        let mut deleted = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        if revive {
            deleted.remove(id);
        } else if deleted.contains(id) {
            return Ok(Published::Clean);
        }
        let wanted = self
            .store
            .shell_init(id)
            .map_err(ShellInitError::Read)?
            .map_or_else(String::new, |saved| saved.content.as_str().to_owned());
        publish_in(&self.dir(id), &wanted).map_err(ShellInitError::Write)
    }

    /// The text saved for `id`, if any.
    ///
    /// # Errors
    /// A message for the user when the database cannot be read.
    pub(crate) fn saved(&self, id: &WorkspaceId) -> Result<Option<String>, ShellInitError> {
        self.store
            .shell_init(id)
            .map(|saved| saved.map(|s| s.content.as_str().to_owned()))
            .map_err(ShellInitError::Read)
    }

    /// Removes `id`'s folder (the workspace is gone). A folder that is not there is fine.
    pub(crate) fn forget(&self, id: &WorkspaceId) {
        let mut deleted = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        deleted.insert(id.clone());
        let dir = self.dir(id);
        if let Err(e) = fs::remove_dir_all(&dir)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(dir = %dir.display(), error = %e, "a deleted workspace's shell init folder was not removed");
        }
    }
}

/// Makes `dir` hold `FILE_NAME` with `wanted` and nothing else. Nothing in it is followed or read
/// through a link: a guest that got write access could plant one.
fn publish_in(dir: &Path, wanted: &str) -> std::io::Result<Published> {
    fs::create_dir_all(dir)?;
    let mut restored = false;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let is_file = entry.file_type()?.is_file();
        if is_file && entry.file_name() == FILE_NAME {
            // The text is compared below, through the same entry.
            continue;
        }
        // What an interrupted write of Puddle's own left is cleared, but nothing in the guest
        // changed it.
        restored |= !(is_file && entry.file_name() == PARTIAL_NAME);
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            fs::remove_dir_all(path)?;
        } else {
            fs::remove_file(path)?;
        }
    }
    let target = dir.join(FILE_NAME);
    let held = read_regular(&target);
    if held.as_deref() == Some(wanted.as_bytes()) {
        return Ok(if restored {
            Published::Restored
        } else {
            Published::Clean
        });
    }
    // A file that is not there yet is a first start, not a change by the guest.
    restored |= fs::symlink_metadata(&target).is_ok();
    // Written beside the target and renamed over it: a link at the target is replaced, never
    // followed, and a reader never sees half a text. `create_new` refuses a name that is taken,
    // links included.
    let partial = dir.join(PARTIAL_NAME);
    let written = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&partial)?;
        file.write_all(wanted.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&partial, &target)
    })();
    // After the rename there is nothing to remove; after a failed write this clears the half
    // written file, which must not stay to be read as the guest's doing at the next start.
    let _ = fs::remove_file(&partial);
    written?;
    Ok(if restored {
        Published::Restored
    } else {
        Published::Clean
    })
}

/// What running the user's script in a throwaway shell in the guest showed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// It parsed and printed nothing.
    Quiet,
    /// It does not parse, or it printed something, or it ran too long; the text says what.
    Refused(String),
}

/// The guest side of the check. The script is on stdin; the exit status says what happened:
/// 0 quiet, 65 syntax error, 66 printed something, 70 could not set up. What it printed is on
/// stdout. Bash when the image has it (people write bash), else `sh`.
const CHECK_SCRIPT: &str = r#"f=$(mktemp) || exit 70
trap 'rm -f "$f"' EXIT
cat >"$f" || exit 70
if command -v bash >/dev/null 2>&1; then s=bash; else s=sh; fi
if ! out=$("$s" -n "$f" 2>&1); then printf '%s' "$out"; exit 65; fi
out=$("$s" -c '. "$1"' "$s" "$f" </dev/null 2>&1; echo x)
if [ "$out" != x ]; then printf '%s' "${out%x}"; exit 66; fi
"#;

/// The request that runs [`CHECK_SCRIPT`] on `content` as `user`, the user whose login shells
/// source it.
pub(crate) fn check_request(content: &str, user: SessionUser) -> ExecRequest {
    let mut request = ExecRequest::new("sh", ["-c", CHECK_SCRIPT])
        .as_user(user.name())
        .with_timeout(CHECK_TIMEOUT)
        .with_max_output(ExecRequest::PROBE_MAX_OUTPUT);
    request.stdin = content.as_bytes().to_vec();
    request
}

/// The bytes of the regular file at `path`, or `None` for anything else or on an error. On Unix
/// the path is opened once without following a link and without waiting for a writer, and the type
/// is checked on the open handle: a guest that swaps the file for a pipe or a link between a check
/// and a read can neither block the read nor redirect it.
fn read_regular(path: &Path) -> Option<Vec<u8>> {
    #[cfg(unix)]
    let opened = {
        use std::os::unix::fs::OpenOptionsExt as _;
        fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
    };
    #[cfg(not(unix))]
    let opened = match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => fs::File::open(path),
        _ => return None,
    };
    let mut file = opened.ok()?;
    if !file.metadata().ok()?.file_type().is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut file, &mut bytes).ok()?;
    Some(bytes)
}

/// Why a workspace's shell init could not be saved, copied or checked. The messages are for the
/// user.
#[derive(Debug, thiserror::Error)]
pub(crate) enum ShellInitError {
    /// The saved text could not be read from the database.
    #[error("cannot read the saved shell init: {0}")]
    Read(#[source] puddle_store::StoreError),
    /// The workspace's folder could not be written.
    #[error("cannot write the shell init for the workspace: {0}")]
    Write(#[source] std::io::Error),
    /// The check script did not run.
    #[error("the check could not run in the workspace (exit {code}): {stderr}")]
    CheckFailed {
        /// The script's exit code.
        code: i32,
        /// What it wrote to its error stream.
        stderr: String,
    },
}

/// The most of a script's output the user is shown.
const SHOWN_BYTES: usize = 2 * 1024;

/// `text` as the user is shown it: at most [`SHOWN_BYTES`] characters, with the characters that
/// hide or reorder text and the terminal's escape sequences replaced by `?` (the guest's script
/// wrote it).
fn cleaned(text: &str) -> String {
    let mut shown: String = text
        .chars()
        .take(SHOWN_BYTES)
        .map(|c| {
            if puddle_agent_proto::is_hostile_text_char(c) && c != '\n' && c != '\t' {
                '?'
            } else {
                c
            }
        })
        .collect();
    if text.chars().nth(SHOWN_BYTES).is_some() {
        shown.push_str(" ...");
    }
    shown
}

/// Reads what the check said.
pub(crate) fn verdict(output: &ExecOutput) -> Result<Verdict, ShellInitError> {
    let said = output.stdout_text();
    let shown = cleaned(said.trim_end());
    match output.status.code {
        0 => Ok(Verdict::Quiet),
        65 => Ok(Verdict::Refused(format!(
            "the shell init does not parse: {shown}"
        ))),
        66 => Ok(Verdict::Refused(format!(
            "the shell init prints output when a shell starts, which breaks tools that read a \
             shell's output (VS Code Remote-SSH, scp, rsync); remove what prints, or print only \
             when the shell is interactive. It printed: {shown}"
        ))),
        code => Err(ShellInitError::CheckFailed {
            code,
            stderr: cleaned(output.stderr_text().trim_end()),
        }),
    }
}

/// The text that says the check did not finish in time.
pub(crate) fn timed_out_message() -> String {
    format!(
        "the shell init took more than {} seconds to finish when a shell started it, and every \
         shell the workspace starts waits for it; make it quicker, or move slow work into the \
         background",
        CHECK_TIMEOUT.as_secs()
    )
}

/// The login-shell files a restart found replaced, from the hook's report: only the one that
/// loads the shell init counts.
pub(crate) fn loader_replaced(replaced: &[impl AsRef<str>]) -> bool {
    replaced
        .iter()
        .map(AsRef::as_ref)
        .collect::<BTreeSet<_>>()
        .contains(LOADER_GUEST)
}

#[cfg(test)]
mod tests;
