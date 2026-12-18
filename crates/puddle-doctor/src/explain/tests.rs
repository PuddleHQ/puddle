// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

/// Every finding, as [`finding_text`] sorts them.
const ALL: [Finding; 62] = [
    Finding::FirmwareVirtualizationOff,
    Finding::WhpNotEnabled,
    Finding::HypervisorNotRunning,
    Finding::NestedVirtualizationOff,
    Finding::RunsInVirtualMachine,
    Finding::VirtualizationUnknown,
    Finding::HypervisorQueryFailed,
    Finding::KvmMissing,
    Finding::KvmAccessDenied,
    Finding::UnsupportedOs,
    Finding::RuntimeMissing,
    Finding::RuntimeVersionMismatch,
    Finding::RuntimeDigestMismatch,
    Finding::RuntimeUnreadable,
    Finding::RuntimePermissions,
    Finding::RuntimeOverridden,
    Finding::BlockedByAppLocker,
    Finding::BlockedByAppControl,
    Finding::BlockedByAntivirus,
    Finding::ProcessCreationDenied,
    Finding::DllMissing,
    Finding::LaunchFailed,
    Finding::LaunchExited,
    Finding::LaunchTimedOut,
    Finding::BootFailed,
    Finding::BootTimedOut,
    Finding::BootBlockedByJob,
    Finding::BootSetupFailed,
    Finding::BootPathTooLong,
    Finding::BootDiskFull,
    Finding::BootAccessDenied,
    Finding::JobWithoutBreakaway,
    Finding::JobUnreadable,
    Finding::CodeIntegrityUnreadable,
    Finding::ProblematicSoftwareInstalled,
    Finding::ProblematicSoftwareUnknown,
    Finding::DiskSpaceLow,
    Finding::DiskSpaceCritical,
    Finding::DiskSpaceUnreadable,
    Finding::DataPathWritable,
    Finding::DataPathBlocked,
    Finding::DataPathAcl,
    Finding::DataPathUnreadable,
    Finding::DiskNotEncrypted,
    Finding::SwapNotEncrypted,
    Finding::DiskEncryptionUnknown,
    Finding::SshAgentMissing,
    Finding::SshAgentLocked,
    Finding::SshAgentEmpty,
    Finding::SshAgentSlow,
    Finding::SshAgentUnusable,
    Finding::AzCliMissing,
    Finding::AzCliUnreadable,
    Finding::CredentialStoreMissing,
    Finding::CredentialStoreLocked,
    Finding::CredentialStoreNoDesktop,
    Finding::CredentialStoreVaultUnreadable,
    Finding::CredentialStoreRecordUnreadable,
    Finding::CredentialStoreKeyRejected,
    Finding::CredentialStoreKeyUnopenable,
    Finding::CredentialStoreKeyFile,
    Finding::CredentialStoreTpmLibrariesMissing,
];

/// Every check, for the texts of a pass and of a check that did not run.
const CHECKS: [CheckId; 14] = [
    CheckId::Virtualization,
    CheckId::Hypervisor,
    CheckId::CodeIntegrity,
    CheckId::Runtime,
    CheckId::Launch,
    CheckId::TestBoot,
    CheckId::JobObject,
    CheckId::ProblematicSoftware,
    CheckId::DiskSpace,
    CheckId::DataPath,
    CheckId::DiskEncryption,
    CheckId::SshAgent,
    CheckId::AzCli,
    CheckId::CredentialStore,
];

/// At most two short sentences.
fn assert_short(what: &str, text: &str) {
    assert!(!text.trim().is_empty(), "{what}: empty");
    assert!(text.chars().count() <= 170, "{what}: {text}");
    assert!(text.ends_with('.'), "{what}: {text}");
    assert!(text.matches(". ").count() <= 1, "{what}: {text}");
}

#[test]
fn every_check_says_what_a_pass_and_a_skip_mean_in_short() {
    for id in CHECKS {
        assert_short(&format!("{id:?} ok"), ok_impact(id));
        assert_short(&format!("{id:?} skipped"), skipped_impact(id));
    }
    assert_short("skipped remedy", SKIPPED_REMEDY);
    assert_short("unworded impact", UNWORDED.0);
    assert_short("unworded remedy", UNWORDED.1);
}

#[test]
fn every_finding_is_worded_by_the_function_it_is_sent_to() {
    for os in [Os::Windows, Os::Linux, Os::MacOs, Os::Other] {
        for finding in ALL {
            let (impact, remedy) = finding_text(os, finding);
            assert_ne!((impact, remedy), UNWORDED, "{finding:?} on {os:?}");
            assert_short(&format!("{finding:?} impact"), impact);
            assert_short(&format!("{finding:?} remedy"), remedy);
        }
    }
}

#[test]
fn a_problem_without_words_gets_the_generic_ones_and_never_an_empty_line() {
    let mut check = Check::new(CheckId::DiskSpace, Status::Warn, "s");
    explain(Os::Linux, &mut check);
    assert_eq!(check.impact, UNWORDED.0);
    assert_eq!(check.remedy.as_deref(), Some(UNWORDED.1));
    // Each area function words only its own findings.
    assert_eq!(machine(Finding::DiskSpaceLow), UNWORDED);
    assert_eq!(runtime(Finding::DiskSpaceLow), UNWORDED);
    assert_eq!(storage(Os::Linux, Finding::KvmMissing), UNWORDED);
    assert_eq!(
        ssh_azure_and_store(Os::Linux, Finding::KvmMissing),
        UNWORDED
    );
}

#[test]
fn the_no_desktop_remedy_names_the_serve_command_only_in_a_build_that_has_it() {
    assert!(no_desktop_remedy(true).contains("puddle serve --headless"));
    let without = no_desktop_remedy(false);
    assert!(
        !without.contains("puddle serve") && !without.contains("--headless"),
        "{without}"
    );
}
