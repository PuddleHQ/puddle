// SPDX-License-Identifier: AGPL-3.0-or-later
//! The agent's side of the control stream: hello first, then every report from the OOM watch.
//! A failed write, or a stream the host or its session ended, reopens the stream (on a new session
//! if the old one died) and resends. After every hello it also resends the latest state it sent
//! (the listening ports, each editor problem, a capture outage), so a new session starts from the
//! guest's current state and not from whatever the host held before.

use std::collections::BTreeMap;
use std::io;
use std::sync::Arc;
use std::time::Duration;

use puddle_agent_proto::AgentMessage;
use puddle_agent_proto::control::EditorProblemKind;
use puddle_agent_proto::control::PREAMBLE;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio_yamux::StreamHandle;

use crate::upstream::Upstream;

/// First wait before reopening a failed control stream; it doubles up to [`MAX_BACKOFF`].
const FIRST_BACKOFF: Duration = Duration::from_millis(100);
/// Longest wait between attempts.
const MAX_BACKOFF: Duration = Duration::from_secs(5);

/// Keeps a control stream open and writes every message from `reports` to it. Returns when
/// `reports` closes.
pub async fn run(upstream: Arc<Upstream>, mut reports: mpsc::Receiver<AgentMessage>) {
    let mut pending: Option<AgentMessage> = None;
    let mut backoff = FIRST_BACKOFF;
    let mut state = State::default();
    loop {
        let mut stream = match open(&upstream, &state).await {
            Ok(stream) => {
                backoff = FIRST_BACKOFF;
                stream
            }
            Err(err) => {
                tracing::warn!(error = %err, retry_ms = backoff.as_millis(), "control stream to the host failed");
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(MAX_BACKOFF);
                continue;
            }
        };
        loop {
            let msg = if let Some(msg) = pending.take() {
                msg
            } else {
                tokio::select! {
                    next = reports.recv() => match next {
                        Some(msg) => msg,
                        None => return,
                    },
                    () = lost(&mut stream) => {
                        tracing::info!("control stream ended by the host or its session, reopening");
                        break;
                    }
                }
            };
            let Some(line) = line_of(&msg) else {
                continue;
            };
            state.note(&msg);
            if let Err(err) = write_line(&mut stream, &line).await {
                tracing::info!(error = %err, "control stream lost, reopening");
                pending = Some(msg);
                break;
            }
        }
    }
}

/// Resolves when the stream ends or fails. The host never writes on it, so a read that returns
/// (end of stream, an error, or a stray byte) means the stream or its session is gone, and the
/// host holds a dead link until a hello arrives again.
async fn lost(stream: &mut StreamHandle) {
    let _ = stream.read(&mut [0u8; 1]).await;
}

async fn open(upstream: &Upstream, state: &State) -> io::Result<StreamHandle> {
    let mut stream = upstream.open().await?;
    stream.write_all(PREAMBLE).await?;
    write(&mut stream, &AgentMessage::hello()).await?;
    for msg in state.resend() {
        write(&mut stream, &msg).await?;
    }
    Ok(stream)
}

/// The messages whose latest one replaces the ones before it: what a host that just got a hello
/// needs to know that it cannot learn from a later change.
#[derive(Default)]
struct State {
    ports: Option<AgentMessage>,
    editor: BTreeMap<EditorProblemKind, AgentMessage>,
    /// The capture outage the host was told of and not yet that it ended.
    capture_outage: Option<AgentMessage>,
}

impl State {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "the enum is non-exhaustive; every other message is an event, not state"
    )]
    fn note(&mut self, msg: &AgentMessage) {
        match msg {
            AgentMessage::Ports { .. } => self.ports = Some(msg.clone()),
            AgentMessage::EditorStatus { kind, .. } => {
                self.editor.insert(*kind, msg.clone());
            }
            AgentMessage::CaptureUnavailable { .. } => self.capture_outage = Some(msg.clone()),
            AgentMessage::CaptureReady => self.capture_outage = None,
            _ => {}
        }
    }

    fn resend(&self) -> impl Iterator<Item = AgentMessage> + '_ {
        self.ports
            .iter()
            .chain(self.editor.values())
            .chain(&self.capture_outage)
            .cloned()
    }
}

/// The line to send for `msg`. A message that can't be written as a line would fail the same way
/// on every attempt, so it is dropped (and logged) instead of being kept to resend in a loop.
fn line_of(msg: &AgentMessage) -> Option<Vec<u8>> {
    match msg.to_line() {
        Ok(line) => Some(line),
        Err(err) => {
            tracing::warn!(error = %err, "dropping a control message that can't be written as a line");
            None
        }
    }
}

async fn write(stream: &mut StreamHandle, msg: &AgentMessage) -> io::Result<()> {
    let line = msg
        .to_line()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    write_line(stream, &line).await
}

async fn write_line(stream: &mut StreamHandle, line: &[u8]) -> io::Result<()> {
    stream.write_all(line).await?;
    stream.flush().await
}

#[cfg(test)]
mod tests;
