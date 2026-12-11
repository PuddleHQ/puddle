// SPDX-License-Identifier: AGPL-3.0-or-later
//! Carries the plan's environment past the places that drop it: `sudo` and shells that read no
//! login file.
//!
//! The environment reaches processes the agent starts through the sandbox's own environment, and
//! login shells through `ENV_FILE_GUEST`. Two paths lose it: `sudo` resets the environment to a
//! short list, and a terminal that starts a shell without a login (an editor's terminal, `su`,
//! `sudo -i` reaching a non-login `bash`) reads only the shell's own startup file. So the plan also
//! writes a `sudo` keep list and the same exports into the startup files of bash and zsh, in a
//! block between two markers (the files belong to the image, see [`puddle_types::MergeFormat`]).

use puddle_types::{
    FileMode, GuestEnv, GuestFile, GuestPath, MergeEntry, MergeFormat, MergeSpec, guest_path,
};

use super::{GENERATED, PROMPT_NAME_FILE_GUEST, PlanError};
use crate::quote::sh_word;

/// The `sudo` rule that keeps every variable of the plan.
pub const SUDOERS_ENV_GUEST: &str = "/etc/sudoers.d/puddle-env";

/// bash's system-wide startup file for interactive shells (Debian's name).
pub const BASH_RC_GUEST: &str = "/etc/bash.bashrc";

/// zsh's system-wide startup file, read by every zsh.
pub const ZSH_ENV_GUEST: &str = "/etc/zsh/zshenv";

/// Set (and exported) by the block the first time it runs in a process tree. A nested shell
/// finds it and keeps the `PATH` or proxy its caller chose; `sudo` drops it with the rest of the
/// environment, so the block applies again there.
const SHELL_ENV_SENTINEL: &str = "PUDDLE_SHELL_ENV_APPLIED";

/// The user's shell init, mounted read-only by the host (a missing file does nothing).
pub const SHELL_INIT_FILE_GUEST: &str = "/puddle/shell-init/init.sh";

/// Set (not exported) by whichever startup file sources [`SHELL_INIT_FILE_GUEST`] first in a shell
/// process. A login shell reads `/etc/profile.d` and, in Debian's `/etc/profile`, `bash.bashrc`
/// too; each checks this and the init runs once. Not exported on purpose: functions and aliases
/// do not reach a nested shell, so that one has to source the init itself.
pub const SHELL_INIT_LOADED_SENTINEL: &str = "PUDDLE_SHELL_INIT_LOADED";

const SUDOERS_MODE: FileMode = FileMode::new(0o440);

/// The files for `env`: none when it is empty.
pub(super) fn files(env: &GuestEnv) -> Result<Vec<GuestFile>, PlanError> {
    if env.iter().next().is_none() {
        return Ok(Vec::new());
    }
    let keep = env.sudo_keep_line(|_| true);
    let sudoers = GuestFile::new(
        guest_path!(SUDOERS_ENV_GUEST),
        format!("{GENERATED}{keep}").into_bytes(),
    )
    .with_mode(SUDOERS_MODE);
    let exports = env
        .iter()
        .map(|(name, value)| format!("  export {name}={}", sh_word(value)))
        .collect::<Vec<_>>()
        .join("\n");
    let exports = format!(
        "if [ -z \"${{{SHELL_ENV_SENTINEL}:-}}\" ]; then\n  export {SHELL_ENV_SENTINEL}=1\n{exports}\nfi"
    );
    let activate = activates_mise(env);
    let init = shell_init_bash();
    let prompt = prompt_name_bash();
    let bash_hooks: Vec<&str> = activate
        .then_some(MISE_ACTIVATE_BASH)
        .into_iter()
        .chain([init.as_str(), prompt.as_str()])
        .collect();
    let zsh_hooks: Vec<&str> = activate.then_some(MISE_ACTIVATE_ZSH).into_iter().collect();
    let merged = |path: &str, hooks: &[&str]| -> Result<GuestFile, PlanError> {
        let body = hooks
            .iter()
            .fold(exports.clone(), |b, h| format!("{b}\n{h}"));
        let spec = MergeSpec::new(
            MergeFormat::ShellBlock,
            vec![MergeEntry::shell_block(&body)],
        )
        .map_err(|e| shell_error(&e))?;
        let path = GuestPath::new(path).map_err(|e| shell_error(&e))?;
        Ok(GuestFile::merged(path, spec))
    };
    Ok(vec![
        sudoers,
        merged(BASH_RC_GUEST, &bash_hooks)?,
        merged(ZSH_ENV_GUEST, &zsh_hooks)?,
    ])
}

/// Interactive bash: the user's shell init, so a non-login shell (an editor's terminal, `su`) has
/// the variables and functions a login shell has. Zsh gets none: `zshenv` is read by every zsh
/// including scripts, and the init is written for bash and `sh`.
fn shell_init_bash() -> String {
    format!(
        "case $- in *i*) if [ -z \"${{{SHELL_INIT_LOADED_SENTINEL}:-}}\" ] && [ -r {SHELL_INIT_FILE_GUEST} ]; then \
         {SHELL_INIT_LOADED_SENTINEL}=1; . {SHELL_INIT_FILE_GUEST}; fi ;; esac"
    )
}

/// Interactive bash: the workspace name in the prompt, so a non-login shell shows what a login
/// shell does. The file guards itself, so a login shell that reads both runs it once.
fn prompt_name_bash() -> String {
    format!("[ -r {PROMPT_NAME_FILE_GUEST} ] && . {PROMPT_NAME_FILE_GUEST}")
}

/// Interactive bash: mise's prompt hook, so a repository's `[env]` follows `cd`. Skipped while
/// the binary is not downloaded yet; the next terminal finds it.
const MISE_ACTIVATE_BASH: &str =
    "case $- in *i*) command -v mise >/dev/null 2>&1 && eval \"$(mise activate bash)\" ;; esac";

/// The same for zsh, whose `zshenv` every zsh reads, so interactive only.
const MISE_ACTIVATE_ZSH: &str = "if [[ -o interactive ]] && command -v mise >/dev/null 2>&1; then eval \"$(mise activate zsh)\"; fi";

/// Whether interactive shells run mise's hook: the managed layer is on (its data folder is set)
/// and the repository's code is trusted. Without trust mise refuses a repository's `[env]` with
/// an error at every prompt, and the shims already give every process the tools.
fn activates_mise(env: &GuestEnv) -> bool {
    env.get("MISE_DATA_DIR").is_some() && env.get("MISE_TRUSTED_CONFIG_PATHS").is_some()
}

fn shell_error(e: &puddle_types::ValidationError) -> PlanError {
    PlanError::ShellEnv {
        reason: e.to_string(),
    }
}
