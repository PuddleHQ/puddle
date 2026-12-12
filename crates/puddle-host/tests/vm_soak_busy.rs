// SPDX-License-Identifier: AGPL-3.0-or-later
//! Busy workspaces on real microVMs (K on Linux KVM, W on Windows WHP), the two soak bars of a
//! day of builds:
//!
//! - `vm_soak_busy_build_keeps_the_heartbeat_stops_in_time_and_resumes`: a CPU- and disk-bound
//!   job runs for 20 minutes beside a one-second heartbeat that goes through the route (one
//!   request to the site the workspace is allowed, one tick per answer). No gap over 5 s (unless a probe loop of the guest with no network stalled with it: the runner, not the route) and the
//!   workspace stays running; Stop while the job runs ends within 75 s; after Start every file of
//!   the build tree that existed when Stop was pressed is there with the same size and
//!   modification time, and an incremental rebuild redoes next to nothing.
//! - `vm_soak_four_busy_workspaces_and_a_bystander`: four workspaces each run a CPU, an IO and a
//!   network job (a package mirror the rules allow) round after round; all exit 0, a fifth,
//!   idle workspace's API answers stay under a bound, and the host's memory and load are logged.
//!
//! Named `vm_soak_` so the per-pull-request jobs skip them (20 and 5 minutes); the nightly run
//! and a manual dispatch of the VM workflows run them.
//!
//! Breakages, each of which must turn the named bar red (`PUDDLE_VM_SOAK_BREAK`):
//! `route-pause` (the route pauses for 10 s in the middle of the build: the heartbeat bar),
//! `touch-tree` (every file of the tree is touched after Start: the tree and the incremental
//! bar), `tight-stop` (the Stop bar is 2 s), `mirror-500` (the mirror answers 500: the exit
//! codes of the jobs). The bars' own judges are unit-tested in `puddle_vm_tests::soak`.

use puddle_host_test_support::support;
use puddle_host_test_support::vm_support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use puddle_e2e::lab::{Responder, WebAnswer, WebOptions};
use puddle_test_kit::eventually_async;
use puddle_types::WorkspaceId;
use puddle_vm_tests::soak::{
    STOP_WITHIN_SECS, Sample, judge_heartbeat, judge_incremental, judge_latency, judge_rounds,
    parse_tree, tree_changes,
};
use puddle_vm_tests::{parse_ticks, resident_bytes};
use serde_json::json;
use support::{Api, ended, named_id_options};
use vm_support::{VmHost, create_workspace_from, guest_as, start_vm_host_platform, web_internet};

/// The site the heartbeat asks, and the one the package mirror answers as.
const STEADY: &str = "steady.invalid";
const MIRROR: &str = "mirror.invalid";
/// Units of the build the incremental rebuild is judged on.
const PLAN_UNITS: u32 = 200;
/// How many of the units that the job adds after the plan (one every 2 s, to keep disk writes
/// going until Stop) there can be.
const LAST_UNIT: u32 = 600;
/// How long past the watched stretch the job's own deadline lies: the Stop must find it running
/// however long the checks after the stretch took.
const JOB_OUTLASTS_SECS: u64 = 600;
/// A package of the mirror: 24 MiB.
const PACKAGE_BYTES: usize = 24 * 1024 * 1024;
/// What the idle workspace's API may take to answer while four others are busy.
const BYSTANDER_BOUND_MS: f64 = 3_000.0;

fn secs_from(var: &str, default: Duration, floor: u64) -> Duration {
    std::env::var(var)
        .ok()
        .and_then(|secs| secs.parse().ok())
        .map_or(default, |secs: u64| Duration::from_secs(secs.max(floor)))
}

fn broken(name: &str) -> bool {
    std::env::var("PUDDLE_VM_SOAK_BREAK").is_ok_and(|v| v == name)
}

/// The build: units `$1..$2` of source (made when missing) and object (made when missing or older
/// than its source), each written under a temporary name and moved into place, so a file in the
/// tree is whole and never written again. Prints `REBUILT <n>`.
const BUILD_SH: &str = r#"set -u
cd "$HOME/soak" || exit 1
n=0
for i in $(seq "$1" "$2"); do
  [ -e src/$i ] || { head -c 2400000 /dev/urandom | base64 > src/$i.tmp && mv src/$i.tmp src/$i; }
  if [ ! -e obj/$i.gz ] || [ src/$i -nt obj/$i.gz ]; then
    gzip -9 < src/$i > obj/$i.tmp && mv obj/$i.tmp obj/$i.gz && n=$((n+1))
  fi
done
echo REBUILT $n
"#;

