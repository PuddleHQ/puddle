// SPDX-License-Identifier: AGPL-3.0-or-later
//! [`MsbSandbox`] itself: a handle needs the SDK's handle of a booted VM, which only a boot makes, so
//! the VM tests (`vm-linux`, `vm-windows`) are what run this file; the coverage gate excuses it whole
//! (`scripts/diff-coverage-exclusions/puddle-compute-msb.txt`).

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};

use microsandbox::sandbox::SandboxRecord;
use microsandbox::{MicrosandboxError, Sandbox as SdkSandbox, SshServer};
use puddle_compute::{ComputeError, ExecOutput, ExecRequest, GuestBoot, Sandbox, SshStream};
use puddle_types::{SandboxName, WorkspaceStatus};
use tokio::sync::OnceCell;

use super::{STOP_TIMEOUT, exec_deadline, spawn_failure, stop_went_unanswered};
use crate::boot::BootId;
use crate::error::{map, runtime};
use crate::runtime::{MsbRuntime, status};

/// A handle to one msb sandbox. Handles from [`puddle_compute::Runtime::create`] and
/// [`puddle_compute::Runtime::start`] own the VM (dropping them kills it); handles from
/// [`puddle_compute::Runtime::get`] don't. A handle belongs to the boot it was made for: after a
/// restart, exec, SSH and stop through it fail with [`ComputeError::StaleHandle`].
pub struct MsbSandbox {
    runtime: MsbRuntime,
    name: SandboxName,
    sdk: SdkSandbox,
    boot: Option<BootId>,
    /// What the agent's ready message said about this boot; `None` for a handle that did not boot
    /// the VM or a message without timings.
    guest_boot: Option<GuestBoot>,
    /// Set when a stop ended the VM by force.
    forced: AtomicBool,
    /// The SSH server every connection of this boot is served with, set up by the first one:
    /// the SDK's server is made to be reused. Setting it up loads the sandbox's host key and
    /// creates it when missing, which the SDK does not do atomically, so a server per
    /// connection let the first connections of a new sandbox race to create the key and all but
    /// one fail with "File exists". Boxed: the SDK server is large and the handle lives in
    /// many futures.
    ssh: OnceCell<Box<SshServer>>,
}

impl std::fmt::Debug for MsbSandbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MsbSandbox")
            .field("name", &self.name)
            .field("boot", &self.boot)
            .field("owns_lifecycle", &self.sdk.owns_lifecycle())
            .finish_non_exhaustive()
    }
}

impl MsbSandbox {
    /// Reads the guest's boot timings from the ready message the SDK's agent connection kept
    /// from this boot's handshake. Best effort: a connection or message the SDK cannot give
    /// leaves them unknown, and a boot never fails for it.
    pub(crate) async fn with_guest_boot(mut self) -> Self {
        self.guest_boot = match self.sdk.client().await.map(|client| client.ready()) {
            Ok(Ok(ready)) => {
                let boot = GuestBoot::from_nanos(
                    ready.boot_time_ns,
                    ready.init_time_ns,
                    ready.ready_time_ns,
                );
                if boot.is_none() {
                    tracing::info!(sandbox = %self.name, boot_time_ns = ready.boot_time_ns, init_time_ns = ready.init_time_ns, ready_time_ns = ready.ready_time_ns, "the guest's ready message carries no boot timings");
                }
                boot
            }
            Ok(Err(e)) => {
                tracing::info!(sandbox = %self.name, error = %e, "the guest's boot timings could not be read");
                None
            }
            Err(e) => {
                tracing::info!(sandbox = %self.name, error = %e, "no agent connection to read the guest's boot timings from");
                None
            }
        };
        self
    }

    pub(crate) fn new(
        runtime: MsbRuntime,
        name: SandboxName,
        sdk: SdkSandbox,
        boot: Option<BootId>,
    ) -> Self {
        Self {
            runtime,
            name,
            sdk,
            boot,
            guest_boot: None,
            forced: AtomicBool::new(false),
            ssh: OnceCell::new(),
        }
    }

    /// The current record, checked to be this handle's boot and running.
    async fn this_boot(&self, op: &'static str) -> Result<SandboxRecord, ComputeError> {
        let record = self
            .runtime
            .record(self.name.as_str())
            .await?
            .ok_or_else(|| ComputeError::NotFound {
                sandbox: self.name.to_string(),
            })?;
        let current = status(record.status_snapshot());
        if current != WorkspaceStatus::Running {
            return Err(ComputeError::InvalidState {
                sandbox: self.name.to_string(),
                op,
                status: current,
            });
        }
        if self.runtime.boot_id(&record).await? != self.boot {
            return Err(ComputeError::StaleHandle {
                sandbox: self.name.to_string(),
            });
        }
        Ok(record)
    }
}

// Every method boxes its future: the SDK's futures are large, and callers nest them (the
// contract suite overflowed a test thread's stack with them inline).
impl Sandbox for MsbSandbox {
    fn stopped_by_force(&self) -> bool {
        self.forced.load(Ordering::Relaxed)
    }

