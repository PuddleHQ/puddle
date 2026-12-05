// SPDX-License-Identifier: AGPL-3.0-or-later
//! The node half of a client, as a process: JSON lines in, one JSON line back per command.
//!
//! Shared by the browser client (`browser.rs`) and the desktop VS Code client (`vscode.rs`); each
//! has its own driver script and its own commands, and this is only the transport: spawn, call
//! with a budget, give up on a driver that hangs or ends, and read the answer.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines};

use crate::browser::{Node, PageOutcome};
use crate::error::HarnessError;

/// How much of the driver's stderr is kept: the last bytes, which say why it ended.
const STDERR_KEEP: usize = 64 * 1024;

/// A running driver script. Dropping it kills the node process and everything it started.
#[derive(Debug)]
pub(crate) struct Driver {
    grace: Duration,
    /// Names a step that got no answer in time, in [`HarnessError::Timeout`].
    label: &'static str,
    /// Names the closing step, in [`HarnessError::Timeout`].
    closing: &'static str,
    child: tokio::process::Child,
    stdin: tokio::process::ChildStdin,
    stdout: Lines<BufReader<tokio::process::ChildStdout>>,
    /// The number of the last command sent; the driver echoes it as `seq` in its answer.
    seq: u64,
    /// The tail of stderr, filled by [`drain`] so a chatty driver never blocks on a full pipe.
    stderr: Arc<Mutex<Vec<u8>>>,
    /// Taken once the first [`Driver::ended`] has waited for it.
    drain: Option<tokio::task::JoinHandle<()>>,
}

/// Reads `stderr` to its end, keeping the last [`STDERR_KEEP`] bytes.
async fn drain(mut stderr: tokio::process::ChildStderr, keep: Arc<Mutex<Vec<u8>>>) {
    let mut chunk = [0_u8; 8192];
    while let Ok(n) = stderr.read(&mut chunk).await {
        if n == 0 {
            break;
        }
        let Ok(mut tail) = keep.lock() else { break };
        tail.extend_from_slice(chunk.get(..n).unwrap_or_default());
        if tail.len() > STDERR_KEEP {
            let excess = tail.len() - STDERR_KEEP;
            tail.drain(..excess);
        }
    }
}

/// Kills the process group `leader` started (see [`Driver::spawn`]). Best effort.
#[cfg(unix)]
pub(crate) fn kill_group(leader: Option<u32>) {
    use rustix::process::{Pid, Signal, kill_process_group};
    let pid = leader
        .and_then(|id| i32::try_from(id).ok())
        .and_then(Pid::from_raw);
    if let Some(pid) = pid {
        let _ = kill_process_group(pid, Signal::KILL);
    }
}

impl Driver {
    /// Starts `node` on `script` (an ES module's source) with `envs` added.
    ///
    /// `grace` is how long node gets beyond a step's own budget.
    pub(crate) fn spawn(
        node: &Node,
        script: &str,
        envs: &[(&str, &OsStr)],
        grace: Duration,
        label: &'static str,
        closing: &'static str,
    ) -> Result<Self, HarnessError> {
        let mut command = node.command(["--input-type=module", "-e", script]);
        command.envs(envs.iter().copied());
        // Its own process group, so what node starts (a browser) ends with it.
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command.spawn().map_err(|source| {
            HarnessError::io("start node", PathBuf::from(&node.program), source)
        })?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().map(|out| BufReader::new(out).lines());
        let stderr = child.stderr.take();
        let (Some(stdin), Some(stdout), Some(stderr)) = (stdin, stdout, stderr) else {
            #[cfg(unix)]
            kill_group(child.id());
            return Err(HarnessError::Browser {
                detail: "node gave no pipes".to_owned(),
            });
        };
        let kept = Arc::new(Mutex::new(Vec::new()));
        let drain = tokio::spawn(drain(stderr, Arc::clone(&kept)));
        Ok(Self {
            grace,
            label,
            closing,
            child,
            stdin,
            stdout,
            seq: 0,
            stderr: kept,
            drain: Some(drain),
        })
    }

