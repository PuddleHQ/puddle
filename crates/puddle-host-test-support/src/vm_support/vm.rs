// SPDX-License-Identifier: AGPL-3.0-or-later
//! The part of the VM harness that needs a real msb runtime and a booted guest: the host on msb, the
//! commands run in a guest, the kill of a VM. Nothing here runs on a machine without a VM (the VM
//! lanes run it), so the coverage gate excuses this file as a whole
//! (`scripts/diff-coverage-exclusions/puddle-host-test-support.txt`); what can run anywhere is in `mod.rs`.
#![expect(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    reason = "VM test: a failed step fails the test; measurements go to stderr"
)]
#![expect(
    clippy::indexing_slicing,
    reason = "VM test: JSON read from the API, a missing key fails the test"
)]

use std::sync::Arc;
use std::time::Duration;

use puddle_compute::{ExecRequest, Runtime, Sandbox};
use puddle_compute_msb::{MsbConfig, MsbRuntime};
use puddle_host::{
    Host, HostConfig, HostError, HostOptions, RuntimeFactory, RuntimeInputs, START_STEPS, prepare,
};
use puddle_secrets::MemoryStore;
use puddle_store::{Actor, Effect, NewRule, Pattern, Scope};
use puddle_test_kit::eventually;
use puddle_types::WorkspaceId;
use puddle_vm_tests::{Settings, VmEnv, test_owner};
use serde_json::json;

use super::{
    DOCKER_PRELUDE, GithubInternet, HarnessPlatform, assert_whole, github_internet, harness_config,
    split_word,
};

/// Opens msb over the harness's private home and runtime pair.
pub struct HarnessFactory {
    settings: Settings,
    msb: std::path::PathBuf,
    libkrunfw: std::path::PathBuf,
    opened: std::sync::Mutex<Option<MsbRuntime>>,
}

impl RuntimeFactory for HarnessFactory {
    type Runtime = MsbRuntime;

    async fn open(&self, inputs: RuntimeInputs<'_>) -> Result<MsbRuntime, HostError> {
        let config = MsbConfig::new(
            self.settings.home(),
            &self.msb,
            &self.libkrunfw,
            inputs.guest_share,
        )
        .with_protected_dir(inputs.data)
        .with_registry_proxy(inputs.pull_proxy.expose())
        .with_registry_roots(inputs.registry_roots)
        .with_runtime_log_level(self.settings.msb_log_level.clone())
        .with_keep_logs_dir(self.settings.kept_logs());
        let config = match inputs.ssh_login_key {
            Some(key) => config.with_ssh_key(key),
            None => config,
        };
        let runtime = MsbRuntime::open(config).await?;
        *self.opened.lock().unwrap() = Some(runtime.clone());
        Ok(runtime)
    }
}

/// [`start_vm_host_config`] on a fake `github.com`: the host clones from it, never from the real
/// one. Keep the returned internet alive while the host runs.
pub async fn start_vm_host_github(tag: &str) -> (VmHost, GithubInternet) {
    let net = github_internet(crate::support::named_id_options()).await;
    let vm = start_vm_host_platform(tag, net.options.clone(), &net.platform, |_| {}).await;
    (vm, net)
}

/// A host on a real msb runtime in the test's own scratch home.
pub struct VmHost {
    pub host: Host<MsbRuntime>,
    pub runtime: MsbRuntime,
    pub settings: Settings,
    /// The host's data folder.
    pub root: std::path::PathBuf,
    /// Where the host keeps the values of secrets: never the machine's own credential store.
    pub secrets: Arc<MemoryStore>,
    /// What the host was started with, so [`restart_vm_host`] starts the same host again.
    launch: Box<Launch>,
}

/// The configuration (after the test's tweak), options and platform a [`VmHost`] started with.
#[derive(Clone)]
struct Launch {
    config: HostConfig,
    options: HostOptions,
    platform: HarnessPlatform,
}

