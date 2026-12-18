// SPDX-License-Identifier: AGPL-3.0-or-later
//! `soak::run::run` end to end, as `puddle-soak run` drives it: a stand-in `puddle` program that
//! only writes its connection file and waits for SIGTERM, a stand-in `msb` that runs the guest
//! script on this machine, and an in-process HTTP API that keeps the state of the four
//! workspaces. A playbook hour lasts two seconds, so a whole day takes about half a minute.
use std::collections::BTreeMap;

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::response::Response;
use tokio::net::TcpListener;

use super::super::plan::{Profile, QUICK};
use super::*;

/// What the stand-in API holds and how it misbehaves.
#[derive(Default)]
struct Fake {
    /// Workspace id to status.
    spaces: BTreeMap<String, String>,
    /// Every request as `METHOD path`.
    calls: Vec<String>,
    /// Requests answered with this status instead: `METHOD path` prefix to code.
    refuse: Vec<(String, u16)>,
    /// Requests answered with 500 once, then served: `METHOD path` prefixes.
    refuse_once: Vec<String>,
    /// Whether a stop request leaves the workspace `stopping` until it is read once.
    stop_takes_a_read: bool,
    /// Whether `/api/problems` names every workspace.
    problems_name_them: bool,
}

type Shared = Arc<Mutex<Fake>>;

fn reply(status: u16, body: impl Into<Body>) -> Response {
    Response::builder()
        .status(status)
        .body(body.into())
        .unwrap()
}

async fn handle(State(shared): State<Shared>, req: Request) -> Response {
    let method = req.method().to_string();
    let path = req.uri().path().to_owned();
    let query = req.uri().query().map(str::to_owned);
    let mut fake = shared.lock().unwrap();
    fake.calls.push(format!("{method} {path}"));
    let key = format!("{method} {path}");
    if let Some((_, code)) = fake
        .refuse
        .iter()
        .find(|(p, _)| key.starts_with(p.as_str()))
    {
        return reply(*code, "{}");
    }
    if let Some(at) = fake
        .refuse_once
        .iter()
        .position(|p| key.starts_with(p.as_str()))
    {
        fake.refuse_once.remove(at);
        return reply(500, "{}");
    }
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    match (method.as_str(), parts.as_slice()) {
        ("PUT", ["api", "rule-sets", _, "switch"] | ["api", "workspaces", _, "ports", _]) => {
            reply(200, "{}")
        }
        ("POST", ["api", "rules"]) => reply(201, "{}"),
        ("POST", ["api", "workspaces"]) => {
            let id = format!("ws-{}", fake.spaces.len());
            fake.spaces.insert(id.clone(), "running".to_owned());
            reply(202, format!("{{\"id\":\"{id}\"}}"))
        }
        ("GET", ["api", "workspaces", id]) => {
            let id = (*id).to_owned();
            let status = fake.spaces.get(&id).cloned().unwrap_or_default();
            if status == "stopping" {
                fake.spaces.insert(id, "stopped".to_owned());
            }
            reply(200, format!("{{\"status\":\"{status}\"}}"))
        }
        ("POST", ["api", "workspaces", id, "stop"]) => {
            let status = if fake.stop_takes_a_read {
                "stopping"
            } else {
                "stopped"
            };
            fake.spaces.insert((*id).to_owned(), status.to_owned());
            reply(202, "{}")
        }
        ("POST", ["api", "workspaces", id, "start"]) => {
            fake.spaces.insert((*id).to_owned(), "running".to_owned());
            reply(202, "{}")
        }
        ("DELETE", ["api", "workspaces", id]) => {
            fake.spaces.remove(*id);
            reply(200, "{}")
        }
        ("GET", ["api", "pending"]) => reply(
            200,
            r#"{"requests":[
                {"id":1,"state":"pending","host":"qa-soak-made-up.example"},
                {"id":2,"state":"pending","host":"crates.io"},
                {"id":3,"state":"allowed","host":"github.com"}]}"#,
        ),
        ("POST", ["api", "pending", _, "approve" | "deny"]) => reply(200, "{}"),
        ("POST", ["api", "backup"]) => reply(200, vec![0x1f_u8, 0x8b, 8, 0]),
        ("GET", ["api", "audit"]) => {
            // Two pages; the second repeats `next_after`, which ends the walk.
            if query.is_some_and(|q| q.contains("after=7")) {
                reply(200, r#"{"records":[{"n":2}],"next_after":7}"#)
            } else {
                reply(200, r#"{"records":[{"n":1}],"next_after":7}"#)
            }
        }
        ("GET", ["api", "problems"]) => {
            let ids: Vec<String> = fake.spaces.keys().cloned().collect();
            if fake.problems_name_them {
                reply(200, serde_json::to_string(&ids).unwrap())
            } else {
                reply(200, "[]")
            }
        }
        ("GET", ["api", "events"]) => reply(200, "data: hello\n\n"),
        _ => reply(404, "{}"),
    }
}

