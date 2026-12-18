// SPDX-License-Identifier: AGPL-3.0-or-later
//! The report: one line per check, a finding code and the exact fix for each problem, as text for
//! people and as versioned JSON for tools and (later) crash reports.

use std::fmt::Write as _;

use serde::Serialize;

/// Version of the JSON layout. Bump it when a field changes meaning or disappears; adding a
/// field, a check or a finding code doesn't need a bump.
pub const SCHEMA_VERSION: u32 = 1;

/// How one check came out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Fine.
    Ok,
    /// Worth knowing; Puddle works.
    Info,
    /// Puddle works, with a limitation the text explains.
    Warn,
    /// Puddle can't run sandboxes until this is fixed.
    Fail,
    /// Not checked, because an earlier check failed or it doesn't apply.
    Skipped,
}

impl Status {
    fn label(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Fail => "FAIL",
            Self::Skipped => "skip",
        }
    }
}

/// Which check a line belongs to. Stable identifiers for the JSON output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckId {
    /// CPU virtualization in firmware.
    Virtualization,
    /// The hypervisor API (WHP / KVM).
    Hypervisor,
    /// Windows code integrity: HVCI and App Control.
    CodeIntegrity,
    /// The bundled msb runtime: present, permitted, right version.
    Runtime,
    /// Starting the bundled msb at all.
    Launch,
    /// Booting a test microVM.
    TestBoot,
    /// The job object Puddle runs in.
    JobObject,
    /// Software known to keep workspaces from working as expected.
    ProblematicSoftware,
    /// Free space on the drive that holds Puddle's data.
    DiskSpace,
    /// The folders above Puddle's data: can other accounts write in them.
    DataPath,
    /// Whether the data drive and the swap are encrypted.
    DiskEncryption,
    /// The SSH agent on this machine.
    SshAgent,
    /// The Azure CLI (`az`), needed only for Azure DevOps sources.
    AzCli,
    /// Whether the credential store takes a write.
    CredentialStore,
}

impl CheckId {
    /// The title shown in the text report.
    #[must_use]
    pub fn title(self) -> &'static str {
        match self {
            Self::Virtualization => "CPU virtualization",
            Self::Hypervisor => "Hypervisor",
            Self::CodeIntegrity => "Code integrity",
            Self::Runtime => "Bundled runtime",
            Self::Launch => "Runtime starts",
            Self::TestBoot => "Test boot",
            Self::JobObject => "Job object",
            Self::ProblematicSoftware => "Known problematic software",
            Self::DiskSpace => "Disk space",
            Self::DataPath => "Data folder path",
            Self::DiskEncryption => "Disk encryption",
            Self::SshAgent => "SSH agent",
            Self::AzCli => "Azure CLI (az)",
            Self::CredentialStore => "Credential store",
        }
    }
}

