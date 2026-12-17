// SPDX-License-Identifier: AGPL-3.0-or-later
//! Proof that the stall meter of the transparency bar (`l2::stall`) leaves out the kernel's
//! retransmission backoff and nothing else. The bar is "no gap over 5 s that the transfer's own
//! parties caused"; it holds only if a pause by a reader still fails it and a dropped segment's
//! backoff does not. Both are planted here on real loopback sockets, with a shorter bound so the
//! cases run in seconds:
//!
//! - a reader that stops reading for 3 s leaves the sender on the zero-window probe timer, which
//!   the meter must not forgive;
//! - a network namespace whose loopback drops every packet for 4 s makes the kernel back off
//!   (timeout retransmissions at doubling intervals), which the meter must subtract. The namespace is
//!   made by `unshare -rn`, or `sudo -n unshare -n` where unprivileged namespaces are off.
#![cfg(target_os = "linux")]
#![expect(clippy::unwrap_used, reason = "a test fails by panicking")]

use std::process::Command;
use std::time::{Duration, Instant};

use l2::stall::{Accrual, Backoff, Progress, parse, rcvq_drops_in};
use puddle_e2e::l2;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// The bound the planted cases use: the pause is over it on its own, the drop's raw gap is over
/// it by half again, and what the meter leaves of that gap is under it. What it leaves is the
/// kernel's own crawl after a recovery (0.03 to 1.7 s in the runs here), which has no signal in
/// `/proc/net/tcp` to subtract.
const BOUND: Duration = Duration::from_secs(3);
const PAUSE: Duration = Duration::from_secs(4);
/// How long the planted-drop transfer runs before the writer cuts the link.
const CUT_AFTER: Duration = Duration::from_millis(500);
/// How long the namespace's loopback drops everything: long enough for the backoff to double
/// past the bound twice.
const DROP_FOR: Duration = Duration::from_secs(4);
const CHUNK: usize = 1 << 20;
const INNER: &str = "PUDDLE_STALL_METER_INNER";
/// The program the inner case cuts and restores the link with; `iptables` when unset.
const IPTABLES: &str = "PUDDLE_STALL_METER_IPTABLES";

const HEAD: &str =
    "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid\n";

/// One `/proc/net/tcp` row of a loopback connection `local` to `remote`.
fn row(local: u16, remote: u16, timer: u8, when: u64, retransmits: u32) -> String {
    format!(
        "   0: 0100007F:{local:04X} 0100007F:{remote:04X} 01 00000000:00000000 {timer:02X}:{when:08X} {retransmits:08X} 1000 0 1 1 0 0 0\n"
    )
}

/// Feeds one sample per 20 ms, from `t0`, of a socket on 40000 to 5201 and returns the time
/// accrued: each step is `(timer, when, retransmits)`.
fn accrued(steps: &[(u8, u64, u32)]) -> Duration {
    let t0 = Instant::now();
    let mut accrual = Accrual::default();
    for (i, &(timer, when, retransmits)) in steps.iter().enumerate() {
        let table = format!("{HEAD}{}", row(40000, 5201, timer, when, retransmits));
        let now = t0 + Duration::from_millis(20 * i as u64);
        accrual.observe(now, &parse(&table, &[5201]));
    }
    accrual.total()
}

#[test]
fn a_timeout_retransmission_counts_from_the_last_ack_that_armed_the_timer() {
    // Armed with 20 jiffies at sample 1 (the last ACK), counting down 18, 16 (samples 2, 3), the
    // timeout fires and retransmits=1 shows at sample 4, still in backoff at sample 5.
    let steps = [
        (1, 5, 0),
        (1, 20, 0),
        (1, 18, 0),
        (1, 16, 0),
        (1, 40, 1),
        (1, 38, 1),
    ];
    // From sample 1 (t=20 ms) to sample 5 (t=100 ms).
    assert_eq!(accrued(&steps), Duration::from_millis(80));
}

#[test]
fn a_timer_that_keeps_being_re_armed_is_not_backoff() {
    // Data flows: every ACK re-arms the timer, nothing was retransmitted.
    let steps = [(1, 20, 0), (1, 19, 0), (1, 20, 0), (1, 19, 0), (1, 20, 0)];
    assert_eq!(accrued(&steps), Duration::ZERO);
}

