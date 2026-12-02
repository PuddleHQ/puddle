// SPDX-License-Identifier: AGPL-3.0-or-later
//! One terminated connection, from the `CONNECT` answer to the last response.

use std::io;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use bytes::Bytes;
use http_body_util::BodyExt as _;
use hyper::client::conn::http1::SendRequest;
use puddle_types::{
    ConnectionOutcome, EgressRequest, ForeignCredentialKind, Host, HttpRequestLine, LimitCode,
    PassThroughCode, ReasonCode, WorkspaceId,
};
use puddle_upstream::TlsClient;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt};

use super::body::{Abort, BodyReader, ChannelBody, pump};
use super::exchange::AnswerBody;
use super::guest::{
    ALPN_HTTP11, FirstBytes, Hello, Prefixed, Proto, Scan, capture_first_record, parse_hello,
    read_hello, scan_hello, server_config,
};
use super::inject::body_too_large;
use super::leg::{self, BoxError, ConnectError, Connected, H1Conn, Made, UpBody};
use super::pipeline::{self, GuestHeaders, GuestRequest, Prepared, RequestAudit, Wire};
use super::request::{self, Parsed, UpstreamVersion};
use super::request_rules::Refused;
use super::stand_in::{ANSWER_WITHHELD, AnswerReport, ScrubNotes, Swapped};
use super::streams::Activity;
use super::{Mode, Termination, h2, response, ws};

mod everything;
mod h1;
mod outcome;
mod pump;
mod shared;
use crate::http::{self, HeadError};
use crate::lookahead::{Lookahead, ReadAhead};
use crate::opened::Opened;
use crate::proxy::{Proxy, ProxyConfig, Refusal, refuse};
use crate::request_target::Target;
use crate::upstream::{Admitted, connect_out};
use everything::{everything_first, split_connect};
use h1::Conn;
pub(crate) use outcome::{MAX_UNSWAPPED_STAND_INS, Outcome, stale_kind};
pub(crate) use pump::{keep_reading, send_and_pump, short};
pub(crate) use shared::SharedOutcome;

/// Ends the guest's handshake with the alert for a name that is not the `CONNECT` host. Nothing
/// goes to the real server.
async fn refuse_name<S>(cx: &Context, start: tokio_rustls::StartHandshake<S>)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    tracing::info!(host = %cx.target.host, "TLS handshake refused: the client asked for another name");
    // the refusal is best effort; the connection closes whether or not the alert goes out
    let _ = async {
        let (refuse_config, _) =
            server_config(cx.termination.ca(), &cx.target.host, &[ALPN_HTTP11]).ok()?;
        tokio::time::timeout(
            cx.proxy.config.guest_handshake_timeout,
            start.into_stream(refuse_config),
        )
        .await
        .ok()
    }
    .await;
}

/// What a terminated connection runs on.
pub(crate) struct Context {
    pub(crate) proxy: Arc<Proxy>,
    pub(crate) termination: Arc<Termination>,
    /// Why this host is decrypted.
    pub(crate) mode: Mode,
    pub(crate) tls: TlsClient,
    pub(crate) workspace: WorkspaceId,
    pub(crate) target: Target,
    pub(crate) admitted: Admitted,
    /// The workspace's connection limit; extra upstream sockets of one guest connection count
    /// against it.
    pub(crate) connections: Arc<tokio::sync::Semaphore>,
    /// The workspace's budget of open HTTP/2 streams.
    pub(crate) streams: Arc<tokio::sync::Semaphore>,
}

/// Records why the guest's TLS handshake failed: Puddle could not make the certificate, or the
/// client refused it (a certificate alert), or neither (an ordinary connection).
fn note_handshake_failure(
    cx: &Context,
    gate: &super::guest::GateFlags,
    err: &io::Error,
    outcome: &SharedOutcome,
) {
    if gate.leaf_failed.load(Ordering::Relaxed) {
        outcome.with(|o| o.certificate_unavailable = true);
        tracing::warn!(workspace = %cx.workspace, host = %cx.target.host, error = %err, "the guest's TLS handshake failed because Puddle could not make a certificate for the host");
    } else if let Some(alert) = super::handshake::rejected_certificate(err) {
        outcome.with(|o| o.certificate_refused = true);
        tracing::info!(workspace = %cx.workspace, host = %cx.target.host, alert, "the client in the workspace did not accept Puddle's certificate for this host");
        if cx.mode == Mode::Everything && cx.termination.interception().is_learning() {
            outcome.with(|o| o.learned = true);
            cx.termination
                .interception()
                .learned()
                .learn(&cx.target.host);
            tracing::warn!(workspace = %cx.workspace, host = %cx.target.host, alert, "a tool in the workspace does not trust Puddle's certificate for this host; the host is passed through from now on (12 hours)");
        }
    } else {
        tracing::debug!(host = %cx.target.host, error = %err, "guest TLS handshake failed");
    }
}