/// What a non-ok check found. Stable codes for the JSON output; tools match on these, never on
/// the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Finding {
    /// CPU virtualization is off in the firmware.
    FirmwareVirtualizationOff,
    /// The Windows Hypervisor Platform feature is off.
    WhpNotEnabled,
    /// WHP is on but the hypervisor isn't running.
    HypervisorNotRunning,
    /// The OS is a VM whose host doesn't pass virtualization through.
    NestedVirtualizationOff,
    /// The hypervisor query failed unexpectedly.
    HypervisorQueryFailed,
    /// `/dev/kvm` doesn't exist.
    KvmMissing,
    /// `/dev/kvm` isn't accessible to this user.
    KvmAccessDenied,
    /// No hypervisor API is known for this OS.
    UnsupportedOs,
    /// The runtime's files are missing.
    RuntimeMissing,
    /// The runtime is another version than this build needs.
    RuntimeVersionMismatch,
    /// A runtime file's bytes differ from the ones this Puddle ships with.
    RuntimeDigestMismatch,
    /// The runtime's file can't be read or isn't msb.
    RuntimeUnreadable,
    /// File permissions deny reading or running the runtime.
    RuntimePermissions,
    /// The runtime was accepted by the developer override.
    RuntimeOverridden,
    /// An `AppLocker` or Software Restriction policy blocks msb.
    BlockedByAppLocker,
    /// App Control for Business (WDAC) or Smart App Control blocks msb.
    BlockedByAppControl,
    /// Antivirus flagged msb.
    BlockedByAntivirus,
    /// Process creation was denied although the file permits it: usually EDR.
    ProcessCreationDenied,
    /// A library msb needs is missing.
    DllMissing,
    /// This computer is a virtual machine and the hypervisor isn't usable.
    RunsInVirtualMachine,
    /// Whether CPU virtualization is on couldn't be read.
    VirtualizationUnknown,
    /// msb couldn't be started for another reason.
    LaunchFailed,
    /// msb exited with an error before answering.
    LaunchExited,
    /// msb didn't answer in time.
    LaunchTimedOut,
    /// The test VM didn't boot.
    BootFailed,
    /// The test VM didn't finish in time.
    BootTimedOut,
    /// The VM process couldn't leave this process's job object.
    BootBlockedByJob,
    /// The test boot couldn't be prepared on the host.
    BootSetupFailed,
    /// msb refused the test VM's folder: a Unix socket path under it is too long.
    BootPathTooLong,
    /// msb ran out of room on the drive while booting the test VM.
    BootDiskFull,
    /// msb was denied access to a file or folder while booting the test VM.
    BootAccessDenied,
    /// This process runs in a job that doesn't allow breakaway.
    JobWithoutBreakaway,
    /// Whether this process runs in a job object, and what it allows, couldn't be read.
    JobUnreadable,
    /// The code integrity state couldn't be read.
    CodeIntegrityUnreadable,
    /// A program from the known-problematic list is installed.
    ProblematicSoftwareInstalled,
    /// Whether the known-problematic programs are installed couldn't be read.
    ProblematicSoftwareUnknown,
    /// Free space is under the warning line.
    DiskSpaceLow,
    /// Free space is under the failure line.
    DiskSpaceCritical,
    /// How much room the drive has couldn't be read.
    DiskSpaceUnreadable,
    /// A folder above Puddle's data is writable by other accounts and not sticky.
    DataPathWritable,
    /// A folder above Puddle's data is not a folder or belongs to another user.
    DataPathBlocked,
    /// Another account holds an ACL entry that lets it change a folder above Puddle's data (macOS).
    DataPathAcl,
    /// The folders above Puddle's data couldn't be read.
    DataPathUnreadable,
    /// The drive that holds Puddle's data is not encrypted.
    DiskNotEncrypted,
    /// The swap is not encrypted.
    SwapNotEncrypted,
    /// Whether the disk and swap are encrypted could not be told.
    DiskEncryptionUnknown,
    /// No SSH agent answers where Puddle asks.
    SshAgentMissing,
    /// The SSH agent is locked.
    SshAgentLocked,
    /// The SSH agent holds no keys.
    SshAgentEmpty,
    /// The SSH agent did not answer in time.
    SshAgentSlow,
    /// What answers where Puddle asks for the SSH agent is not one.
    SshAgentUnusable,
    /// No Azure CLI (`az`) is on the search path.
    AzCliMissing,
    /// An Azure CLI (`az`) is there, but `az version` gave no version.
    AzCliUnreadable,
    /// No credential store answers where Puddle keeps its secrets.
    CredentialStoreMissing,
    /// The credential store answers and refuses a write: it is locked.
    CredentialStoreLocked,
    /// The operating system's store works, and this computer has no graphical login session, so
    /// its keyring may be locked after a reboot.
    CredentialStoreNoDesktop,
    /// The file vault's header cannot be read.
    CredentialStoreVaultUnreadable,
    /// `secrets/store.json` cannot be read.
    CredentialStoreRecordUnreadable,
    /// The sealed vault key does not open: a changed machine id, a lost host key or a changed
    /// Secure Boot setting.
    CredentialStoreKeyRejected,
    /// The sealed vault key does not open for another reason (no `systemd-creds`, systemd before
    /// 256, a wrong name, a service that does not answer).
    CredentialStoreKeyUnopenable,
    /// The file vault's key is a plain file in the config folder.
    CredentialStoreKeyFile,
    /// The key was sealed without the TPM2 although a TPM2 device is there: its libraries are
    /// missing.
    CredentialStoreTpmLibrariesMissing,
}

/// One line of the report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Check {
    /// Which check.
    pub id: CheckId,
    /// How it came out.
    pub status: Status,
    /// One line: what was found.
    pub summary: String,
    /// The finding code when the status isn't ok.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finding: Option<Finding>,
    /// The exact fix (for a failure) or what the limitation means (for a warning).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
    /// Raw evidence: an OS error, msb's last output lines.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// What this means for the person, in one or two short sentences: for an ok check what it
    /// protects or makes possible, otherwise what the finding costs them.
    pub impact: String,
    /// What to do about it, in one or two short sentences; `None` when the check is ok. The long
    /// form, with commands and where to look, is the `fix` field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remedy: Option<String>,
}

impl Check {
    pub(crate) fn new(id: CheckId, status: Status, summary: impl Into<String>) -> Self {
        Self {
            id,
            status,
            summary: summary.into(),
            finding: None,
            fix: None,
            detail: None,
            impact: String::new(),
            remedy: None,
        }
    }

