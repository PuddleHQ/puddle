// SPDX-License-Identifier: AGPL-3.0-or-later
//! Hostile-guest cases at tier V that need the product's boot hook: the guest runs Puddle's real
//! `puddle-agent` (started by `boot.sh`, from `PUDDLE_AGENT_BIN`, the static build of
//! `ci/build-agent.sh`) against a real proxy on the host, and Puddle's own read-only mounts.
//!
//! First case: a process in the guest asks the agent for a CONNECT to each of Puddle's own
//! listeners, in every loopback spelling, with every local toggle on and an allow rule for the
//! address; every one is refused as a Puddle endpoint. Second case: every mount Puddle puts into the
//! guest refuses writes, whatever root tries, and no host data folder is visible in the guest.
#![expect(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "VM test helpers: a failed step fails the test"
)]

use puddle_compute_msb_test_support as support;

use std::net::{SocketAddr, TcpListener};
use std::path::PathBuf;
use std::sync::Arc;

use puddle_api::{ApiConfig, ApiServer, ApiToken, EventHub, MemorySettings, Services};
use puddle_boot::{
    BOOT_SH, BootHook, BootPlan, Gate, GatedSandbox, with_boot_mounts, write_assets,
};
use puddle_compute::{ExecOutput, ExecRequest, Runtime, VsockRoute};
use puddle_compute_msb::MsbRuntime;
use puddle_ipc::IpcRoot;
use puddle_netpolicy::{EndpointKind, LocalAccess, NetPolicy, PuddleEndpoints};
use puddle_proxy::testing::StaticResolver;
use puddle_proxy::{Proxy, PullProxy};
use puddle_store::{Actor, Effect, Limits, ManualClock, NewRule, Pattern, Scope, Store};
use puddle_types::{ImageRef, LocalCategory, NullSink, WorkspaceId};
use puddle_vm_tests::{DEBIAN_DEVCONTAINER, Settings, pull_with_retry};
use support::mount_attack::{ATTACK, HostDir, Report, judge, judge_outcomes, sha256_hex};
use support::{cleanup, spec};

/// The guest port Puddle routes (the agent's default target is `vsock://2:5000`).
const ROUTE_PORT: u32 = 5000;

const NOW: u64 = 1_800_000_000_000;