struct Rig {
    dir: tempfile::TempDir,
    shared: Shared,
    opts: Options,
    port: u16,
}

/// The stand-in `puddle`: writes its connection file, runs `before`, then waits and handles
/// SIGTERM with `on_term`.
fn puddle_script(port: u16, before: &str, on_term: &str) -> String {
    format!(
        "#!/bin/sh\nwhile [ $# -gt 0 ]; do [ \"$1\" != --connection-file ] || f=$2; shift; done\n\
         mkdir -p \"$(dirname \"$f\")\"\nd=$(dirname \"$f\")\n\
         printf '{{\"url\":\"http://127.0.0.1:{port}/\",\"token\":\"tok\"}}' > \"$f\"\n\
         {before}\ntrap '{on_term}' TERM\nwhile :; do sleep 0.1; done\n"
    )
}

impl Rig {
    /// A rig with the stand-in program, runtime and scripts; `profile` sets the pace.
    async fn new(profile: Profile) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let shared = Shared::default();
        let app = Router::new().fallback(handle).with_state(shared.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let puddle = dir.path().join("puddle-stand-in");
        puddle_test_kit::write_executable(&puddle, &puddle_script(port, "", "exit 0"));
        let runtime = dir.path().join("msb-runtime");
        std::fs::create_dir_all(&runtime).unwrap();
        // `msb exec ID -- su -l agent -c SCRIPT`: run SCRIPT here.
        puddle_test_kit::write_executable(
            &runtime.join("msb"),
            "#!/bin/sh\nshift 7\nexec sh -c \"$1\"\n",
        );
        let scripts = dir.path().join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        for name in [
            "build-setup.sh",
            "js-setup.sh",
            "agent-setup.sh",
            "web-setup.sh",
            "probe.sh",
            "build-round.sh",
            "js-round.sh",
            "agent-round.sh",
        ] {
            std::fs::write(scripts.join(name), format!("echo {name} \"$@\"\n")).unwrap();
        }
        let agent = dir.path().join("agent-bin");
        std::fs::write(&agent, "agent").unwrap();
        let opts = Options {
            puddle,
            runtime: Some(runtime),
            agent: Some(agent),
            out: dir.path().join("out"),
            profile,
            scripts: Some(scripts),
            ui: None,
            port: 0,
            min_ram_gib: 0,
            min_disk_gib: 0,
        };
        Self {
            dir,
            shared,
            opts,
            port,
        }
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.opts.out.join("run.log")).unwrap_or_default()
    }

    fn calls(&self) -> Vec<String> {
        self.shared.lock().unwrap().calls.clone()
    }

    fn refuse(&self, prefix: &str, code: u16) {
        self.shared
            .lock()
            .unwrap()
            .refuse
            .push((prefix.to_owned(), code));
    }

    fn puddle(&self, before: &str, on_term: &str) {
        puddle_test_kit::write_executable(
            &self.opts.puddle,
            &puddle_script(self.port, before, on_term),
        );
    }

    /// A stand-in that ends itself on a condition of the run, not after a delay: the first start
    /// when the day has begun, a restarted one when the run has logged the restart. A delay would
    /// be a wager on how fast a loaded machine gets through the day's steps.
    fn dies_on_the_run_log(&self, every_start: bool) {
        let before = if every_start {
            "if [ ! -e \"$d/seen\" ]; then : > \"$d/seen\"; m='hour 0 at'; else m='puddle serve restarted'; fi; \
             until grep -q \"$m\" \"$d/../run.log\" 2>/dev/null; do sleep 0.1; done; exit 1"
        } else {
            "if [ ! -e \"$d/seen\" ]; then : > \"$d/seen\"; \
             until grep -q 'hour 0 at' \"$d/../run.log\" 2>/dev/null; do sleep 0.1; done; exit 1; fi"
        };
        self.puddle(before, "exit 0");
    }

    /// Takes the runtime and scripts away: the run has no workspaces, only the server and the sampler.
    fn without_workloads(&mut self) {
        self.opts.runtime = None;
        self.opts.scripts = None;
    }

    fn refuse_once(&self, prefix: &str) {
        self.shared
            .lock()
            .unwrap()
            .refuse_once
            .push(prefix.to_owned());
    }

    fn script(&self, name: &str, body: &str) {
        std::fs::write(self.opts.scripts.as_ref().unwrap().join(name), body).unwrap();
    }
}

