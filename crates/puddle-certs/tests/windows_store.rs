// SPDX-License-Identifier: AGPL-3.0-or-later
//! The real Windows certificate stores (Windows CI job): a root in `CurrentUser\Disallowed` is
//! not exported, machine (Intune-style) and Group Policy roots are, and a `CurrentUser\Root`
//! root is wherever the session may add one (the development certificate's trust dialog is
//! answered No and Yes on the runner by `ci/trust-dialog.ps1`, see `trust_dialog`).
//!
//! These tests change the stores of the user running them, so they only run where `CI` or
//! `PUDDLE_STORE_TESTS` is set; elsewhere they pass without doing anything. Every certificate
//! they add is removed again, pass or fail. The stores are one state for the whole machine, so
//! the tests take turns: each holds [`lock_stores`] from start to end.
#![cfg(windows)]
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    clippy::print_stderr,
    reason = "test helpers outside #[test] fns: a failed setup fails the test"
)]

use std::cell::Cell;
use std::ffi::OsStr;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use puddle_certs::{
    CorporateRoots, Fingerprint, Location, Physical, SkipReason, StoreName, StoreSource,
    read_host_stores,
};

const CU_ROOT: StoreSource =
    StoreSource::new(Location::CurrentUser, StoreName::Root, Physical::Default);
const LM_ROOT: StoreSource =
    StoreSource::new(Location::LocalMachine, StoreName::Root, Physical::Default);
const LM_ROOT_GP: StoreSource = StoreSource::new(
    Location::LocalMachine,
    StoreName::Root,
    Physical::GroupPolicy,
);

/// The longest one PowerShell call may take. A call is usually 1 to 3 s (a workstation under heavy
/// load only reaches 2 to 3 s), but on the hosted runner the first calls of a job sometimes stall,
/// cause not shown. Of the last 27 runs that printed durations, 4 had a store test over 26 s
/// (slowest 51 s, all passed), and one had two unrelated first calls (an `X509Certificate2` import
/// and a `Get-CimInstance` query) run over 20 s. 60 s is above the slowest whole test seen, so a
/// slow call finishes and a hung one (adding to `CurrentUser\Root` also waits for a confirmation
/// dialog on an interactive desktop) is still killed and named; [`TEST_BUDGET`] keeps a hang
/// inside nextest's 120 s.
const CALL_LIMIT: Duration = Duration::from_secs(60);

/// What one test may spend on waiting for its turn at the stores and on its PowerShell calls
/// together, so that a test with several calls still fails with a named cause before nextest
/// kills the process at 120 s. A call never gets less than [`MIN_CALL`], so a cleanup after a spent
/// budget can still try to remove its certificate.
const TEST_BUDGET: Duration = Duration::from_secs(100);

/// The least a call is given when the test's budget is spent. A cleanup stops at its first hung
/// call, so a spent budget costs at most one more call.
const MIN_CALL: Duration = Duration::from_secs(5);

const _: () = assert!(
    TEST_BUDGET.as_secs() + MIN_CALL.as_secs() < 120,
    "a spent budget plus one more call must end before nextest's 120 s per-test kill"
);

thread_local! {
    /// When this test's budget ends; set when it asks for its turn at the stores. A test that
    /// never takes the lock is bound by [`CALL_LIMIT`] per call only.
    static DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// What the next call may take, and whether the test's budget (not [`CALL_LIMIT`]) set it.
fn call_limit() -> (Duration, bool) {
    match DEADLINE.get() {
        Some(deadline) => {
            let left = deadline.saturating_duration_since(Instant::now());
            if left < CALL_LIMIT {
                (left.max(MIN_CALL), true)
            } else {
                (CALL_LIMIT, false)
            }
        }
        None => (CALL_LIMIT, false),
    }
}

/// Held for a test's whole run: a test that reads the stores must not see another test's
/// certificate come and go between two reads. A file lock, so it holds across nextest's test
/// processes and `cargo test`'s threads alike; the OS releases it when a test process dies.
/// The holder's name goes in a second file: Windows refuses reads of a locked file.
struct StoreLock {
    _file: File,
    holder: PathBuf,
}

impl Drop for StoreLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.holder);
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "the lock is shared by every test process, so it must sit at one fixed path"
)]
fn lock_paths() -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir();
    (
        dir.join("puddle-store-tests.lock"),
        dir.join("puddle-store-tests.holder"),
    )
}

/// Who this process is, as the next waiter should see it: nextest runs one test per process and
/// passes its name as an argument, `cargo test` names the thread.
fn who_am_i() -> String {
    format!(
        "pid {}, thread {:?}, arguments {:?}",
        std::process::id(),
        std::thread::current().name().unwrap_or("unnamed"),
        std::env::args().skip(1).collect::<Vec<_>>()
    )
}