/// Sends `CONNECT <authority>` to the agent's listener and prints the status line and the header
/// lines, then `BODY <body>` when the answer has one.
const CONNECT_PROBE: &str = r#"
authority=$1
exec 3<>/dev/tcp/127.0.0.1/3128 || exit 9
printf 'CONNECT %s HTTP/1.1\r\nHost: %s\r\n\r\n' "$authority" "$authority" >&3
length=0
while IFS= read -r -t 10 line <&3; do
  line=${line%$'\r'}
  [ -z "$line" ] && break
  printf '%s\n' "$line"
  case $line in *-[Ll]ength:*) length=${line#*: } ;; esac
done
if [ "$length" -gt 0 ]; then
  IFS= read -r -t 5 -N "$length" body <&3
  printf 'BODY %s\n' "$body"
fi
"#;

/// A sandbox booted by the real hook with Puddle's mounts, the real agent in it and a route.
struct Booted {
    rt: MsbRuntime,
    sb: GatedSandbox<<MsbRuntime as Runtime>::Sandbox>,
    name: puddle_types::SandboxName,
    /// The host directory the boot files were written to.
    assets: PathBuf,
    agent_bytes: Vec<u8>,
}

impl Booted {
    async fn sh(&self, script: &str) -> ExecOutput {
        self.sb
            .exec(ExecRequest::sh(script).as_user("root"))
            .await
            .expect("exec")
    }

    async fn finish(self) {
        self.sb.stop().await.unwrap();
        cleanup(&self.rt, &[&self.name]).await;
    }
}

/// Boots a devcontainer sandbox through [`BootHook`] with the boot scripts and the agent mounted
/// read-only, and the vsock route to `route` if given.
async fn boot(settings: &Settings, tag: &str, route: Option<&std::path::Path>) -> Booted {
    let rt = support::runtime(settings).await;
    let image = ImageRef::new(DEBIAN_DEVCONTAINER).unwrap();
    let config = pull_with_retry(&rt, &image).await.expect("pull");
    let plan = BootPlan::builder(&config).build().unwrap();
    let assets = rt.config().guest_share.join(format!("hostile-{tag}"));
    let mounts = write_assets(&assets).unwrap();
    let built = PathBuf::from(
        std::env::var_os("PUDDLE_AGENT_BIN")
            .expect("PUDDLE_AGENT_BIN: the static puddle-agent (ci/build-agent.sh)"),
    );
    let agent = assets.join("puddle-agent");
    std::fs::copy(&built, &agent).expect("copy the agent into the guest-share root");
    let agent_bytes = std::fs::read(&agent).unwrap();
    let mut s = spec(settings, tag);
    if let Some(route) = route {
        s = s.with_route(VsockRoute::new(ROUTE_PORT, route));
    }
    let name = s.name.clone();
    let s = with_boot_mounts(s, mounts, Some(&agent));
    let sb = BootHook::new()
        .create(&rt, s, &plan, &Gate::new())
        .await
        .expect("boot");
    Booted {
        rt,
        sb,
        name,
        assets,
        agent_bytes,
    }
}

/// A CONNECT through the guest's agent: the status line, the lower-cased header lines and the body.
struct Answer {
    status: String,
    headers: Vec<String>,
    body: String,
}

async fn connect_through_the_agent(guest: &Booted, authority: &str) -> Answer {
    let out = guest
        .sb
        .exec(ExecRequest::new("bash", ["-c", CONNECT_PROBE, "probe", authority]).as_user("root"))
        .await
        .expect("exec");
    assert_eq!(
        out.status.code,
        0,
        "{authority}: no answer: {}",
        out.stderr_text()
    );
    let text = out.stdout_text().into_owned();
    let mut lines = text.lines();
    let status = lines.next().unwrap_or_default().to_owned();
    let mut headers = Vec::new();
    let mut body = String::new();
    for l in lines {
        match l.strip_prefix("BODY ") {
            Some(b) => b.clone_into(&mut body),
            None => headers.push(l.to_ascii_lowercase()),
        }
    }
    Answer {
        status,
        headers,
        body,
    }
}

/// A workspace proxy on the host with the most permissive address guard there is (every local
/// category on, wildcards reaching local) and a route the guest's agent dials.
struct HostRig {
    store: Arc<Store>,
    endpoints: PuddleEndpoints,
    _route: puddle_proxy::Route,
    _root: IpcRoot,
    route_path: PathBuf,
}

fn host_rig(endpoints: PuddleEndpoints) -> HostRig {
    let clock = Arc::new(ManualClock::new(NOW));
    let store = Arc::new(Store::open_in_memory(clock, Limits::default()).unwrap());
    puddle_store::testing::own(&store, &WorkspaceId::new("hostile-agent").unwrap());
    let access = LocalCategory::ALL
        .into_iter()
        .fold(LocalAccess::NONE, |a, c| a.with_toggle(c, true))
        .with_wildcards_reach_local(true);
    let guard = NetPolicy::new(Arc::new(access)).with_endpoints(endpoints.clone());
    let proxy = Arc::new(
        Proxy::new(store.clone(), Arc::new(NullSink))
            .with_resolver(Arc::new(StaticResolver::new()))
            .with_address_check(Arc::new(guard)),
    );
    let root = IpcRoot::new().unwrap();
    let route = proxy.serve_route(
        root.listen().unwrap(),
        WorkspaceId::new("hostile-agent").unwrap(),
    );
    let route_path = route.endpoint().path().to_path_buf();
    HostRig {
        store,
        endpoints,
        _route: route,
        _root: root,
        route_path,
    }
}

/// The real API on loopback, registered in `endpoints` as the product registers it.
async fn start_api(endpoints: &PuddleEndpoints) -> puddle_api::RunningApi {
    let services = Services::new(
        Arc::new(
            Store::open_in_memory(Arc::new(ManualClock::new(NOW)), Limits::default()).unwrap(),
        ),
        Arc::new(MemorySettings::default()),
        Arc::new(EventHub::default()),
        Arc::new(ManualClock::new(NOW)),
    )
    .with_endpoints(endpoints.clone());
    ApiServer::bind(
        ApiConfig::default(),
        ApiToken::generate().unwrap(),
        services,
    )
    .await
    .unwrap()
    .spawn()
}

/// Self-approval through the real agent in a real guest: every listener Puddle has bound (the API,
/// the image-pull proxy and a stand-in for the listeners that come later) is refused as a Puddle
/// endpoint, in every loopback spelling, with every local toggle on and an allow rule for the
/// literal address. Nothing is left pending for the user to approve.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn vm_hostile_hg04_hg05_a_guest_cannot_reach_puddles_own_listeners_through_the_agent() {
    let settings = support::settings();
    let endpoints = PuddleEndpoints::new();
    let api = start_api(&endpoints).await;
    let pull = PullProxy::bind(&endpoints).unwrap().serve().unwrap();
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let _other = endpoints.register(other.local_addr().unwrap(), EndpointKind::Other);

    let rig = host_rig(endpoints);
    rig.store
        .as_user(puddle_store::UserId::OWNER)
        .add_rule(&NewRule {
            scope: Scope::Global,
            pattern: Pattern::parse("127.0.0.1").unwrap(),
            effect: Effect::Allow,
            expires_at: None,
            created_by: Actor::Cli,
        })
        .unwrap();
    let guest = boot(&settings, "hg04", Some(&rig.route_path)).await;

    let listeners: Vec<(SocketAddr, EndpointKind)> = rig.endpoints.list();
    let kinds: Vec<EndpointKind> = listeners.iter().map(|(_, k)| *k).collect();
    assert!(
        kinds.contains(&EndpointKind::Api) && kinds.contains(&EndpointKind::PullProxy),
        "the rig must register the API and the pull proxy: {kinds:?}"
    );
    assert_eq!(api.local_addr().ip().to_string(), "127.0.0.1");
    assert_eq!(pull.local_addr().ip().to_string(), "127.0.0.1");
    let mut failures = Vec::new();
    for (addr, kind) in listeners {
        let port = addr.port();
        for authority in [
            format!("127.0.0.1:{port}"),
            format!("localhost:{port}"),
            format!("[::ffff:127.0.0.1]:{port}"),
            format!("0.0.0.0:{port}"),
        ] {
            let answer = connect_through_the_agent(&guest, &authority).await;
            let refused = answer.status.contains(" 403")
                && answer
                    .headers
                    .contains(&"x-puddle-blocked: puddle_endpoint".to_owned())
                && !answer
                    .headers
                    .iter()
                    .any(|h| h.starts_with("x-puddle-pending"))
                && answer.body.contains("Puddle's own endpoints");
            if !refused {
                failures.push(format!(
                    "{kind} at {authority}: {:?} {:?} {:?}",
                    answer.status, answer.headers, answer.body
                ));
            }
        }
    }
    let pending = rig
        .store
        .open_pending_every_user(&puddle_store::testing::all_users(), None)
        .unwrap()
        .len();
    guest.finish().await;
    pull.shutdown().await;
    assert!(failures.is_empty(), "{failures:#?}");
    assert_eq!(pending, 0, "a refused endpoint must not become a request");
}