/// Two real seconds an hour, eight hours of load, one idle hour.
const FAST: Profile = Profile {
    name: "test",
    hour_secs: 2,
    active_hours: 8,
    idle_hours: 1,
};

/// A day that ends with the first hour: a restart of Puddle or a hard kill is not reached.
const SHORT: Profile = Profile {
    name: "test-short",
    hour_secs: 2,
    active_hours: 1,
    idle_hours: 1,
};

/// As `SHORT` with a night of four hours: a check of the night happens once a second, and the
/// night starts late when the day before it runs behind, so a short night can pass without one.
const LONG_NIGHT: Profile = Profile {
    name: "test-long-night",
    hour_secs: 2,
    active_hours: 1,
    idle_hours: 4,
};

/// As `SHORT` with hours long enough for a restart and the next death to fall inside the day or the night.
const DYING: Profile = Profile {
    name: "test-dying",
    hour_secs: 6,
    active_hours: 1,
    idle_hours: 1,
};

fn has(outcome: &Outcome, text: &str) -> bool {
    outcome.lines.iter().any(|l| l.contains(text))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_whole_day_plays_every_event_and_round_and_writes_its_artefacts() {
    let mut rig = Rig::new(FAST).await;
    rig.script("probe.sh", "echo same\n");
    rig.opts.ui = Some(
        "[ \"$PUDDLE_SOAK_EVENT\" != rules ] || { echo boom; exit 3; }; echo \"$PUDDLE_SOAK_URL $PUDDLE_SOAK_EVENT\""
            .to_owned(),
    );
    let out = rig.opts.out.clone();
    let outcome = run(rig.opts.clone()).await.unwrap();
    let log = rig.log();
    let calls = rig.calls();

    for want in [
        "event inbox-batch",
        "event restart-js",
        "event restart-puddle",
        "event backup",
        "event hard-kill",
        "inbox batch: 1 allowed, 1 denied",
        "backup: 4 bytes",
        "activity: passed",
        "inbox-keys: passed",
        "the night begins",
        "the morning round",
        "web app answered 0 s after RestartPuddle",
        "web app answered 0 s after HardKill",
        "setup of qa-soak-js: exit 0 in ",
        "limit puddle serve start: longest ",
        "limit guest setup, probe or baseline script: longest ",
        "limit ui command: longest ",
        "limit web app answers after a restart: longest ",
        "limit request to the API or the web app: longest ",
    ] {
        assert!(log.contains(want), "{want:?} missing from\n{log}");
    }
    assert!(calls.contains(&"POST /api/workspaces/ws-1/stop".to_owned()));
    assert!(calls.contains(&"POST /api/workspaces/ws-1/start".to_owned()));
    assert!(calls.contains(&"PUT /api/workspaces/ws-3/ports/3000".to_owned()));
    assert!(calls.contains(&"DELETE /api/workspaces/ws-3".to_owned()));
    assert!(calls.contains(&"POST /api/pending/1/deny".to_owned()));
    assert!(calls.contains(&"POST /api/pending/2/approve".to_owned()));
    assert!(calls.contains(&"GET /api/events".to_owned()));

    assert!(
        has(&outcome, "the rules event failed in the UI"),
        "{:?}",
        outcome.lines
    );
    assert!(outcome.major);
    let ui_log = std::fs::read_to_string(out.join("ui-rules.log")).unwrap();
    assert!(ui_log.contains("boom"), "{ui_log}");
    let rounds = std::fs::read_to_string(out.join("rounds.tsv")).unwrap();
    assert!(rounds.contains("Build\t"), "{rounds}");
    assert!(rounds.contains("Agent\t"), "{rounds}");
    let audit = std::fs::read_to_string(out.join("audit.jsonl")).unwrap();
    assert_eq!(audit.lines().count(), 2, "{audit}");
    assert!(out.join("problems.json").exists());
    assert!(out.join("summary.md").exists());
    let findings = std::fs::read_to_string(out.join("findings.txt")).unwrap();
    assert!(findings.contains("finding(s)"), "{findings}");
    assert!(out.join("program/runtime/puddle-agent").exists());
    drop(rig.dir);
}

/// A round that is still running when the loops stop is waited for, however long it takes: the
/// round is held by the test, not by a delay that a loaded machine could outlast.
#[tokio::test]
async fn the_loops_stop_only_when_the_round_in_flight_ends() {
    let mut rig = Rig::new(SHORT).await;
    rig.without_workloads();
    let mut bare = bare_run(&rig);
    let (release, held) = tokio::sync::oneshot::channel::<()>();
    bare.loops.push((
        Workload::Build,
        tokio::spawn(async move {
            let _ = held.await;
        }),
    ));
    let bare_log = rig.dir.path().join("bare.log");
    let release_when_waiting = async {
        // flake-ok: waits for the log line that says the stop began, then acts once
        while !std::fs::read_to_string(&bare_log)
            .is_ok_and(|l| l.contains("waiting for Build's last round"))
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        release.send(()).unwrap();
    };
    tokio::join!(bare.stop_loops(), release_when_waiting);
    assert!(bare.loops.is_empty());
}

/// Three hours of load: a restart of Puddle and the UI events are reached.
const MID: Profile = Profile {
    name: "test-mid",
    hour_secs: 2,
    active_hours: 3,
    idle_hours: 1,
};

/// Five hours of load: the backup and the hard kill are reached.
const LATE: Profile = Profile {
    name: "test-late",
    hour_secs: 2,
    active_hours: 5,
    idle_hours: 1,
};

/// A `Run` over a stand-in server, to call its steps one at a time.
fn bare_run(rig: &Rig) -> Run {
    let child = Command::new("sleep")
        .arg("30")
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let api = Target {
        addr: "127.0.0.1:1".to_owned(),
        token: None,
    };
    let sampler = Sampler::start(
        Config {
            api: api.clone(),
            w4: None,
            process_prefixes: Vec::new(),
            db: None,
            files: Vec::new(),
            disk: None,
        },
        now,
    );
    Run {
        opts: rig.opts.clone(),
        log: Log {
            sink: Arc::new(Mutex::new(
                std::fs::File::create(rig.dir.path().join("bare.log")).unwrap(),
            )),
            start: Instant::now(),
            profile: rig.opts.profile,
        },
        data: rig.dir.path().join("data"),
        exe: rig.opts.puddle.clone(),
        serve: Serve {
            child,
            api,
            took: Duration::ZERO,
        },
        sampler: Arc::new(tokio::sync::Mutex::new(sampler)),
        notes: Vec::new(),
        spaces: Vec::new(),
        loops: Vec::new(),
        loop_failures: Arc::new(Mutex::new(Vec::new())),
        skips: Vec::new(),
        cuts: Cuts::default(),
        crashes: 0,
        headroom: Headroom::default(),
    }
}

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| (*s).to_owned()).collect()
}

