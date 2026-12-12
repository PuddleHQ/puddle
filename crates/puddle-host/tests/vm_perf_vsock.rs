// SPDX-License-Identifier: AGPL-3.0-or-later
//! The vsock egress path under load, on a real microVM (K on Linux KVM, W on Windows WHP): 256 parallel
//! downloads from a host-side server go through the guest agent, the vsock, and the host's proxy, and
//! every one must complete with every byte and none may go 5 s without progress (the bar of the
//! original vsock bench). The guest runs one `curl` (`puddle_vm_tests::load`); the server holds every
//! body until all 256 have connected, so the load is simultaneous.
//!
//! The tests are named `vm_perf_` so that `ci/vm-filter.sh` runs them on the nightly and on a
//! dispatch only: a wall-clock bar on a shared runner is too noisy to gate a merge. The run prints
//! its figures (`vsock load: ...`) for the record.
//!
//! `vm_perf_keepalive_request_costs_within_three_times_linux` is the other bar of the same path: the
//! cost of one request on a kept-alive connection (1000 in a row through the proxy), which was 0.52 ms
//! on Linux KVM and 15.5 ms on Windows. On Windows it is marked known-failing, see `KNOWN_FAILING_HERE`.
//!
//! `vm_perf_vsock_detector_fails_on_a_stalled_stream` is the test's check on itself: the same script
//! against a server that stops after 64 KiB must be reported as a stall, in the same VM path. (The
//! detector alone is also tested without a VM, in `puddle-vm-tests/tests/load_selftest.rs`.)
#![expect(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "VM test: a failed step fails the test; figures go to stderr"
)]

use puddle_host_test_support::support;
use puddle_host_test_support::vm_support;

use std::time::{Duration, Instant};

use puddle_compute_msb::MsbRuntime;
use puddle_e2e::lab::WebOptions;
use puddle_store::{Actor, Effect, NewRule, Pattern, Scope};
use puddle_types::WorkspaceId;
use puddle_vm_tests::BulkHost;
use puddle_vm_tests::keepalive;
use puddle_vm_tests::load::{Report, Route, parse_transfers, script};
use serde_json::json;
use support::{Api, ended, named_id_options};
use vm_support::{VmHost, guest_within, start_vm_host_platform, web_internet};

/// The fake site's name: no real name, so nothing leaves the machine.
const BULK_HOST: &str = "bulk.invalid";
/// A site the harness needs only to have a company proxy and a platform.
const FILLER: &str = "filler.invalid";

/// The parallel downloads of the bar.
const CONNECTIONS: usize = 256;
/// Bytes per download: eight times yamux's initial stream window (256 KiB), so every stream needs
/// window updates and one that is not served stalls inside its body, not only at its start.
/// 512 MiB moves in all.
const BYTES: u64 = 2 * 1024 * 1024;
/// A cap on one download, under the guest command's own deadline.
const MAX_TRANSFER_SECS: u32 = 240;
const GUEST_DEADLINE: Duration = Duration::from_secs(300);

/// Requests on one kept-alive connection.
const KEEPALIVE_REQUESTS: usize = 1000;
/// What a kept-alive request cost on Linux KVM, milliseconds (measured: 0.52).
const KEEPALIVE_LINUX_MS: f64 = 0.52;
/// The bar: a request on a kept-alive connection costs at most this many times Linux's figure.
const KEEPALIVE_FACTOR: f64 = 3.0;
/// Windows' kept-alive cost is known to miss the bar (about 15.5 ms a request, hosted and local runs):
/// the test then records the figure and passes while it misses, and fails when it meets the bar, so
/// the fix gets noticed and this marker is deleted with it.
const KNOWN_FAILING_HERE: bool = cfg!(windows);
/// While the known failure stands, a request may cost at most this many milliseconds (twice the
/// recorded 15.5): a worse figure fails the run instead of only printing.
const KNOWN_FAILING_CEILING_MS: f64 = 31.0;

