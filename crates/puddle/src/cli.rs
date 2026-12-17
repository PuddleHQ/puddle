// SPDX-License-Identifier: AGPL-3.0-or-later
//! Command-line parsing for the host program, kept apart from `main` so it is unit-testable.

/// What the program should do, decided from its arguments.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// Print the version line.
    Version,
    /// Print usage.
    Help,
    /// Relay stdio to a workspace's SSH endpoint (`ProxyCommand`), see [`crate::cmd::ssh_bridge`].
    SshBridge {
        /// The workspace's endpoint (named pipe or Unix socket path).
        endpoint: std::path::PathBuf,
    },
    /// Say why a workspace has no SSH way in and fail (`ProxyCommand` of an entry with no
    /// endpoint), see [`crate::cmd::ssh_bridge`].
    SshBridgeClosed {
        /// The state that closes it.
        closed: puddle_ssh::Closed,
    },
    /// Check this machine's prerequisites, see [`crate::cmd::doctor`].
    Doctor(crate::cmd::doctor::DoctorArgs),
    /// Copy the data folder's database, settings and workspace list, see [`crate::cmd::backup`].
    Backup(crate::cmd::backup::BackupArgs),
    /// Write a bundle of the logs, versions and settings with secrets cut out, see [`crate::cmd::logs`].
    Logs(crate::cmd::logs::LogsArgs),
    /// Run the host process until asked to stop, see [`crate::cmd::serve`].
    Serve(crate::cmd::serve::ServeArgs),
    /// Add, list, remove or reset a user, see [`crate::cmd::user`].
    User(crate::cmd::user::UserArgs),
    /// Show the activity log's size or delete its old records, see [`crate::cmd::audit`].
    Audit(crate::cmd::audit::AuditArgs),
    /// Show, move or restart the store that keeps secrets, see [`crate::cmd::secrets`].
    VaultAdmin(crate::cmd::secrets::VaultAdminArgs),
}

/// Arguments that don't form a valid command.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum UsageError {
    /// An argument Puddle doesn't know.
    #[error("unknown argument: {0}")]
    UnknownArgument(String),
    /// No command given.
    #[error("no command given")]
    Missing,
    /// An option's value is not one the option takes.
    #[error("{option} must be {expected}, found {value:?}")]
    InvalidValue {
        /// The flag.
        option: &'static str,
        /// What it takes.
        expected: &'static str,
        /// What was given.
        value: String,
    },
    /// An argument is not valid Unicode.
    #[error("argument is not valid Unicode: {0:?}")]
    NotUnicode(String),
    /// A command lacks its argument; holds the usage of that command.
    #[error("missing argument: {0}")]
    MissingArgument(&'static str),
}

/// Usage text for `--help` and for usage errors, with the `serve` command (the `serve` feature).
#[cfg(feature = "serve")]
pub const USAGE: &str = "usage: puddle [--version | --help | doctor [--json] [--no-boot] [--config <path>] [--data-dir <path>] | serve [--config <path>] [--print-config] [--port <n>] [--connection-file <path>] [--data-dir <path>] [--secret-store <store>] [--headless | --no-headless] [--log <filter>] [--remote | --no-remote] [--public-hosts <host,...>] [--workspace-base-domain <domain>] [--listen-interface <ip>] [--listen-port <n>] [--allowed-proxies <ip,...>] [--multi-user | --no-multi-user] | user add|remove|reset [--config <path>] [--data-dir <path>] <name> | user list [--config <path>] [--data-dir <path>] | backup [--config <path>] [--data-dir <path>] <dest> | logs bundle [--output <path>] [--config <path>] [--data-dir <path>] | audit status|prune [--days <n>] [--config <path>] [--data-dir <path>] | secrets status|reset [--yes] [--config <path>] [--data-dir <path>] | secrets migrate --to os|file [--config <path>] [--data-dir <path>] | ssh-bridge <endpoint> | ssh-bridge --closed <direct-ssh-off|not-running|puddle-stopped>]\nserve options and the config file: https://github.com/PuddleHQ/puddle/blob/main/docs/serve.md";

/// Usage text for `--help` and for usage errors. The v0.1 build leaves `serve` out.
#[cfg(not(feature = "serve"))]
pub const USAGE: &str = "usage: puddle [--version | --help | doctor [--json] [--no-boot] [--config <path>] [--data-dir <path>] | user add|remove|reset [--config <path>] [--data-dir <path>] <name> | user list [--config <path>] [--data-dir <path>] | backup [--config <path>] [--data-dir <path>] <dest> | logs bundle [--output <path>] [--config <path>] [--data-dir <path>] | audit status|prune [--days <n>] [--config <path>] [--data-dir <path>] | secrets status|reset [--yes] [--config <path>] [--data-dir <path>] | secrets migrate --to os|file [--config <path>] [--data-dir <path>] | ssh-bridge <endpoint> | ssh-bridge --closed <direct-ssh-off|not-running|puddle-stopped>]";

/// Parse the raw operating-system arguments after the program name.
///
/// # Errors
///
/// [`UsageError::NotUnicode`] for an argument that is not valid Unicode, else as [`parse`].
pub fn parse_os<I>(args: I) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = std::ffi::OsString>,
{
    let args = args
        .into_iter()
        .map(|arg| {
            arg.into_string()
                .map_err(|raw| UsageError::NotUnicode(raw.to_string_lossy().into_owned()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    parse(args)
}

/// Parse the arguments after the program name.
///
/// # Errors
///
/// [`UsageError`] when the arguments are empty or contain anything other than one known flag.
pub fn parse<I, S>(args: I) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut args = args.into_iter();
    let command = match args.next() {
        None => return Err(UsageError::Missing),
        Some(arg) => match arg.as_ref() {
            "--version" | "-V" => Command::Version,
            "--help" | "-h" => Command::Help,
            "ssh-bridge" => return crate::cmd::ssh_bridge::parse(args),
            "doctor" => return crate::cmd::doctor::parse(args),
            "serve" if cfg!(feature = "serve") => return crate::cmd::serve::parse(args),
            "backup" => return crate::cmd::backup::parse(args),
            "logs" => return crate::cmd::logs::parse(args),
            "user" => return crate::cmd::user::parse(args),
            "audit" => return crate::cmd::audit::parse(args),
            "secrets" => return crate::cmd::secrets::parse(args),
            other => return Err(UsageError::UnknownArgument(other.to_owned())),
        },
    };
    match args.next() {
        None => Ok(command),
        Some(extra) => Err(UsageError::UnknownArgument(extra.as_ref().to_owned())),
    }
}

#[cfg(test)]
mod tests;