#[tokio::test]
async fn the_run_command_prints_a_major_and_exits_1() {
    let mut rig = Rig::new(QUICK).await;
    rig.without_workloads();
    // A server that dies on its own twice: both crashes are findings, the second ends the run.
    rig.dies_on_the_run_log(true);
    let mut out = Vec::new();
    let code = super::super::cli::run(
        &args(&[
            "run",
            "--puddle",
            rig.opts.puddle.to_str().unwrap(),
            "--out",
            rig.opts.out.to_str().unwrap(),
            "--profile",
            "quick",
            "--min-ram-gib",
            "0",
            "--min-disk-gib",
            "0",
        ]),
        &mut out,
    )
    .await
    .unwrap();
    let text = String::from_utf8(out).unwrap();
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("puddle serve ended by itself"), "{text}");
    assert!(
        text.contains("a second unplanned crash ends the run"),
        "{text}"
    );
    assert!(text.ends_with("MAJOR: the run fails\n"), "{text}");
}

#[tokio::test]
async fn the_run_command_rejects_what_it_cannot_run() {
    let cli = |a: &[&str]| {
        let a = args(a);
        async move {
            super::super::cli::run(&a, &mut Vec::new())
                .await
                .unwrap_err()
        }
    };
    assert_eq!(cli(&["run", "--out", "x"]).await, "--puddle is required");
    assert_eq!(cli(&["run", "--puddle", "p"]).await, "--out is required");
    assert_eq!(
        cli(&["run", "--puddle", "p", "--out", "x", "--profile", "nope"]).await,
        "--profile: no profile `nope`"
    );
    assert_eq!(
        cli(&["run", "stray", "--puddle", "p", "--out", "x"]).await,
        "unexpected word `stray`; options are --name value"
    );
    assert_eq!(
        cli(&["sample", "stray", "--out", "x", "--api", "a"]).await,
        "unexpected word `stray`; options are --name value"
    );
}