    /// Asks the driver to quit and waits for node to end.
    pub(crate) async fn quit(mut self) -> Result<(), HarnessError> {
        let _ = self.stdin.write_all(b"{\"op\":\"quit\"}\n").await;
        let _ = self.stdin.flush().await;
        let ended = tokio::time::timeout(self.grace, self.child.wait()).await;
        #[cfg(unix)]
        kill_group(self.child.id());
        match ended {
            Ok(_) => Ok(()),
            Err(_) => Err(HarnessError::Timeout {
                what: self.closing,
                limit: self.grace,
            }),
        }
    }

    /// Sends one command and reads its answer, waiting at most `budget` plus the grace.
    pub(crate) async fn call(
        &mut self,
        command: &Value,
        budget: Duration,
    ) -> Result<PageOutcome, HarnessError> {
        self.seq += 1;
        let mut numbered = command.clone();
        if let Some(object) = numbered.as_object_mut() {
            object.insert("seq".to_owned(), Value::from(self.seq));
        }
        let mut line = numbered.to_string();
        line.push('\n');
        // A driver that has ended refuses the write or gives no answer; either way its stderr says why.
        let sent = match self.stdin.write_all(line.as_bytes()).await {
            Ok(()) => self.stdin.flush().await,
            Err(e) => Err(e),
        };
        if sent.is_err() {
            return Err(self.ended().await);
        }
        let limit = budget + self.grace;
        let until = tokio::time::Instant::now() + limit;
        loop {
            let answer = tokio::time::timeout_at(until, self.stdout.next_line())
                .await
                .map_err(|_| HarnessError::Timeout {
                    what: self.label,
                    limit,
                })?;
            match answer {
                Ok(Some(answer)) => match reply_seq(&answer) {
                    // The late answer to a call that gave up: not for this one.
                    Some(seq) if seq < self.seq => {}
                    Some(seq) if seq > self.seq => {
                        return Err(HarnessError::Browser {
                            detail: format!(
                                "the driver answered command {seq} but only {} was sent",
                                self.seq
                            ),
                        });
                    }
                    _ => return parse_reply(&answer),
                },
                Ok(None) | Err(_) => return Err(self.ended().await),
            }
        }
    }

    /// The error for a driver that ended: what it wrote to stderr (read once).
    async fn ended(&mut self) -> HarnessError {
        // The drain ends when the pipe closes; give it a moment to take the last bytes.
        if let Some(drain) = self.drain.take() {
            let _ = tokio::time::timeout(Duration::from_secs(5), drain).await;
        }
        let stderr = self
            .stderr
            .lock()
            .map(|tail| String::from_utf8_lossy(&tail).into_owned())
            .unwrap_or_default();
        HarnessError::Browser {
            detail: format!(
                "the driver ended without an answer; stderr: {}",
                stderr.trim()
            ),
        }
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        if let Some(drain) = &self.drain {
            drain.abort();
        }
        #[cfg(unix)]
        kill_group(self.child.id());
    }
}

/// The `seq` the driver echoed, when the line is JSON and has one.
fn reply_seq(line: &str) -> Option<u64> {
    serde_json::from_str::<Value>(line)
        .ok()?
        .get("seq")?
        .as_u64()
}

/// Reads one of the driver's answers.
fn parse_reply(line: &str) -> Result<PageOutcome, HarnessError> {
    let fail = |detail: String| HarnessError::Browser { detail };
    let reply: Value =
        serde_json::from_str(line).map_err(|e| fail(format!("unreadable driver answer: {e}")))?;
    let field = |key: &str| reply.get(key).unwrap_or(&Value::Null);
    let strings = |key: &str| -> Vec<String> {
        field(key)
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect()
    };
    let console = strings("console");
    let page_errors = strings("pageErrors");
    if field("ok").as_bool() != Some(true) {
        return Err(fail(format!(
            "{}; console: {console:?}; page errors: {page_errors:?}",
            field("error").as_str().unwrap_or("no reason given")
        )));
    }
    Ok(PageOutcome {
        result: field("result").clone(),
        console,
        page_errors,
    })
}

#[cfg(test)]
mod tests;