struct Rig {
    runtime: MsbRuntime,
    sandbox: WorkspaceId,
    // Held for their lifetimes: the host, the fake internet and the server.
    _host: VmHost,
    _bulk: BulkHost,
    _internet: vm_support::WebInternet,
}

/// A running workspace that may reach `bulk.invalid`, which leads to a host-side server whose
/// `/gate/` bodies wait for `gate` askers.
async fn rig(tag: &str, gate: usize) -> Rig {
    let bulk = BulkHost::start(gate).await.expect("the bulk server");
    let internet = web_internet(&[FILLER], WebOptions::default(), named_id_options()).await;
    internet
        .proxy
        .route(&format!("{BULK_HOST}:80"), bulk.addr());
    let host =
        start_vm_host_platform(tag, internet.options.clone(), &internet.platform, |_| {}).await;
    let name = format!("{}-{tag}", host.settings.prefix.as_str());
    let sandbox = WorkspaceId::new(&name).unwrap();
    puddle_store::testing::own(host.host.store(), &sandbox);
    host.host
        .store()
        .as_user(puddle_store::UserId::OWNER)
        .add_rule(&NewRule {
            scope: Scope::Workspace(sandbox.clone()),
            pattern: Pattern::parse(BULK_HOST).unwrap(),
            effect: Effect::Allow,
            expires_at: None,
            created_by: Actor::Cli,
        })
        .unwrap();
    let api = Api::new(host.host.url(), host.host.token());
    let mut events = api.events().await;
    let name_static: &'static str = Box::leak(name.clone().into_boxed_str());
    let reply = api
        .post(
            "/api/workspaces",
            &json!({"name": name, "memory_mib": 1024}).to_string(),
        )
        .await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    let end = events
        .until(ended(name_static), Duration::from_secs(600))
        .await;
    assert_eq!(end["step"], "done", "{end}");
    let runtime = host.runtime.clone();
    Rig {
        runtime,
        sandbox,
        _host: host,
        _bulk: bulk,
        _internet: internet,
    }
}

