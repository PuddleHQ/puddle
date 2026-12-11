// SPDX-License-Identifier: AGPL-3.0-or-later
//! The `upload` stream: the host writes one file into a folder of the guest.
//!
//! The host opens it ([`crate::kind::StreamKind::Upload`]), writes [`PREAMBLE`] and one JSON
//! [`UploadRequest`] line, and waits for one [`UploadReply`] line: [`UploadReply::Ready`] when the
//! agent accepts the folder and the name, [`UploadReply::Refused`] when it does not. After `ready`
//! the host sends exactly [`UploadRequest::size`] raw bytes and reads a last line:
//! [`UploadReply::Stored`] with the path the file got, or [`UploadReply::Refused`]. A stream that
//! ends before all the bytes arrived leaves no file behind.
//!
//! The agent never overwrites: a name that is taken becomes `name (1).ext`, `name (2).ext` and so
//! on. The file belongs to whoever owns the folder it lands in. The host chooses the folder and the name
//! and never takes either from the guest; the agent checks both again, because the host's answer to
//! its own user is not a reason to write outside a folder.
//!
//! ```
//! use puddle_agent_proto::upload::{UploadReply, UploadRequest, unique_name};
//! let request = UploadRequest::new("/workspace/uploads", "a.txt", 3);
//! assert_eq!(UploadRequest::from_line(&request.to_line()), Ok(request));
//! assert_eq!(unique_name("a.txt", 2), "a (2).txt");
//! assert_eq!(UploadReply::Ready.to_line(), b"{\"type\":\"ready\"}\n");
//! ```

use std::io;
use std::time::Duration;

use futures_util::{Stream, StreamExt as _};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt as _;

use crate::control::LineError;
use crate::forward::{GuestLink, OpenError, read_line_exact};

/// Bytes that open an upload stream ([`crate::kind::StreamKind::Upload`] v1).
pub const PREAMBLE: &[u8] = crate::kind::StreamKind::Upload.preamble();

/// The folder a file goes to when the user names none.
pub const DEFAULT_FOLDER: &str = "/workspace/uploads";

/// Longest request or reply line, newline included.
pub const MAX_LINE: usize = 4096;

/// Longest file name in bytes (the guest filesystem's own limit).
pub const MAX_NAME_BYTES: usize = 255;

/// Longest folder path in bytes.
pub const MAX_FOLDER_BYTES: usize = 1024;

/// Largest file the agent accepts, 4 GiB: more than a paste or a drop moves, small enough that a
/// wrong size cannot fill a disk on its own.
pub const MAX_FILE_BYTES: u64 = 4 << 30;

/// How long the host waits for the agent to accept the request, and the agent for the request line.
pub const READY_TIMEOUT: Duration = Duration::from_secs(10);

/// How long the host waits for the agent's last line after the last byte (the agent syncs and
/// links the file before it answers).
pub const FINISH_TIMEOUT: Duration = Duration::from_secs(60);

/// How many names the agent tries before it gives up on a folder that holds `name`, `name (1)`
/// and so on.
pub const MAX_CLASHES: u32 = 10_000;

/// What the host asks the agent to store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UploadRequest {
    /// An absolute folder of the guest; the agent creates what is missing.
    pub folder: String,
    /// The file's name: one path part.
    pub name: String,
    /// How many bytes follow the agent's `ready`.
    pub size: u64,
}

/// A request or name the agent refuses, in words for the person who chose it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Refusal(pub String);

fn refuse(reason: &str) -> Refusal {
    Refusal(reason.to_owned())
}

impl UploadRequest {
    /// A request for `name` in `folder`.
    #[must_use]
    pub fn new(folder: impl Into<String>, name: impl Into<String>, size: u64) -> Self {
        Self {
            folder: folder.into(),
            name: name.into(),
            size,
        }
    }

    /// The request as one line, newline included.
    #[must_use]
    pub fn to_line(&self) -> Vec<u8> {
        line(self)
    }

    /// Parses one line (with or without its newline).
    ///
    /// # Errors
    ///
    /// [`LineError::Json`] if the line is not a request.
    pub fn from_line(bytes: &[u8]) -> Result<Self, LineError> {
        let bytes = bytes.strip_suffix(b"\n").unwrap_or(bytes);
        serde_json::from_slice(bytes).map_err(|e| LineError::Json(e.to_string()))
    }

    /// The request with its folder cleaned ([`clean_folder`]), after checking the name and the
    /// size.
    ///
    /// # Errors
    ///
    /// [`Refusal`] saying what is wrong.
    pub fn checked(&self) -> Result<Self, Refusal> {
        check_name(&self.name)?;
        if self.size > MAX_FILE_BYTES {
            return Err(refuse("the file is larger than 4 GiB"));
        }
        Ok(Self {
            folder: clean_folder(&self.folder)?,
            name: self.name.clone(),
            size: self.size,
        })
    }
}