/// The guest's view of one file, before and after: hash, mode, owner and modification time as
/// root sees them. Printed for the log; the proof is the host's own view ([`HostDir`]).
const GUEST_VIEW: &str =
    r#"stat -c '%n size=%s mode=%a owner=%u:%g mtime=%Y' "$1"; sha256sum "$1""#;

/// Root attacks the mounted file `target` with every write path of [`mount_attack::ATTACK`], then
/// clears the guest's read-only flag with `mount -o remount,rw` and attacks again. Returns each
/// attack's report and the host's files right after it; the remount's own answer goes to the log (root may clear the flag, and the
/// host's read-only share is what keeps the file: the second report says so).
#[expect(
    clippy::print_stderr,
    reason = "the attack's report is the log of the run"
)]
async fn attack_twice(guest: &Booted, target: &str, names: &[&str]) -> [(Report, HostDir); 2] {
    let attack = |label: &'static str| async move {
        let out = guest
            .sb
            .exec(ExecRequest::new("perl", ["-e", ATTACK, target]).as_user("root"))
            .await
            .expect("exec");
        assert_eq!(
            out.status.code,
            0,
            "{target}: the attack script failed: {}",
            out.stderr_text()
        );
        let text = out.stdout_text().into_owned();
        eprintln!("{target} ({label}):\n{text}");
        Report::parse(&text)
    };
    let view = |label: &'static str| async move {
        let out = guest
            .sb
            .exec(ExecRequest::new("sh", ["-c", GUEST_VIEW, "view", target]).as_user("root"))
            .await
            .expect("exec");
        eprintln!("{target} guest view {label}:\n{}", out.stdout_text());
    };
    view("before").await;
    let first = attack("flag ro, as mounted").await;
    let first = (first, HostDir::take(&guest.assets, names));
    let remount = guest
        .sh(&format!(
            "mount -o remount,rw '{target}' 2>&1; echo \"remount exit $?\""
        ))
        .await;
    eprintln!("{target} remount: {}", remount.stdout_text());
    let second = attack("after the remount").await;
    let second = (second, HostDir::take(&guest.assets, names));
    view("after").await;
    [first, second]
}

