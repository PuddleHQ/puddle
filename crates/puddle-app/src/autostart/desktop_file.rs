// SPDX-License-Identifier: AGPL-3.0-or-later
//! The Linux entry: an XDG autostart file, `puddle.desktop` under `$XDG_CONFIG_HOME/autostart`
//! (default `~/.config/autostart`), which desktop sessions start at sign-in.
//!
//! The rest of the shell speaks one command text (`"<program>" --at-login`, see
//! [`super::command_for`]). This module turns it into the file's `Exec` key, quoted and escaped
//! per the Desktop Entry specification, and reads it back to the same text.

use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::{ENTRY_NAME, LoginEntry, LoginError};

/// The file's name in the autostart folder.
const FILE_NAME: &str = "puddle.desktop";

/// Puddle's autostart file in one folder.
#[derive(Debug, Clone)]
pub struct DesktopFile {
    /// The autostart folder; `None` when the session names no config or home folder.
    dir: Option<PathBuf>,
}

impl DesktopFile {
    /// The current user's autostart folder: `$XDG_CONFIG_HOME/autostart` when that is an absolute
    /// path, else `~/.config/autostart`.
    #[must_use]
    pub fn user() -> Self {
        Self::from_env(
            std::env::var_os("XDG_CONFIG_HOME"),
            std::env::var_os("HOME"),
        )
    }

    fn from_env(config_home: Option<OsString>, home: Option<OsString>) -> Self {
        let absolute =
            |value: Option<OsString>| value.map(PathBuf::from).filter(|p| p.is_absolute());
        let config = absolute(config_home).or_else(|| absolute(home).map(|h| h.join(".config")));
        Self {
            dir: config.map(|dir| dir.join("autostart")),
        }
    }

    /// The file in `dir` (tests use a temporary folder).
    #[must_use]
    pub fn in_dir(dir: &Path) -> Self {
        Self {
            dir: Some(dir.to_owned()),
        }
    }

    fn dir(&self) -> Result<&Path, LoginError> {
        self.dir.as_deref().ok_or_else(|| {
            failed("written")(std::io::Error::new(
                ErrorKind::NotFound,
                "no config or home folder is set",
            ))
        })
    }
}

fn failed(action: &'static str) -> impl FnOnce(std::io::Error) -> LoginError {
    move |source| LoginError::System { action, source }
}

impl LoginEntry for DesktopFile {
    fn command(&self) -> Result<Option<String>, LoginError> {
        let Some(dir) = &self.dir else {
            return Ok(None);
        };
        match std::fs::read_to_string(dir.join(FILE_NAME)) {
            Ok(text) => Ok(Some(
                text.lines()
                    .find_map(|line| line.strip_prefix("Exec="))
                    .map(command_from_exec)
                    .unwrap_or_default(),
            )),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
            Err(err) => Err(failed("read")(err)),
        }
    }

    fn set(&self, command: &str) -> Result<(), LoginError> {
        let dir = self.dir()?;
        let text = format!(
            "[Desktop Entry]\nType=Application\nName={ENTRY_NAME}\nExec={}\nTerminal=false\n\
             X-GNOME-Autostart-enabled=true\n",
            exec_from_command(command)
        );
        // A temporary file beside the target, renamed over it: a reader never sees half a file.
        puddle_fs::private::write_atomic(&dir.join(FILE_NAME), text.as_bytes())
            .map_err(failed("written"))
    }

    fn clear(&self) -> Result<(), LoginError> {
        let Some(dir) = &self.dir else {
            return Ok(());
        };
        match std::fs::remove_file(dir.join(FILE_NAME)) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
            Err(err) => Err(failed("removed")(err)),
        }
    }
}

/// Characters an `Exec` argument in double quotes must escape with a backslash.
const QUOTED_SPECIALS: [char; 4] = ['"', '`', '$', '\\'];

/// `"<program>" <rest>` as an `Exec` value: the program quoted, its special characters escaped
/// for the quoting, every backslash doubled again for the file's own string escapes, and `%`
/// doubled so it is no field code. Text in another shape is written as it is.
fn exec_from_command(command: &str) -> String {
    let Some((quoted, rest)) = command.rsplit_once("\" ") else {
        return command.to_owned();
    };
    let Some(program) = quoted.strip_prefix('"') else {
        return command.to_owned();
    };
    let mut out = String::from("\"");
    for c in program.chars() {
        if QUOTED_SPECIALS.contains(&c) {
            out.push_str("\\\\");
        }
        if c == '\\' {
            out.push('\\');
        }
        if c == '%' {
            out.push('%');
        }
        out.push(c);
    }
    out.push_str("\" ");
    out.push_str(rest);
    out
}

/// The reverse of [`exec_from_command`]: the command text an `Exec` value stands for.
fn command_from_exec(exec: &str) -> String {
    let Some((quoted, rest)) = exec
        .strip_prefix('"')
        .and_then(|inner| inner.rsplit_once("\" "))
    else {
        return exec.to_owned();
    };
    // First the file's string escape (`\\` is one backslash), then the quoting's (a backslash
    // before a special character), then `%%`.
    let unstringed = quoted.replace("\\\\", "\\");
    let mut program = String::new();
    let mut chars = unstringed.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, chars.peek().copied()) {
            ('\\', Some(next)) if QUOTED_SPECIALS.contains(&next) => {
                chars.next();
                program.push(next);
            }
            ('%', Some('%')) => {
                chars.next();
                program.push('%');
            }
            _ => program.push(c),
        }
    }
    format!("\"{program}\" {rest}")
}

#[cfg(test)]
mod tests;
