// SPDX-License-Identifier: AGPL-3.0-or-later
//! Two workspaces keep fetching through the real guest agent and proxy while the link behind the
//! proxy comes and goes (QA playbook 16, S6a): ten seconds down (a black hole, a refused
//! connection, a black hole again), then a steady stretch, three times over. The link is a
//! userspace shim (see `rig/link_shim.rs`), so no root and no namespace are needed.
//!
//! The bars: a fetch made while the link is steady succeeds; one made while it is down fails and
//! the client gives up on its own timeout; and when the link is steady for good, no connection
//! stays open in either proxy, no problem stands, and the activity log has one record per attempt
//! (none lost, none doubled) with an outcome that names the network, never a Puddle refusal.
//! The playbook's run is 30 minutes against `tc netem`; this one keeps its 10 s down blocks and
//! shortens the steady stretches, so a leak that grows per cycle shows at a smaller count.
#![cfg(target_os = "linux")]
#![expect(
    clippy::unwrap_used,
    reason = "helpers outside #[test] functions fail the test by panicking"
)]

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use puddle_proxy::testing::StaticResolver;
use puddle_upstream::{Config as DiscoveryConfig, Discovery, FakeOs, Hop, ProxyConfig};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::time::{sleep, timeout};

use crate::rig::{LOCAL, LinkShim, Rig, allow, basic, connection_records, rig_with, try_tunnel};

const NAME: &str = "lab.test";
const DOWN: Duration = Duration::from_secs(10);
const STEADY: Duration = Duration::from_secs(12);
/// What `curl -m` is told: shorter than the proxy's own 10 s connect time, so the client leaves first.
const CLIENT_LIMIT: Duration = Duration::from_secs(5);
const BODY: usize = 256 * 1024;

/// An origin that answers every request with a `content-length` body and closes.
async fn origin() -> SocketAddr {
    let listener = TcpListener::bind((LOCAL, 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut conn, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut byte = [0_u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if conn.read_exact(&mut byte).await.is_err() {
                        return;
                    }
                    head.push(byte[0]);
                }
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {BODY}\r\nconnection: close\r\n\r\n"
                );
                let _ = conn.write_all(reply.as_bytes()).await;
                let _ = conn.write_all(&vec![7_u8; BODY]).await;
                let _ = conn.shutdown().await;
            });
        }
    });
    addr
}

async fn rig() -> Rig {
    let os = FakeOs::new(ProxyConfig {
        pac_url: Some("http://pac.corp/proxy.pac".into()),
        ..ProxyConfig::default()
    });
    os.set_pac(|_| Ok(vec![Hop::Direct]));
    let discovery = Discovery::new(os, DiscoveryConfig::default());
    let resolver = StaticResolver::new().with(NAME, &[IpAddr::V4(LOCAL)]);
    let rig = rig_with(
        discovery,
        basic("lab", &puddle_types::fixture::password("lab")),
        resolver,
    )
    .await;
    allow(&rig.store, NAME);
    rig
}

/// One fetch through a tunnel, as `curl -m` makes it: the whole body, or an error text.
async fn fetch(rig: &Rig, port: u16) -> Result<(), String> {
    let authority = format!("{NAME}:{port}");
    let work = async {
        let mut tunnel = try_tunnel(rig.agent.local_addr(), &authority).await?;
        tunnel
            .write_all(
                format!("GET / HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n")
                    .as_bytes(),
            )
            .await
            .map_err(|e| e.to_string())?;
        let mut all = Vec::new();
        tunnel
            .read_to_end(&mut all)
            .await
            .map_err(|e| e.to_string())?;
        let split = all
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .map(|at| at + 4);
        match split {
            Some(at) if all.len() - at == BODY => Ok(()),
            other => Err(format!("a short answer of {} bytes ({other:?})", all.len())),
        }
    };
    timeout(CLIENT_LIMIT, work)
        .await
        .unwrap_or_else(|_| Err("the client's own timeout".to_owned()))
}

struct Attempt {
    start: Instant,
    end: Instant,
    result: Result<(), String>,
}