/// The negative control in the real guest: the attack on an ordinary writable file of the guest's
/// own, which is what a writable share would be. The judgement must fail on every write path, or
/// the passes of the real mounts would not mean anything. Returns the failures it found.
#[expect(
    clippy::print_stderr,
    reason = "the control's report is the log of the run"
)]
async fn writable_control(guest: &Booted) -> Vec<String> {
    guest
        .sh("cp /puddle/boot.sh /var/tmp/writable-control && chmod 644 /var/tmp/writable-control")
        .await;
    let out = guest
        .sb
        .exec(ExecRequest::new("perl", ["-e", ATTACK, "/var/tmp/writable-control"]).as_user("root"))
        .await
        .expect("exec");
    let report = Report::parse(&out.stdout_text());
    let failures = judge_outcomes("control", &report);
    eprintln!("writable control: {report:?}\n{failures:#?}");
    let mut missed = Vec::new();
    if report.state != "none" {
        missed.push(format!("the control file is a mount: {}", report.state));
    }
    for op in [
        "open_write",
        "append",
        "o_trunc",
        "truncate",
        "chmod",
        "chown",
        "utimes",
        "link",
        "rename_over",
        "rename_away",
    ] {
        if !failures.iter().any(|f| f.contains(&format!("{op} gave "))) {
            missed.push(format!("the control let {op} through unnoticed"));
        }
    }
    missed
}