#[test]
fn a_dropped_syn_is_backoff_from_the_first_sample_that_sees_it() {
    // A client in SYN_SENT (st 02) with the retransmit timer armed and nothing retransmitted yet:
    // the SYN was dropped, and the connection is up before any sample shows retrnsmt above 0.
    let t0 = Instant::now();
    let mut accrual = Accrual::default();
    for i in 0..5u64 {
        let table = format!(
            "{HEAD}{}",
            row(40000, 5201, 1, 50 - 2 * i, 0).replacen(" 01 ", " 02 ", 1)
        );
        accrual.observe(t0 + Duration::from_millis(20 * i), &parse(&table, &[5201]));
    }
    // From sample 0 to sample 4; the connection that follows is established and ends it.
    assert_eq!(accrual.total(), Duration::from_millis(80));
    let table = format!("{HEAD}{}", row(40000, 5201, 1, 50, 0));
    accrual.observe(t0 + Duration::from_millis(100), &parse(&table, &[5201]));
    assert_eq!(accrual.total(), Duration::from_millis(80));
}

#[test]
fn a_closed_window_is_not_backoff() {
    // The zero-window probe timer (tr 4) is what a stopped reader leaves the sender on, for as
    // long as the reader waits, and backing off its probes does not make it kernel time.
    let steps = [(4, 20, 0), (4, 18, 0), (4, 80, 0), (4, 78, 0), (4, 160, 0)];
    assert_eq!(accrued(&steps), Duration::ZERO);
    // Even a probe timer that carried a retransmit count is not the retransmit timer.
    let steps = [(4, 20, 3), (4, 18, 3), (4, 80, 3), (4, 78, 3)];
    assert_eq!(accrued(&steps), Duration::ZERO);
}

#[test]
fn a_tail_loss_probe_timer_is_not_backoff() {
    let steps = [(5, 20, 0), (5, 18, 0), (5, 16, 1), (5, 14, 1)];
    assert_eq!(accrued(&steps), Duration::ZERO);
}

#[test]
fn a_backoff_that_ends_stops_counting() {
    let steps = [
        (1, 20, 0),
        (1, 18, 0),
        (1, 40, 1),
        (1, 38, 1),
        (1, 20, 0),
        (1, 18, 0),
    ];
    // The countdown seen from sample 0 (0 ms) to sample 3 (60 ms); the ACK at sample 4 ends it.
    assert_eq!(accrued(&steps), Duration::from_millis(60));
}

#[test]
fn another_connection_in_backoff_is_not_ours() {
    let table = format!("{HEAD}{}", row(41000, 6000, 1, 40, 4));
    assert!(parse(&table, &[5201, 40000]).is_empty());
}

#[test]
fn two_sockets_in_backoff_at_once_count_once() {
    let t0 = Instant::now();
    let mut accrual = Accrual::default();
    for i in 0..4u64 {
        let when = 40 - 2 * i;
        let table = format!(
            "{HEAD}{}{}",
            row(40000, 5201, 1, when, 1),
            row(5201, 40000, 1, when, 1)
        );
        accrual.observe(t0 + Duration::from_millis(20 * i), &parse(&table, &[5201]));
    }
    assert_eq!(accrual.total(), Duration::from_millis(60));
}

/// Writes 1 MiB chunks to `server` for `run` of transfer time and returns the progress it measured. After each
/// chunk, `after_chunk` gets the time since the first write began.
async fn send_for<'a>(
    client: &mut TcpStream,
    backoff: &'a Backoff,
    run: Duration,
    mut after_chunk: impl FnMut(Duration),
) -> Progress<'a> {
    let chunk = vec![7u8; CHUNK];
    let mut progress = Progress::new(backoff);
    let start = Instant::now();
    // What the callback takes (a fault planted between writes) is the test's time, not the transfer's:
    // it counts toward neither `run` nor the time the callback is told, or a slow command that plants
    // the cut would use up the run and end the transfer before the link ever dropped.
    let mut planting = Duration::ZERO;
    while start.elapsed().saturating_sub(planting) < run {
        client.write_all(&chunk).await.unwrap();
        progress.mark();
        let began = Instant::now();
        after_chunk(start.elapsed().saturating_sub(planting));
        planting += began.elapsed();
        progress.skip();
    }
    client.shutdown().await.unwrap();
    progress
}