/// Takes the lock at `lock`, polling for `wait`; `Err` names the holder written to `holder`.
fn acquire(lock: &Path, holder: &Path, wait: Duration) -> Result<StoreLock, String> {
    let file = File::create(lock).unwrap();
    let start = Instant::now();
    // flake-ok: a bounded retry of taking the lock whose timeout is an `Err` naming the holder (a test checks it), not a panic
    loop {
        match file.try_lock() {
            Ok(()) => {
                std::fs::write(holder, who_am_i()).unwrap();
                return Ok(StoreLock {
                    _file: file,
                    holder: holder.to_owned(),
                });
            }
            Err(std::fs::TryLockError::WouldBlock) => {}
            Err(std::fs::TryLockError::Error(e)) => panic!("locking {}: {e}", lock.display()),
        }
        if start.elapsed() >= wait {
            let who = std::fs::read_to_string(holder)
                .unwrap_or_else(|_| "unknown (no holder file)".to_owned());
            return Err(format!(
                "no turn at the certificate stores after {wait:?}; last recorded holder {who} (a process that was killed leaves its record, so it may be gone; otherwise the stores are wedged or the holder is hung in a PowerShell call: see its output)"
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn lock_stores() -> StoreLock {
    DEADLINE.set(Some(Instant::now() + TEST_BUDGET));
    let (lock, holder) = lock_paths();
    acquire(&lock, &holder, TEST_BUDGET).unwrap_or_else(|e| panic!("{e}"))
}

/// The lock when the store tests run here, `None` when they are skipped.
fn enabled() -> Option<StoreLock> {
    let on = std::env::var_os("CI").is_some() || std::env::var_os("PUDDLE_STORE_TESTS").is_some();
    if !on {
        // The tests edit the machine's certificate stores, so they run where CI is set or where the
        // person asked with PUDDLE_STORE_TESTS=1; the Windows job sets PUDDLE_REQUIRE_STORE_TESTS to
        // fail if it ever stops qualifying.
        assert!(
            std::env::var_os("PUDDLE_REQUIRE_STORE_TESTS").is_none(),
            "PUDDLE_REQUIRE_STORE_TESTS is set but the store tests are not enabled (set CI or PUDDLE_STORE_TESTS)"
        );
        eprintln!("skipped: changes the certificate stores; set PUDDLE_STORE_TESTS=1 to run");
        return None;
    }
    Some(lock_stores())
}

/// Why a child process call failed: a hang is told apart from an exit so a cleanup can stop
/// calling a store that no longer answers.
enum Failure {
    TimedOut(String),
    Exited(String),
}

impl Failure {
    fn into_message(self) -> String {
        match self {
            Self::TimedOut(m) | Self::Exited(m) => m,
        }
    }
}

/// `HH:MM:SS` UTC, so the nextest dump of a hung run shows when the last call started.
fn clock() -> String {
    let secs = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        % 86_400;
    format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

/// Kills `child` and everything it started: a PowerShell killed alone leaves its own children
/// holding the stores for the next test.
fn kill_tree(child: &mut std::process::Child) {
    let _ = Command::new("taskkill.exe")
        .args(["/T", "/F", "/PID", &child.id().to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = child.kill();
    let _ = child.wait();
}

/// The machine-wide counters of [`machine_state`]: a label and the `typeperf` path, in the order
/// `typeperf` prints their columns.
const COUNTERS: [(&str, &str); 6] = [
    ("% Processor Time", "\\Processor(_Total)\\% Processor Time"),
    ("Processor Queue Length", "\\System\\Processor Queue Length"),
    ("Processes", "\\System\\Processes"),
    ("Handle Count", "\\Process(_Total)\\Handle Count"),
    ("Available MBytes", "\\Memory\\Available MBytes"),
    (
        "Avg. Disk Queue Length",
        "\\PhysicalDisk(_Total)\\Avg. Disk Queue Length",
    ),
];

/// `typeperf`'s CSV as one `counters:` line: the last sample, each value named by its position in
/// [`COUNTERS`]. The names come from here, not from the CSV header: a runner printed a header
/// without its first name over rows that still carried every value, and a test that searched the
/// header for `Processor Time` failed on that. Output with no sample row is kept as it came.
fn counter_report(csv: &str) -> String {
    let fields = |line: &str| -> Vec<String> {
        line.trim()
            .split("\",\"")
            .map(|f| f.trim_matches('"').trim().to_owned())
            .collect()
    };
    let sample = csv
        .lines()
        .filter(|l| l.trim_start().starts_with('"') && !l.contains("PDH-CSV"))
        .map(fields)
        .rfind(|row| row.len() == COUNTERS.len() + 1)
        .and_then(|row| {
            let (time, values) = row.split_first()?;
            Some((time.clone(), values.to_vec()))
        });
    match sample {
        Some((time, row)) => {
            let values: Vec<String> = COUNTERS
                .iter()
                .zip(&row)
                .map(|((label, _), value)| format!("{label} = {value}"))
                .collect();
            format!("counters at {}: {}\n", time, values.join(", "))
        }
        None => format!("counters: no sample row in typeperf output:\n{csv}\n"),
    }
}

/// The services whose state [`machine_state`] reads: Group Policy and the cryptographic services.
const SERVICES: [&str; 2] = ["gpsvc", "CryptSvc"];

/// How many Group Policy events [`machine_state`] prints.
const GROUP_POLICY_EVENTS: u32 = 15;

/// What the machine was doing at a PowerShell timeout, so the next stall names its cause: the
/// PowerShell family, test binaries and likely CPU holders from `tasklist /v` (status, CPU time),
/// how many `powershell.exe` run at once (other tests and the doctor start them too), and the
/// counters of the whole machine (CPU, run queue, handles, free memory, processes, disk queue).
/// Only native tools that do not start PowerShell, each bounded, so the capture adds no stall.
fn machine_state(hung_pid: Option<u32>) -> String {
    const TOOL_LIMIT: Duration = Duration::from_secs(10);
    const WATCHED: [&str; 11] = [
        "powershell",
        "pwsh",
        "puddle",
        "windows_store",
        "doctor",
        "git_inject",
        "certutil",
        "msmpeng",
        "tiworker",
        "trustedinstaller",
        "wmiprvse",
    ];
    use std::fmt::Write as _;
    let mut out = String::new();
    let _ = writeln!(out, "--- machine state at {} ---", clock());
    let mut tasklist = Command::new("tasklist.exe");
    tasklist.args(["/v", "/fo", "csv", "/nh"]);
    match run_bounded_with(tasklist, "tasklist /v", TOOL_LIMIT, false) {
        Ok(text) => {
            let image = |line: &str| line.trim_start_matches('"').to_ascii_lowercase();
            let running = |name: &str| text.lines().filter(|l| image(l).starts_with(name)).count();
            let _ = writeln!(
                out,
                "powershell.exe running at once: {}, pwsh.exe: {}, processes: {}",
                running("powershell.exe"),
                running("pwsh.exe"),
                text.lines().count()
            );
            for line in text.lines() {
                let lower = line.to_ascii_lowercase();
                if WATCHED.iter().any(|name| lower.contains(name)) {
                    out.push_str(line);
                    out.push('\n');
                }
            }
        }
        Err(failure) => {
            let _ = writeln!(out, "tasklist: {}", failure.into_message());
        }
    }
    let mut counters = Command::new("typeperf.exe");
    counters
        .args(COUNTERS.iter().map(|(_, path)| *path))
        .args(["-sc", "2"]);
    match run_bounded_with(counters, "typeperf", TOOL_LIMIT, false) {
        Ok(text) => out.push_str(&counter_report(&text)),
        Err(failure) => {
            let _ = writeln!(out, "counters: typeperf: {}", failure.into_message());
        }
    }
    out.push_str(&service_state(TOOL_LIMIT));
    out.push_str(&group_policy_log(TOOL_LIMIT));
    if let Some(pid) = hung_pid {
        out.push_str(&wait_reasons(pid, TOOL_LIMIT));
        out.push_str(&hang_dump(pid, TOOL_LIMIT));
    }
    out
}

/// The services a certificate-store or policy write goes through, from `sc query` (no PowerShell):
/// one `name: STATE` line each, or the tool's failure.
fn service_state(limit: Duration) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    for service in SERVICES {
        let mut query = Command::new("sc.exe");
        query.args(["query", service]);
        match run_bounded_with(query, "sc query", limit, false) {
            Ok(text) => {
                let state = text
                    .lines()
                    .find(|l| l.trim_start().starts_with("STATE"))
                    .map_or("no STATE line", str::trim);
                let _ = writeln!(out, "service {service}: {state}");
            }
            Err(failure) => {
                let _ = writeln!(out, "service {service}: {}", failure.into_message());
            }
        }
    }
    out
}

/// The newest [`GROUP_POLICY_EVENTS`] events of the Group Policy operational log, newest first:
/// a policy refresh that runs while a test writes `HKLM\SOFTWARE\Policies` shows here.
fn group_policy_log(limit: Duration) -> String {
    let mut query = Command::new("wevtutil.exe");
    query.args([
        "qe",
        "Microsoft-Windows-GroupPolicy/Operational",
        &format!("/c:{GROUP_POLICY_EVENTS}"),
        "/rd:true",
        "/f:text",
    ]);
    match run_bounded_with(query, "wevtutil GroupPolicy/Operational", limit, false) {
        Ok(text) => {
            let brief: Vec<&str> = text
                .lines()
                .map(str::trim)
                .filter(|l| {
                    ["Date:", "Event ID:", "Description:"]
                        .iter()
                        .any(|key| l.starts_with(key))
                        || l.starts_with("Group Policy")
                        || l.starts_with("Completed")
                        || l.starts_with("Starting")
                })
                .collect();
            format!(
                "GroupPolicy/Operational, newest {GROUP_POLICY_EVENTS}:\n{}\n",
                brief.join("\n")
            )
        }
        Err(failure) => format!("GroupPolicy/Operational: {}\n", failure.into_message()),
    }
}

/// What the threads of the hung call (`pid`) and of the other processes that tests start are
/// waiting for, one line each (`state/wait reason = threads`), so a call stuck on a lock or on
/// an answer from a service says so. The probe is a PowerShell of its own: a machine that cannot
/// start one in [`machine_state`]'s limit says that instead.
fn wait_reasons(pid: u32, limit: Duration) -> String {
    let script = format!(
        "$names = 'powershell','pwsh','certutil','git','reg'; \
         Get-Process -ErrorAction SilentlyContinue | \
         Where-Object {{ $_.Id -eq {pid} -or $names -contains $_.ProcessName }} | \
         ForEach-Object {{ $threads = $_.Threads | Group-Object {{ \"$($_.ThreadState)/$($_.WaitReason)\" }} | \
         ForEach-Object {{ \"$($_.Name)=$($_.Count)\" }}; \
         $who = if ($_.Id -eq {pid}) {{ ' (the hung call)' }} elseif ($_.Id -eq $PID) {{ ' (this probe)' }} else {{ '' }}; \
         \"pid $($_.Id) $($_.ProcessName)$who, started $($_.StartTime.ToString('HH:mm:ss')): $($threads -join ', ')\" }}"
    );
    let mut probe = Command::new("powershell.exe");
    probe
        .args(["-NoProfile", "-NonInteractive", "-Command"])
        .arg(script);
    match run_bounded_with(probe, "thread wait reasons", limit, false) {
        Ok(text) => format!(
            "thread wait reasons before the kill:\n{}\n",
            text.trim_end()
        ),
        Err(failure) => format!("thread wait reasons: {}\n", failure.into_message()),
    }
}

/// With `PUDDLE_HANG_DUMP_DIR` set, a full minidump of the hung call (`comsvcs.dll` `MiniDump`,
/// no extra tool) written there before the kill; its path goes in the message. Without it
/// nothing is written, so a local run leaves no files behind.
fn hang_dump(pid: u32, limit: Duration) -> String {
    let Some(dir) = std::env::var_os("PUDDLE_HANG_DUMP_DIR") else {
        return String::new();
    };
    let file = PathBuf::from(dir).join(format!("hung-call-{pid}.dmp"));
    let mut dump = Command::new("rundll32.exe");
    dump.arg("C:\\Windows\\System32\\comsvcs.dll,")
        .arg("MiniDump")
        .arg(pid.to_string())
        .arg(&file)
        .arg("full");
    match run_bounded_with(dump, "MiniDump", limit, false) {
        Ok(_) if file.exists() => format!("dump of the hung call: {}\n", file.display()),
        Ok(_) => format!(
            "dump of the hung call: none written at {}\n",
            file.display()
        ),
        Err(failure) => format!("dump of the hung call: {}\n", failure.into_message()),
    }
}

/// Runs `command` (`call` names it in messages); `Ok(stdout and stderr)` on exit 0. A call over
/// `limit` is killed with its whole process tree and reported as hung.
fn run_bounded(command: Command, call: &str, limit: Duration) -> Result<String, Failure> {
    run_bounded_with(command, call, limit, true)
}

/// [`run_bounded`]; `with_state` adds [`machine_state`] to a timeout (the capture's own tools
/// pass `false`, so a stalled capture does not start another).
fn run_bounded_with(
    mut command: Command,
    call: &str,
    limit: Duration,
    with_state: bool,
) -> Result<String, Failure> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    // The longest this process went without running between two polls. A 100 ms sleep that took
    // seconds means the whole machine stalled (a runner freeze delays every process, PowerShell's
    // start included), so the timeout is not this call's doing.
    let mut longest_gap = Duration::ZERO;
    let mut last_poll = start;
    // flake-ok: waits for a child with a limit whose outcome is a killed process tree and an `Err` value the caller matches on, not a panic
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if start.elapsed() > limit {
            // Before the kill: the hung call and its siblings are still in the process list.
            let state = if with_state {
                format!("\n{}", machine_state(Some(child.id())))
            } else {
                String::new()
            };
            kill_tree(&mut child);
            return Err(Failure::TimedOut(format!(
                "timed out after {limit:?}, process tree killed: {call} (this test process was \
                 itself away for up to {longest_gap:?} between two 100 ms polls; over a second \
                 means the machine stalled, not this call){state}"
            )));
        }
        std::thread::sleep(Duration::from_millis(100));
        let now = Instant::now();
        longest_gap = longest_gap.max(now - last_poll);
        last_poll = now;
    }
    let out = child.wait_with_output().unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if out.status.success() {
        Ok(text)
    } else {
        Err(Failure::Exited(text))
    }
}

/// Runs a PowerShell script, logging when it starts.
fn powershell_call(script: &str) -> Result<String, Failure> {
    powershell_with("powershell.exe", script)
}

/// [`powershell_call`] with `program` standing in for `powershell.exe`.
fn powershell_with(program: impl AsRef<OsStr>, script: &str) -> Result<String, Failure> {
    let mut command = Command::new(program);
    command
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
        ])
        .arg(script);
    eprintln!("{} powershell: {script}", clock());
    let (limit, by_budget) = call_limit();
    run_bounded(command, script, limit).map_err(|failure| match failure {
        Failure::TimedOut(m) if by_budget => Failure::TimedOut(format!(
            "{m} (the test's {TEST_BUDGET:?} budget for waiting and calls was spent)"
        )),
        other => other,
    })
}

/// Runs a PowerShell script; `Ok(stdout)` on exit 0, `Err(output)` otherwise or on timeout.
fn powershell(script: &str) -> Result<String, String> {
    powershell_call(script).map_err(Failure::into_message)
}

struct TestCert {
    der: Vec<u8>,
    file: PathBuf,
    thumbprint: String,
    /// Owns the folder `file` sits in; none for a `TestCert` that names no real file.
    _dir: Option<tempfile::TempDir>,
}

fn test_root(tag: &str) -> TestCert {
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let mut p = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    // flake-ok: a certificate subject, not a path; the store lock runs one test at a time and the tag differs per test
    p.distinguished_name.push(
        rcgen::DnType::CommonName,
        format!("Puddle test root {tag} {nanos}"),
    );
    p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    p.not_after = rcgen::date_time_ymd(2040, 1, 1);
    let key = rcgen::KeyPair::generate().unwrap();
    let der = p.self_signed(&key).unwrap().der().to_vec();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(format!("puddle-root-sync-{tag}.cer"));
    std::fs::write(&file, &der).unwrap();
    let thumbprint = powershell(&format!(
        "(New-Object System.Security.Cryptography.X509Certificates.X509Certificate2('{}')).Thumbprint",
        file.display()
    ))
    .unwrap()
    .trim()
    .to_owned();
    TestCert {
        der,
        file,
        thumbprint,
        _dir: Some(dir),
    }
}

/// Imports `cert` into `store` (`Cert:\\...` path); `Err` with PowerShell's output when refused.
fn try_add(cert: &TestCert, store: &str) -> Result<(), String> {
    powershell(&format!(
        "Import-Certificate -FilePath '{}' -CertStoreLocation '{store}' | Out-Null",
        cert.file.display()
    ))
    .map(drop)
}

fn add(cert: &TestCert, store: &str) {
    try_add(cert, store).unwrap_or_else(|e| panic!("import into {store}: {e}"));
}

/// Writes `cert` as a serialized certificate (property 32 = the DER) under `key`, the way
/// `CryptoAPI`'s registry stores hold it; Group Policy writes these the same way.
fn write_registry_blob(cert: &TestCert, key: &str) {
    let script = format!(
        "$raw = [IO.File]::ReadAllBytes('{file}'); \
         $blob = [byte[]](0x20,0,0,0,1,0,0,0) + [BitConverter]::GetBytes([int]$raw.Length) + $raw; \
         $k = '{key}\\Certificates\\{t}'; \
         New-Item -Path $k -Force | Out-Null; \
         New-ItemProperty -Path $k -Name Blob -PropertyType Binary -Value $blob -Force | Out-Null",
        file = cert.file.display(),
        t = cert.thumbprint,
    );
    powershell(&script).unwrap_or_else(|e| panic!("registry write under {key}: {e}"));
}

/// Removes `cert` from every store path given, ignoring "not there". A call that hangs ends the
/// clean-up with `Err` naming the store and thumbprint: the stores are not answering, and each
/// further call would only wait out its own limit.
fn remove_with(
    call: &dyn Fn(&str) -> Result<String, Failure>,
    cert: &TestCert,
    stores: &[&str],
    registry_keys: &[&str],
) -> Result<(), String> {
    let targets = stores
        .iter()
        .map(|store| (*store, format!("{store}\\{}", cert.thumbprint), ""))
        .chain(registry_keys.iter().map(|key| {
            (
                *key,
                format!("{key}\\Certificates\\{}", cert.thumbprint),
                " -Recurse",
            )
        }));
    for (store, path, flags) in targets {
        let script =
            format!("Remove-Item -LiteralPath '{path}'{flags} -ErrorAction SilentlyContinue");
        if let Err(Failure::TimedOut(m)) = call(&script) {
            let _ = std::fs::remove_file(&cert.file);
            return Err(format!(
                "cleanup of store {store}, thumbprint {}: {m}",
                cert.thumbprint
            ));
        }
    }
    let _ = std::fs::remove_file(&cert.file);
    Ok(())
}

struct Cleanup<'a>(Vec<(&'a TestCert, Vec<&'static str>, Vec<&'static str>)>);

impl Drop for Cleanup<'_> {
    fn drop(&mut self) {
        for (cert, stores, keys) in &self.0 {
            if let Err(hung) = remove_with(&powershell_call, cert, stores, keys) {
                // A panic while another panic unwinds aborts the process, hiding both.
                if std::thread::panicking() {
                    eprintln!("{hung}; this process holds the store lock ({})", who_am_i());
                } else {
                    panic!("{hung}; this process holds the store lock ({})", who_am_i());
                }
                return;
            }
        }
    }
}