    fn name(&self) -> &SandboxName {
        &self.name
    }

    fn owns_lifecycle(&self) -> bool {
        self.sdk.owns_lifecycle()
    }

    fn guest_boot(&self) -> Option<GuestBoot> {
        self.guest_boot
    }

    fn status(&self) -> impl Future<Output = Result<WorkspaceStatus, ComputeError>> + Send {
        Box::pin(async move {
            let record = self
                .runtime
                .record(self.name.as_str())
                .await?
                .ok_or_else(|| ComputeError::NotFound {
                    sandbox: self.name.to_string(),
                })?;
            Ok(status(record.status_snapshot()))
        })
    }

    fn stop(&self) -> impl Future<Output = Result<(), ComputeError>> + Send {
        Box::pin(async move {
            let record = self
                .runtime
                .record(self.name.as_str())
                .await?
                .ok_or_else(|| ComputeError::NotFound {
                    sandbox: self.name.to_string(),
                })?;
            if status(record.status_snapshot()).is_down() {
                return Ok(());
            }
            if self.runtime.boot_id(&record).await? != self.boot {
                return Err(ComputeError::StaleHandle {
                    sandbox: self.name.to_string(),
                });
            }
            match self
                .runtime
                .sdk(self.sdk.stop_with_timeout(STOP_TIMEOUT))
                .await
            {
                Ok(()) => Ok(()),
                Err(e) if stop_went_unanswered(&e) => {
                    tracing::warn!(sandbox = %self.name, error = %e, "graceful stop got no answer; killing the VM");
                    self.runtime
                        .sdk(self.sdk.kill())
                        .await
                        .map_err(|e| map("kill", self.name.as_str(), e))?;
                    // Down, but not shut down: the caller can ask and tell the user.
                    self.forced.store(true, Ordering::Relaxed);
                    Ok(())
                }
                Err(e) => Err(map("stop", self.name.as_str(), e)),
            }
        })
    }

    fn exec(
        &self,
        request: ExecRequest,
    ) -> impl Future<Output = Result<ExecOutput, ComputeError>> + Send {
        Box::pin(async move {
            self.this_boot("exec").await?;
            let ExecRequest {
                program,
                args,
                env,
                cwd,
                user,
                stdin,
                timeout,
                max_output,
            } = request;
            let env: Vec<(String, String)> = env
                .iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect();
            let call = self.sdk.exec_with(program.clone(), move |mut e| {
                e = e.args(args).envs(env).timeout(timeout).tty(false);
                if let Some(cap) = max_output {
                    e = e.max_output(cap);
                }
                if let Some(cwd) = cwd {
                    e = e.cwd(cwd.as_str());
                }
                if let Some(user) = user {
                    e = e.user(user);
                }
                if stdin.is_empty() {
                    e.stdin_null()
                } else {
                    e.stdin_bytes(stdin)
                }
            });
            let timed_out = || ComputeError::ExecTimeout {
                sandbox: self.name.to_string(),
                program: program.clone(),
                timeout,
            };
            let Ok(result) =
                tokio::time::timeout(exec_deadline(timeout), self.runtime.sdk(call)).await
            else {
                return Err(timed_out());
            };
            match result {
                Ok(output) => {
                    let mut out = ExecOutput::new(
                        output.status().code,
                        output.stdout_bytes().to_vec(),
                        output.stderr_bytes().to_vec(),
                    );
                    out.stdout_truncated = output.stdout_truncated();
                    out.stderr_truncated = output.stderr_truncated();
                    Ok(out)
                }
                Err(MicrosandboxError::ExecTimeout(_)) => Err(timed_out()),
                Err(MicrosandboxError::ExecFailed(failure)) => {
                    spawn_failure(&failure).ok_or_else(|| runtime("exec", &failure.message))
                }
                Err(e) => Err(map("exec", self.name.as_str(), e)),
            }
        })
    }

    fn serve_ssh<S: SshStream>(
        &self,
        stream: S,
    ) -> impl Future<Output = Result<(), ComputeError>> + Send {
        Box::pin(async move {
            self.this_boot("serve ssh for").await?;
            let server = self
                .ssh
                .get_or_try_init(|| async {
                    let ssh = self.runtime.config().ssh.clone();
                    let ops = self.sdk.ssh();
                    self.runtime
                        .sdk(ops.server_with(move |mut o| {
                            for key in ssh.authorized_keys {
                                o = o.authorized_key(key);
                            }
                            match ssh.inactivity_timeout {
                                Some(t) => o.inactivity_timeout(t),
                                None => o.disable_inactivity_timeout(),
                            }
                        }))
                        .await
                        .map(Box::new)
                })
                .await
                .map_err(|e| runtime("serve ssh", &e))?;
            self.runtime
                .sdk(server.serve_connection(stream))
                .await
                .map_err(|e| runtime("serve ssh", &e))
        })
    }
}
