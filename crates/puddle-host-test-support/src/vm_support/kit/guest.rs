// SPDX-License-Identifier: AGPL-3.0-or-later
//! The part of [`PackageKit`] that runs scripts in a guest: needs a booted VM, so the
//! coverage gate excuses this file as a whole
//! (`scripts/diff-coverage-exclusions/puddle-host-test-support.txt`); the kit's files, cache and
//! fake-website answers are in `kit.rs`.
#![expect(
    clippy::print_stderr,
    reason = "VM test: what the guest said goes to the log"
)]

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use puddle_compute::{ExecRequest, Runtime, Sandbox};
use puddle_types::WorkspaceId;

use super::{KIT_HOST, PackageKit, save};
use crate::vm_support::VmHost;

impl PackageKit {
    /// Installs the packages in `workspace` and runs `check` (a guest command that fails when they
    /// are not usable); returns what `check` printed. The workspace must allow [`KIT_HOST`] and, for
    /// a cold run, the mirror.
    pub async fn install(&self, vm: &VmHost, workspace: &WorkspaceId, check: &str) -> String {
        let note = format!(
            " (live third party: {}; an outage there fails this test)",
            self.mirror
        );
        if self.bytes.lock().unwrap().is_some() {
            let (code, out, err) = self.unpack_and_install(vm, workspace).await;
            let (checked, said, _) =
                exec(vm, workspace, check, Duration::from_secs(60), false).await;
            if code == 0 && checked == 0 {
                return said;
            }
            eprintln!(
                "the cached kit did not install (exit {code}, check {checked}); using the mirror: {out}{err}{said}"
            );
        }
        // Cold, or the cached kit did not fit this image: download from the mirror, keep the files
        // for the next run and install them the way a warm run does.
        let (code, packed, err) = exec(
            vm,
            workspace,
            &self.flavour.build(self.packages),
            Duration::from_secs(300),
            true,
        )
        .await;
        assert_eq!(
            code, 0,
            "the packages could not be fetched{note}: {packed}{err}"
        );
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(packed.trim())
            .unwrap_or_else(|e| panic!("the kit came out of the guest unreadable: {e}"));
        if let Some(file) = &self.file {
            save(file, &bytes);
        }
        *self.bytes.lock().unwrap() = Some(Arc::new(bytes));
        let (code, out, err) = self.unpack_and_install(vm, workspace).await;
        assert_eq!(code, 0, "the packages did not install{note}: {out}{err}");
        let (code, said, err) = exec(vm, workspace, check, Duration::from_secs(60), false).await;
        assert_eq!(code, 0, "the packages are not usable{note}: {said}{err}");
        said
    }

    async fn unpack_and_install(
        &self,
        vm: &VmHost,
        workspace: &WorkspaceId,
    ) -> (i32, String, String) {
        let script = format!(
            "rm -rf /root/kit && mkdir -p /root/kit && cd /root/kit
             {{ curl -fsS --max-time 120 -o kit.tar http://{KIT_HOST}/kit.tar 2>/dev/null \
                || wget -qO kit.tar http://{KIT_HOST}/kit.tar; }} || {{ echo 'kit download failed'; exit 1; }}
             tar -xf kit.tar && rm kit.tar || {{ echo 'kit unpack failed'; exit 1; }}
             {}",
            self.flavour.install()
        );
        exec(vm, workspace, &script, Duration::from_secs(180), false).await
    }
}

/// Runs `script` as root in the guest (with the workspace's proxy settings): exit code, stdout,
/// stderr. A script that does not finish in `timeout` fails the test.
async fn exec(
    vm: &VmHost,
    workspace: &WorkspaceId,
    script: &str,
    timeout: Duration,
    whole: bool,
) -> (i32, String, String) {
    let handle = vm.runtime.get(&workspace.sandbox_name()).await.unwrap();
    let mut request = ExecRequest::sh(format!(
        "cd && exec sh -l -c '{}'",
        script.replace('\'', "'\\''")
    ))
    .as_user("root")
    .with_timeout(timeout);
    if whole {
        // The kit comes out of the guest as one base64 stdout of tens of MiB; the default cap
        // (256 KiB) would cut it and `apt` would then read a truncated .deb.
        request = request.uncapped();
    }
    let out = handle
        .exec(request)
        .await
        .unwrap_or_else(|e| panic!("the guest script did not finish: {e}\n{script}"));
    assert!(
        !out.stdout_truncated,
        "the guest's stdout was cut at the exec cap: {script}"
    );
    (
        out.status.code,
        out.stdout_text().to_string(),
        out.stderr_text().to_string(),
    )
}