fn select() -> CorporateRoots {
    let snapshot = read_host_stores().unwrap();
    for u in snapshot.unreadable() {
        eprintln!("unreadable store {}: {}", u.source, u.reason);
    }
    CorporateRoots::select(&snapshot, SystemTime::now())
}

fn synced_sources(roots: &CorporateRoots, der: &[u8]) -> Option<Vec<StoreSource>> {
    let fp = Fingerprint::of(der);
    roots
        .certificates()
        .iter()
        .find(|c| c.fingerprint() == fp)
        .map(|c| c.sources().to_vec())
}

const LM_GP_ROOT_KEY: &str = "HKLM:\\SOFTWARE\\Policies\\Microsoft\\SystemCertificates\\Root";

/// Adds the certificate in `file` to `CurrentUser\Root` through .NET's `X509Store` (the add
/// opens the dialog, owned by that PowerShell process; `Import-Certificate` opens none and is
/// refused) while the answerer presses `answer`.
/// Returns the dialog's text; `Err` when no dialog appears (the import is then killed) or the
/// import itself fails.
fn import_answered(file: &Path, answer: trust_dialog::Answer) -> Result<String, String> {
    let mut import = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
        ])
        .arg(format!(
            "$s = New-Object Security.Cryptography.X509Certificates.X509Store('Root', 'CurrentUser'); \
             $s.Open('ReadWrite'); \
             $s.Add((New-Object Security.Cryptography.X509Certificates.X509Certificate2('{}'))); \
             $s.Close()",
            file.display()
        ))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| panic!("starting the import: {e}"));
    let dialog = match trust_dialog::run_answerer(
        answer.word(),
        import.id(),
        trust_dialog::DIALOG_WAIT.as_secs(),
        None,
    ) {
        Ok(text) => text,
        Err(e) => {
            let _ = import.kill();
            let _ = import.wait();
            return Err(format!(
                "the dialog was not answered {}: {e}",
                answer.word()
            ));
        }
    };
    let out = import.wait_with_output().unwrap();
    if out.status.success() {
        Ok(dialog)
    } else {
        Err(format!(
            "the import failed after the dialog was answered {}: {}{}",
            answer.word(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ))
    }
}