#[tokio::test]
async fn a_run_that_cannot_start_its_server_is_an_error_not_a_finding() {
    let rig = Rig::new(QUICK).await;
    rig.puddle("", "exit 0");
    puddle_test_kit::write_executable(&rig.opts.puddle, "#!/bin/sh\nexit 7\n");
    let err = run(rig.opts.clone()).await.unwrap_err();
    assert!(err.starts_with("puddle serve exited at start"), "{err}");
}

#[tokio::test]
async fn a_run_whose_sampler_writes_nothing_is_an_error() {
    let mut rig = Rig::new(QUICK).await;
    rig.without_workloads();
    // `metrics.tsv` cannot be appended to when a folder stands in its place.
    std::fs::create_dir_all(rig.opts.out.join("metrics.tsv")).unwrap();
    let err = run(rig.opts.clone()).await.unwrap_err();
    assert_eq!(err, "the sampler wrote nothing while it ran alone");
}

#[tokio::test]
async fn a_server_that_dies_once_is_restarted_and_the_run_goes_on() {
    let mut rig = Rig::new(SHORT).await;
    rig.without_workloads();
    // The first start dies once the day has begun; the next one stays.
    rig.dies_on_the_run_log(false);
    let outcome = run(rig.opts.clone()).await.unwrap();
    assert!(
        has(&outcome, "puddle serve ended by itself"),
        "{:?}",
        outcome.lines
    );
    assert!(has(&outcome, "crash 1 of the run"), "{:?}", outcome.lines);
    assert!(!has(&outcome, "second unplanned"), "{:?}", outcome.lines);
    assert!(outcome.major);
}

#[tokio::test]
async fn a_server_that_keeps_dying_ends_the_night_early() {
    let mut rig = Rig::new(DYING).await;
    rig.without_workloads();
    // Each start dies as soon as the run can see it: the first once the day has begun, the next once the restart is logged.
    rig.dies_on_the_run_log(true);
    let outcome = run(rig.opts.clone()).await.unwrap();
    assert!(
        has(&outcome, "a second unplanned crash ends the run"),
        "{:?}",
        outcome.lines
    );
}

#[tokio::test]
async fn each_refused_setup_call_names_what_it_was_doing() {
    for (prefix, want) in [
        (
            "PUT /api/rule-sets/builtin:package-registries",
            "switch on package-registries: 500",
        ),
        ("POST /api/rules", "allow sh.rustup.rs: 500"),
        ("POST /api/workspaces", "create qa-soak-build: 500"),
    ] {
        let rig = Rig::new(SHORT).await;
        rig.refuse(prefix, 500);
        let err = run(rig.opts.clone()).await.unwrap_err();
        assert!(err.contains(want), "{err}");
    }
}

#[tokio::test]
async fn a_setup_script_that_fails_ends_the_run_with_its_output() {
    let rig = Rig::new(SHORT).await;
    rig.script("js-setup.sh", "echo no network; exit 4\n");
    let err = run(rig.opts.clone()).await.unwrap_err();
    assert!(err.starts_with("setup of qa-soak-js: exit 4"), "{err}");
    assert!(err.contains("no network"), "{err}");
}

#[tokio::test]
async fn a_web_app_that_does_not_start_after_a_restart_is_a_finding_not_the_end() {
    let rig = Rig::new(SHORT).await;
    // The first start works; the one after the JavaScript workspace's restart does not.
    let seen = rig.dir.path().join("web-seen");
    rig.script(
        "web-setup.sh",
        &format!(
            "[ ! -e {0} ] || {{ echo boom; exit 1; }}\n: > {0}\n",
            seen.display()
        ),
    );
    let outcome = run(rig.opts.clone()).await.unwrap();
    assert!(
        has(&outcome, "the web app did not start: boom"),
        "{:?}",
        outcome.lines
    );
}

