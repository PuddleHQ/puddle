// SPDX-License-Identifier: AGPL-3.0-or-later
//! Decrypt-every-host mode: the hello is read first, and a connection that is not TLS or names
//! another host is passed through.

use super::{
    AsyncRead, AsyncWrite, AsyncWriteExt, ConnectError, Connected, ConnectionOutcome, Context,
    EgressRequest, FirstBytes, Hello, Made, Opened, PassThroughCode, Prefixed, Refusal, Scan,
    SharedOutcome, capture_first_record, connect_out, leg, parse_hello, scan_hello,
};

/// How long a host decrypted only because the workspace decrypts every host may stay silent
/// before it is taken for a protocol where the server speaks first (SSH on port 443, say) and
/// passed through. A TLS client sends its hello at once.
pub(super) const FIRST_BYTES_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// The guest's connection and the upstream connection, after the real server was tried: what the
/// guest's handshake and requests are served from.
pub(super) type Ready<S> = (
    tokio_rustls::StartHandshake<Prefixed<S>>,
    Hello,
    Option<Connected>,
    Option<Refusal>,
);

/// Notes the first upstream connection in `outcome` and splits it into the connection, or the
/// refusal the first request will get.
pub(super) fn split_connect(
    made: Result<Made, Refusal>,
    outcome: &SharedOutcome,
) -> (Option<Connected>, Option<Refusal>) {
    match made {
        Ok(made) => {
            outcome.with(|o| {
                o.hop = made.hop;
                o.resolved_ip = made.ip;
                o.connect = Some(ConnectionOutcome::Connected);
            });
            (Some(made.conn), None)
        }
        Err(refusal) => {
            outcome.with(|o| o.connect = refusal.outcome);
            (None, Some(refusal))
        }
    }
}

/// The start of a connection to a host decrypted only because the workspace decrypts every host:
/// like a bound host's, except that whatever cannot be decrypted without breaking the tool is
/// passed through to the real server untouched, with the bytes already read replayed. `None`: the
/// connection was passed through (or ended) and there is nothing more to do.
pub(super) async fn everything_first<S>(
    cx: &Context,
    mut stream: S,
    early: Vec<u8>,
    outcome: &SharedOutcome,
) -> Option<Ready<S>>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let config = cx.proxy.config;
    let first = capture_first_record(
        &mut stream,
        early,
        FIRST_BYTES_WAIT,
        config.guest_handshake_timeout,
    )
    .await;
    let captured = match first {
        Ok(FirstBytes::Tls(captured)) => captured,
        Ok(FirstBytes::Other(read)) => {
            pass_through(cx, stream, read, PassThroughCode::NotTls, outcome).await;
            return None;
        }
        Err(err) => {
            tracing::debug!(host = %cx.target.host, error = %err, "guest connection failed before a TLS hello");
            return None;
        }
    };
    let Some(hello) = parse_hello(&captured, &cx.target.host) else {
        pass_through(cx, stream, captured, PassThroughCode::NotTls, outcome).await;
        return None;
    };
    // No credential is at stake on this host, so a client that asks for another name (or hides
    // it, as encrypted ClientHello does) is passed through rather than refused.
    if !hello.name_matches {
        // Another name is passed through, unless it is a token endpoint: that one goes only
        // through a decrypted connection, where its refresh token is swapped.
        if let Scan::Name(Some(name)) = scan_hello(&captured)
            && cx.termination.is_token_endpoint(&name)
        {
            tracing::info!(workspace = %cx.workspace, "connection refused: the TLS hello asks for a token endpoint");
            // best effort: the peer may already have closed, and nothing else depends on this write
            let _ = stream.write_all(&crate::token_gate::ALERT).await;
            let _ = stream.shutdown().await;
            outcome.with(|o| o.refused = Some(crate::token_gate::CODE));
            return None;
        }
        pass_through(cx, stream, captured, PassThroughCode::SniMismatch, outcome).await;
        return None;
    }
    let made = match leg::connect_noting(cx, &hello.upstream_offer()).await {
        Ok(made) if made.wants_client_certificate => {
            pass_through(
                cx,
                stream,
                captured,
                PassThroughCode::ServerClientCertificate,
                outcome,
            )
            .await;
            return None;
        }
        Ok(made) => Ok(made),
        Err(ConnectError {
            pass_through: Some(code),
            ..
        }) => {
            pass_through(cx, stream, captured, code, outcome).await;
            return None;
        }
        Err(err) => Err(err.refusal),
    };
    let (first, deferred) = split_connect(made, outcome);
    let start = tokio::time::timeout(
        config.guest_handshake_timeout,
        tokio_rustls::LazyConfigAcceptor::new(
            rustls::server::Acceptor::default(),
            Prefixed::new(stream, captured),
        ),
    )
    .await;
    match start {
        Ok(Ok(start)) => Some((start, hello, first, deferred)),
        Ok(Err(err)) => {
            tracing::debug!(host = %cx.target.host, error = %err, "guest TLS hello not read");
            None
        }
        Err(_) => {
            tracing::debug!(host = %cx.target.host, "guest TLS hello timed out");
            None
        }
    }
}

/// Passes the guest's connection through to the real server untouched, as if the host were not
/// decrypted: a fresh connection to the server, the bytes already read from the guest sent first,
/// then both directions copied. `code` is why, for the audit.
pub(super) async fn pass_through<S>(
    cx: &Context,
    guest: S,
    replay: Vec<u8>,
    code: PassThroughCode,
    outcome: &SharedOutcome,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    tracing::info!(workspace = %cx.workspace, host = %cx.target.host, %code, "connection passed through undecrypted");
    outcome.with(|o| o.passed_through = Some(code));
    let out = match connect_out(
        cx.proxy.upstream(),
        &cx.target,
        true,
        &cx.admitted,
        cx.proxy.config.connect_timeout,
    )
    .await
    {
        Ok(out) => out,
        Err(refusal) => {
            // The guest was told the tunnel is open and speaks TLS (or something else) to
            // us: there is no HTTP answer to give, the connection just ends.
            outcome.with(|o| o.connect = refusal.outcome);
            return;
        }
    };
    outcome.with(|o| {
        o.connect = Some(ConnectionOutcome::Connected);
        o.resolved_ip = out.addr.map(|addr| addr.ip());
        o.hop = out.hop;
    });
    // SSH to a Git host's name is refused here as in any tunnel: what is not TLS on port 443 of
    // such a name (`ssh.github.com`) is passed through only when it is not SSH.
    let request = EgressRequest::new(cx.workspace.clone(), cx.target.host.clone(), cx.target.port);
    let ssh_for = Some(&request)
        .filter(|request| crate::proxy::is_git_ssh_name(Some(&cx.termination), &request.host));
    let guest = Opened {
        stream: guest,
        early: replay,
        answered: true,
    };
    // The gate also reads a hello that arrives in pieces, which the checks made before the pass
    // through could not parse: a token endpoint is refused here too.
    let end = crate::proxy::tunnel(
        guest,
        out.stream,
        ssh_for,
        out.watch,
        Some(std::sync::Arc::clone(&cx.termination)),
        None,
    )
    .await;
    outcome.with(|o| {
        o.ssh = end.ssh;
        if end.token_endpoint {
            o.refused = Some(crate::token_gate::CODE);
        }
    });
}