/// Terminates `guest`'s connection (a `CONNECT` whose head was read). The guest's
/// `ClientHello` is read first and its name checked; then the real server is connected to, offering
/// the protocols the guest offered, and the guest is offered what the server chose.
pub(crate) async fn run<S>(cx: Arc<Context>, mut guest: Opened<S>, outcome: &SharedOutcome)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    if let Err(err) = guest.answer().await {
        tracing::debug!(error = %err, "guest went away before the TLS handshake");
        return;
    }
    let Opened { stream, early, .. } = guest;
    let config = cx.proxy.config;
    let (start, hello, first, deferred) = match cx.mode {
        Mode::Bound => {
            let hello = tokio::time::timeout(
                config.guest_handshake_timeout,
                read_hello(Prefixed::new(stream, early), &cx.target.host),
            )
            .await;
            let (start, hello) = match hello {
                Ok(Ok(read)) => read,
                Ok(Err(err)) => {
                    tracing::debug!(host = %cx.target.host, error = %err, "guest TLS hello not read");
                    return;
                }
                Err(_) => {
                    tracing::debug!(host = %cx.target.host, "guest TLS hello timed out");
                    return;
                }
            };
            if !hello.name_matches {
                refuse_name(&cx, start).await;
                outcome.with(|o| o.sni_mismatch = true);
                return;
            }
            // Upstream first: what the real server speaks decides what the guest is offered.
            let (first, deferred) =
                split_connect(leg::connect(&cx, &hello.upstream_offer()).await, outcome);
            (start, hello, first, deferred)
        }
        Mode::Everything => match everything_first(&cx, stream, early, outcome).await {
            Some(ready) => ready,
            None => return,
        },
    };
    let guest_proto = match &first {
        Some(conn) => hello.guest_proto(conn.proto()),
        // The real server could not be used: the guest still gets the handshake, and the first
        // request is answered with the reason.
        None if hello.offers_h1 => Proto::H1,
        None => Proto::H2,
    };
    let built = server_config(cx.termination.ca(), &cx.target.host, &[guest_proto.alpn()])
        .inspect_err(
            |err| tracing::error!(error = %err, "could not build the guest TLS configuration"),
        );
    let Ok((server_config, gate)) = built else {
        return; // the CA cannot sign for a name it was checked to permit
    };
    let tls = match tokio::time::timeout(
        config.guest_handshake_timeout,
        start.into_stream(server_config),
    )
    .await
    {
        Ok(Ok(tls)) => tls,
        Ok(Err(err)) => {
            note_handshake_failure(&cx, &gate, &err, outcome);
            return;
        }
        Err(_) => {
            tracing::debug!(host = %cx.target.host, "guest TLS handshake timed out");
            return;
        }
    };
    match guest_proto {
        Proto::H2 => h2::serve(cx, tls, first, deferred, outcome.clone()).await,
        Proto::H1 => {
            let upstream = match first {
                Some(Connected::H1(conn)) => Some(conn),
                _ => None,
            };
            let (read, write) = tokio::io::split(tls);
            let mut conn = Conn {
                cx: &cx,
                reader: Lookahead::new(read),
                writer: write,
                upstream,
                deferred,
                outcome: outcome.clone(),
                scrubbed: Arc::default(),
                unknown_tokens: Arc::new(AnswerReport::of(&cx)),
                first: true,
            };
            conn.outcome
                .attach_notes(Arc::clone(&conn.scrubbed), Arc::clone(&conn.unknown_tokens));
            conn.serve().await;
        }
    }
}

#[cfg(test)]
mod tests;
