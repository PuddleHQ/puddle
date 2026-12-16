// SPDX-License-Identifier: AGPL-3.0-or-later
//! The error response a refused connection gets.

use crate::request_target::Target;
use puddle_types::{ConnectionOutcome, ReasonCode};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};

/// An error response: status, extra headers, a one-line explanation for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Refusal {
    pub(crate) status: std::borrow::Cow<'static, str>,
    pub(crate) headers: Vec<(&'static str, String)>,
    pub(crate) message: String,
    /// The reason the connection record carries, for a refusal Puddle made on purpose (not an
    /// upstream failure): also sent as `x-puddle-blocked`.
    pub(crate) code: Option<ReasonCode>,
    /// How reaching the destination went, for a refusal that is a failure to get there (not a
    /// decision): the connection record's `outcome`.
    pub(crate) outcome: Option<ConnectionOutcome>,
    /// Where the guest was going, for a refusal of a request head that never became a request:
    /// the proxy records it (a refusal of a decided request is recorded where it is decided).
    pub(crate) target: Option<Box<Target>>,
}

impl Refusal {
    pub(crate) fn new(
        status: impl Into<std::borrow::Cow<'static, str>>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            status: status.into(),
            headers: Vec::new(),
            message: message.into(),
            code: None,
            outcome: None,
            target: None,
        }
    }

    /// Names where the guest was going, so the refusal is recorded against it.
    pub(crate) fn at(mut self, target: Target) -> Self {
        self.target = Some(Box::new(target));
        self
    }

    /// Marks this refusal as a failure to reach the destination, which the connection record
    /// carries as `outcome`.
    pub(crate) fn failed(mut self, outcome: ConnectionOutcome) -> Self {
        self.outcome = Some(outcome);
        self
    }

    /// Marks this refusal as one Puddle made on purpose: the connection record gets `code` as its
    /// reason, and the guest reads it in `x-puddle-blocked`.
    pub(crate) fn coded(mut self, code: ReasonCode) -> Self {
        self.code = Some(code);
        self.header("x-puddle-blocked", code.as_str())
    }

    pub(crate) fn header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }

    pub(super) fn bytes(&self) -> Vec<u8> {
        let body = format!("puddle: {}\n", self.message);
        let mut out = format!(
            "HTTP/1.1 {}\r\ncontent-type: text/plain; charset=utf-8\r\ncontent-length: {}\r\n",
            self.status,
            body.len()
        );
        for (name, value) in &self.headers {
            out.push_str(name);
            out.push_str(": ");
            out.push_str(value);
            out.push_str("\r\n");
        }
        out.push_str("connection: close\r\n\r\n");
        out.push_str(&body);
        out.into_bytes()
    }
}

/// Sends `refusal` and closes the stream cleanly: a refusal is a normal end, and dropping the
/// stream without the shutdown would reset it, which can reach the client before the response.
pub(crate) async fn refuse<S: AsyncWrite + Unpin>(stream: &mut S, refusal: &Refusal) {
    let sent = async {
        stream.write_all(&refusal.bytes()).await?;
        stream.shutdown().await
    };
    if let Err(err) = sent.await {
        tracing::debug!(error = %err, "guest went away before the refusal was sent");
    }
}

/// The longest [`drain`] keeps a refused guest's stream open.
const DRAIN_WITHIN: Duration = Duration::from_secs(30);

/// Reads and discards what the guest still sends after a refusal, until it ends its side or
/// [`DRAIN_WITHIN`] passes. A stream dropped while the guest is still writing is reset, and the
/// reset can reach the guest before it has read the refusal (an oversized head is refused after
/// its first 64 KiB while the guest is still sending megabytes). Nothing is kept: the bytes go
/// to a sink, so the heap stays flat however much the guest sends.
pub(crate) async fn drain<R: AsyncRead + Unpin>(reader: &mut R) {
    // Boxed: the copy's 8 KiB buffer would otherwise sit in every future that awaits a drain.
    let mut sink = tokio::io::sink();
    let copy = Box::pin(tokio::io::copy(reader, &mut sink));
    let _ = tokio::time::timeout(DRAIN_WITHIN, copy).await;
}