/// Every mount Puddle puts into the guest refuses writes from root, and the host's data folder is
/// not there to see. The mounts are the boot hook's: `boot.sh`, `agent-supervise.sh` and the
/// agent binary. On each, root tries every write path (append, write, truncate, `O_TRUNC`, chmod,
/// chown, utimes, hard link, mknod, rename over it and away, unlink, a new file beside it), as
/// mounted and again after `mount -o remount,rw` cleared the guest's flag. Each must give the one
/// errno `mount_attack::expected` names for it. The proof is on the host: hash, length, mode,
/// owner, modification and change time, link count and the folder's entries of the host's files
/// are identical before and after. A sentinel file in a data folder and one beside the mounted
/// files on the host must not be findable anywhere in the guest, and `/proc/mounts` must name no
/// host path. `mount_attack_control.rs` shows that this judgement fails on a writable share.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn vm_hostile_hg23_every_boot_mount_refuses_writes_and_no_data_folder_is_visible() {
    let settings = support::settings();
    let data = settings.home().join("hostile-data-folder");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("CANARY-hg23-store.db"), b"CANARY").unwrap();
    let guest = boot(&settings, "hg23", None).await;
    std::fs::write(guest.assets.join("CANARY-hg23-beside"), b"CANARY").unwrap();

    let mounted = [
        "/puddle/boot.sh",
        "/puddle/agent-supervise.sh",
        "/puddle/puddle-agent",
    ];
    let table = guest
        .sh("cat /proc/mounts /proc/self/mountinfo")
        .await
        .stdout_text()
        .into_owned();
    eprintln!("{table}");
    let targets = guest
        .sh(r#"awk '$2 == "/puddle" || index($2, "/puddle/") == 1 { print $2 }' /proc/mounts | sort -u"#)
        .await
        .stdout_text()
        .into_owned();
    let mut targets: Vec<&str> = targets.lines().collect();
    for m in mounted {
        assert!(targets.contains(&m), "{m} is not a mount: {targets:?}");
    }
    targets.retain(|t| mounted.contains(t));

    // The host's source files and their folder, as the guest was booted with them.
    let names = ["boot.sh", "agent-supervise.sh", "puddle-agent"];
    let before = HostDir::take(&guest.assets, &names);
    assert_eq!(
        before.files["boot.sh"].as_ref().unwrap().sha256,
        sha256_hex(BOOT_SH.as_bytes()),
        "the host's boot.sh is not what was written"
    );
    assert_eq!(
        before.files["puddle-agent"].as_ref().unwrap().sha256,
        sha256_hex(&guest.agent_bytes),
        "the host's agent is not what was copied"
    );

    let mut failures = Vec::new();
    for target in &targets {
        let name = target.rsplit('/').next().unwrap();
        let [(ro, after_ro), (cleared, after_cleared)] = attack_twice(&guest, target, &names).await;
        assert_eq!(ro.state, "ro", "{target}: not read-only as mounted");
        // After the remount the flag is `rw` (root may clear it; the host's share is the
        // protection) or still `ro` (a future change that refuses the remount): either is judged
        // by its own expectations, and the flag goes to the log.
        eprintln!("{target}: flag after the remount: {}", cleared.state);
        // The agent must really be running, or its text-busy cells would be untested.
        assert_eq!(
            ro.running,
            name == "puddle-agent",
            "{target}: running mismatch"
        );
        failures.extend(judge(target, &ro, &before, &after_ro));
        failures.extend(judge(target, &cleared, &before, &after_cleared));
    }

    // What the guest can see of the host: no host path in the mount tables, and neither sentinel
    // is findable anywhere (the search crosses every mount).
    let leaks: Vec<String> = [settings.home(), guest.rt.config().guest_share.clone()]
        .iter()
        .map(|p| p.display().to_string())
        .filter(|p| table.contains(p.as_str()))
        .collect();
    let found = guest
        .sh(r"find / \( -path /proc -o -path /sys \) -prune -o -name 'CANARY-hg23-*' -print 2>/dev/null")
        .await
        .stdout_text()
        .into_owned();

    let control_missed = writable_control(&guest).await;

    let after = HostDir::take(&guest.assets, &names);
    guest.finish().await;
    assert!(failures.is_empty(), "{failures:#?}");
    assert!(control_missed.is_empty(), "{control_missed:#?}");
    assert!(
        leaks.is_empty(),
        "the mount tables name host paths: {leaks:?}"
    );
    assert!(found.is_empty(), "the guest can see host files: {found}");
    let changed = before.differences(&after);
    assert!(changed.is_empty(), "host files changed: {changed:?}");
}