/// `CurrentUser\\Root` asks for each added root in a dialog, which `ci/trust-dialog.ps1` answers Yes
/// (see `trust_dialog`). The guard deletes the store's registry key afterwards: removing through
/// the certificate API would open a second dialog.
#[test]
fn a_current_user_root_is_exported_when_one_can_be_added() {
    let Some(_stores) = enabled() else {
        return;
    };
    let trusted = test_root("user");
    let _remove = trust_dialog::RootGuard::new(&trusted.thumbprint);
    let dialog = import_answered(&trusted.file, trust_dialog::Answer::Yes)
        .unwrap_or_else(|e| panic!("CurrentUser\\Root import: {}", e.trim()));
    trust_dialog::assert_dialog_names(&dialog, &trusted.thumbprint);
    assert_eq!(
        synced_sources(&select(), &trusted.der),
        Some(vec![CU_ROOT]),
        "the CurrentUser root is not exported"
    );
}

#[test]
fn a_root_in_current_user_disallowed_is_not_exported() {
    let Some(_stores) = enabled() else {
        return;
    };
    let banned = test_root("banned");
    let _cleanup = Cleanup(vec![(
        &banned,
        vec![
            "Cert:\\LocalMachine\\Root",
            "Cert:\\CurrentUser\\Disallowed",
        ],
        vec![],
    )]);
    add(&banned, "Cert:\\LocalMachine\\Root");
    let roots = select();
    assert_eq!(
        synced_sources(&roots, &banned.der),
        Some(vec![LM_ROOT]),
        "control: trusted before it is distrusted"
    );
    add(&banned, "Cert:\\CurrentUser\\Disallowed");
    let roots = select();
    assert_eq!(
        synced_sources(&roots, &banned.der),
        None,
        "a Disallowed root was exported"
    );
    let skipped = roots
        .skipped()
        .iter()
        .find(|s| s.fingerprint == Fingerprint::of(&banned.der))
        .expect("the Disallowed root is listed as skipped");
    assert_eq!(skipped.reason, SkipReason::Disallowed);
    eprintln!(
        "{} certificates synced, {} left out",
        roots.certificates().len(),
        roots.skipped().len()
    );
}

