// SPDX-License-Identifier: AGPL-3.0-or-later
//! The `forward` stream: the host reaches a port inside the guest.
//!
//! The one stream kind the **host** opens. It writes [`PREAMBLE`] and one line with the port
//! (`3000\n`); the agent connects to that port on the guest's loopback and answers with one line,
//! [`Answer::Ok`] (`ok\n`) or [`Answer::Refused`] (`refused <reason>\n`). After `ok` the stream
//! is the connection, byte for byte, until either side closes it.
//!
//! The host opens it on the session that carries the agent's control stream ([`GuestLink`]).
//! Nothing here is addressed by anything the guest controls: the host names a port, never an
//! address, so a forward can only ever reach the guest's own loopback.
//!
//! ```
//! use puddle_agent_proto::forward::{Answer, parse_request, request};
//! assert_eq!(request(3000), b"\0puddle-forward/1\n3000\n");
//! assert_eq!(parse_request(b"3000\n"), Ok(3000));
//! assert_eq!(Answer::Ok.to_line(), b"ok\n");
//! assert_eq!(Answer::from_line(b"refused nothing listens\n"), Ok(Answer::Refused("nothing listens".into())));
//! ```

use std::io;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio_yamux::{Control, StreamHandle};

use crate::host::SessionId;

/// Bytes that open a forward stream ([`crate::kind::StreamKind::Forward`] v1).
pub const PREAMBLE: &[u8] = crate::kind::StreamKind::Forward.preamble();

/// Longest request line the agent reads, newline included (a port is at most five digits).
pub const MAX_REQUEST_LINE: usize = 16;

/// Longest answer line the host reads, newline included.
pub const MAX_ANSWER_LINE: usize = 256;

/// How long the host waits for the agent's answer, and the agent for the request line.
pub const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);

/// A forward request or answer that can't be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LineError {
    /// Not a port number from 1 to 65535.
    #[error("not a port number")]
    BadPort,
    /// Not `ok` or `refused <reason>`.
    #[error("not an answer to a forward request")]
    BadAnswer,
}

/// The bytes the host writes to open a forward to `port`.
#[must_use]
pub fn request(port: u16) -> Vec<u8> {
    let mut bytes = PREAMBLE.to_vec();
    bytes.extend_from_slice(format!("{port}\n").as_bytes());
    bytes
}

/// The port in a request line (newline included or not).
///
/// # Errors
///
/// [`LineError::BadPort`] for anything but a port from 1 to 65535.
pub fn parse_request(line: &[u8]) -> Result<u16, LineError> {
    let text = std::str::from_utf8(line).map_err(|_| LineError::BadPort)?;
    let text = text.strip_suffix('\n').unwrap_or(text);
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(LineError::BadPort);
    }
    match text.parse::<u16>() {
        Ok(0) | Err(_) => Err(LineError::BadPort),
        Ok(port) => Ok(port),
    }
}

/// The agent's answer to a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// Connected: the stream is the connection from here on.
    Ok,
    /// Not connected, and why (the agent's own text; the host cleans it before use).
    Refused(String),
}

impl Answer {
    /// A refusal with `reason` cut to fit one line.
    #[must_use]
    pub fn refused(reason: &str) -> Self {
        Self::Refused(
            reason
                .chars()
                .filter(|c| !crate::is_hostile_text_char(*c))
                .take(MAX_ANSWER_LINE - 16)
                .collect(),
        )
    }

    /// The answer as one line, newline included.
    #[must_use]
    pub fn to_line(&self) -> Vec<u8> {
        match self {
            Self::Ok => b"ok\n".to_vec(),
            Self::Refused(reason) => format!("refused {reason}\n").into_bytes(),
        }
    }

    /// Parses an answer line (newline included or not).
    ///
    /// # Errors
    ///
    /// [`LineError::BadAnswer`] for anything else.
    pub fn from_line(line: &[u8]) -> Result<Self, LineError> {
        let text = std::str::from_utf8(line).map_err(|_| LineError::BadAnswer)?;
        let text = text.strip_suffix('\n').unwrap_or(text);
        if text == "ok" {
            return Ok(Self::Ok);
        }
        text.strip_prefix("refused ")
            .map(Self::refused)
            .ok_or(LineError::BadAnswer)
    }
}