/// Starts a host over its own store and workspace folder, named by `tag` (a few characters), so
/// what one test creates (an identity, a rule, a workspace) is never in another's host. Tests of
/// one binary share the run's prefix, and a host over a shared folder reads the identities an
/// earlier test left.
pub async fn start_vm_host(tag: &str) -> VmHost {
    start_vm_host_with(tag, crate::support::named_id_options()).await
}

pub async fn start_vm_host_with(tag: &str, options: HostOptions) -> VmHost {
    start_vm_host_config(tag, options, |_| {}).await
}

/// [`start_vm_host_with`] with `tweak` applied to the host's configuration first.
pub async fn start_vm_host_config(
    tag: &str,
    options: HostOptions,
    tweak: impl FnOnce(&mut HostConfig),
) -> VmHost {
    start_vm_host_platform(tag, options, &HarnessPlatform::default(), tweak).await
}

/// [`start_vm_host_config`] over `platform` (a host that reports corporate roots, say).
pub async fn start_vm_host_platform(
    tag: &str,
    options: HostOptions,
    platform: &HarnessPlatform,
    tweak: impl FnOnce(&mut HostConfig),
) -> VmHost {
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .try_init();
    let settings = Settings::from_lookup(|var| std::env::var(var).ok()).expect("VM test settings");
    let pair = settings.prepare().expect("msb runtime pair");
    super::share_image_cache(
        &settings.home(),
        std::env::var_os("PUDDLE_VM_IMAGE_CACHE").map(std::path::PathBuf::from),
    );
    let root = settings
        .claim_scratch_home(tag, &test_owner())
        .expect("one scratch home tag per test");
    std::fs::create_dir_all(&root).unwrap();
    let agent = std::path::PathBuf::from(
        std::env::var_os("PUDDLE_AGENT_BIN")
            .expect("PUDDLE_AGENT_BIN: the static puddle-agent (ci/build-agent.sh)"),
    );
    let mut config = harness_config(&settings, &pair, &root, agent);
    tweak(&mut config);
    let launch_config = config.clone();
    let factory = HarnessFactory {
        settings: settings.clone(),
        msb: pair.msb.clone(),
        libkrunfw: pair.libkrunfw.clone(),
        opened: std::sync::Mutex::new(None),
    };
    let prepared = prepare(config, platform).unwrap();
    let secrets = Arc::new(MemoryStore::new());
    let mut options = options;
    options.secret_store = Some(secrets.clone());
    let launch = Box::new(Launch {
        config: launch_config,
        options: options.clone(),
        platform: platform.clone(),
    });
    let host = Host::start(prepared, &factory, options)
        .await
        .expect("the host starts");
    assert_eq!(host.steps(), START_STEPS);
    let runtime = factory.opened.lock().unwrap().clone().unwrap();
    VmHost {
        host,
        runtime,
        settings,
        root,
        secrets,
        launch,
    }
}

/// Quits `vm`'s host and starts a new one over the same data folder and runtime, as a quit and a
/// launch of Puddle do (or a reboot of the computer): the sandboxes stay in the runtime, stopped.
/// The new host has the options, platform and configuration the old one started with.
pub async fn restart_vm_host(vm: VmHost) -> VmHost {
    let VmHost {
        host,
        settings,
        root,
        secrets,
        launch,
        ..
    } = vm;
    let down = host.shutdown().await;
    assert!(down.sandboxes.all_stopped(), "{down:?}");
    drop(host);
    let pair = settings.prepare().expect("msb runtime pair");
    let factory = HarnessFactory {
        settings: settings.clone(),
        msb: pair.msb.clone(),
        libkrunfw: pair.libkrunfw.clone(),
        opened: std::sync::Mutex::new(None),
    };
    let prepared = prepare(launch.config.clone(), &launch.platform).unwrap();
    let host = Host::start(prepared, &factory, launch.options.clone())
        .await
        .expect("the host starts again");
    let runtime = factory.opened.lock().unwrap().clone().unwrap();
    VmHost {
        host,
        runtime,
        settings,
        root,
        secrets,
        launch,
    }
}