/// The load until the deadline `$1` (epoch seconds): a CPU burner per core, a writer that fsyncs
/// 256 MiB over and over, and more units of the build, one every 2 s. The writer rewrites the
/// same blocks (`notrunc`), for the reason given at [`ROUNDS_SH`].
const JOB_SH: &str = r#"end=$1
cd "$HOME/soak" || exit 1
for c in $(seq 1 "$(nproc)"); do sha256sum /dev/zero > /dev/null & done
( while :; do dd if=/dev/zero of=spill/x bs=1M count=256 conv=notrunc,fsync 2>/dev/null; done ) &
i=$((PLAN + 1))
while [ "$(date +%s)" -lt "$end" ]; do
  [ "$i" -le "$LAST" ] && { bash build.sh $i $i > /dev/null; i=$((i+1)); }
  sleep 2
done
kill $(jobs -p)
"#;

/// One tick per answer of the allowed site, a second apart: a route that stops shows as a gap.
const HEARTBEAT_SH: &str = r#"cd "$HOME/soak" || exit 1
while :; do
  curl -sS -o /dev/null --fail --max-time 4 https://steady.invalid/ 2>/dev/null && date +%s >> hb
  sleep 1
done
"#;

/// The heartbeat's control: the same one-second loop with no network in it. A gap of the heartbeat
/// that this loop shares is the guest or the runner not running, not the route.
const PROBE_SH: &str = r#"cd "$HOME/soak" || exit 1
while :; do
  date +%s >> probe
  sleep 1
done
"#;

async fn agent(vm: &VmHost, workspace: &WorkspaceId, script: &str, within: Duration) -> String {
    let (code, out) = guest_as(&vm.runtime, workspace, "agent", script, within).await;
    assert_eq!(code, 0, "{script}\n{out}");
    out
}

/// Writes the three scripts of the build test into `$HOME/soak` of the workspace.
async fn install_scripts(vm: &VmHost, workspace: &WorkspaceId) {
    let job = JOB_SH;
    agent(
        vm,
        workspace,
        &format!(
            "mkdir -p $HOME/soak/src $HOME/soak/obj $HOME/soak/spill && cd $HOME/soak\n\
             cat > build.sh <<'EOF_BUILD'\n{BUILD_SH}EOF_BUILD\n\
             cat > job.sh <<'EOF_JOB'\nPLAN={PLAN_UNITS}; LAST={LAST_UNIT}\n{job}EOF_JOB\n\
             cat > hb.sh <<'EOF_HB'\n{HEARTBEAT_SH}EOF_HB\n\
             cat > probe.sh <<'EOF_PROBE'\n{PROBE_SH}EOF_PROBE\n"
        ),
        Duration::from_secs(60),
    )
    .await;
}

/// The tree as the guest lists it: whole files only.
async fn tree(vm: &VmHost, workspace: &WorkspaceId) -> String {
    agent(
        vm,
        workspace,
        "cd $HOME/soak && find src obj -type f ! -name '*.tmp' -printf '%p %T@ %s\\n'",
        Duration::from_secs(60),
    )
    .await
}

async fn ticks(vm: &VmHost, workspace: &WorkspaceId, file: &str) -> Vec<i64> {
    parse_ticks(
        &agent(
            vm,
            workspace,
            &format!("cat $HOME/soak/{file} 2>/dev/null; true"),
            Duration::from_secs(60),
        )
        .await,
    )
}

async fn status(api: &Api, workspace: &WorkspaceId) -> String {
    let ws = api
        .get(&format!("/api/workspaces/{}", workspace.as_str()))
        .await
        .json();
    ws.get("status")
        .and_then(|s| s.as_str())
        .unwrap_or_default()
        .to_owned()
}

/// Posts `action` (`stop` or `start`) and waits for the progress event that ends it; returns how
/// long that took.
async fn change(api: &Api, workspace: &WorkspaceId, action: &str) -> Duration {
    let name: &'static str = Box::leak(workspace.as_str().to_owned().into_boxed_str());
    let mut events = api.events().await;
    let from = Instant::now();
    let reply = api
        .post(&format!("/api/workspaces/{name}/{action}"), "")
        .await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    let end = events.until(ended(name), Duration::from_mins(5)).await;
    assert_eq!(
        end.get("step").and_then(|s| s.as_str()),
        Some("done"),
        "{end}"
    );
    from.elapsed()
}