#[test]
fn machine_and_group_policy_roots_are_exported() {
    let Some(_stores) = enabled() else {
        return;
    };
    let intune = test_root("machine");
    let gpo = test_root("gpo");
    let _cleanup = Cleanup(vec![
        (&intune, vec!["Cert:\\LocalMachine\\Root"], vec![]),
        (&gpo, vec![], vec![LM_GP_ROOT_KEY]),
    ]);
    // Needs an elevated runner (GitHub's is); Intune puts its roots in LocalMachine\Root.
    add(&intune, "Cert:\\LocalMachine\\Root");
    // A GPO-pushed root, written where Group Policy writes it.
    write_registry_blob(&gpo, LM_GP_ROOT_KEY);

    let roots = select();
    assert_eq!(synced_sources(&roots, &intune.der), Some(vec![LM_ROOT]));
    assert_eq!(synced_sources(&roots, &gpo.der), Some(vec![LM_ROOT_GP]));
}

#[test]
fn reading_the_stores_twice_gives_the_same_selection() {
    let _stores = lock_stores();
    let now = SystemTime::now();
    let one = CorporateRoots::select(&read_host_stores().unwrap(), now);
    let two = CorporateRoots::select(&read_host_stores().unwrap(), now);
    assert_eq!(one, two);
}

// ---- the development certificate ---------------------------------------------------------------

