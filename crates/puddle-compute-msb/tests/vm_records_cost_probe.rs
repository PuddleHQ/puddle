// SPDX-License-Identifier: AGPL-3.0-or-later
//! PROBE (not for landing): what one `Runtime::list()` costs on Windows with 1, 5 and 20 sandboxes.
//! No VM boots: rows go straight into msb's catalog. A "running" row has a run row for this test's own
//! process and the `sdk-process.json` file msb publishes beside a live runtime, so the list walks the
//! same path as for a running workspace (load_latest_run, recorded_owner file read, OpenProcess,
//! WaitForSingleObject). A "stopped" row is only read.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::print_stdout,
    clippy::print_stderr,
    unsafe_code,
    reason = "probe"
)]
#![cfg(windows)]

use std::time::{Duration, Instant};

use puddle_compute::Runtime;
use puddle_compute_msb::{MsbConfig, MsbRuntime};

fn birth_of_this_process() -> u64 {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let mut c: FILETIME = unsafe { std::mem::zeroed() };
    let (mut e, mut k, mut u) = (c, c, c);
    // SAFETY: the pseudo handle of this process and four valid out pointers.
    let ok = unsafe { GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u) };
    assert_ne!(ok, 0);
    (u64::from(c.dwHighDateTime) << 32) | u64::from(c.dwLowDateTime)
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

async fn measure(n: usize, running: bool, label: &str) {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().to_path_buf();
    let sandboxes = base.join("s");
    let rt = MsbRuntime::open(MsbConfig::new(
        base.join("home"),
        base.join("no-msb"),
        base.join("no-libkrunfw"),
        sandboxes.clone(),
    ))
    .await
    .unwrap();
    let db = rusqlite::Connection::open(base.join("home").join("db").join("msb.db")).unwrap();
    db.busy_timeout(Duration::from_secs(10)).unwrap();
    let pid = i32::try_from(std::process::id()).unwrap();
    let birth = birth_of_this_process();
    let config = serde_json::to_string(&microsandbox::sandbox::SandboxConfig::default()).unwrap();
    for i in 0..n {
        let name = format!("probe-{i:03}");
        let status = if running { "Running" } else { "Stopped" };
        db.execute(
            "INSERT INTO sandbox (name, config, status, ephemeral) VALUES (?1, ?2, ?3, 0)",
            (&name, &config, status),
        )
        .unwrap();
        if running {
            db.execute(
                "INSERT INTO run (sandbox_id, pid, status) SELECT id, ?2, 'Running' FROM sandbox WHERE name = ?1",
                (&name, pid),
            )
            .unwrap();
            let (sandbox_id, run_id): (i64, i64) = db
                .query_row(
                    "SELECT s.id, r.id FROM sandbox s JOIN run r ON r.sandbox_id = s.id WHERE s.name = ?1",
                    [&name],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            let dir = sandboxes.join(&name).join("runtime");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("sdk-process.json"),
                serde_json::json!({
                    "sandbox_id": sandbox_id, "run_id": run_id, "pid": pid,
                    "birth": birth, "lifecycle_lock": true,
                })
                .to_string(),
            )
            .unwrap();
        }
    }
    drop(db);

    let t = Instant::now();
    let first = rt.list().await.unwrap();
    let cold = t.elapsed();
    assert_eq!(first.len(), n);
    if running {
        assert!(
            first
                .iter()
                .all(|s| s.status == puddle_types::WorkspaceStatus::Running),
            "a row was reconciled away from Running: {:?}",
            first.iter().map(|s| s.status).collect::<Vec<_>>()
        );
    }
    let mut warm = Vec::new();
    for _ in 0..40 {
        let t = Instant::now();
        let again = rt.list().await.unwrap();
        warm.push(t.elapsed());
        assert_eq!(again.len(), n);
    }
    warm.sort();
    println!(
        "RECORDS_COST defender={label} kind={} n={n} cold_ms={:.2} warm_min_ms={:.2} warm_median_ms={:.2} warm_p95_ms={:.2} warm_max_ms={:.2}",
        if running { "running" } else { "stopped" },
        ms(cold),
        ms(warm[0]),
        ms(warm[warm.len() / 2]),
        ms(warm[warm.len() * 95 / 100]),
        ms(warm[warm.len() - 1]),
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn vm_perf_records_cost_probe_prints_figures() {
    let label = std::env::var("PROBE_DEFENDER").unwrap_or_else(|_| "unset".into());
    for round in 0..3 {
        println!("RECORDS_COST round {round}");
        for n in [1, 5, 20, 50] {
            measure(n, true, &label).await;
            measure(n, false, &label).await;
        }
    }
}