#[expect(clippy::too_many_lines, reason = "one story, read top to bottom")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn vm_soak_busy_build_keeps_the_heartbeat_stops_in_time_and_resumes() {
    let busy = secs_from("PUDDLE_VM_SOAK_BUSY_SECS", Duration::from_mins(20), 60);
    let stop_bar = if broken("tight-stop") {
        2
    } else {
        STOP_WITHIN_SECS
    };
    let net = web_internet(&[STEADY], WebOptions::default(), named_id_options()).await;
    let vm = start_vm_host_platform("soakbusy", net.options.clone(), &net.platform, |_| {}).await;
    let api = Api::new(vm.host.url(), vm.host.token());
    let workspace =
        create_workspace_from(&vm, &api, "busy", &[STEADY], json!({"memory_mib": 2048})).await;
    install_scripts(&vm, &workspace).await;

    // The full build, timed: what an incremental rebuild is judged against.
    let from = Instant::now();
    let built = agent(
        &vm,
        &workspace,
        &format!("bash $HOME/soak/build.sh 1 {PLAN_UNITS}"),
        Duration::from_mins(15),
    )
    .await;
    let full = from.elapsed().as_secs_f64();
    assert!(
        built.contains(&format!("REBUILT {PLAN_UNITS}")),
        "a full build makes every unit: {built}"
    );
    let cores = agent(&vm, &workspace, "nproc", Duration::from_secs(30)).await;
    eprintln!(
        "full build of {PLAN_UNITS} units: {full:.1} s on {} core(s)",
        cores.trim()
    );

    // The heartbeat first, then the load.
    agent(
        &vm,
        &workspace,
        "cd $HOME/soak && rm -f hb probe && setsid nohup bash hb.sh >/dev/null 2>&1 </dev/null & \
         setsid nohup bash $HOME/soak/probe.sh >/dev/null 2>&1 </dev/null & echo up",
        Duration::from_secs(30),
    )
    .await;
    eventually_async(
        "the heartbeat has ticked three times",
        Duration::from_secs(60),
        || async { ticks(&vm, &workspace, "hb").await.len() >= 3 },
    )
    .await;
    let end = agent(&vm, &workspace, "date +%s", Duration::from_secs(30))
        .await
        .trim()
        .parse::<u64>()
        .unwrap()
        + busy.as_secs()
        + JOB_OUTLASTS_SECS;
    agent(
        &vm,
        &workspace,
        &format!(
            "cd $HOME/soak && setsid nohup bash job.sh {end} >job.log 2>&1 </dev/null & echo up"
        ),
        Duration::from_secs(30),
    )
    .await;

    // The busy stretch: a look once a minute. The workspace stays running and the job alive.
    let started = Instant::now();
    let mut paused = false;
    // flake-ok: a fixed stretch of load is the thing under test; each minute is checked, not waited for
    while started.elapsed() < busy {
        tokio::time::sleep(Duration::from_secs(60).min(busy.saturating_sub(started.elapsed())))
            .await;
        if broken("route-pause") && !paused && started.elapsed() > busy / 2 {
            paused = true;
            net.proxy.set_outage(true);
            // flake-ok: the breakage is a route that stands still for a fixed 10 s
            tokio::time::sleep(Duration::from_secs(10)).await;
            net.proxy.set_outage(false);
        }
        assert_eq!(status(&api, &workspace).await, "running");
        let alive = agent(
            &vm,
            &workspace,
            "pgrep -fc '[b]ash job.sh' || true",
            Duration::from_secs(60),
        )
        .await;
        eprintln!(
            "busy {} s, job processes {}",
            started.elapsed().as_secs(),
            alive.trim()
        );
    }

    // Bar 1: no gap over 5 s through the whole stretch.
    let all = ticks(&vm, &workspace, "hb").await;
    let probe = ticks(&vm, &workspace, "probe").await;
    let min_ticks = usize::try_from(busy.as_secs() / 5).unwrap();
    let gaps = judge_heartbeat(&all, &probe, min_ticks).unwrap_or_else(|why| panic!("{why}"));
    eprintln!(
        "heartbeat over {} s: {} ticks, {gaps:?}",
        busy.as_secs(),
        all.len()
    );
    assert_eq!(status(&api, &workspace).await, "running");

    // Bar 2: Stop while the job still runs. The tree is read just before: every file in it is
    // whole and never written again, so nothing in the listing may differ afterwards.
    let alive = agent(
        &vm,
        &workspace,
        "pgrep -fc '[b]ash job.sh' || true",
        Duration::from_secs(60),
    )
    .await;
    assert!(
        alive.trim() != "0",
        "the job ended before the Stop: {alive}"
    );
    let before = parse_tree(&tree(&vm, &workspace).await);
    assert!(
        before.len() >= 2 * PLAN_UNITS as usize,
        "the tree before Stop has {} files",
        before.len()
    );
    let stopped_in = change(&api, &workspace, "stop").await;
    eprintln!("Stop on a busy workspace: {stopped_in:?}");
    assert_eq!(status(&api, &workspace).await, "stopped");
    // flake-ok: the bar is the spec's 75 s for a Stop on a busy workspace, a product limit on a VM host, not a margin
    assert!(
        stopped_in < Duration::from_secs(stop_bar),
        "Stop took {stopped_in:?}, bar {stop_bar} s"
    );

    // Bar 3: after Start the tree is as it was and a rebuild is short.
    let started_in = change(&api, &workspace, "start").await;
    eprintln!("Start after the stop: {started_in:?}");
    if broken("touch-tree") {
        agent(
            &vm,
            &workspace,
            "cd $HOME/soak && touch src/* obj/*",
            Duration::from_secs(60),
        )
        .await;
    }
    let after = parse_tree(&tree(&vm, &workspace).await);
    let changes = tree_changes(&before, &after);
    assert!(
        changes.is_empty(),
        "{} of {} files changed or lost, first: {:?}",
        changes.len(),
        before.len(),
        changes.iter().take(5).collect::<Vec<_>>()
    );
    let from = Instant::now();
    let rebuilt = agent(
        &vm,
        &workspace,
        &format!("bash $HOME/soak/build.sh 1 {PLAN_UNITS}"),
        Duration::from_mins(15),
    )
    .await;
    let secs = from.elapsed().as_secs_f64();
    let units: u64 = rebuilt
        .lines()
        .find_map(|l| l.strip_prefix("REBUILT "))
        .and_then(|n| n.trim().parse().ok())
        .unwrap_or_else(|| panic!("no REBUILT line in {rebuilt:?}"));
    eprintln!("incremental rebuild: {units} units in {secs:.1} s (full {full:.1} s)");
    judge_incremental(units, 2, secs, full).unwrap_or_else(|why| panic!("{why}"));

    let down = vm.host.shutdown().await;
    assert!(down.sandboxes.all_stopped(), "{down:?}");
}