use puddle_certs::devcert::{
    DevCertManager, DevCertStatus, DevCertTrust, UntrustOutcome, WindowsTrust,
};

mod trust_dialog;

#[test]
fn the_machine_roots_count_as_trusted_and_an_unknown_certificate_does_not() {
    let Some(_stores) = enabled() else {
        return;
    };
    let snapshot = read_host_stores().unwrap();
    let machine_root = snapshot
        .certs()
        .iter()
        .find(|c| c.source == LM_ROOT)
        .expect("a machine root");
    assert!(WindowsTrust.is_trusted(&machine_root.der).unwrap());
    assert!(!WindowsTrust.is_trusted(&test_root("never").der).unwrap());
}

/// The generated leaf is offered to `CurrentUser\Root`, which opens Windows's confirmation
/// dialog on the desktop and waits for a click. `ci/trust-dialog.ps1` reads that dialog through
/// UI Automation and presses the button each test names (see `trust_dialog`), so both answers are
/// run here, on the hosted runner too.
#[test]
fn declining_the_trust_dialog_reports_trust_declined_and_leaves_the_store_alone() {
    let Some(_stores) = enabled() else {
        return;
    };
    let before = trust_dialog::current_user_root();
    let data = tempfile::tempdir().unwrap();
    let manager = Arc::new(DevCertManager::new(data.path(), WindowsTrust));
    let answered = trust_dialog::ensure_answered(&manager, trust_dialog::Answer::No)
        .unwrap_or_else(|e| panic!("{e}"));
    let thumbprint = trust_dialog::thumbprint(answered.report.material.cert_der());
    let _remove = trust_dialog::RootGuard::new(&thumbprint);
    eprintln!("dialog:\n{}", answered.dialog);

    assert_eq!(answered.report.status, DevCertStatus::TrustDeclined);
    trust_dialog::assert_dialog_names(&answered.dialog, &thumbprint);
    assert_eq!(
        trust_dialog::current_user_root(),
        before,
        "No must leave CurrentUser\\Root as it was"
    );
}

#[test]
fn trusting_the_leaf_in_the_dialog_adds_it_to_current_user_root() {
    let Some(_stores) = enabled() else {
        return;
    };
    let data = tempfile::tempdir().unwrap();
    let manager = Arc::new(DevCertManager::new(data.path(), WindowsTrust));
    let answered = trust_dialog::ensure_answered(&manager, trust_dialog::Answer::Yes)
        .unwrap_or_else(|e| panic!("{e}"));
    let der = answered.report.material.cert_der().to_vec();
    let thumbprint = trust_dialog::thumbprint(&der);
    let remove = trust_dialog::RootGuard::new(&thumbprint);
    eprintln!("dialog:\n{}", answered.dialog);

    assert_eq!(answered.report.status, DevCertStatus::Trusted);
    trust_dialog::assert_dialog_names(&answered.dialog, &thumbprint);
    assert!(
        trust_dialog::current_user_root().contains(&der),
        "the leaf is in CurrentUser\\Root after Yes"
    );
    assert!(WindowsTrust.is_trusted(&der).unwrap());

    remove.remove();
    assert!(
        !trust_dialog::current_user_root().contains(&der),
        "the test removed the leaf again"
    );
}

/// The title of the confirmation Windows shows when one is removed from it (read from the
/// runner: the removal dialog is not the add dialog).
const REMOVE_DIALOG: &str = "Root Certificate Store";

/// Removes `der` from `CurrentUser\Root` through the certificate API (which opens a confirmation
/// of its own) while the answerer presses `answer`.
fn untrust_answered(
    der: &[u8],
    answer: trust_dialog::Answer,
) -> Result<
    (
        Result<UntrustOutcome, puddle_certs::devcert::TrustError>,
        String,
    ),
    String,
> {
    let der = der.to_vec();
    trust_dialog::answered(answer, &[REMOVE_DIALOG], move || WindowsTrust.untrust(&der))
}

/// Removing a trusted leaf goes through the certificate API, which opens its own confirmation
/// ("Security Warning"). Answering No keeps the leaf and reports it declined; Yes removes it.
#[test]
fn removing_a_trusted_leaf_follows_the_users_answer_to_the_confirmation() {
    let Some(_stores) = enabled() else {
        return;
    };
    let data = tempfile::tempdir().unwrap();
    let manager = Arc::new(DevCertManager::new(data.path(), WindowsTrust));
    let trusted = trust_dialog::ensure_answered(&manager, trust_dialog::Answer::Yes)
        .unwrap_or_else(|e| panic!("{e}"));
    let der = trusted.report.material.cert_der().to_vec();
    let _remove = trust_dialog::RootGuard::new(&trust_dialog::thumbprint(&der));
    assert!(WindowsTrust.is_trusted(&der).unwrap());

    let (declined, dialog) =
        untrust_answered(&der, trust_dialog::Answer::No).unwrap_or_else(|e| panic!("{e}"));
    eprintln!("remove dialog (No):\n{dialog}");
    assert_eq!(declined, Ok(UntrustOutcome::Declined));
    assert!(WindowsTrust.is_trusted(&der).unwrap(), "No keeps the leaf");

    let (removed, dialog) =
        untrust_answered(&der, trust_dialog::Answer::Yes).unwrap_or_else(|e| panic!("{e}"));
    eprintln!("remove dialog (Yes):\n{dialog}");
    assert_eq!(removed, Ok(UntrustOutcome::Removed));
    assert!(!WindowsTrust.is_trusted(&der).unwrap(), "Yes removes it");
    assert!(!trust_dialog::current_user_root().contains(&der));

    // Nothing there any more: removing again is done, with no dialog to answer.
    assert_eq!(WindowsTrust.untrust(&der), Ok(UntrustOutcome::Removed));
}