/// Runs the load in the guest and judges it.
async fn load(rig: &Rig, path: &str, count: usize) -> (Report, f64) {
    let url = format!("http://{BULK_HOST}{path}");
    let started = Instant::now();
    let output = guest_within(
        &rig.runtime,
        &rig.sandbox,
        &script(&url, count, Route::EnvProxyTunnel, MAX_TRANSFER_SECS),
        GUEST_DEADLINE,
    )
    .await;
    let wall = started.elapsed().as_secs_f64();
    let transfers = parse_transfers(&output).expect("curl's lines parse");
    (Report::new(count, BYTES, transfers), wall)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn vm_perf_vsock_256_parallel_downloads_complete_without_a_stall() {
    let rig = rig("perf256", CONNECTIONS).await;
    let (report, wall) = load(&rig, &format!("/gate/{BYTES}"), CONNECTIONS).await;
    let load_average = std::fs::read_to_string("/proc/loadavg").unwrap_or_default();
    eprintln!(
        "vsock load: {} (host load average {})",
        report.summary(wall),
        load_average
            .split_whitespace()
            .take(3)
            .collect::<Vec<_>>()
            .join(" ")
    );
    assert_eq!(report.problems(), Vec::<String>::new());
    assert_eq!(report.completed(), CONNECTIONS);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn vm_perf_vsock_detector_fails_on_a_stalled_stream() {
    let rig = rig("perfstall", 1).await;
    let (report, wall) = load(&rig, &format!("/stall/{BYTES}"), 8).await;
    eprintln!("vsock stall self-test: {}", report.summary(wall));
    assert_eq!(report.stalled(), 8, "{:?}", report.problems());
    assert_eq!(report.completed(), 0);
    assert!(
        report
            .problems()
            .iter()
            .any(|p| p.contains("went 5 s without progress")),
        "{:?}",
        report.problems()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn vm_perf_keepalive_request_costs_within_three_times_linux() {
    let rig = rig("perfkeep", 1).await;
    let url = format!("http://{BULK_HOST}/keepalive/16");
    let output = guest_within(
        &rig.runtime,
        &rig.sandbox,
        &keepalive::script(
            &url,
            KEEPALIVE_REQUESTS,
            Route::EnvProxyTunnel,
            MAX_TRANSFER_SECS,
        ),
        GUEST_DEADLINE,
    )
    .await;
    let report = keepalive::Report::new(
        KEEPALIVE_REQUESTS,
        keepalive::parse_requests(&output).expect("curl's lines parse"),
    );
    eprintln!("keepalive cost: {}", report.summary());
    assert_eq!(report.problems(), Vec::<String>::new());
    let bar = KEEPALIVE_LINUX_MS * KEEPALIVE_FACTOR;
    let cost = report.per_request_ms().expect("1000 requests");
    match (cost <= bar, KNOWN_FAILING_HERE) {
        (true, false) => {}
        (false, true) => {
            eprintln!(
                "keepalive cost: {cost:.3} ms misses the bar of {bar:.2} ms, a known failure here"
            );
            assert!(
                cost <= KNOWN_FAILING_CEILING_MS,
                "a kept-alive request costs {cost:.3} ms, over the known-failure ceiling of {KNOWN_FAILING_CEILING_MS} ms"
            );
        }
        (false, false) => panic!("a kept-alive request costs {cost:.3} ms, the bar is {bar:.2} ms"),
        (true, true) => panic!(
            "a kept-alive request costs {cost:.3} ms, within the bar of {bar:.2} ms: the known failure is fixed, delete KNOWN_FAILING_HERE"
        ),
    }
}

/// The process's timer resolution and a request to change it (Windows only; the 15.6 ms tick is the suspect behind
/// the kept-alive cost). Raw `extern` declarations: `windows-sys` is no dependency of this crate's tests.
#[cfg(windows)]
mod timer {
    #![expect(unsafe_code, reason = "FFI to ntdll and winmm in a measurement probe")]

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQueryTimerResolution(min: *mut u32, max: *mut u32, current: *mut u32) -> i32;
    }
    #[link(name = "winmm")]
    unsafe extern "system" {
        fn timeBeginPeriod(ms: u32) -> u32;
        fn timeEndPeriod(ms: u32) -> u32;
    }

    /// `(coarsest, finest, current)` in milliseconds; the kernel reports 100 ns units.
    pub fn resolution_ms() -> (f64, f64, f64) {
        let (mut min, mut max, mut current) = (0u32, 0u32, 0u32);
        // SAFETY: three valid out-pointers to locals.
        let status = unsafe { NtQueryTimerResolution(&mut min, &mut max, &mut current) };
        assert_eq!(status, 0, "NtQueryTimerResolution");
        let ms = |t: u32| f64::from(t) / 10_000.0;
        (ms(min), ms(max), ms(current))
    }

    pub fn begin(ms: u32) {
        // SAFETY: plain integer argument; 0 is TIMERR_NOERROR.
        assert_eq!(unsafe { timeBeginPeriod(ms) }, 0, "timeBeginPeriod");
    }

    pub fn end(ms: u32) {
        // SAFETY: pairs the `begin` of the same value.
        assert_eq!(unsafe { timeEndPeriod(ms) }, 0, "timeEndPeriod");
    }
}

/// Mean of `n` one-millisecond sleeps, in milliseconds: what a short wait costs in this process right now.
async fn sleep_1ms_mean(n: u32) -> (f64, f64) {
    let started = Instant::now();
    for _ in 0..n {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    let tokio_ms = started.elapsed().as_secs_f64() * 1000.0 / f64::from(n);
    let started = Instant::now();
    for _ in 0..n {
        std::thread::sleep(Duration::from_millis(1));
    }
    (
        tokio_ms,
        started.elapsed().as_secs_f64() * 1000.0 / f64::from(n),
    )
}

/// A measurement, no bar: the kept-alive cost with the host process at its default timer resolution and with
/// `timeBeginPeriod(1)` held, alternating (default, 1 ms, default, 1 ms) in one VM, each phase with the
/// process's own timer resolution and what a 1 ms sleep costs in the test process. Prints `timer probe:` lines.
/// Off Windows the resolution reads NaN and the phases are the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn vm_perf_keepalive_timer_resolution_probe_prints_figures() {
    let rig = rig("perftimer", 1).await;
    let url = format!("http://{BULK_HOST}/keepalive/16");
    for (phase, one_ms) in [
        ("default-1", false),
        ("1ms-1", true),
        ("default-2", false),
        ("1ms-2", true),
    ] {
        #[cfg(windows)]
        if one_ms {
            timer::begin(1);
        }
        #[cfg(windows)]
        let (coarsest, finest, current) = timer::resolution_ms();
        #[cfg(not(windows))]
        let (coarsest, finest, current) = (f64::NAN, f64::NAN, f64::NAN);
        let (tokio_ms, thread_ms) = sleep_1ms_mean(200).await;
        let output = guest_within(
            &rig.runtime,
            &rig.sandbox,
            &keepalive::script(
                &url,
                KEEPALIVE_REQUESTS,
                Route::EnvProxyTunnel,
                MAX_TRANSFER_SECS,
            ),
            GUEST_DEADLINE,
        )
        .await;
        let report = keepalive::Report::new(
            KEEPALIVE_REQUESTS,
            keepalive::parse_requests(&output).expect("curl's lines parse"),
        );
        eprintln!(
            "timer probe: phase={phase} process_timer_ms(coarsest/finest/current)={coarsest:.3}/{finest:.3}/{current:.3} \
             sleep1ms_tokio_ms={tokio_ms:.3} sleep1ms_thread_ms={thread_ms:.3} keepalive: {}",
            report.summary()
        );
        assert_eq!(report.problems(), Vec::<String>::new());
        #[cfg(windows)]
        if one_ms {
            timer::end(1);
        }
        #[cfg(not(windows))]
        let _ = one_ms;
    }
}

/// Windows only: lists the processes below this one (the msb runtime and the VMM) and, on request, runs
/// `timeBeginPeriod`/`timeEndPeriod` inside each of them through a remote thread, so their timer request can be
/// changed without a fork build. `NtQueryTimerResolution` has no per-process form, so the effect is read from the
/// kept-alive cost, not from a query.
#[cfg(windows)]
const CHILD_TIMER_PS1: &str = r#"
param([string]$Action, [uint32]$Ms, [int]$Root)
Add-Type -TypeDefinition @"
using System; using System.Runtime.InteropServices; using System.Text;
public static class Inj {
 [DllImport("kernel32")] public static extern IntPtr OpenProcess(uint a, bool i, int pid);
 [DllImport("kernel32")] public static extern IntPtr VirtualAllocEx(IntPtr p, IntPtr a, UIntPtr s, uint t, uint pr);
 [DllImport("kernel32")] public static extern bool WriteProcessMemory(IntPtr p, IntPtr a, byte[] b, UIntPtr s, out UIntPtr w);
 [DllImport("kernel32")] public static extern IntPtr CreateRemoteThread(IntPtr p, IntPtr sa, UIntPtr ss, IntPtr start, IntPtr param, uint fl, out uint id);
 [DllImport("kernel32")] public static extern uint WaitForSingleObject(IntPtr h, uint ms);
 [DllImport("kernel32")] public static extern bool GetExitCodeThread(IntPtr h, out uint code);
 [DllImport("kernel32")] public static extern IntPtr GetModuleHandle(string n);
 [DllImport("kernel32")] public static extern IntPtr LoadLibrary(string n);
 [DllImport("kernel32")] public static extern IntPtr GetProcAddress(IntPtr m, string n);
 [DllImport("kernel32")] public static extern bool CloseHandle(IntPtr h);
 static uint Remote(IntPtr h, IntPtr start, IntPtr param) {
  uint id; IntPtr t = CreateRemoteThread(h, IntPtr.Zero, UIntPtr.Zero, start, param, 0, out id);
  if (t == IntPtr.Zero) return 0xFFFFFFF0;
  WaitForSingleObject(t, 10000); uint code; GetExitCodeThread(t, out code); CloseHandle(t); return code;
 }
 public static string Call(int pid, string fn, uint ms) {
  IntPtr h = OpenProcess(0x1F0FFF, false, pid);
  if (h == IntPtr.Zero) return "open-failed";
  IntPtr k32 = GetModuleHandle("kernel32.dll");
  byte[] name = Encoding.ASCII.GetBytes("winmm.dll\0");
  IntPtr mem = VirtualAllocEx(h, IntPtr.Zero, (UIntPtr)(uint)name.Length, 0x3000, 4);
  UIntPtr w; WriteProcessMemory(h, mem, name, (UIntPtr)(uint)name.Length, out w);
  uint lib = Remote(h, GetProcAddress(k32, "LoadLibraryA"), mem);
  LoadLibrary("winmm.dll");
  IntPtr f = GetProcAddress(GetModuleHandle("winmm.dll"), fn);
  uint rc = Remote(h, f, (IntPtr)ms);
  CloseHandle(h);
  return "loadlib=" + lib + " " + fn + "(" + ms + ")=" + rc;
 }
}
"@
$all = Get-CimInstance Win32_Process
$kids = New-Object System.Collections.Generic.HashSet[int]
$queue = New-Object System.Collections.Generic.Queue[int]
$queue.Enqueue($Root)
while ($queue.Count -gt 0) {
  $p = $queue.Dequeue()
  foreach ($c in ($all | Where-Object { $_.ParentProcessId -eq $p })) {
    if ($kids.Add([int]$c.ProcessId)) { $queue.Enqueue([int]$c.ProcessId) }
  }
}
foreach ($p in $all) {
  if ($p.Name -match '^(msb|microsandbox|libkrun)' -and $p.ProcessId -ne $PID) { [void]$kids.Add([int]$p.ProcessId) }
}
foreach ($id in $kids) {
  $p = $all | Where-Object { $_.ProcessId -eq $id }
  if ($p.Name -match '^(powershell|pwsh|conhost|cmd)\.exe$') { continue }
  $cmd = "$($p.CommandLine)"; if ($cmd.Length -gt 120) { $cmd = $cmd.Substring(0, 120) }
  $res = ""
  if ($Action -eq "begin") { $res = [Inj]::Call($id, "timeBeginPeriod", $Ms) }
  if ($Action -eq "end") { $res = [Inj]::Call($id, "timeEndPeriod", $Ms) }
  Write-Output "child pid=$id ppid=$($p.ParentProcessId) name=$($p.Name) cmd=[$cmd] $res"
}
"#;

#[cfg(windows)]
fn children_timer(action: &str, ms: u32) {
    let script = std::env::temp_dir().join("child-timer.ps1");
    std::fs::write(&script, CHILD_TIMER_PS1).expect("write the script");
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script)
        .args(["-Action", action, "-Ms", &ms.to_string(), "-Root"])
        .arg(std::process::id().to_string())
        .output()
        .expect("run powershell");
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        eprintln!("timer probe: action={action} {line}");
    }
    eprintln!(
        "timer probe: action={action} powershell status={} stderr={}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A measurement, no bar: the kept-alive cost when the 1 ms timer request is held in this (host) process, in the
/// processes below it (msb and the VMM), in both, and in neither. Prints `timer probe:` lines, the process tree and
/// the result of each injected call. Windows only (it is a no-op measurement elsewhere).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn vm_perf_keepalive_msb_timer_probe_prints_figures() {
    let rig = rig("perfmsbtimer", 1).await;
    let url = format!("http://{BULK_HOST}/keepalive/16");
    #[cfg(windows)]
    children_timer("list", 0);
    for (phase, host_1ms, child_1ms) in [
        ("neither-1", false, false),
        ("host-only", true, false),
        ("host-and-children", true, true),
        ("children-only", false, true),
        ("neither-2", false, false),
    ] {
        #[cfg(windows)]
        {
            if host_1ms {
                timer::begin(1);
            }
            if child_1ms {
                children_timer("begin", 1);
            }
        }
        #[cfg(windows)]
        let (_, _, current) = timer::resolution_ms();
        #[cfg(not(windows))]
        let current = f64::NAN;
        let output = guest_within(
            &rig.runtime,
            &rig.sandbox,
            &keepalive::script(
                &url,
                KEEPALIVE_REQUESTS,
                Route::EnvProxyTunnel,
                MAX_TRANSFER_SECS,
            ),
            GUEST_DEADLINE,
        )
        .await;
        let report = keepalive::Report::new(
            KEEPALIVE_REQUESTS,
            keepalive::parse_requests(&output).expect("curl's lines parse"),
        );
        eprintln!(
            "timer probe: phase={phase} system_timer_ms={current:.3} keepalive: {}",
            report.summary()
        );
        assert_eq!(report.problems(), Vec::<String>::new());
        #[cfg(windows)]
        {
            if child_1ms {
                children_timer("end", 1);
            }
            if host_1ms {
                timer::end(1);
            }
        }
        #[cfg(not(windows))]
        let _ = (host_1ms, child_1ms);
    }
}

/// The guest's timer facts: kernel tick, clocksource, timer event device, and what a short sleep costs in the guest.
const GUEST_TIMER_DIAG: &str = r#"
echo "DIAG uname $(uname -r)"
echo "DIAG cmdline $(cat /proc/cmdline)"
echo "DIAG clocksource $(cat /sys/devices/system/clocksource/clocksource0/current_clocksource) available=$(cat /sys/devices/system/clocksource/clocksource0/available_clocksource)"
(zcat /proc/config.gz 2>/dev/null || cat /boot/config-$(uname -r) 2>/dev/null) | grep -E '^CONFIG_(HZ|HZ_[0-9]+|NO_HZ[A-Z_]*|HIGH_RES_TIMERS|PREEMPT[A-Z_]*|VIRTIO_VSOCKETS[A-Z_]*|HYPERV[A-Z_]*|KVM_GUEST|PARAVIRT[A-Z_]*)=' | sed 's/^/DIAG config /'
grep -m6 -E 'resolution|Clock Event Device|event_handler|max_delta_ns' /proc/timer_list 2>/dev/null | sed 's/^/DIAG timer_list /'
loc() { awk '/^ *LOC:/ {s=0; for (i=2;i<=NF;i++) if ($i ~ /^[0-9]+$/) s+=$i; print s}' /proc/interrupts; }
a=$(loc); sleep 1; b=$(loc); echo "DIAG idle_local_timer_irqs_per_s $((b-a))"
grep -E 'virtio|vsock' /proc/interrupts | sed 's/^/DIAG irq /'
t0=$(date +%s%N); for i in $(seq 200); do true; done; t1=$(date +%s%N)
for i in $(seq 200); do sleep 0.001; done; t2=$(date +%s%N)
echo "DIAG guest_loop_true_us $(( (t1-t0)/200000 )) guest_sleep_1ms_us $(( (t2-t1)/200 / 1000 ))"
exit 0
"#;

/// Requests per phase of the hop probe.
const HOP_REQUESTS: usize = 300;

/// Percentile `q` (0..1) of a sorted slice.
fn percentile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "probe arithmetic on small counts"
    )]
    let at = ((sorted.len() - 1) as f64 * q).round() as usize;
    sorted[at]
}