/// Checks that `name` is one path part a file can have: not empty, at most [`MAX_NAME_BYTES`], no
/// `/`, `\`, control or direction-changing character, not `.` or `..`, and not ending in a space
/// or a dot.
///
/// # Errors
///
/// [`Refusal`] saying what is wrong.
pub fn check_name(name: &str) -> Result<(), Refusal> {
    if name.is_empty() {
        return Err(refuse("the file has no name"));
    }
    if name.len() > MAX_NAME_BYTES {
        return Err(refuse("the file's name is longer than 255 bytes"));
    }
    if name == "." || name == ".." {
        return Err(refuse("a file cannot be named . or .."));
    }
    if name.contains(['/', '\\']) {
        return Err(refuse("a file's name is one part: it has no / or \\"));
    }
    if name.chars().any(crate::is_hostile_text_char) {
        return Err(refuse("the file's name has a control character"));
    }
    if name.ends_with([' ', '.']) {
        return Err(refuse("the file's name ends in a space or a dot"));
    }
    Ok(())
}

/// `folder` as the agent uses it: absolute, without empty, `.` or `..` parts, at most
/// [`MAX_FOLDER_BYTES`], at least one part.
///
/// # Errors
///
/// [`Refusal`] saying what is wrong.
pub fn clean_folder(folder: &str) -> Result<String, Refusal> {
    if folder.len() > MAX_FOLDER_BYTES {
        return Err(refuse("the folder's path is longer than 1024 bytes"));
    }
    if !folder.starts_with('/') {
        return Err(refuse("the folder is a full path that starts with /"));
    }
    if folder
        .chars()
        .any(|c| c == '\\' || crate::is_hostile_text_char(c))
    {
        return Err(refuse("the folder's path has a control character or a \\"));
    }
    let mut parts = Vec::new();
    for part in folder.split('/').filter(|p| !p.is_empty()) {
        if part == ".." || part == "." {
            return Err(refuse("the folder's path has a . or .. part"));
        }
        if part.len() > MAX_NAME_BYTES {
            return Err(refuse(
                "a part of the folder's path is longer than 255 bytes",
            ));
        }
        parts.push(part);
    }
    if parts.is_empty() {
        return Err(refuse("the folder is not the root of the disk"));
    }
    Ok(format!("/{}", parts.join("/")))
}

/// The name for the `n`th try after `name` is taken: `a.txt` becomes `a (1).txt`, a name with no
/// extension (or only a leading dot) gets the number at its end. `n` of 0 is `name` itself.
#[must_use]
pub fn unique_name(name: &str, n: u32) -> String {
    if n == 0 {
        return name.to_owned();
    }
    match name.rfind('.') {
        Some(dot) if dot > 0 => format!("{} ({n}){}", &name[..dot], &name[dot..]),
        _ => format!("{name} ({n})"),
    }
}

/// The agent's answer to a request, or to the bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UploadReply {
    /// The request is accepted: send the bytes.
    Ready,
    /// The file is in place at `path` (the name it got, which differs from the asked one when that
    /// was taken).
    Stored {
        /// The file's full path in the guest.
        path: String,
    },
    /// Nothing was stored, and why (the agent's own text; the host cleans it before use).
    Refused {
        /// What went wrong.
        reason: String,
    },
}

impl UploadReply {
    /// A refusal with `reason` cut to fit one line.
    #[must_use]
    pub fn refused(reason: &str) -> Self {
        Self::Refused {
            reason: reason
                .chars()
                .filter(|c| !crate::is_hostile_text_char(*c))
                .take(512)
                .collect(),
        }
    }

    /// The reply as one line, newline included.
    #[must_use]
    pub fn to_line(&self) -> Vec<u8> {
        line(self)
    }

    /// Parses one line (with or without its newline).
    ///
    /// # Errors
    ///
    /// [`LineError::Json`] if the line is not a reply.
    pub fn from_line(bytes: &[u8]) -> Result<Self, LineError> {
        let bytes = bytes.strip_suffix(b"\n").unwrap_or(bytes);
        serde_json::from_slice(bytes).map_err(|e| LineError::Json(e.to_string()))
    }
}

fn line<T: Serialize>(value: &T) -> Vec<u8> {
    // These types hold strings and numbers: serialising cannot fail, and a line past the cap is
    // refused when it is read.
    let mut bytes = serde_json::to_vec(value).unwrap_or_default();
    bytes.push(b'\n');
    bytes
}