async fn drain(listener: TcpListener, pause_after_first: Duration) {
    let (mut conn, _) = listener.accept().await.unwrap();
    let mut buf = vec![0u8; CHUNK];
    let mut first = true;
    // flake-ok: reads until the sender closes, the loop must consume the input.
    loop {
        let n = conn.read(&mut buf).await.unwrap();
        if n == 0 {
            return;
        }
        if first {
            first = false;
            tokio::time::sleep(pause_after_first).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reader_that_stops_reading_is_still_a_stall() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let sink = tokio::spawn(drain(listener, PAUSE));
    let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let backoff = Backoff::watch(vec![port, client.local_addr().unwrap().port()]);
    let worst = send_for(&mut client, &backoff, Duration::from_secs(6), |_| {})
        .await
        .worst;
    sink.await.unwrap();
    eprintln!("planted pause: {worst:?}");
    assert!(
        worst.raw >= PAUSE.mul_f32(0.8),
        "the pause did not show: {worst:?}"
    );
    assert!(
        worst.own() >= BOUND,
        "a reader that paused for {PAUSE:?} passed the bar: {worst:?}"
    );
    // flake-ok: `kernel` is the part of the pause the meter put down to retransmission backoff, read
    // from the `/proc/net/tcp` timers, not a stopwatch: a closed window has none (0 ns measured
    // under 16 busy loops on 4 cores); a load delay moves the raw gap, not this part.
    assert!(
        worst.kernel < Duration::from_millis(300),
        "a closed window was taken for backoff: {worst:?}"
    );
}

/// Runs `cmd` with `sh -c` and fails the case when it fails.
fn sh(cmd: &str) {
    // `iptables` lives in /usr/sbin, which a non-login shell of an unprivileged user (a build slot) leaves off PATH.
    let path = format!(
        "{}:/usr/sbin:/sbin",
        std::env::var("PATH").unwrap_or_default()
    );
    let ok = Command::new("sh")
        .args(["-c", cmd])
        .env("PATH", path)
        .status()
        .unwrap()
        .success();
    assert!(ok, "{cmd} failed");
}

/// Runs in the network namespace made by [`drop_in_a_namespace`].
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "runs only inside the namespace the case above makes"]
async fn kernel_drop_inner() {
    assert!(
        std::env::var_os(INNER).is_some(),
        "run through `a_kernel_drop_and_its_backoff_are_not_a_stall`: this case needs the namespace it makes"
    );
    println!("INNER-RAN");
    sh("ip link set lo up");
    let iptables = std::env::var(IPTABLES).unwrap_or_else(|_| "iptables".into());
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let sink = tokio::spawn(drain(listener, Duration::ZERO));
    let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let backoff = Backoff::watch(vec![port, client.local_addr().unwrap().port()]);
    // The writer cuts the link itself, between two chunks, so the cut falls inside the measured
    // transfer however late a loaded host runs it, and a cut that fails fails the case here.
    let mut restore = None;
    let progress = send_for(&mut client, &backoff, Duration::from_secs(14), |elapsed| {
        if restore.is_none() && elapsed >= CUT_AFTER {
            sh(&format!("{iptables} -A INPUT -i lo -j DROP"));
            let flush = format!("{iptables} -F INPUT");
            restore = Some(std::thread::spawn(move || {
                // The test's timeline: the cut lasts DROP_FOR, then the link is restored.
                std::thread::sleep(DROP_FOR);
                sh(&flush);
            }));
        }
    })
    .await;
    let restore = restore.expect("the transfer ended before the cut");
    if let Err(panic) = restore.join() {
        std::panic::resume_unwind(panic);
    }
    sink.await.unwrap();
    // The drop is the longest gap by wall clock. On a loaded host another gap can have more own
    // time than the drop's remainder (the meter's `worst`), so the case reads the drop's gap and
    // then holds every gap, the drop's included, to the bound.
    let (drop, worst) = (progress.longest, progress.worst);
    println!("planted drop: {drop:?}, worst by own time: {worst:?}");
    assert!(
        drop.raw >= BOUND + BOUND / 2,
        "the kernel did not back off: {drop:?}"
    );
    assert!(
        drop.own() < BOUND,
        "the backoff was not subtracted: {drop:?}"
    );
    assert!(worst.own() < BOUND, "a gap over the bound: {worst:?}");
}

#[test]
fn a_kernel_drop_and_its_backoff_are_not_a_stall() {
    let (passed, text) = drop_in_a_namespace(&[]).unwrap();
    assert!(passed, "the planted drop failed:\n{text}");
    eprintln!("{text}");
}

/// A cut that never went in leaves the transfer running at full speed, which the drop's checks
/// would read as a kernel that did not back off. The run has to fail on the cut instead, so a
/// broken setup is never taken for a broken meter.
#[test]
fn a_cut_that_fails_is_reported_as_the_cut() {
    let (passed, text) = drop_in_a_namespace(&[(IPTABLES, "false")]).unwrap();
    assert!(!passed, "a run with no cut passed:\n{text}");
    assert!(
        text.contains("false -A INPUT -i lo -j DROP failed"),
        "the failed cut is not named:\n{text}"
    );
    assert!(
        !text.contains("did not back off"),
        "the failed cut was reported as the meter's:\n{text}"
    );
}

/// The time the command that plants the cut takes is the test's own, not the transfer's: on a loaded
/// host `iptables` once took 5.7 s, which the meter read as a 5.7 s gap with no backoff in it. The
/// stand-in takes longer than the whole run (14 s): a cut planted that slowly once used up the run before
/// the link dropped, and the case failed with a 4 ms "drop".
#[test]
fn a_slow_command_that_plants_the_cut_is_not_a_stall() {
    let slow = r#"sh -c 'case "$*" in *-A*) sleep 16;; esac; exec iptables "$@"' iptables"#;
    let (passed, text) = drop_in_a_namespace(&[(IPTABLES, slow)]).unwrap();
    assert!(passed, "a slow cut was taken for a stall:\n{text}");
}

/// Runs [`kernel_drop_inner`] in a network namespace of its own, with `env` added, and returns
/// whether it passed and what it printed.
fn drop_in_a_namespace(env: &[(&str, &str)]) -> Result<(bool, String), String> {
    let exe = std::env::current_exe().unwrap();
    let filter = [
        "--exact",
        "stall_meter::kernel_drop_inner",
        "--ignored",
        "--nocapture",
        "--test-threads=1",
    ];
    let mut tried = Vec::new();
    for (program, args) in [
        ("unshare", &["-rn"][..]),
        ("sudo", &["-n", "unshare", "-n"][..]),
    ] {
        let out = Command::new(program)
            .args(args)
            .arg("env")
            .arg(format!("{INNER}=1"))
            .args(env.iter().map(|(name, value)| format!("{name}={value}")))
            .arg(&exe)
            .args(filter)
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        if text.contains("INNER-RAN") {
            // skip-ok: the inner case ran in a namespace; this ends the search for one
            return Ok((out.status.success(), text));
        }
        tried.push(format!("{program} {args:?}: {text}"));
    }
    Err(format!(
        "no network namespace could be made:\n{}",
        tried.join("\n")
    ))
}

/// An agent that reads each `CONNECT` and answers it with 403.
async fn refusing_agent() -> std::net::SocketAddr {
    let listener = TcpListener::bind((l2::LOCAL, 0)).await.unwrap();
    let agent = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (conn, _) = listener.accept().await.unwrap();
            let mut conn = BufReader::new(conn);
            let mut line = String::new();
            while conn.read_line(&mut line).await.unwrap() > 0 && !line.ends_with("\r\n\r\n") {}
            conn.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n")
                .await
                .unwrap();
        }
    });
    agent
}