/// A measurement, no bar: where a kept-alive request's time goes on this platform. The host-side server answers
/// `/delay/<us>` after a spin of `us` microseconds and stamps each request (head in, reply out) on the host's
/// monotonic clock; curl in the guest times each request. Per phase: the guest's time per request, the server's
/// own time, and the host-side gap between a reply leaving the server and the next request reaching it (everything
/// outside the server: host proxy, the vsock route, msb, the guest). The server delay sweeps past 10 ms at the
/// default system timer and at 1 ms: a wait that polls every 10 ms shows as steps of about 10 ms; an
/// event-driven path shows the delay plus a constant. Prints `hop probe:` lines.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn vm_perf_keepalive_hop_probe_prints_figures() {
    let rig = rig("perfhop", 1).await;
    let diag = guest_within(&rig.runtime, &rig.sandbox, GUEST_TIMER_DIAG, GUEST_DEADLINE).await;
    for line in diag.lines().filter(|l| l.starts_with("DIAG ")) {
        eprintln!("hop probe: guest {line}");
    }
    for one_ms in [false, true] {
        #[cfg(windows)]
        if one_ms {
            timer::begin(1);
        }
        #[cfg(windows)]
        let (_, _, system_timer) = timer::resolution_ms();
        #[cfg(not(windows))]
        let system_timer = f64::NAN;
        for delay_ms in [0u64, 2, 4, 6, 8, 10, 12, 16, 20, 24] {
            puddle_vm_tests::DELAY_STAMPS.lock().unwrap().clear();
            let url = format!("http://{BULK_HOST}/delay/{}", delay_ms * 1000);
            let output = guest_within(
                &rig.runtime,
                &rig.sandbox,
                &keepalive::script(&url, HOP_REQUESTS, Route::EnvProxyTunnel, MAX_TRANSFER_SECS),
                GUEST_DEADLINE,
            )
            .await;
            let requests = keepalive::parse_requests(&output).expect("curl's lines parse");
            let mut guest: Vec<f64> = requests
                .iter()
                .skip(1)
                .map(|r| r.seconds * 1000.0)
                .collect();
            guest.sort_by(f64::total_cmp);
            let report = keepalive::Report::new(HOP_REQUESTS, requests);
            let stamps = puddle_vm_tests::DELAY_STAMPS.lock().unwrap().clone();
            let mut server: Vec<f64> = stamps
                .iter()
                .skip(1)
                .map(|(a, w)| w.duration_since(*a).as_secs_f64() * 1000.0)
                .collect();
            server.sort_by(f64::total_cmp);
            let mut outside: Vec<f64> = stamps
                .windows(2)
                .skip(1)
                .map(|p| p[1].0.duration_since(p[0].1).as_secs_f64() * 1000.0)
                .collect();
            outside.sort_by(f64::total_cmp);
            let mean = |v: &[f64]| {
                #[expect(clippy::cast_precision_loss, reason = "probe arithmetic")]
                let n = v.len() as f64;
                v.iter().sum::<f64>() / n
            };
            eprintln!(
                "hop probe: timer={} system_timer_ms={system_timer:.3} delay_ms={delay_ms} \
                 guest_per_request_ms mean={:.3} p10={:.3} p50={:.3} p90={:.3} max={:.3} | \
                 host_server_ms mean={:.3} | host_outside_server_ms mean={:.3} p10={:.3} p50={:.3} p90={:.3} n={} | {}",
                if one_ms { "1ms" } else { "default" },
                mean(&guest),
                percentile(&guest, 0.1),
                percentile(&guest, 0.5),
                percentile(&guest, 0.9),
                percentile(&guest, 1.0),
                mean(&server),
                mean(&outside),
                percentile(&outside, 0.1),
                percentile(&outside, 0.5),
                percentile(&outside, 0.9),
                outside.len(),
                report.summary()
            );
            assert_eq!(report.problems(), Vec::<String>::new());
        }
        #[cfg(windows)]
        if one_ms {
            timer::end(1);
        }
    }
}