/// A client that fetches once every `every` until `stop`.
async fn client(rig: Arc<Rig>, port: u16, every: Duration, stop: Arc<AtomicBool>) -> Vec<Attempt> {
    let mut attempts = Vec::new();
    // flake-ok: a client that fetches at its own pace, as a shell loop with `sleep 1` does; no state is awaited.
    while !stop.load(Ordering::SeqCst) {
        let start = Instant::now();
        let result = fetch(&rig, port).await;
        attempts.push(Attempt {
            start,
            end: Instant::now(),
            result,
        });
        // flake-ok: the pause between two fetches of the client loop.
        sleep(every).await;
    }
    attempts
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_link_that_comes_and_goes_leaves_no_stuck_connection_no_problem_and_one_record_per_attempt()
 {
    let link = LinkShim::start(origin().await);
    let port = link.addr().port();
    let (a, b) = (Arc::new(rig().await), Arc::new(rig().await));
    let stop = Arc::new(AtomicBool::new(false));
    let curl = tokio::spawn(client(
        Arc::clone(&a),
        port,
        Duration::from_secs(1),
        Arc::clone(&stop),
    ));
    let gits = tokio::spawn(client(
        Arc::clone(&b),
        port,
        Duration::from_secs(3),
        Arc::clone(&stop),
    ));

    // flake-ok: the link stays steady for a fixed time by design; nothing signals "long enough".
    sleep(STEADY).await;
    let mut down = Vec::new();
    let mut open_at_cycle_end = Vec::new();
    // flake-ok: three scripted down and steady cycles, not a wait for a condition.
    for cycle in 0..3 {
        let from = Instant::now();
        if cycle == 1 {
            link.cut().await;
        } else {
            link.blackhole().await;
        }
        // flake-ok: the link stays down for a fixed time by design.
        sleep(DOWN).await;
        link.restore().await;
        down.push((from, Instant::now()));
        // flake-ok: the link stays steady for a fixed time by design.
        sleep(STEADY).await;
        open_at_cycle_end.push(a.proxy.open_guest_streams() + b.proxy.open_guest_streams());
    }
    stop.store(true, Ordering::SeqCst);
    let mut attempts = curl.await.unwrap();
    let from_git = gits.await.unwrap();
    let per_rig = [attempts.len(), from_git.len()];
    attempts.extend(from_git);

    // Failures come in the down blocks and nowhere else; each block shows at least one.
    let hit_by =
        |at: &Attempt, window: &(Instant, Instant)| at.start < window.1 && at.end > window.0;
    for at in &attempts {
        if !down.iter().any(|window| hit_by(at, window)) {
            assert!(
                at.result.is_ok(),
                "a fetch made while the link was steady failed: {:?}",
                at.result
            );
        }
    }
    for (i, window) in down.iter().enumerate() {
        assert!(
            attempts
                .iter()
                .any(|at| hit_by(at, window) && at.result.is_err()),
            "down block {i}: no fetch failed, so the link was not down"
        );
    }
    assert!(
        attempts.iter().filter(|at| at.result.is_ok()).count() >= 6,
        "too few fetches got through"
    );

    // Nothing stays open: every connection of both proxies ended and has its record.
    for rig in [&a, &b] {
        puddle_test_kit::eventually(
            "no guest connection stays open in the proxy",
            Duration::from_secs(30),
            || (rig.proxy.open_guest_streams() == 0).then_some(()),
        )
        .await;
        assert!(rig.problems.list().is_empty(), "{:?}", rig.problems.list());
    }
    // Nothing grew from one steady stretch to the next: at most the two clients' own fetches were in flight.
    assert!(
        open_at_cycle_end.iter().all(|open| *open <= 2),
        "open connections at the end of each steady stretch: {open_at_cycle_end:?}"
    );

    // One record per attempt, none doubled, and a failure names the network.
    let mut records = Vec::new();
    for (rig, attempted) in [&a, &b].into_iter().zip(per_rig) {
        let own = connection_records(&rig.store, attempted).await;
        assert_eq!(own.len(), attempted, "a record lost or doubled");
        records.extend(own);
    }
    for record in &records {
        let outcome = record["outcome"].as_str().unwrap_or("none");
        assert!(
            ["connected", "connect_failed", "timeout"].contains(&outcome),
            "a record that does not name the network: {record}"
        );
        assert_ne!(record["decision"], "deny", "{record}");
    }
}
