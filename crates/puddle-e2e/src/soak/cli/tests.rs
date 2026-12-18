// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| (*s).to_owned()).collect()
}

async fn judge_file(text: &str, extra: &[&str]) -> (Result<u8, String>, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("metrics.tsv");
    std::fs::write(&path, text).unwrap();
    let mut a = vec!["judge", path.to_str().unwrap()];
    a.extend_from_slice(extra);
    let mut out = Vec::new();
    let code = run(&args(&a), &mut out).await;
    (code, String::from_utf8(out).unwrap())
}

/// A run whose RSS steps up 40 % at hour 2.
fn leaking() -> String {
    let mut s = Series::default();
    for i in 0..=(8 * 12) {
        let t = 5000 + i * 300;
        s.push(
            t,
            "proc.w.1.rss_kb",
            if i < 24 { 100_000.0 } else { 140_000.0 },
        );
    }
    s.render()
}

fn quiet() -> String {
    let mut s = Series::default();
    for i in 0..=(12 * 12) {
        s.push(5000 + i * 300, "proc.w.1.rss_kb", 100_000.0);
        s.push(5000 + i * 300, "api.health.ms", 20.0);
    }
    s.render()
}

#[tokio::test]
async fn judge_exits_1_with_the_finding_on_a_major_and_0_on_a_quiet_run() {
    let (code, out) = judge_file(&leaking(), &[]).await;
    assert_eq!(code, Ok(1));
    assert!(out.contains("MAJOR Leak proc.w.1.rss_kb"), "{out}");
    assert!(out.contains("the run fails"));
    let (code, out) = judge_file(&quiet(), &["--start", "5000"]).await;
    assert_eq!(code, Ok(0), "{out}");
    assert!(out.contains("0 finding(s), no MAJOR"), "{out}");
}

#[tokio::test]
async fn judge_reads_the_start_and_the_active_hours_from_its_flags() {
    // Only 3 active hours: hour 8 is the end of the data, so the step is a rise to hour 3's level.
    let (code, _) = judge_file(&leaking(), &["--active-hours", "3"]).await;
    assert_eq!(code, Ok(1));
    let (code, _) = judge_file(&leaking(), &["--start", "x"]).await;
    assert_eq!(code.unwrap_err(), "--start: `x` is not a number");
}

#[tokio::test]
async fn bad_input_is_a_usage_error() {
    assert!(
        run(&args(&[]), &mut Vec::new())
            .await
            .unwrap_err()
            .starts_with("usage")
    );
    assert!(
        run(&args(&["judge"]), &mut Vec::new())
            .await
            .unwrap_err()
            .starts_with("usage")
    );
    assert!(
        run(&args(&["judge", "/nonexistent/m.tsv"]), &mut Vec::new())
            .await
            .is_err()
    );
    let (code, _) = judge_file("garbage\n", &[]).await;
    assert!(code.unwrap_err().starts_with("metrics line 1"));
    let (code, _) = judge_file("# nothing\n", &[]).await;
    assert_eq!(code.unwrap_err(), "the file holds no measurement");
    assert_eq!(
        run(&args(&["judge", "a", "--start"]), &mut Vec::new())
            .await
            .unwrap_err(),
        "--start needs a value"
    );
    assert_eq!(
        run(&args(&["sample"]), &mut Vec::new()).await.unwrap_err(),
        "--out is required"
    );
    assert!(
        run(&args(&["sample", "--bogus", "1"]), &mut Vec::new())
            .await
            .unwrap_err()
            .starts_with("unknown flag --bogus")
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn sample_appends_one_sample_per_round_to_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("metrics.tsv");
    let volume = dir.path().join("vol.img");
    std::fs::write(&volume, [0_u8; 12]).unwrap();
    let file = format!("vol={}", volume.display());
    let a = args(&[
        "sample",
        "--out",
        out.to_str().unwrap(),
        "--api",
        "127.0.0.1:1",
        "--w4",
        "127.0.0.1:1",
        "--file",
        &file,
        "--interval",
        "1",
        "--count",
        "2",
    ]);
    assert_eq!(run(&a, &mut Vec::new()).await, Ok(0));
    let series = Series::parse(&std::fs::read_to_string(&out).unwrap()).unwrap();
    assert_eq!(series.points("host.free_ram_kb").len(), 2);
    assert_eq!(series.points("file.vol.bytes").len(), 2);
    assert_eq!(
        series.points("file.vol.bytes").first().map(|p| p.1),
        Some(12.0)
    );
    let bad = args(&[
        "sample",
        "--out",
        out.to_str().unwrap(),
        "--api",
        "a",
        "--file",
        "novalue",
    ]);
    assert_eq!(
        run(&bad, &mut Vec::new()).await.unwrap_err(),
        "--file needs NAME=PATH"
    );
}

#[tokio::test]
async fn a_misspelt_flag_is_an_error_not_the_default() {
    let (code, _) = judge_file(&quiet(), &["--active-hour", "2"]).await;
    let err = code.unwrap_err();
    assert!(err.contains("unknown flag --active-hour"), "{err}");

    let mut out = Vec::new();
    let err = run(&args(&["run", "--profil", "full"]), &mut out)
        .await
        .unwrap_err();
    assert!(err.contains("unknown flag --profil"), "{err}");
}

#[tokio::test]
async fn an_hours_count_that_overflows_is_an_error() {
    let (code, _) = judge_file(&quiet(), &["--active-hours", "18446744073709551615"]).await;
    assert_eq!(code.unwrap_err(), "--active-hours is too large");
}

#[tokio::test]
async fn a_host_log_with_many_lag_lines_fails_the_judge() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("serve.log");
    let lag = "WARN the runtime woke a timer late late_ms=2500\n".repeat(6);
    std::fs::write(&log, lag).unwrap();
    let flag = log.to_str().unwrap();
    let (code, text) = judge_file("5000\tproc.w.1.rss_kb\t100000\n", &["--host-log", flag]).await;
    assert_eq!(code.unwrap(), 1, "{text}");
    assert!(
        text.contains("MAJOR RuntimeLag serve.log: 6 runtime lag"),
        "{text}"
    );

    let missing = dir.path().join("none.log");
    let (code, _) = judge_file(
        "5000\tproc.w.1.rss_kb\t100000\n",
        &["--host-log", missing.to_str().unwrap()],
    )
    .await;
    assert!(code.unwrap_err().contains("none.log"));
}