/// Reads one line a byte at a time, so nothing after it is consumed: the connection's own data
/// follows an answer at once.
///
/// # Errors
///
/// A read error, `UnexpectedEof` for a stream that ends inside the line, `InvalidData` for a line
/// past `max` bytes.
pub async fn read_line_exact<R: AsyncRead + Unpin>(
    reader: &mut R,
    max: usize,
) -> io::Result<Vec<u8>> {
    let mut line = Vec::with_capacity(32);
    loop {
        let mut byte = [0u8; 1];
        reader.read_exact(&mut byte).await?;
        line.push(byte[0]);
        if byte[0] == b'\n' {
            return Ok(line);
        }
        if line.len() >= max {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "line too long"));
        }
    }
}

/// Why the host could not open a forward.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum OpenError {
    /// The agent's session is gone.
    #[error("the workspace's agent is not connected")]
    Disconnected,
    /// The agent did not answer in time.
    #[error("the workspace's agent did not answer in {0:?}")]
    Timeout(Duration),
    /// The agent could not connect to the port.
    #[error("{0}")]
    Refused(String),
    /// The stream failed or the answer was not one.
    #[error("the agent's answer could not be read: {0}")]
    Io(String),
}

/// The host's handle on one agent session: opens streams to the agent. Cheap to clone.
#[derive(Clone)]
pub struct GuestLink {
    control: Control,
    session: SessionId,
}

impl std::fmt::Debug for GuestLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GuestLink").finish_non_exhaustive()
    }
}

impl GuestLink {
    pub(crate) fn new(control: Control, session: SessionId) -> Self {
        Self { control, session }
    }

    /// The session this link opens streams on. The same value comes to
    /// [`crate::host::GuestWatcher::session_ended`] when that session ends, so a watcher can tell
    /// whether the session that ended carried the link it holds.
    #[must_use]
    pub fn session(&self) -> SessionId {
        self.session
    }

    /// Opens a stream to the agent, writes `request`, and reads the agent's one answer line
    /// (at most `limit` bytes, newline included) within `timeout`. The stream is returned
    /// beside the line: for some requests it carries the connection afterwards.
    ///
    /// # Errors
    ///
    /// [`OpenError`] says whether the agent is gone, silent, or the stream failed.
    pub(crate) async fn exchange(
        &self,
        request: &[u8],
        limit: usize,
        timeout: Duration,
    ) -> Result<(StreamHandle, Vec<u8>), OpenError> {
        let mut control = self.control.clone();
        let mut stream = control
            .open_stream()
            .await
            .map_err(|_| OpenError::Disconnected)?;
        let asked = async {
            stream.write_all(request).await?;
            stream.flush().await?;
            read_line_exact(&mut stream, limit).await
        };
        let line = tokio::time::timeout(timeout, asked)
            .await
            .map_err(|_| OpenError::Timeout(timeout))?
            .map_err(|e| OpenError::Io(e.to_string()))?;
        Ok((stream, line))
    }

    /// Opens a connection to `port` on the guest's loopback. The returned stream carries the
    /// connection's bytes.
    ///
    /// # Errors
    ///
    /// [`OpenError`] says whether the agent is gone, silent, or could not connect.
    pub async fn open_forward(&self, port: u16) -> Result<StreamHandle, OpenError> {
        let (stream, line) = self
            .exchange(&request(port), MAX_ANSWER_LINE, ANSWER_TIMEOUT)
            .await?;
        match Answer::from_line(&line) {
            Ok(Answer::Ok) => Ok(stream),
            Ok(Answer::Refused(reason)) => Err(OpenError::Refused(reason)),
            Err(e) => Err(OpenError::Io(e.to_string())),
        }
    }
}

#[cfg(test)]
mod tests;
