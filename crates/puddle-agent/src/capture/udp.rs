// SPDX-License-Identifier: AGPL-3.0-or-later
//! Tells the host about UDP the rules refused.
//!
//! The refusal itself is the kernel's (an `icmpx port-unreachable`, so the sender fails in well
//! under a second). The rules also copy each refused datagram's headers to a netfilter log group,
//! rate-limited in the kernel; this module reads that group and reports each distinct
//! destination, with a count, at most once per [`QUIET`] and never more than [`PER_SECOND`] reports
//! a second, so a guest spraying datagrams can neither hide behind the limit nor flood the host.

use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

use puddle_agent_proto::AgentMessage;

/// The same destination is reported again only after this long; refusals in between are counted.
pub const QUIET: Duration = Duration::from_secs(10);
/// Most reports sent per second.
pub const PER_SECOND: usize = 5;
/// Most distinct destinations tracked at once.
const TRACKED: usize = 1024;

/// Decides which refused datagrams become reports.
#[derive(Debug, Default)]
pub struct Reporter {
    seen: HashMap<(IpAddr, u16), Entry>,
    window_start: Option<Instant>,
    sent_in_window: usize,
}

#[derive(Debug)]
struct Entry {
    last_report: Option<Instant>,
    unreported: u32,
}

impl Reporter {
    /// Notes one refused datagram; returns the report to send now, if one is due.
    pub fn refused(&mut self, now: Instant, dest: IpAddr, port: u16) -> Option<AgentMessage> {
        if self.seen.len() >= TRACKED && !self.seen.contains_key(&(dest, port)) {
            // Full: forget everything not reported within the quiet period. That is at most a
            // few dozen entries, since reports are rate-limited.
            self.seen.retain(|_, e| {
                e.last_report
                    .is_some_and(|at| now.saturating_duration_since(at) < QUIET)
            });
        }
        let entry = self.seen.entry((dest, port)).or_insert(Entry {
            last_report: None,
            unreported: 0,
        });
        entry.unreported = entry.unreported.saturating_add(1);
        let due = entry
            .last_report
            .is_none_or(|at| now.saturating_duration_since(at) >= QUIET);
        if !due {
            return None;
        }
        if self
            .window_start
            .is_none_or(|start| now.saturating_duration_since(start) >= Duration::from_secs(1))
        {
            self.window_start = Some(now);
            self.sent_in_window = 0;
        }
        if self.sent_in_window >= PER_SECOND {
            return None;
        }
        self.sent_in_window += 1;
        let count = std::mem::take(&mut entry.unreported);
        entry.last_report = Some(now);
        Some(AgentMessage::udp_refused(dest.to_string(), port, count))
    }
}

/// Whether a logged packet is one the host is told about: UDP, or TCP to an IPv6 address (the
/// rules log no IPv4 TCP, which is redirected, but the check keeps this independent of them).
#[must_use]
#[cfg(any(test, target_os = "linux"))]
fn reportable(dest: IpAddr, proto: u8) -> bool {
    proto == 17 || (proto == 6 && dest.is_ipv6())
}

/// Whether a read failed because the kernel dropped log messages the socket had no room for.
#[cfg(target_os = "linux")]
fn lost_some(err: &std::io::Error) -> bool {
    err.raw_os_error() == Some(libc::ENOBUFS)
}

/// Reads the log group and reports until the agent stops.
#[cfg(target_os = "linux")]
pub async fn watch(group: u16, reports: tokio::sync::mpsc::Sender<AgentMessage>) {
    use tokio::sync::mpsc;

    use super::{netlink, nft};
    let (tx, mut rx) = mpsc::channel(256);
    let reader = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        let socket = netlink::subscribe_nflog(group, 64)?;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match socket.read(buf.as_mut_slice()) {
                Ok(len) => {
                    for item in nft::logged(buf.get(..len).unwrap_or_default()) {
                        // Over capacity the datagram is only not counted; it was refused anyway.
                        let _ = tx.try_send(item);
                    }
                }
                // The socket's buffer overflowed after a burst: some datagrams were lost, the
                // ones after them still arrive.
                Err(err) if lost_some(&err) => {}
                Err(err)
                    if matches!(
                        err.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    if tx.is_closed() {
                        return Ok(());
                    }
                }
                Err(err) => return Err(err),
            }
        }
    });
    let mut reporter = Reporter::default();
    while let Some((dest, proto, port)) = rx.recv().await {
        if !reportable(dest, proto) {
            continue;
        }
        if let Some(report) = reporter.refused(Instant::now(), dest, port) {
            // a full report queue drops one refusal notice; the datagram itself was refused regardless
            let _ = reports.try_send(report);
        }
    }
    match reader.await {
        Ok(Err(err)) => tracing::warn!(error = %err, "UDP refusals are no longer reported"),
        Ok(Ok(())) => {}
        Err(err) => tracing::warn!(error = %err, "UDP refusal reader stopped"),
    }
}

#[cfg(test)]
mod tests;