/// The mirror: `/pool/<anything>.bin` is a 24 MiB package; with the breakage it answers 500.
fn mirror() -> WebOptions {
    let body = Arc::new(vec![b'p'; PACKAGE_BYTES]);
    let responder: Responder = Arc::new(move |seen| {
        let on_mirror = seen
            .headers_named("host")
            .first()
            .is_some_and(|h| h.split(':').next() == Some(MIRROR));
        if !on_mirror || !seen.target.starts_with("/pool/") {
            return None;
        }
        Some(if broken("mirror-500") {
            WebAnswer {
                status: 500,
                content_type: "text/plain",
                body: b"mirror down".to_vec(),
            }
        } else {
            WebAnswer {
                status: 200,
                content_type: "application/octet-stream",
                body: body.as_ref().clone(),
            }
        })
    });
    WebOptions {
        responder: Some(responder),
        ..WebOptions::default()
    }
}

/// One workspace's rounds: a CPU, an IO and a network job at once, until `$END`. Prints one
/// `ROUND cpu=<exit> io=<exit> net=<exit>` per round.
///
/// The IO job rewrites one file in place (`notrunc`) instead of writing a new one and deleting
/// it: msb mounts a volume without `discard`, so the blocks of a file deleted in the guest stay
/// taken on the host until a trim, and a fresh file each round grew the four disk images by up
/// to 2 GiB a round (a CI runner fell from 81 to 8 GB free in this test, and under its 5 GB floor
/// when the partition's other tests had left a few gigabytes).
const ROUNDS_SH: &str = r#"mkdir -p "$HOME/round" && cd "$HOME/round" || exit 1
while [ "$(date +%s)" -lt "$END" ]; do
  ( head -c 200M /dev/urandom | gzip -9 > /dev/null ) & cpu=$!
  ( dd if=/dev/zero of=io.bin bs=1M count=512 conv=notrunc,fsync 2>/dev/null && sha256sum io.bin > /dev/null ) & io=$!
  ( for k in 1 2 3 4; do
      curl -sS --fail --max-time 120 -o /dev/null -w '%{size_download}\n' "https://mirror.invalid/pool/$k.bin" &
    done | awk '$1 != 25165824 { bad = 1 } END { exit bad || NR != 4 }' ) & net=$!
  wait $cpu; a=$?; wait $io; b=$?; wait $net; c=$?
  echo "ROUND cpu=$a io=$b net=$c"
done
"#;