/// The manager's own path: a leaf Puddle replaces is taken out of the user's roots at the next
/// `ensure`, the new one is added, and the user answers both confirmations.
#[test]
fn a_replaced_leaf_leaves_current_user_root_and_the_new_one_enters() {
    let Some(_stores) = enabled() else {
        return;
    };
    let data = tempfile::tempdir().unwrap();
    let manager = Arc::new(DevCertManager::new(data.path(), WindowsTrust));
    let first = trust_dialog::ensure_answered(&manager, trust_dialog::Answer::Yes)
        .unwrap_or_else(|e| panic!("{e}"));
    let old = first.report.material.cert_der().to_vec();
    let _remove_old = trust_dialog::RootGuard::new(&trust_dialog::thumbprint(&old));

    // A start that may not ask replaces the leaf (a year on) and lists the old one.
    let later = SystemTime::now() + Duration::from_hours(340 * 24);
    manager.prepare(later).unwrap();
    assert!(WindowsTrust.is_trusted(&old).unwrap(), "prepare never asks");

    // `ensure` then adds the new leaf and removes the old one: two confirmations, both Yes.
    let m = Arc::clone(&manager);
    let (renewed, dialogs) = trust_dialog::answered(
        trust_dialog::Answer::Yes,
        &[trust_dialog::ADD_DIALOG, REMOVE_DIALOG],
        move || m.ensure(later),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    eprintln!("dialogs:\n{dialogs}");
    let renewed = renewed.unwrap();
    assert_eq!(renewed.status, DevCertStatus::Trusted);
    assert_eq!(renewed.detail, None);
    let new = renewed.material.cert_der().to_vec();
    let _remove_new = trust_dialog::RootGuard::new(&trust_dialog::thumbprint(&new));
    assert_ne!(new, old);
    let roots = trust_dialog::current_user_root();
    assert!(!roots.contains(&old), "the replaced leaf is still trusted");
    assert!(roots.contains(&new));
}

/// A dialog that never opens is a named failure of the answerer, never a pass: the script is
/// pointed at this process, which has no dialog.
#[test]
fn the_answerer_names_a_dialog_that_never_appears() {
    let Some(_stores) = enabled() else {
        return;
    };
    let err = trust_dialog::run_answerer("Yes", std::process::id(), 2, None)
        .expect_err("no dialog is open, so the answerer must fail");
    assert!(err.contains("NO DIALOG titled 'Security Warning'"), "{err}");
    assert!(err.contains("exit code: 1"), "{err}");
}

// ---- a hung call fails fast and names itself ---------------------------------------------------

/// A child that outlives its parent: `cmd.exe` runs a long `ping` whose output goes to `held`.
/// A kill of `cmd.exe` alone leaves the `ping`, which is what a killed `powershell.exe` does to
/// its own children, and the `ping` keeps `held` open until it ends.
fn hung_command(held: &Path) -> Command {
    use std::os::windows::process::CommandExt;
    let mut command = Command::new("cmd.exe");
    command.raw_arg(format!("/c ping -n 3000 127.0.0.1 >\"{}\"", held.display()));
    command
}

/// Whether some process still holds `held` open: Windows refuses to delete a file that a process
/// has open without delete sharing, and `cmd.exe` and `ping` open it that way. No PowerShell or
/// WMI query is involved, so a slow runner cannot make the check itself time out.
fn is_held(held: &Path) -> bool {
    std::fs::remove_file(held).is_err()
}

/// The output of the runner that printed no name for its first column (the timeout assertion
/// failed on it); every value is still named.
#[test]
fn the_counters_are_named_by_position_not_by_the_csv_header() {
    let headerless = "\r\n\"(PDH-CSV 4.0)\",\"\\\\host\\System\\Processor Queue Length\",\"\\\\host\\System\\Processes\"\r\n\"11/19/2026 12:38:06.989\",\"62.626197\",\"0.000000\",\"159.000000\",\"51961.000000\",\"12904.000000\",\"0.030740\"\r\n\"11/19/2026 12:38:08.004\",\"77.297987\",\"0.000000\",\"155.000000\",\"51295.000000\",\"12996.000000\",\"0.015041\"\r\nExiting, please wait...\r\n";
    let report = counter_report(headerless);
    assert!(
        report.starts_with("counters at 11/19/2026 12:38:08.004: "),
        "{report}"
    );
    assert!(report.contains("% Processor Time = 77.297987"), "{report}");
    assert!(report.contains("Handle Count = 51295.000000"), "{report}");
    assert!(
        report.contains("Avg. Disk Queue Length = 0.015041"),
        "{report}"
    );
}

#[test]
fn counters_with_no_sample_row_are_kept_as_printed() {
    let report = counter_report("Error: no valid counters.\r\n");
    assert!(report.starts_with("counters: no sample row"), "{report}");
    assert!(report.contains("no valid counters"), "{report}");
}

#[test]
fn a_hung_call_is_killed_with_its_children_and_named() {
    let dir = tempfile::tempdir().unwrap();
    let held = dir.path().join("ping.out");
    let Err(Failure::TimedOut(message)) = run_bounded(
        hung_command(&held),
        "Remove-Item the-hung-call",
        Duration::from_secs(2),
    ) else {
        panic!("a call that outlives its limit must be reported as hung");
    };
    // No time bar: the child pings for 3000 s, so a kill that waited for it never returns here,
    // and the test fails by nextest's own timeout instead of passing slowly.
    assert!(message.contains("Remove-Item the-hung-call"), "{message}");
    assert!(
        message.contains("between two 100 ms polls"),
        "a timeout says how long this process itself was away: {message}"
    );
    assert!(held.exists(), "the call never started its child: {message}");
    // Each part of the machine state is there, as the tool's answer or as its own named failure:
    // the capture tools are bounded too, and on a slow runner PowerShell alone took over 10 s to
    // start, so the wait-reasons probe printed its timeout instead of its answer.
    let parts: [(&str, &[&str]); 6] = [
        (
            "process list",
            &["powershell.exe running at once:", "tasklist: "],
        ),
        ("counters", &["counters at ", "counters: "]),
        ("gpsvc", &["service gpsvc: "]),
        ("CryptSvc", &["service CryptSvc: "]),
        ("Group Policy log", &["GroupPolicy/Operational"]),
        (
            "thread wait reasons",
            &[
                "thread wait reasons before the kill:",
                "thread wait reasons: ",
            ],
        ),
    ];
    for (part, starts) in parts {
        assert!(
            message
                .lines()
                .any(|line| starts.iter().any(|start| line.starts_with(start))),
            "a timeout carries the machine state, but its {part} line is missing: {message}"
        );
    }
    // The kill ends the processes a moment after `taskkill` returns, so the file is let go
    // shortly after; a child that survived holds it for 3000 s. The deadline is checked after a
    // try, so a stall that eats the whole wait still gets one look after it.
    let deadline = Instant::now() + Duration::from_secs(30);
    // flake-ok: waits for the killed processes to release a file with a deadline; the last try comes after the deadline and its result is the assertion
    while is_held(&held) {
        assert!(
            Instant::now() < deadline,
            "the child of the killed call still holds {} after 30 s",
            held.display()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn a_cleanup_call_that_hangs_names_its_store_and_thumbprint_and_stops() {
    let cert = TestCert {
        der: Vec::new(),
        file: std::path::absolute("puddle-cleanup-hang-test.cer").unwrap(),
        thumbprint: "ABCDEF0123".to_owned(),
        _dir: None,
    };
    let calls = std::cell::RefCell::new(Vec::new());
    let hang = |script: &str| {
        calls.borrow_mut().push(script.to_owned());
        Err(Failure::TimedOut("timed out".to_owned()))
    };
    let err = remove_with(
        &hang,
        &cert,
        &["Cert:\\CurrentUser\\My", "Cert:\\CurrentUser\\CA"],
        &[],
    )
    .unwrap_err();
    assert!(err.contains("Cert:\\CurrentUser\\My"), "{err}");
    assert!(err.contains("ABCDEF0123"), "{err}");
    assert_eq!(
        calls.borrow().len(),
        1,
        "no further call to a store that hung"
    );
}

#[test]
fn a_cleanup_that_is_refused_goes_on_to_the_next_store() {
    let cert = TestCert {
        der: Vec::new(),
        file: std::path::absolute("puddle-cleanup-refused-test.cer").unwrap(),
        thumbprint: "ABCDEF0123".to_owned(),
        _dir: None,
    };
    let calls = Cell::new(0);
    let refuse = |_: &str| {
        calls.set(calls.get() + 1);
        Err(Failure::Exited("access denied".to_owned()))
    };
    remove_with(
        &refuse,
        &cert,
        &["Cert:\\CurrentUser\\My"],
        &["HKLM:\\SOFTWARE\\x"],
    )
    .unwrap();
    assert_eq!(calls.get(), 2);
}

#[test]
fn waiting_for_the_stores_ends_naming_the_holder() {
    let dir = tempfile::tempdir().unwrap();
    let lock = dir.path().join("l.lock");
    let holder = dir.path().join("l.holder");
    let first = acquire(&lock, &holder, Duration::from_secs(5)).unwrap();
    // No time bar: `first` is held for the whole test, so an `acquire` that ignored its 1 s limit
    // would never return and nextest's timeout would end the test.
    let err = acquire(&lock, &holder, Duration::from_secs(1))
        .err()
        .expect("the second turn must not be granted while the first is held");
    assert!(
        err.contains(&format!("pid {}", std::process::id())),
        "{err}"
    );
    drop(first);
    assert!(!holder.exists(), "a released lock leaves no holder behind");
    acquire(&lock, &holder, Duration::from_secs(1)).expect("free again after the release");
}

// ---- a slow call is not a hung call, and the test's budget bounds the sum ---------------------

/// A stand-in for `powershell.exe` that takes `seconds`, then prints `finished`. `ping -n N` waits
/// N - 1 seconds.
fn slow_shim(dir: &Path, seconds: u32) -> PathBuf {
    let shim = dir.join("slow-powershell.cmd");
    std::fs::write(
        &shim,
        format!(
            "@echo off\r\nping -n {} 127.0.0.1 >nul\r\necho finished\r\n",
            seconds + 1
        ),
    )
    .unwrap();
    shim
}

/// A runner stalled the first calls of a job for over 20 s and then answered them; failing the
/// test on that was the regression a 20 s limit caused.
#[test]
fn a_call_that_is_slow_but_finishes_does_not_fail_the_test() {
    let dir = tempfile::tempdir().unwrap();
    let shim = slow_shim(dir.path(), 25);
    let start = Instant::now();
    let out = powershell_with(&shim, "Import-Certificate slow-but-fine")
        .unwrap_or_else(|f| panic!("a 25 s call must finish: {}", f.into_message()));
    assert!(out.contains("finished"), "{out}");
    assert!(
        start.elapsed() >= Duration::from_secs(24),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn a_call_over_the_limit_is_killed_and_the_spent_budget_is_named() {
    let dir = tempfile::tempdir().unwrap();
    let shim = slow_shim(dir.path(), 300);
    DEADLINE.set(Some(Instant::now()));
    // No time bar: the shim sleeps 300 s and the budget is spent, so a call that was not killed
    // at the shortest limit returns `Ok` after 300 s (or nextest ends the test first): never a pass.
    let Err(Failure::TimedOut(message)) = powershell_with(&shim, "Remove-Item the-spent-budget")
    else {
        panic!("a call past the test's budget must be reported as hung");
    };
    assert!(
        message.contains("Remove-Item the-spent-budget"),
        "{message}"
    );
    assert!(message.contains("budget"), "{message}");
}

#[test]
fn a_call_draws_on_what_is_left_of_the_test_budget() {
    DEADLINE.set(None);
    assert_eq!(call_limit(), (CALL_LIMIT, false));
    DEADLINE.set(Some(Instant::now() + TEST_BUDGET));
    assert_eq!(call_limit(), (CALL_LIMIT, false));
    DEADLINE.set(Some(Instant::now() + Duration::from_secs(30)));
    let (limit, by_budget) = call_limit();
    // flake-ok: no elapsed time is measured; `limit` is the 30 s deadline less the microseconds
    // since it was set, so it stays above `MIN_CALL` (5 s) unless the thread stalls for 25 s.
    assert!(
        by_budget && limit <= Duration::from_secs(30) && limit > MIN_CALL,
        "{limit:?}"
    );
    DEADLINE.set(Some(Instant::now()));
    assert_eq!(call_limit(), (MIN_CALL, true));
}