/// Why the host could not store a file in the guest.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum UploadError {
    /// The agent's session is gone.
    #[error("the workspace's agent is not connected")]
    Disconnected,
    /// The agent did not answer in time.
    #[error("the workspace's agent did not answer in {0:?}")]
    Timeout(Duration),
    /// The agent refused, and why.
    #[error("{0}")]
    Refused(String),
    /// The bytes that came were not as many as the request said.
    #[error("the file had {got} bytes where {announced} were announced")]
    SizeMismatch {
        /// The size the request announced.
        announced: u64,
        /// What the body held (at least; a longer body is cut at the first extra byte).
        got: u64,
    },
    /// The source of the bytes failed.
    #[error("the file could not be read: {0}")]
    Source(String),
    /// The stream failed or an answer was not one.
    #[error("the agent's answer could not be read: {0}")]
    Io(String),
}

impl From<OpenError> for UploadError {
    fn from(err: OpenError) -> Self {
        match err {
            OpenError::Disconnected => Self::Disconnected,
            OpenError::Timeout(after) => Self::Timeout(after),
            OpenError::Refused(reason) => Self::Refused(reason),
            OpenError::Io(reason) => Self::Io(reason),
        }
    }
}

impl GuestLink {
    /// Stores the bytes of `body` in the guest as `request` says and returns the path the file got.
    /// The bytes flow as they arrive, so memory use does not grow with the file, and no time limit
    /// covers the whole transfer: the body ends the upload by ending, failing or stalling (its own
    /// idle limit is the caller's).
    ///
    /// # Errors
    ///
    /// [`UploadError`] says whether the agent is gone, silent or refused, whether the body was not
    /// the size announced, or whether the source failed. A failed upload leaves no file.
    pub async fn upload<S>(
        &self,
        request: &UploadRequest,
        mut body: S,
    ) -> Result<String, UploadError>
    where
        S: Stream<Item = io::Result<Vec<u8>>> + Unpin,
    {
        let mut asked = PREAMBLE.to_vec();
        asked.extend_from_slice(&request.to_line());
        let (mut stream, answer) = self.exchange(&asked, MAX_LINE, READY_TIMEOUT).await?;
        match UploadReply::from_line(&answer).map_err(|e| UploadError::Io(e.to_string()))? {
            UploadReply::Ready => {}
            UploadReply::Refused { reason } => return Err(UploadError::Refused(reason)),
            UploadReply::Stored { .. } => {
                return Err(UploadError::Io(
                    "the agent stored a file nobody sent".into(),
                ));
            }
        }
        let mut sent: u64 = 0;
        while let Some(piece) = body.next().await {
            let piece = piece.map_err(|e| UploadError::Source(e.to_string()))?;
            let len = piece.len() as u64;
            if sent.saturating_add(len) > request.size {
                return Err(UploadError::SizeMismatch {
                    announced: request.size,
                    got: sent.saturating_add(len),
                });
            }
            if let Err(err) = stream.write_all(&piece).await {
                // The agent may have stopped on purpose (a full disk); its line says why.
                return Err(refusal_after(&mut stream, &err).await);
            }
            sent += len;
        }
        if sent != request.size {
            return Err(UploadError::SizeMismatch {
                announced: request.size,
                got: sent,
            });
        }
        stream
            .flush()
            .await
            .map_err(|e| UploadError::Io(e.to_string()))?;
        let line = tokio::time::timeout(FINISH_TIMEOUT, read_line_exact(&mut stream, MAX_LINE))
            .await
            .map_err(|_| UploadError::Timeout(FINISH_TIMEOUT))?
            .map_err(|e| UploadError::Io(e.to_string()))?;
        match UploadReply::from_line(&line).map_err(|e| UploadError::Io(e.to_string()))? {
            UploadReply::Stored { path } => Ok(path),
            UploadReply::Refused { reason } => Err(UploadError::Refused(reason)),
            UploadReply::Ready => Err(UploadError::Io("the agent said ready twice".into())),
        }
    }
}

async fn refusal_after<R: tokio::io::AsyncRead + Unpin>(
    stream: &mut R,
    write_error: &io::Error,
) -> UploadError {
    match tokio::time::timeout(Duration::from_secs(2), read_line_exact(stream, MAX_LINE)).await {
        Ok(Ok(line)) => match UploadReply::from_line(&line) {
            Ok(UploadReply::Refused { reason }) => UploadError::Refused(reason),
            _ => UploadError::Io(write_error.to_string()),
        },
        _ => UploadError::Io(write_error.to_string()),
    }
}

#[cfg(test)]
mod tests;