/// Seconds of `/proc/loadavg`'s first field, the memory the host has available and what the VM
/// root (the disk images among it) takes on the host's drive, for the log.
fn host_load() -> String {
    let load = std::fs::read_to_string("/proc/loadavg").unwrap_or_default();
    let mem = std::fs::read_to_string("/proc/meminfo")
        .unwrap_or_default()
        .lines()
        .find(|l| l.starts_with("MemAvailable:"))
        .unwrap_or_default()
        .to_owned();
    let held = std::env::var_os(puddle_vm_tests::ROOT_VAR)
        .and_then(|root| {
            std::process::Command::new("du")
                .args(["-sm"])
                .arg(root)
                .output()
                .ok()
        })
        .and_then(|out| {
            String::from_utf8_lossy(&out.stdout)
                .split_whitespace()
                .next()
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "?".to_owned());
    format!(
        "load {} / {mem} / the VM root holds {held} MiB on the host",
        load.split_whitespace().next().unwrap_or("?")
    )
}

/// The runner's witness: a thread that asks nothing of the host and ticks the run's clock about
/// every 100 ms. A tick far behind the last means the runner did not run this process.
fn start_witness(
    clock: Instant,
) -> (
    Arc<std::sync::atomic::AtomicBool>,
    std::thread::JoinHandle<Vec<i64>>,
) {
    let on = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let handle = {
        let on = on.clone();
        std::thread::spawn(move || {
            let mut ticks = Vec::new();
            // flake-ok: ticks the run's clock until told to stop; it waits for no condition
            while on.load(std::sync::atomic::Ordering::Relaxed) {
                ticks.push(i64::try_from(clock.elapsed().as_millis()).unwrap_or(i64::MAX));
                std::thread::sleep(Duration::from_millis(100));
            }
            ticks
        })
    };
    (on, handle)
}

/// A task on the same runtime that only sleeps 50 ms: how late it wakes is how long the
/// runtime's workers were all busy, which no OS-thread witness can see.
fn start_lag_probe(
    clock: Instant,
) -> (
    Arc<std::sync::atomic::AtomicBool>,
    tokio::task::JoinHandle<(i64, f64)>,
) {
    let on = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let handle = {
        let on = on.clone();
        tokio::spawn(async move {
            let mut worst = (0_i64, 0.0_f64);
            // flake-ok: ticks until told to stop; it waits for no condition
            while on.load(std::sync::atomic::Ordering::Relaxed) {
                let from = Instant::now();
                tokio::time::sleep(Duration::from_millis(50)).await;
                ext_probe::beat();
                let late = from.elapsed().as_secs_f64() * 1000.0 - 50.0;
                if late > worst.1 {
                    worst = (
                        i64::try_from(from.duration_since(clock).as_millis()).unwrap_or(i64::MAX),
                        late,
                    );
                }
            }
            worst
        })
    };
    (on, handle)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn vm_soak_four_busy_workspaces_and_a_bystander() {
    let busy = secs_from("PUDDLE_VM_SOAK_MULTI_SECS", Duration::from_mins(5), 30);
    let net = web_internet(&[MIRROR], mirror(), named_id_options()).await;
    let vm = start_vm_host_platform("soakmulti", net.options.clone(), &net.platform, |_| {}).await;
    let api = Api::new(vm.host.url(), vm.host.token());
    let mut workers = Vec::new();
    for n in 1..=4 {
        workers.push(
            create_workspace_from(
                &vm,
                &api,
                &format!("work{n}"),
                &[MIRROR],
                json!({"memory_mib": 1024}),
            )
            .await,
        );
    }
    let bystander =
        create_workspace_from(&vm, &api, "bystander", &[], json!({"memory_mib": 1024})).await;
    eprintln!("five workspaces up; host before the load: {}", host_load());

    let end = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + busy.as_secs();
    let runs: Vec<_> = workers
        .iter()
        .map(|workspace| {
            let (vm_runtime, workspace) = (vm.runtime.clone(), workspace.clone());
            tokio::spawn(async move {
                let (code, out) = guest_as(
                    &vm_runtime,
                    &workspace,
                    "agent",
                    &format!("END={end}\n{ROUNDS_SH}"),
                    busy + Duration::from_mins(10),
                )
                .await;
                (workspace, code, out)
            })
        })
        .collect();

    let clock = Instant::now();
    let (witness_on, witness) = start_witness(clock);
    let ext = ext_probe::start();
    let (lag_on, lag) = start_lag_probe(clock);

    // The bystander's API, asked twice a second while the others work.
    let mut samples = Vec::new();
    let mut peak_rss = 0_u64;
    let mut last_log = Instant::now();
    // flake-ok: samples the bystander's API while the four jobs run; the loop ends when they do, it waits for no condition
    while !runs.iter().all(tokio::task::JoinHandle::is_finished) {
        let from = Instant::now();
        let ws = api
            .get(&format!("/api/workspaces/{}", bystander.as_str()))
            .await;
        samples.push(Sample {
            at_ms: i64::try_from(from.duration_since(clock).as_millis()).unwrap_or(i64::MAX),
            took_ms: from.elapsed().as_secs_f64() * 1000.0,
        });
        assert_eq!(ws.status, 200, "{}", ws.body);
        peak_rss = peak_rss.max(resident_bytes(std::process::id()).unwrap_or(0));
        if last_log.elapsed() > Duration::from_secs(60) {
            last_log = Instant::now();
            eprintln!(
                "host RSS {} MiB; {}",
                resident_bytes(std::process::id()).unwrap_or(0) >> 20,
                host_load()
            );
        }
        // flake-ok: a sampling interval, not a wait for a condition
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    eprintln!("host after the load: {}", host_load());
    eprintln!("REPORT host RSS peak {} MiB", peak_rss >> 20);
    witness_on.store(false, std::sync::atomic::Ordering::Relaxed);
    lag_on.store(false, std::sync::atomic::Ordering::Relaxed);
    ext_probe::finish(ext);
    let (lag_at, lag_ms) = lag.await.unwrap();
    let mut slowest: Vec<_> = samples.iter().map(|s| (s.took_ms, s.at_ms)).collect();
    slowest.sort_by(|a, b| b.0.total_cmp(&a.0));
    slowest.truncate(3);
    eprintln!(
        "REPORT runtime lag: worst wake {lag_ms:.0} ms late at {lag_at} ms; slowest answers (ms, at ms) {slowest:?}"
    );
    let witness = witness.join().expect("the witness thread ends");
    let latency = judge_latency(&samples, &witness, 10, BYSTANDER_BOUND_MS)
        .unwrap_or_else(|why| panic!("{why}"));
    eprintln!(
        "REPORT bystander API: {} answers, slowest {:.0} ms",
        latency.samples, latency.worst_ms
    );

    for run in runs {
        let (workspace, code, out) = run.await.unwrap();
        assert_eq!(code, 0, "{}: {out}", workspace.as_str());
        let rounds =
            judge_rounds(&out, 1).unwrap_or_else(|why| panic!("{}: {why}", workspace.as_str()));
        eprintln!("{}: {rounds} round(s), all exit 0", workspace.as_str());
    }
    assert_eq!(status(&api, &bystander).await, "running");

    let down = vm.host.shutdown().await;
    assert!(down.sandboxes.all_stopped(), "{down:?}");
}

/// REPRO (scratch branch only): a sampler in ANOTHER process (python as root) that watches a
/// heartbeat the soak's own lag probe writes to /dev/shm; when the beat stops for 300 ms it reads
/// each thread's state, wchan, syscall and kernel stack, and signals each runtime worker, whose
/// handler appends its user stack (raw addresses) to a file. Nothing of it runs in this process
/// until a stall, and the addresses are symbolized with nm only after the load.
#[allow(unsafe_code, unreachable_pub, clippy::all, clippy::pedantic, clippy::nursery)]
mod ext_probe {
    use std::ffi::c_void;
    use std::os::unix::fs::FileExt;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicI32, AtomicU64, Ordering::Relaxed};

    static HB: OnceLock<std::fs::File> = OnceLock::new();
    static COUNT: AtomicU64 = AtomicU64::new(0);
    static BT_FD: AtomicI32 = AtomicI32::new(-1);

    const SAMPLER: &str = r#"
import os, sys, time, ctypes
pid, hb, out, sig = int(sys.argv[1]), sys.argv[2], sys.argv[3], int(sys.argv[4])
libc = ctypes.CDLL(None, use_errno=True)
libc.mmap.restype = ctypes.c_void_p
libc.mmap.argtypes = [ctypes.c_void_p, ctypes.c_size_t, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_long]
libc.mincore.argtypes = [ctypes.c_void_p, ctypes.c_size_t, ctypes.c_char_p]
PAGE = os.sysconf('SC_PAGE_SIZE')
t0 = time.monotonic()
def rd(p):
    try:
        with open(p) as f: return f.read().strip()
    except Exception as e: return '?'
def beat():
    try:
        with open(hb, 'rb') as f: return f.read(8)
    except Exception: return b''
o = open(out, 'w', buffering=1)
exe = os.readlink('/proc/%d/exe' % pid)
size = os.path.getsize(exe)
fd = os.open(exe, os.O_RDONLY)
base = libc.mmap(None, size, 1, 1, fd, 0)
npages = (size + PAGE - 1) // PAGE
def resident():
    v = ctypes.create_string_buffer(npages)
    libc.mincore(base, size, v)
    return bytes(b & 1 for b in v.raw)
def cg():
    path = rd('/proc/%d/cgroup' % pid).split('::')[-1]
    d = '/sys/fs/cgroup' + path
    st = dict(l.split() for l in rd(d + '/memory.stat').split('\n') if ' ' in l)
    mi = dict((l.split(':')[0], l.split()[1]) for l in rd('/proc/meminfo').split('\n') if ':' in l)
    return 'cgroup=%s memory.max=%s memory.high=%s memory.current=%s cg_file=%s cg_active_file=%s cg_inactive_file=%s cg_workingset_refault_file=%s | MemTotal=%s MemFree=%s MemAvailable=%s Cached=%s Dirty=%s Writeback=%s Active(file)=%s Inactive(file)=%s' % (
        path, rd(d + '/memory.max'), rd(d + '/memory.high'), rd(d + '/memory.current'), st.get('file'), st.get('active_file'), st.get('inactive_file'), st.get('workingset_refault_file'),
        mi.get('MemTotal'), mi.get('MemFree'), mi.get('MemAvailable'), mi.get('Cached'), mi.get('Dirty'), mi.get('Writeback'), mi.get('Active(file)'), mi.get('Inactive(file)'))
def maps():
    m = []
    for l in rd('/proc/%d/maps' % pid).split('\n'):
        f = l.split()
        if len(f) >= 6 and f[5] == exe:
            a, b = (int(x, 16) for x in f[0].split('-'))
            m.append((a, b, int(f[2], 16)))
    return m
first = resident()
o.write('sampler up: exe %s, %d MiB, resident at load start %d of %d pages\n' % (exe, size >> 20, sum(first), npages))
o.write('memory at load start: %s\n' % cg())
snaps = [(0.0, first)]
last, seen, stalls, k, nextat, nextsnap = beat(), time.monotonic(), 0, 0, 0, time.monotonic() + 1
while os.path.exists('/proc/%d' % pid):
    time.sleep(0.02)
    now = time.monotonic(); b = beat()
    if now > nextsnap and not k:
        snaps.append((now - t0, resident())); snaps = snaps[:1] + snaps[-3:]; nextsnap = now + 1
    if b != last:
        if k:
            r = resident()
            o.write('stall#%d ended after about %d ms silent; resident now %d pages\n' % (stalls, (now - seen) * 1000, sum(r)))
        last, seen, k = b, now, 0
        continue
    silent = (now - seen) * 1000
    if silent < 300 or k >= 4 or now < nextat or stalls > 6: continue
    if k == 0: stalls += 1
    k += 1; nextat = now + 0.4
    o.write('=== stall#%d sample#%d: silent %d ms, sampler clock %.3f s, loadavg [%s] io [%s] cpu [%s]\n' % (stalls, k, silent, now - t0, rd('/proc/loadavg'), rd('/proc/pressure/io').split('\n')[0], rd('/proc/pressure/cpu').split('\n')[0]))
    o.write('  memory: %s\n' % cg())
    r = resident()
    o.write('  exe resident now %d pages; snapshots: %s\n' % (sum(r), ', '.join('%.1fs:%d' % (t, sum(x)) for t, x in snaps)))
    mp = maps()
    for tid in sorted(int(t) for t in os.listdir('/proc/%d/task' % pid)):
        b = '/proc/%d/task/%d' % (pid, tid)
        comm = rd(b + '/comm'); st = rd(b + '/stat')
        state = st.rsplit(')', 1)[-1].split()[0] if ')' in st else '?'
        worker = comm.startswith('tokio-r')
        if not worker and state not in ('D', 'R'): continue
        sc = rd(b + '/syscall').split()
        pc = sc[-1] if len(sc) > 2 else '-'
        page = ''
        if pc.startswith('0x'):
            v = int(pc, 16)
            for a, e, off in mp:
                if a <= v < e:
                    i = (v - a + off) // PAGE
                    page = ' exe_page=%d resident_now=%d at_start=%d in_snapshots=%s' % (i, r[i], first[i], ''.join(str(x[i]) for _, x in snaps))
        o.write('  tid=%d comm=%s state=%s wchan=%s syscall=%s pc=%s%s\n' % (tid, comm, state, rd(b + '/wchan'), sc[0] if sc else '?', pc, page))
        ks = rd(b + '/stack')
        if ks and ks != '?' and state == 'D':
            for line in ks.split('\n')[:6]: o.write('    k ' + line + '\n')
        if worker and state == 'D':
            libc.syscall(234, pid, tid, sig)
o.write('memory at the end: %s\n' % cg())
o.write('sampler done\n')
"#;

    fn signo() -> libc::c_int {
        libc::SIGRTMIN() + 4
    }

    extern "C" fn on_signal(_: libc::c_int) {
        let mut buf = [std::ptr::null_mut::<c_void>(); 64];
        // SAFETY: glibc's backtrace into a stack buffer; write(2) is async-signal-safe.
        let n = unsafe { libc::backtrace(buf.as_mut_ptr(), 64) };
        let fd = BT_FD.load(Relaxed);
        if fd < 0 || n <= 0 {
            return;
        }
        let mut line = [0u8; 64 * 17 + 32];
        let mut at = 0;
        let tid = unsafe { libc::syscall(libc::SYS_gettid) } as u64;
        for b in b"bt tid=" {
            line[at] = *b;
            at += 1;
        }
        at = hex(&mut line, at, tid);
        for p in &buf[..n as usize] {
            line[at] = b' ';
            at += 1;
            at = hex(&mut line, at, *p as u64);
        }
        line[at] = b'\n';
        at += 1;
        unsafe { libc::write(fd, line.as_ptr().cast(), at) };
    }

    fn hex(out: &mut [u8], mut at: usize, v: u64) -> usize {
        let digits = b"0123456789abcdef";
        let mut started = false;
        for i in (0..16).rev() {
            let d = ((v >> (i * 4)) & 0xf) as usize;
            if d != 0 || started || i == 0 {
                started = true;
                out[at] = digits[d];
                at += 1;
            }
        }
        at
    }

    pub struct Ext {
        child: Option<std::process::Child>,
        out: String,
        bt: String,
    }

    /// The lag probe's beat: an 8-byte write to a tmpfs file, no allocation.
    pub fn beat() {
        if let Some(f) = HB.get() {
            let n = COUNT.fetch_add(1, Relaxed) + 1;
            let _ = f.write_at(&n.to_le_bytes(), 0);
        }
    }

    pub fn start() -> Ext {
        let pid = std::process::id();
        let hb = format!("/dev/shm/soak-hb-{pid}");
        let out = format!("/dev/shm/soak-sampler-{pid}.txt");
        let bt = format!("/dev/shm/soak-bt-{pid}.txt");
        let _ = HB.set(std::fs::File::create(&hb).expect("the heartbeat file"));
        let btf = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&bt)
            .expect("the stack file");
        use std::os::fd::IntoRawFd;
        BT_FD.store(btf.into_raw_fd(), Relaxed);
        // SAFETY: a handler for a real-time signal nothing else uses; the warm-up makes glibc
        // load its unwinder here, not inside the handler.
        unsafe {
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as usize;
            sa.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut sa.sa_mask);
            libc::sigaction(signo(), &sa, std::ptr::null_mut());
            let mut warm = [std::ptr::null_mut::<c_void>(); 4];
            libc::backtrace(warm.as_mut_ptr(), 4);
        }
        let child = std::process::Command::new("sudo")
            .args(["-n", "python3", "-I", "-c", SAMPLER])
            .arg(pid.to_string())
            .arg(&hb)
            .arg(&out)
            .arg(signo().to_string())
            .stdin(std::process::Stdio::null())
            .spawn()
            .map_err(|e| eprintln!("REPRO sampler did not start: {e}"))
            .ok();
        Ext { child, out, bt }
    }

    pub fn finish(mut ext: Ext) {
        if let Some(c) = ext.child.as_mut() {
            let _ = std::process::Command::new("sudo")
                .args(["-n", "kill", &c.id().to_string()])
                .status();
            let _ = c.wait();
        }
        let sampled = std::fs::read_to_string(&ext.out).unwrap_or_default();
        eprintln!("REPRO sampler output:\n{sampled}");
        let bt = std::fs::read_to_string(&ext.bt).unwrap_or_default();
        if bt.is_empty() {
            return;
        }
        let syms = Symbols::load();
        for line in bt.lines() {
            let mut it = line.split(' ');
            let _ = it.next();
            let tid = it.next().unwrap_or("");
            let mut out = format!("REPRO user stack {tid}:\n");
            let mut last = String::new();
            for a in it.skip(2) {
                let name = syms.name(u64::from_str_radix(a, 16).unwrap_or(0));
                if name != last {
                    out.push_str(&format!("      {name}\n"));
                    last = name;
                }
            }
            eprintln!("{out}");
        }
    }

    struct Symbols {
        bias: u64,
        syms: Vec<(u64, String)>,
        maps: Vec<(u64, u64, String)>,
    }

    impl Symbols {
        fn load() -> Self {
            let exe = std::env::current_exe().unwrap_or_default();
            let exe_s = exe.to_string_lossy().to_string();
            let mut maps = Vec::new();
            let mut first_exe = None;
            for line in std::fs::read_to_string("/proc/self/maps").unwrap_or_default().lines() {
                let f: Vec<&str> = line.split_whitespace().collect();
                if f.len() < 6 {
                    continue;
                }
                let mut r = f[0].split('-');
                let a = u64::from_str_radix(r.next().unwrap_or("0"), 16).unwrap_or(0);
                let b = u64::from_str_radix(r.next().unwrap_or("0"), 16).unwrap_or(0);
                let path = f[5..].join(" ");
                if path == exe_s && first_exe.is_none() {
                    first_exe = Some(a);
                }
                maps.push((a, b, path));
            }
            let mut syms = Vec::new();
            if let Ok(out) = std::process::Command::new("nm").args(["--defined-only", "-C"]).arg(&exe).output() {
                for line in String::from_utf8_lossy(&out.stdout).lines() {
                    let mut it = line.splitn(3, ' ');
                    let (Some(a), Some(t), Some(n)) = (it.next(), it.next(), it.next()) else {
                        continue;
                    };
                    if matches!(t, "t" | "T" | "W" | "w" | "i") {
                        if let Ok(a) = u64::from_str_radix(a, 16) {
                            syms.push((a, n.to_owned()));
                        }
                    }
                }
            }
            syms.sort_by_key(|s| s.0);
            Self { bias: first_exe.unwrap_or(0), syms, maps }
        }

        fn name(&self, ip: u64) -> String {
            let ip = ip.saturating_sub(1);
            let in_exe = ip.wrapping_sub(self.bias);
            if let Some(i) = self.syms.partition_point(|s| s.0 <= in_exe).checked_sub(1) {
                let (a, n) = &self.syms[i];
                if in_exe - a < 1 << 22 {
                    let mut n = n.clone();
                    n.truncate(200);
                    return n;
                }
            }
            for (a, b, p) in &self.maps {
                if ip >= *a && ip < *b {
                    return format!("{}+{:#x}", p.rsplit('/').next().unwrap_or(p), ip - a);
                }
            }
            format!("{ip:#x}")
        }
    }
}