#[tokio::test]
async fn a_loop_round_that_fails_or_is_killed_is_a_finding_with_its_last_lines() {
    let rig = Rig::new(SHORT).await;
    // The baseline passes; every later round fails, and a build round outlasts its limit (twice
    // its period, 1.3 s here) and is killed.
    rig.script(
        "agent-round.sh",
        "[ \"$1\" = baseline ] || { echo failing; exit 2; }\n",
    );
    rig.script(
        "build-round.sh",
        "case \"$1\" in baseline|morning) ;; *) sleep 5;; esac\n",
    );
    let outcome = run(rig.opts.clone()).await.unwrap();
    assert!(
        has(
            &outcome,
            "a loop round failed: Agent round 0: exit 2: failing"
        ),
        "{:?}",
        outcome.lines
    );
    assert!(
        has(&outcome, "Build round 0: exit 124"),
        "{:?}",
        outcome.lines
    );
}

#[tokio::test]
async fn a_server_that_dies_twice_in_the_day_ends_the_day() {
    let rig = Rig::new(DYING).await;
    rig.dies_on_the_run_log(true);
    let outcome = run(rig.opts.clone()).await.unwrap();
    assert!(
        has(&outcome, "a second unplanned crash ends the run"),
        "{:?}",
        outcome.lines
    );
    assert!(!rig.log().contains("the night begins"));
}

#[tokio::test]
async fn a_round_that_is_started_while_the_last_one_runs_is_skipped_and_the_third_in_a_row_is_major()
 {
    let mut rig = Rig::new(SHORT).await;
    rig.without_workloads();
    let run_dir = rig.opts.out.clone();
    std::fs::create_dir_all(&run_dir).unwrap();
    let mut bare = bare_run(&rig);
    bare.spaces.push(Space {
        name: "qa-soak-build",
        id: "ws-0".to_owned(),
    });
    let stuck = tokio::spawn(std::future::pending::<()>());
    bare.loops.push((Workload::Build, stuck));
    for round in 1..=3 {
        bare.start_round(Workload::Build, round);
    }
    let severities: Vec<Severity> = bare.notes.iter().map(|n| n.severity).collect();
    assert_eq!(
        severities,
        [Severity::Minor, Severity::Minor, Severity::Major]
    );
    assert!(
        bare.notes[2]
            .text
            .contains("Build round 3 skipped: the last one still runs (3 in a row)"),
        "{:?}",
        bare.notes
    );
    // A workload whose workspace does not exist starts nothing.
    bare.start_round(Workload::Js, 0);
    assert_eq!(bare.loops.len(), 1);
}

#[tokio::test]
async fn a_restart_of_the_js_workspace_that_is_refused_or_slow_is_a_finding() {
    let rig = Rig::new(SHORT).await;
    rig.refuse("POST /api/workspaces/ws-1/stop", 500);
    let outcome = run(rig.opts.clone()).await.unwrap();
    assert!(
        has(&outcome, "stop the JavaScript workspace: 500"),
        "{:?}",
        outcome.lines
    );

    let rig = Rig::new(SHORT).await;
    rig.refuse("POST /api/workspaces/ws-1/start", 500);
    let outcome = run(rig.opts.clone()).await.unwrap();
    assert!(
        has(&outcome, "start qa-soak-js after the restart: 500"),
        "{:?}",
        outcome.lines
    );
}

#[tokio::test]
async fn the_inbox_batch_names_a_refused_listing_or_answer() {
    let rig = Rig::new(SHORT).await;
    rig.refuse("GET /api/pending", 500);
    let outcome = run(rig.opts.clone()).await.unwrap();
    assert!(
        has(&outcome, "GET /api/pending: 500"),
        "{:?}",
        outcome.lines
    );

    let rig = Rig::new(SHORT).await;
    rig.refuse("POST /api/pending/2/approve", 500);
    let outcome = run(rig.opts.clone()).await.unwrap();
    assert!(
        has(&outcome, "approve crates.io: 500"),
        "{:?}",
        outcome.lines
    );
}