    pub(crate) fn finding(mut self, finding: Finding) -> Self {
        self.finding = Some(finding);
        self
    }

    pub(crate) fn fix(mut self, fix: impl Into<String>) -> Self {
        self.fix = Some(fix.into());
        self
    }

    pub(crate) fn detail(mut self, detail: impl Into<String>) -> Self {
        let detail = detail.into();
        if !detail.trim().is_empty() {
            self.detail = Some(detail);
        }
        self
    }
}

/// The whole report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Report {
    /// [`SCHEMA_VERSION`].
    pub schema_version: u32,
    /// The Puddle version that ran the checks.
    pub puddle_version: String,
    /// `windows`, `linux` or `other`.
    pub os: String,
    /// The CPU architecture.
    pub arch: String,
    /// `true` when no check failed.
    pub ok: bool,
    /// The checks, in a fixed order.
    pub checks: Vec<Check>,
    /// How long the checks took, in milliseconds.
    pub elapsed_ms: u64,
}

impl Report {
    /// The checks that failed.
    pub fn failures(&self) -> impl Iterator<Item = &Check> {
        self.checks.iter().filter(|c| c.status == Status::Fail)
    }

    /// The check with this id, if the report has one.
    #[must_use]
    pub fn check(&self, id: CheckId) -> Option<&Check> {
        self.checks.iter().find(|c| c.id == id)
    }

    /// The report as pretty-printed JSON.
    #[must_use]
    pub fn to_json(&self) -> String {
        // A struct of strings, numbers, bools and unit enums always serializes.
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// The report as text for a terminal.
    #[must_use]
    pub fn to_text(&self) -> String {
        let width = self
            .checks
            .iter()
            .map(|c| c.id.title().len())
            .max()
            .unwrap_or(0);
        let mut out = format!(
            "puddle doctor (puddle {}, {} {})\n\n",
            self.puddle_version, self.os, self.arch
        );
        for c in &self.checks {
            // Writing to a String can't fail.
            let _ignored = writeln!(
                out,
                "{:<5} {:<width$}  {}",
                c.status.label(),
                c.id.title(),
                c.summary
            );
            if c.status != Status::Ok {
                push_block(&mut out, "impact:", &c.impact);
                if let Some(remedy) = &c.remedy {
                    push_block(&mut out, "remedy:", remedy);
                }
            }
            if let Some(fix) = &c.fix {
                let label = if c.status == Status::Fail {
                    "fix:"
                } else {
                    "note:"
                };
                push_block(&mut out, label, fix);
            }
            if let Some(detail) = &c.detail {
                push_block(&mut out, "from:", detail);
            }
        }
        let fails = self.failures().count();
        let warns = self
            .checks
            .iter()
            .filter(|c| c.status == Status::Warn)
            .count();
        let secs = self.elapsed_ms / 1000;
        let tenths = self.elapsed_ms % 1000 / 100;
        let verdict = match (fails, warns) {
            (0, 0) => "No problems found.".to_owned(),
            (0, w) => format!("No problems found; {} to know about.", plural(w, "warning")),
            (f, 0) => format!(
                "{} to fix before Puddle can run sandboxes.",
                plural(f, "problem")
            ),
            (f, w) => format!(
                "{} to fix before Puddle can run sandboxes; {}.",
                plural(f, "problem"),
                plural(w, "warning")
            ),
        };
        let _ignored = writeln!(out, "\n{verdict} ({secs}.{tenths} s)");
        out
    }
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

/// How wide the text of a fix or detail block may get before it wraps.
const WRAP: usize = 84;

/// Appends `text` under a check line: the label on the first line, the rest aligned below it.
/// Prose wraps at [`WRAP`] columns; lines that start with two spaces (commands) never wrap.
fn push_block(out: &mut String, label: &str, text: &str) {
    let mut first = true;
    for line in text.lines().flat_map(wrap) {
        let prefix = if first { label } else { "" };
        first = false;
        let _ignored = writeln!(out, "      {prefix:<7} {line}");
    }
}

/// Splits one line at spaces so no piece is longer than [`WRAP`] (a longer word stays whole).
fn wrap(line: &str) -> Vec<String> {
    if line.starts_with("  ") || line.chars().count() <= WRAP {
        return vec![line.to_owned()];
    }
    let mut lines = Vec::new();
    let mut cur = String::new();
    for word in line.split(' ') {
        if !cur.is_empty() && cur.chars().count() + 1 + word.chars().count() > WRAP {
            lines.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(word);
    }
    lines.push(cur);
    lines
}

#[cfg(test)]
mod tests;