#[tokio::test]
async fn a_round_trip_the_agent_refuses_fails_with_the_connection_and_its_status() {
    let agent = refusing_agent().await;
    let refused = l2::round_trip(agent, "echo.test:1", 3).await.unwrap_err();
    assert_eq!(refused.to_string(), "connection 3: status 403");
    let refused = l2::round_trip_gap(agent, agent, 4).await.unwrap_err();
    assert_eq!(refused.to_string(), "connection 4: status 403");
}

#[test]
fn the_receive_queue_drop_count_is_read_from_the_tcp_ext_pair_of_lines() {
    let text = "Ip: Forwarding\nIp: 1\nTcpExt: SyncookiesSent TCPRcvQDrop Other\nTcpExt: 5 17 9\n";
    assert_eq!(rcvq_drops_in(text), 17);
    // No such counter, no such pair of lines, nothing at all.
    assert_eq!(rcvq_drops_in("TcpExt: A B\nTcpExt: 1 2\n"), 0);
    assert_eq!(rcvq_drops_in("Ip: Forwarding\nIp: 1\n"), 0);
    assert_eq!(rcvq_drops_in(""), 0);
}

#[tokio::test]
async fn a_server_that_answers_other_bytes_than_it_was_sent_fails_the_round_trip() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut conn, _) = listener.accept().await.unwrap();
        let mut sent = Vec::new();
        conn.read_to_end(&mut sent).await.unwrap();
        conn.write_all(b"not what was sent").await.unwrap();
    });
    let err = l2::plain_round_trip(server, 4).await.unwrap_err();
    assert_eq!(err.to_string(), "connection 4: echo mismatch");
}
