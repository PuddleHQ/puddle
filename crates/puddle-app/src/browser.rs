// SPDX-License-Identifier: AGPL-3.0-or-later
//! Opens a web address in the user's default browser so that the browser outlives Puddle.
//!
//! On Windows Puddle and everything it starts run in one kill-on-close job. The opener plugin asks
//! the shell to open the address from Puddle's own process, so a browser that was not running yet
//! starts as a child of Puddle, inside the job, and Puddle's Quit closes the user's browser with
//! all its tabs. Here the shell is asked from a helper (`rundll32 url.dll,FileProtocolHandler`)
//! started outside the job ([`puddle_process::command_outside_job`]), so whatever it starts is in
//! no job of Puddle's. When that helper cannot start (a foreign job forbids breakaway, or the
//! program is missing) the opener plugin is used as before. Other systems use the plugin alone.

use std::fmt::Display;
use std::process::{Command, Stdio};

/// The helper that hands `url` to the shell from outside Puddle's job.
#[cfg(windows)]
fn handler(url: &str) -> Command {
    let mut command = puddle_process::command_outside_job("rundll32");
    command.args(["url.dll,FileProtocolHandler", url]);
    command
}

/// Opens `url` in the default browser: through the helper when this system has one, else (or when
/// it cannot start) through `fallback`, the opener plugin. A failure of `fallback` is returned.
///
/// # Errors
///
/// What `fallback` reported, as text.
pub fn open<E: Display>(
    url: &str,
    fallback: impl FnOnce(&str) -> Result<(), E>,
) -> Result<(), String> {
    // Other systems have no job: the opener plugin alone opens the address.
    #[cfg(windows)]
    let helper = Some(handler(url));
    #[cfg(not(windows))]
    let helper = None;
    open_with(helper, url, fallback)
}

fn open_with<E: Display>(
    helper: Option<Command>,
    url: &str,
    fallback: impl FnOnce(&str) -> Result<(), E>,
) -> Result<(), String> {
    if let Some(mut helper) = helper {
        helper
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        match helper.spawn() {
            Ok(_started) => return Ok(()),
            Err(err) => tracing::warn!(%err, "the browser helper did not start: using the opener"),
        }
    }
    fallback(url).map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests;