/// Runs `script` as root in the guest and returns what it printed; fails the test if it fails.
pub async fn guest(runtime: &MsbRuntime, sandbox: &WorkspaceId, script: &str) -> String {
    guest_within(runtime, sandbox, script, Duration::from_secs(120)).await
}

/// [`guest`] with its own time limit, for a script that may take longer than two minutes.
pub async fn guest_within(
    runtime: &MsbRuntime,
    sandbox: &WorkspaceId,
    script: &str,
    timeout: Duration,
) -> String {
    guest_with_third_party(runtime, sandbox, script, timeout, None).await
}

/// [`guest`] for a script that reaches a live third party on purpose (`hosts`, for example a
/// package mirror): a timeout or a failure then says that host is the thing to check.
pub async fn guest_live(
    runtime: &MsbRuntime,
    sandbox: &WorkspaceId,
    script: &str,
    hosts: &str,
) -> String {
    guest_with_third_party(
        runtime,
        sandbox,
        script,
        Duration::from_secs(120),
        Some(hosts),
    )
    .await
}

async fn guest_with_third_party(
    runtime: &MsbRuntime,
    sandbox: &WorkspaceId,
    script: &str,
    timeout: Duration,
    hosts: Option<&str>,
) -> String {
    let note = hosts.map_or_else(String::new, |h| {
        format!(" (this test reaches the live third party {h}; an outage there fails it)")
    });
    let handle = runtime.get(&sandbox.sandbox_name()).await.unwrap();
    let out = handle
        .exec(
            ExecRequest::sh(script)
                .as_user("root")
                .with_timeout(timeout),
        )
        .await
        .map_err(|e| format!("the guest script failed to finish: {e}{note}\n{script}"))
        .unwrap();
    assert_whole(&out, script);
    assert!(
        out.status.success(),
        "{script}\n{}{}{note}",
        out.stdout_text(),
        out.stderr_text()
    );
    format!("{}{}", out.stdout_text(), out.stderr_text())
}

/// Filesystems that are not disk: the token search prunes these by mount type, never by folder
/// name, so a `dev/` or `proc/` folder anywhere else is still searched.
const PSEUDO_FS: &str = "proc|sysfs|devtmpfs|devpts|cgroup|cgroup2|mqueue|securityfs|debugfs|tracefs|binfmt_misc|configfs|fusectl|pstore|bpf|autofs|hugetlbfs|selinuxfs";

/// Where the control plants the first token: a plain file, a nested `dev/proc/sys` folder, the
/// tmpfs under `/dev/shm`, and the `Authorization` base64 form.
const PLANTED_FILES: [&str; 4] = [
    "/root/planted.txt",
    "/root/dev/proc/sys/planted-nested.txt",
    "/dev/shm/planted-shm.txt",
    "/root/planted-b64.txt",
];

