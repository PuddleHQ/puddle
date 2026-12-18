// SPDX-License-Identifier: AGPL-3.0-or-later
use std::future::Future;

use super::*;

#[test]
fn the_default_checkout_rule_names_the_folder_and_what_is_wrong() {
    let dir = tempfile::tempdir().unwrap();
    let err = crate::fake::FakeRuntime::default()
        .check_checkout(dir.path())
        .unwrap_err();
    let reason = err.to_string();
    assert!(matches!(err, ComputeError::InvalidSpec { .. }), "{reason}");
    assert!(
        reason.contains(&format!("the checkout {} ", dir.path().display())),
        "{reason}"
    );
}

#[test]
fn info_names_parse_only_when_valid() {
    let ours = SandboxInfo {
        name: "box".into(),
        status: WorkspaceStatus::Running,
        puddle_owned: true,
        root_disk: None,
        routes: Vec::new(),
        volume_mounts: Vec::new(),
    };
    assert_eq!(ours.sandbox_name().unwrap().as_str(), "box");
    let foreign = SandboxInfo {
        name: "Foreign_Box".into(),
        status: WorkspaceStatus::Stopped,
        puddle_owned: false,
        root_disk: None,
        routes: Vec::new(),
        volume_mounts: Vec::new(),
    };
    assert!(foreign.sandbox_name().is_none());
    let vol = VolumeInfo {
        name: "ws-a".into(),
        size: DiskSize::mib(1),
        used: None,
        holder: None,
    };
    assert_eq!(vol.volume_name().unwrap().as_str(), "ws-a");
    let vol = VolumeInfo {
        name: "Bad".into(),
        ..vol
    };
    assert!(vol.volume_name().is_none());
}

#[test]
fn image_env_last_value_wins() {
    let c = ImageConfig {
        env: vec![
            ("PATH".into(), "/a".into()),
            ("X".into(), "1".into()),
            ("PATH".into(), "/b".into()),
        ],
        ..ImageConfig::default()
    };
    assert_eq!(c.env_var("PATH"), Some("/b"));
    assert_eq!(c.env_var("NOPE"), None);
}

#[test]
fn guest_boot_reads_the_three_times_and_ignores_an_agent_that_sent_none() {
    use std::time::Duration;
    let boot = GuestBoot::from_nanos(210_000_000, 35_000_000, 480_000_000).unwrap();
    assert_eq!(boot.kernel, Duration::from_millis(210));
    assert_eq!(boot.init, Duration::from_millis(35));
    assert_eq!(boot.ready, Duration::from_millis(480));
    assert_eq!(GuestBoot::from_nanos(0, 0, 0), None);
}

/// A handle that implements only what the trait requires, so it takes every default.
struct Bare(SandboxName);

impl Sandbox for Bare {
    fn name(&self) -> &SandboxName {
        &self.0
    }

    fn owns_lifecycle(&self) -> bool {
        false
    }

    fn status(&self) -> impl Future<Output = Result<WorkspaceStatus, ComputeError>> + Send {
        std::future::pending()
    }

    fn stop(&self) -> impl Future<Output = Result<(), ComputeError>> + Send {
        std::future::pending()
    }

    fn exec(
        &self,
        _request: ExecRequest,
    ) -> impl Future<Output = Result<ExecOutput, ComputeError>> + Send {
        std::future::pending()
    }

    fn serve_ssh<S: SshStream>(
        &self,
        _stream: S,
    ) -> impl Future<Output = Result<(), ComputeError>> + Send {
        std::future::pending()
    }
}

#[test]
fn a_handle_that_does_not_say_has_no_guest_boot_times() {
    let bare = Bare(SandboxName::new("bare").unwrap());
    assert_eq!(bare.guest_boot(), None);
    assert!(!bare.stopped_by_force());
}