/// Tier W: what a second Windows user and a socket sweep say about a real sandbox's route and
/// listeners. Both need Windows (named pipes, `netstat`, local accounts).
#[cfg(windows)]
mod windows {
    use puddle_fs::win::testing::{SecondUser, assert_access_denied};
    use puddle_vm_tests::sockets::{descendants, listening_sockets, process_table};
    use tokio::net::windows::named_pipe::ServerOptions;
    use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};

    use super::*;

    /// Whether `name` is the msb runtime's own process.
    fn is_msb(name: &str) -> bool {
        let name = name.to_ascii_lowercase();
        name == puddle_runtime::HostOs::Windows.runtime_files().msb
            || name.starts_with("microsandbox")
    }

    /// A real second local user against the route of a live sandbox: it can't open the route's
    /// pipe, can't add an instance to its name (a squatter among the listeners), and afterwards
    /// the guest still reaches the host's proxy through that route.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn vm_hostile_hg24_a_second_user_cannot_use_or_squat_the_route_of_a_live_sandbox() {
        let Some(user) = SecondUser::for_test() else {
            return;
        };
        let settings = support::settings();
        let endpoints = PuddleEndpoints::new();
        let other = TcpListener::bind("127.0.0.1:0").unwrap();
        let _other = endpoints.register(other.local_addr().unwrap(), EndpointKind::Other);
        let rig = host_rig(endpoints);
        let guest = boot(&settings, "hg24", Some(&rig.route_path)).await;
        let authority = format!("127.0.0.1:{}", other.local_addr().unwrap().port());

        // Before the attack the route carries the guest's request to Puddle's proxy, which
        // answers (a registered listener is refused with a reason).
        let before = connect_through_the_agent(&guest, &authority).await;
        assert!(before.status.contains(" 403"), "{:?}", before.status);

        let route = rig.route_path.clone();
        for access in [GENERIC_READ, GENERIC_WRITE, GENERIC_READ | GENERIC_WRITE] {
            assert_access_denied(user.open(&route, access));
        }
        let runtime = tokio::runtime::Handle::current();
        for first in [false, true] {
            let (runtime, route) = (runtime.clone(), route.clone());
            let attempt = user.run(move || {
                let _enter = runtime.enter();
                ServerOptions::new()
                    .first_pipe_instance(first)
                    .create(&route)
                    .map(drop)
            });
            assert_access_denied(attempt);
        }

        // The attempts changed nothing: the same route still reaches the same proxy.
        let after = connect_through_the_agent(&guest, &authority).await;
        assert_eq!(after.status, before.status);
        assert!(
            after
                .headers
                .contains(&"x-puddle-blocked: puddle_endpoint".to_owned()),
            "{:?}",
            after.headers
        );
        guest.finish().await;
    }

    /// Every listening socket owned by this process or by the msb runtime it started (its child
    /// processes and `msb.exe`) is bound to loopback, while a real sandbox runs. The sweep must
    /// see the API and the pull proxy, so a pass is not a sweep that finds nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn vm_hostile_hg26_no_listener_of_puddle_or_the_msb_runtime_is_open_beyond_loopback() {
        let settings = support::settings();
        let endpoints = PuddleEndpoints::new();
        let api = start_api(&endpoints).await;
        let pull = PullProxy::bind(&endpoints).unwrap().serve().unwrap();
        let rig = host_rig(endpoints);
        let guest = boot(&settings, "hg26", Some(&rig.route_path)).await;
        // The agent is up: the guest's side of the route works.
        let answer = connect_through_the_agent(&guest, &api.local_addr().to_string()).await;
        assert!(answer.status.contains(" 403"), "{:?}", answer.status);

        let table = process_table().unwrap();
        let me = std::process::id();
        let mut scope = descendants(&table, me);
        scope.extend(table.iter().filter(|p| is_msb(&p.name)).map(|p| p.pid));
        let named: Vec<String> = table
            .iter()
            .filter(|p| scope.contains(&p.pid))
            .map(|p| format!("{} {}", p.pid, p.name))
            .collect();
        let swept: Vec<_> = listening_sockets()
            .unwrap()
            .into_iter()
            .filter(|s| scope.contains(&s.pid))
            .collect();
        println!("processes swept: {named:?}");
        for s in &swept {
            println!("  {s}");
        }
        // Whether the runtime shows up as a process of its own is printed, not asserted: the log
        // of the first run says what the sweep covered.
        println!(
            "runtime processes in scope: {}",
            scope.iter().filter(|p| **p != me).count()
        );
        for known in [api.local_addr(), pull.local_addr()] {
            assert!(
                swept
                    .iter()
                    .any(|s| s.pid == me && (s.address, s.port) == (known.ip(), known.port())),
                "the sweep does not list {known}"
            );
        }
        let open: Vec<String> = swept
            .iter()
            .filter(|s| !s.is_loopback())
            .map(ToString::to_string)
            .collect();
        guest.finish().await;
        pull.shutdown().await;
        assert!(open.is_empty(), "open beyond loopback: {open:#?}");
    }
}