/// The guest holds none of `tokens`: not in any process's environment or command line, not in any
/// file of the disk, neither plain nor in the two base64 forms a Git `Authorization` header takes.
/// The control comes first: the first token planted in a file and in a process's environment must
/// be found, or the search proves nothing.
pub async fn assert_guest_holds_no_token(vm: &VmHost, sandbox: &WorkspaceId, tokens: &[&str]) {
    let first = tokens.first().expect("at least one token to look for");
    let patterns = tokens.iter().fold(String::new(), |mut out, token| {
        use std::fmt::Write as _;
        let _ = write!(
            out,
            "w={w}; printf '%s\\n' \"$w\" \"$(printf 'x-access-token:%s' \"$w\" | base64 -w0)\" \"$(printf '%s' \"$w\" | base64 -w0)\" >> /dev/shm/.p; ",
            w = split_word(token)
        );
        out
    });
    let search = format!(
        "rm -f /dev/shm/.p; {patterns}\
         echo procs=$(cat /proc/[0-9]*/environ /proc/[0-9]*/cmdline 2>/dev/null | tr '\\0' '\\n' | grep -cFf /dev/shm/.p); \
         echo files=$(while read -r _ mp fs _; do case $fs in {PSEUDO_FS}) ;; *) \
         find \"$mp\" -xdev -type f ! -path /dev/shm/.p -exec grep -laFf /dev/shm/.p {{}} + 2>/dev/null;; esac; done </proc/mounts | tr '\\n' ' '); \
         rm -f /dev/shm/.p; echo done"
    );
    let planted = format!(
        "w={w}; printf '%s\\n' \"$w\" > /root/planted.txt; \
         mkdir -p /root/dev/proc/sys /dev/shm; \
         printf '%s\\n' \"$w\" > /root/dev/proc/sys/planted-nested.txt; \
         printf '%s\\n' \"$w\" > /dev/shm/planted-shm.txt; \
         printf 'x-access-token:%s' \"$w\" | base64 -w0 > /root/planted-b64.txt; \
         env PLANTED=\"$w\" sleep 120 & pid=$!; sleep 1; {search}; kill $pid; \
         rm -rf /root/planted.txt /root/planted-b64.txt /root/dev /dev/shm/planted-shm.txt",
        w = split_word(first)
    );
    let control = guest_within(&vm.runtime, sandbox, &planted, Duration::from_secs(600)).await;
    assert!(
        !control.contains("procs=0"),
        "the search must find a planted token in a process: {control}"
    );
    for planted in PLANTED_FILES {
        assert!(
            control.contains(planted),
            "the search must find a token planted at {planted}: {control}"
        );
    }
    let found = guest_within(&vm.runtime, sandbox, &search, Duration::from_secs(600)).await;
    assert!(
        found.contains("procs=0"),
        "a token is in a process: {found}"
    );
    assert!(
        found.contains("files= done") || found.contains("files=\ndone"),
        "a token is on the guest's disk: {found}"
    );
}

/// Runs `script` in a login shell as `user`, the way a terminal of the workspace does and
/// returns its exit code and what it printed. The script is an argument, not stdin, so a tool that
/// reads stdin cannot eat the rest of it.
pub async fn guest_as(
    runtime: &MsbRuntime,
    sandbox: &WorkspaceId,
    user: &str,
    script: &str,
    timeout: Duration,
) -> (i32, String) {
    let handle = runtime.get(&sandbox.sandbox_name()).await.unwrap();
    let out = handle
        .exec(
            ExecRequest::sh(format!(
                "cd && exec sh -l -c '{}'",
                script.replace('\'', "'\\''")
            ))
            .as_user(user)
            .with_timeout(timeout),
        )
        .await
        .unwrap_or_else(|e| panic!("the guest script did not finish: {e}\n{script}"));
    assert_whole(&out, script);
    (
        out.status.code,
        format!("{}{}", out.stdout_text(), out.stderr_text()),
    )
}

/// Kills the VM of `sandbox` the hard way (no shutdown, no flush), the way a crash or a power cut
/// of the VMM would, and waits until the runtime sees it down.
pub async fn kill_vm(runtime: &MsbRuntime, settings: &Settings, sandbox: &WorkspaceId) {
    let harness = VmEnv::new(settings.clone()).await.unwrap();
    let pid = harness
        .process_id_of(sandbox.as_str())
        .await
        .expect("msb records the VM pid");
    let status = if cfg!(windows) {
        std::process::Command::new("taskkill")
            .args(["/F", "/PID", &pid.to_string()])
            .status()
    } else {
        std::process::Command::new("kill")
            .args(["-9", &pid.to_string()])
            .status()
    };
    assert!(status.unwrap().success(), "killing VM process {pid}");
    puddle_test_kit::eventually_async(
        "the VM down after the kill",
        Duration::from_secs(60),
        || async {
            let status = runtime
                .list()
                .await
                .unwrap()
                .into_iter()
                .find(|s| s.name == sandbox.as_str())
                .map(|s| s.status);
            if status.is_some_and(puddle_types::WorkspaceStatus::is_down) {
                Ok(())
            } else {
                Err(format!("still {status:?}"))
            }
        },
    )
    .await;
}

