// SPDX-License-Identifier: AGPL-3.0-or-later
//! The upstream's response, written to the guest.
//!
//! The upstream client (hyper) has already framed and checked the response; what is written here
//! is rebuilt from its parts: a fresh status line, the end-to-end headers, and framing chosen for
//! the guest. 3xx responses are passed through like any other: Puddle never follows a redirect,
//! so a `Location` for another host is the guest's to follow, and it goes through the proxy as a
//! new `CONNECT`.

use std::future::Future;
use std::io;
use std::time::Duration;

use ::http::header::{self, HeaderMap, HeaderName};
use ::http::{Response, StatusCode};
use http_body::Body as _;
use http_body_util::BodyExt as _;
use tokio::io::{AsyncWrite, AsyncWriteExt};

use super::exchange::AnswerBody;

/// Headers that describe the upstream connection, not the message.
fn is_hop_by_hop(name: &HeaderName) -> bool {
    matches!(
        name.as_str(),
        "connection"
            | "keep-alive"
            | "proxy-connection"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "content-length"
    )
}

/// How the body is sent to the guest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Framing {
    /// No body follows the head (`HEAD`, `1xx`, `204`, `304`).
    None,
    Length(u64),
    Chunked,
    /// The body runs to the end of the connection (an HTTP/1.0 guest, unknown length).
    UntilClose,
}

/// What came of writing a response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Written {
    /// The guest connection may carry another request.
    KeepOpen,
    /// It may not (the guest asked to close, or the body ran to the end of the stream).
    Close,
}

/// The HTTP version the guest speaks, and for 1.1 whether it asked to close afterwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GuestHttp {
    /// HTTP/1.0: the connection always closes after the response.
    Http10,
    /// HTTP/1.1.
    Http11 {
        /// The request carried `Connection: close`.
        close_requested: bool,
    },
}

impl GuestHttp {
    /// The same guest, with the connection to close after this response.
    pub(crate) const fn closing(self) -> Self {
        match self {
            Self::Http10 => Self::Http10,
            Self::Http11 { .. } => Self::Http11 {
                close_requested: true,
            },
        }
    }
}

/// Writes `response` to `writer` for a `guest` speaking HTTP/1.1 or 1.0, answering a
/// `method` request. `idle` bounds the wait for each piece of the body.
///
/// # Errors
/// The upstream failed or stalled, or the guest went away; the response may be partly written,
/// so the caller must drop the connection without a clean close.
pub(crate) async fn write<W: AsyncWrite + Unpin>(
    writer: &mut W,
    response: Response<AnswerBody>,
    method: &str,
    guest: GuestHttp,
    idle: Duration,
) -> io::Result<Written> {
    let (mut parts, mut body) = response.into_parts();
    super::alt_svc::strip_h3(&mut parts.headers);
    let status = parts.status;
    let no_body = method.eq_ignore_ascii_case("HEAD")
        || status.is_informational()
        || status == StatusCode::NO_CONTENT
        || status == StatusCode::NOT_MODIFIED;
    let framing = if no_body {
        Framing::None
    } else if let Some(n) = body.size_hint().exact() {
        Framing::Length(n)
    } else if matches!(guest, GuestHttp::Http11 { .. }) {
        Framing::Chunked
    } else {
        Framing::UntilClose
    };
    let close = match guest {
        GuestHttp::Http11 { close_requested } => close_requested,
        GuestHttp::Http10 => true,
    } || framing == Framing::UntilClose;
    let ending = if close {
        Written::Close
    } else {
        Written::KeepOpen
    };
    let mut head = head_bytes(status, &parts.headers, framing, ending);
    put(writer, &head, idle).await?;
    head.clear();
    let mut sent: u64 = 0;
    if framing != Framing::None {
        loop {
            let frame = tokio::time::timeout(idle, body.frame())
                .await
                .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "upstream stopped sending"))?;
            let Some(frame) = frame else { break };
            let frame = frame.map_err(io::Error::other)?;
            let Ok(data) = frame.into_data() else {
                continue; // trailers are not forwarded
            };
            if data.is_empty() {
                continue;
            }
            sent += data.len() as u64;
            if let Framing::Length(n) = framing
                && sent > n
            {
                return Err(io::Error::other(
                    "upstream sent more than its Content-Length",
                ));
            }
            if framing == Framing::Chunked {
                put(writer, format!("{:x}\r\n", data.len()).as_bytes(), idle).await?;
                put(writer, &data, idle).await?;
                put(writer, b"\r\n", idle).await?;
            } else {
                put(writer, &data, idle).await?;
            }
        }
        match framing {
            Framing::Length(n) if sent != n => {
                return Err(io::Error::other(
                    "upstream sent less than its Content-Length",
                ));
            }
            Framing::Chunked => put(writer, b"0\r\n\r\n", idle).await?,
            Framing::None | Framing::Length(_) | Framing::UntilClose => {}
        }
    }
    bounded(idle, writer.flush()).await?;
    Ok(ending)
}

/// Waits for `write` for at most `idle`: a guest that stopped reading must not hold the
/// connection, the upstream and a slot for ever.
async fn bounded<T>(idle: Duration, write: impl Future<Output = io::Result<T>>) -> io::Result<T> {
    tokio::time::timeout(idle, write)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "guest stopped reading"))?
}

async fn put<W: AsyncWrite + Unpin>(
    writer: &mut W,
    bytes: &[u8],
    idle: Duration,
) -> io::Result<()> {
    bounded(idle, writer.write_all(bytes)).await
}

fn head_bytes(
    status: StatusCode,
    headers: &HeaderMap,
    framing: Framing,
    ending: Written,
) -> Vec<u8> {
    let no_body = framing == Framing::None;
    let mut out = format!(
        "HTTP/1.1 {} {}\r\n",
        status.as_str(),
        status.canonical_reason().unwrap_or("Unknown")
    )
    .into_bytes();
    let named_in_connection: Vec<String> = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|t| t.trim().to_ascii_lowercase())
        .collect();
    for (name, value) in headers {
        if is_hop_by_hop(name) || named_in_connection.iter().any(|t| t == name.as_str()) {
            continue;
        }
        out.extend_from_slice(name.as_str().as_bytes());
        out.extend_from_slice(b": ");
        out.extend_from_slice(value.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    match framing {
        Framing::Length(n) => out.extend_from_slice(format!("content-length: {n}\r\n").as_bytes()),
        Framing::Chunked => out.extend_from_slice(b"transfer-encoding: chunked\r\n"),
        Framing::None | Framing::UntilClose => {}
    }
    if no_body
        && status != StatusCode::NO_CONTENT
        && !status.is_informational()
        && let Some(length) = headers
            .get(header::CONTENT_LENGTH)
            .filter(|v| v.as_bytes().iter().all(u8::is_ascii_digit))
    {
        // `HEAD` and `304` describe the body they leave out.
        out.extend_from_slice(b"content-length: ");
        out.extend_from_slice(length.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    if ending == Written::Close {
        out.extend_from_slice(b"connection: close\r\n");
    }
    out.extend_from_slice(b"\r\n");
    out
}

#[cfg(test)]
mod tests;