#[tokio::test]
async fn a_workspace_that_stops_in_the_night_is_a_finding_unless_a_notice_says_why() {
    for (notice, want) in [
        (false, "stopped by itself in the night"),
        (true, "(with a notice)"),
    ] {
        let rig = Rig::new(LONG_NIGHT).await;
        rig.shared.lock().unwrap().problems_name_them = notice;
        let (shared, log_path) = (rig.shared.clone(), rig.opts.out.join("run.log"));
        let flipper = tokio::spawn(async move {
            // flake-ok: waits for the run's own log line that says the night began, then acts once
            loop {
                if std::fs::read_to_string(&log_path).is_ok_and(|l| l.contains("the night begins"))
                {
                    shared
                        .lock()
                        .unwrap()
                        .spaces
                        .insert("ws-1".to_owned(), "stopped".to_owned());
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        });
        let outcome = run(rig.opts.clone()).await.unwrap();
        flipper.await.unwrap();
        assert!(has(&outcome, want), "{notice}: {:?}", outcome.lines);
        assert_eq!(
            has(&outcome, "and no notice says why"),
            !notice,
            "{:?}",
            outcome.lines
        );
    }
}

#[tokio::test]
async fn the_morning_is_compared_with_hour_0() {
    let rig = Rig::new(SHORT).await;
    // The probes never read the same twice, and the morning build round is slow.
    rig.script("probe.sh", "date +%s%N\n");
    rig.script("build-round.sh", "[ \"$1\" != morning ] || sleep 7\n");
    let outcome = run(rig.opts.clone()).await.unwrap();
    assert!(
        has(&outcome, "the morning probes differ from hour 0"),
        "{:?}",
        outcome.lines
    );
    assert!(has(&outcome, "morning round took"), "{:?}", outcome.lines);
}

#[tokio::test]
async fn a_baseline_round_that_fails_is_a_finding_with_its_last_lines() {
    let rig = Rig::new(SHORT).await;
    rig.script(
        "js-round.sh",
        "[ \"$1\" != baseline ] || { echo bad-baseline; exit 5; }\n",
    );
    let outcome = run(rig.opts.clone()).await.unwrap();
    assert!(
        has(&outcome, "Js baseline round failed: exit 5: bad-baseline"),
        "{:?}",
        outcome.lines
    );
}

#[tokio::test]
async fn a_restart_of_puddle_that_ends_badly_and_events_without_a_ui_command_are_findings_or_skips()
{
    let rig = Rig::new(MID).await;
    // The server answers SIGTERM with a failure status.
    rig.puddle("", "exit 3");
    let outcome = run(rig.opts.clone()).await.unwrap();
    assert!(
        has(&outcome, "puddle serve did not quit cleanly"),
        "{:?}",
        outcome.lines
    );
    let log = rig.log();
    assert!(log.contains("activity: no --ui command, skipped"), "{log}");
}

#[tokio::test]
async fn a_refused_backup_and_a_server_that_leaves_a_process_behind_are_findings() {
    let rig = Rig::new(LATE).await;
    rig.refuse("POST /api/backup", 500);
    // A child that outlives the server's kill by more than the 5 s the bar allows.
    rig.puddle("sleep 12 &", "exit 0");
    let outcome = run(rig.opts.clone()).await.unwrap();
    assert!(
        has(&outcome, "backup while the loops run: 500"),
        "{:?}",
        outcome.lines
    );
    assert!(
        has(&outcome, "outlived the hard kill by 5 s"),
        "{:?}",
        outcome.lines
    );
}

#[tokio::test]
async fn a_guest_round_that_cannot_run_reports_why() {
    let rig = Rig::new(SHORT).await;
    let space = Space {
        name: "qa-soak-build",
        id: "x".to_owned(),
    };
    let data = rig.dir.path();
    let limit = Duration::from_secs(5);
    let mut no_scripts = rig.opts.clone();
    no_scripts.scripts = None;
    assert_eq!(
        guest(&no_scripts, data, &space, "a.sh", &[], limit).await,
        (127, "no runtime or scripts".to_owned())
    );
    let (code, text) = guest(&rig.opts, data, &space, "missing.sh", &[], limit).await;
    assert_eq!(code, 127);
    assert!(text.starts_with("missing.sh: "), "{text}");
    let mut no_msb = rig.opts.clone();
    no_msb.runtime = Some(rig.dir.path().join("empty"));
    let (code, text) = guest(&no_msb, data, &space, "probe.sh", &[], limit).await;
    assert_eq!(code, -1);
    assert!(text.starts_with("msb exec: "), "{text}");
}

#[test]
fn a_minor_note_reads_minor() {
    let note = Note {
        severity: Severity::Minor,
        text: "skipped".to_owned(),
    };
    assert_eq!(note.to_string(), "MINOR Run skipped");
}

#[test]
fn a_quiet_series_and_no_notes_pass_and_the_report_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let mut series = Series::default();
    for i in 0..=(12 * 12) {
        series.push(5000 + i * 300, "proc.w.1.rss_kb", 100_000.0);
        series.push(5000 + i * 300, "api.health.ms", 20.0);
    }
    let metrics = dir.path().join("metrics.tsv");
    std::fs::write(&metrics, series.render()).unwrap();
    let schedule = Schedule {
        start: 5000,
        active_secs: 8 * 3600,
        idle_secs: 4 * 3600,
        hour: 3600,
    };
    let outcome = verdict(dir.path(), &metrics, schedule, &[]).unwrap();
    assert!(!outcome.major, "{:?}", outcome.lines);
    let report = std::fs::read_to_string(dir.path().join("findings.txt")).unwrap();
    assert!(
        report.ends_with("0 finding(s), no MAJOR: the run passes\n"),
        "{report}"
    );
}

#[tokio::test]
async fn a_workspace_that_is_slow_to_stop_and_a_port_that_is_slow_to_forward_are_waited_for() {
    let rig = Rig::new(SHORT).await;
    rig.shared.lock().unwrap().stop_takes_a_read = true;
    // The agent has not listed the web app's listener yet at the first forward.
    rig.refuse_once("PUT /api/workspaces/ws-3/ports/3000");
    let outcome = run(rig.opts.clone()).await.unwrap();
    assert!(!has(&outcome, "did not stop"), "{:?}", outcome.lines);
    assert!(!has(&outcome, "forward of port"), "{:?}", outcome.lines);
    let forwards = rig
        .calls()
        .iter()
        .filter(|c| *c == "PUT /api/workspaces/ws-3/ports/3000")
        .count();
    assert!(forwards >= 2, "{forwards}");
}

#[tokio::test]
async fn an_audit_log_that_cannot_be_read_leaves_an_empty_file() {
    let rig = Rig::new(SHORT).await;
    rig.refuse("GET /api/audit", 500);
    run(rig.opts.clone()).await.unwrap();
    let audit = std::fs::read_to_string(rig.opts.out.join("audit.jsonl")).unwrap();
    assert_eq!(audit, "");
}

#[tokio::test]
async fn a_server_that_does_not_come_back_from_the_planned_restart_ends_the_run() {
    let rig = Rig::new(MID).await;
    // Starts once; any later start exits at once.
    rig.puddle("[ ! -e \"$d/seen\" ] || exit 9\n: > \"$d/seen\"", "exit 0");
    let outcome = run(rig.opts.clone()).await.unwrap();
    assert!(
        has(&outcome, "puddle serve exited at start"),
        "{:?}",
        outcome.lines
    );
    assert!(!rig.log().contains("the night begins"));
}

#[tokio::test]
async fn page_loads_open_the_event_stream_and_skip_a_server_that_is_down() {
    let rig = Rig::new(SHORT).await;
    let up = Target {
        addr: format!("127.0.0.1:{}", rig.port),
        token: Some("tok".to_owned()),
    };
    let slot = Arc::new(Mutex::new(up));
    let loads = tokio::spawn(page_loads(slot.clone(), Duration::from_millis(50)));
    // flake-ok: waits for the stand-in API to record the stream request, bounded by the deadline
    let deadline = Instant::now() + Duration::from_secs(10);
    while !rig.calls().contains(&"GET /api/events".to_owned()) {
        assert!(Instant::now() < deadline, "no page load reached the API");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // Nothing listens on port 1: the loop goes on without a request.
    *slot.lock().unwrap() = Target {
        addr: "127.0.0.1:1".to_owned(),
        token: None,
    };
    // flake-ok: an absence window; the loop must still be alive after a few of its 50 ms rounds
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!loads.is_finished());
    loads.abort();
}