/// `create_workspace` with `extra` fields (an image, a memory size) in the request.
pub async fn create_workspace_from(
    vm: &VmHost,
    api: &crate::support::Api,
    tag: &str,
    allowed: &[&str],
    extra: serde_json::Value,
) -> WorkspaceId {
    let name = format!("{}-{tag}", vm.settings.prefix.as_str());
    let workspace = WorkspaceId::new(&name).unwrap();
    for site in allowed {
        puddle_store::testing::own(vm.host.store(), &workspace);
        vm.host
            .store()
            .as_user(puddle_store::UserId::OWNER)
            .add_rule(&NewRule {
                scope: Scope::Workspace(workspace.clone()),
                pattern: Pattern::parse(site).unwrap(),
                effect: Effect::Allow,
                expires_at: None,
                created_by: Actor::Cli,
            })
            .unwrap();
    }
    let mut events = api.events().await;
    let reply = api
        .post("/api/workspaces", &{
            let mut body = extra;
            body["name"] = json!(name);
            body.to_string()
        })
        .await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    // The host dedupes a name another test of the run holds (`<name>-2`). Waiting for the end of
    // `<name>` then never returns: say so now.
    let named = reply.json()["id"].as_str().map(str::to_owned);
    assert_eq!(
        named.as_deref(),
        Some(name.as_str()),
        "the host made workspace {named:?}, not {name}: another test of this run holds the name, so give this one a tag no other test uses"
    );
    let name: &'static str = Box::leak(name.into_boxed_str());
    let end = events
        .until(crate::support::ended(name), Duration::from_secs(600))
        .await;
    assert_eq!(end["step"], "done", "{end}");
    workspace
}

/// Runs `script` as `agent` (the session user) with [`DOCKER_PRELUDE`] first.
pub async fn as_agent(vm: &VmHost, workspace: &WorkspaceId, script: &str) -> (i32, String) {
    guest_as(
        &vm.runtime,
        workspace,
        "agent",
        &format!("{DOCKER_PRELUDE}{script}"),
        Duration::from_secs(180),
    )
    .await
}

/// The number of allowed connection records to `host:port` in the audit.
pub fn allowed_connections(vm: &VmHost, host: &str, port: u16) -> usize {
    vm.host
        .store()
        .audit_lines(0, 100_000)
        .unwrap()
        .iter()
        .filter(|(_, line)| {
            let record: serde_json::Value = serde_json::from_str(line).unwrap_or_default();
            record["type"] == "connection"
                && record["host"] == host
                && record["port"] == port
                && record["decision"] == "allow"
        })
        .count()
}

/// Waits until the audit holds more allowed connection records to `host:port` than `before`.
///
/// The proxy writes a connection's record when the connection ends, which is after the guest
/// tool that opened it has exited and the test has read its output, so reading the audit
/// right away races the proxy's write.
pub async fn wait_for_connection_record(vm: &VmHost, host: &str, port: u16, before: usize) {
    eventually(
        &format!("a connection record for {host}:{port}"),
        Duration::from_secs(20),
        || {
            if allowed_connections(vm, host, port) > before {
                return Ok(());
            }
            let lines: Vec<String> = vm
                .host
                .store()
                .audit_lines(0, 100_000)
                .unwrap()
                .into_iter()
                .map(|(_, line)| line)
                .filter(|line| line.contains(host))
                .collect();
            Err(format!("audit lines naming it: {lines:#?}"))
        },
    )
    .await;
}
