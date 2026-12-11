// SPDX-License-Identifier: AGPL-3.0-or-later
//! Decide, connect and relay one `CONNECT` whose destination is known.

use std::sync::Arc;

use puddle_agent_proto::host::GuestStream;
use puddle_types::{
    BlockReason, ConnectionDecision, ConnectionEvent, ConnectionOutcome, ConnectionReason,
    EgressRequest, HttpRequestLine, PassThroughCode,
};
use tokio::net::TcpStream;

use crate::counted::Counted;
use crate::http::Head;
use crate::opened::Opened;
use crate::request_target::Target;
use crate::ssh;
use crate::terminate::{self};
use crate::token_gate::{self};
use crate::upstream::{Out, connect_out};
use puddle_upstream::RouteWatch;

use super::admit::{note_block, refuse_not_running, refuse_ssh};
use super::audit::AuditGuard;
use super::plan::{Admitted, ConnectionPlan, GuestHints, Seen, Splice};
use super::{GuestReader, Proxy, Refusal, WorkspaceHandler, admit, apply_reason, refuse, tunnel};

/// Sends a refusal to the guest: inside the tunnel when a tool that trusts the workspace's CA can
/// read it there (see [`terminate::refused`]), else as the answer to the `CONNECT`.
async fn tell(
    proxy: &Proxy,
    seen: &Seen,
    request: &EgressRequest,
    head: &Head,
    mut reader: GuestReader,
    refusal: &Refusal,
) -> Option<HttpRequestLine> {
    match seen.refusal_ca(request, GuestHints::of(request, head), refusal) {
        Some(ca) => {
            terminate::refused::serve(
                &proxy.config,
                &ca,
                &request.host,
                Opened::from(reader),
                refusal,
            )
            .await
        }
        None => {
            refuse(reader.get_mut(), refusal).await;
            None
        }
    }
}

/// Decides, connects and relays one `CONNECT` whose destination is known; returns what the audit
/// records about it (bytes are filled in by the caller once the stream is gone). Plain HTTP goes
/// to [`plain::serve`] instead.
pub(super) async fn relay(
    handler: &WorkspaceHandler,
    mut reader: GuestReader,
    request: &EgressRequest,
    head: &Head,
    target: &Target,
    audit: &AuditGuard,
) -> ConnectionEvent {
    let proxy = &handler.proxy;
    let seen = proxy.seen(&request.workspace);
    let plan = ConnectionPlan::new(proxy, &seen, request, head, GuestHints::of(request, head));
    let plan = match plan {
        ConnectionPlan::GitSsh {
            git,
            termination,
            host,
        } => {
            return crate::ssh_git::serve(handler, reader, request, git, &termination, host, audit)
                .await;
        }
        ConnectionPlan::NotRunning => {
            return refused(&mut reader, refuse_not_running(request)).await;
        }
        ConnectionPlan::SshRefused => {
            return refused(&mut reader, refuse_ssh(proxy, request).await).await;
        }
        ConnectionPlan::Admit(plan) => plan,
    };
    let (admitted, mut event) = admit(proxy, request).await;
    audit.snapshot(&event);
    let admitted = match admitted {
        Ok(admitted) => admitted,
        Err(refusal) => {
            event.outcome = refusal.outcome;
            event.http = tell(proxy, &seen, request, head, reader, &refusal).await;
            return event;
        }
    };
    let (mut guest, splice) = match plan {
        Admitted::RuleRefusesPort(refusal, change) => {
            change(&mut event);
            refuse(reader.get_mut(), &refusal).await;
            return event;
        }
        Admitted::Splice(splice) => (Opened::from(reader), splice),
        Admitted::Terminate {
            termination,
            mode,
            tls,
            ssh_first,
            splice,
        } => {
            // SSH to a name that is not a Git host is spliced, even on port 443 of a decrypted
            // name. The header that says SSH is the guest's word, so there the first bytes decide:
            // an identification line is spliced, anything else is decrypted like every
            // connection to the name.
            let mut guest = Opened::from(reader);
            if ssh_first {
                guest.read_first(proxy.config.head_timeout).await;
            }
            if ssh::started(&guest.early) {
                (guest, splice)
            } else {
                // A bound host is terminated: the guest's TLS handshake comes first, so a client
                // that asks for the wrong name never causes a connection to the real server.
                let cx = Arc::new(terminate::Context {
                    proxy: Arc::clone(proxy),
                    termination,
                    mode,
                    tls: tls.clone(),
                    workspace: request.workspace.clone(),
                    target: target.clone(),
                    admitted,
                    connections: Arc::clone(&handler.streams),
                    streams: Arc::clone(&handler.h2_streams),
                });
                return terminate_connection(cx, guest, event, audit).await;
            }
        }
    };
    let out = match connect_out(
        proxy.upstream.as_ref(),
        target,
        true,
        &admitted,
        proxy.config.connect_timeout,
    )
    .await
    {
        Ok(out) => out,
        Err(refusal) => {
            event.outcome = refusal.outcome;
            // A guest that has its `200` already gets no second answer: the connection ends.
            if !guest.answered {
                refuse(&mut guest.stream, &refusal).await;
            }
            return event;
        }
    };
    note_connected(&mut event, &out, splice.passed_through, audit);
    note_tunnel(
        proxy,
        guest,
        (out.stream, out.watch),
        request,
        splice,
        &mut event,
    )
    .await;
    event
}

/// Puts on `event` that the connection to the destination was made, and keeps that as the record
/// a cut would write.
fn note_connected(
    event: &mut ConnectionEvent,
    out: &Out,
    passed_through: Option<PassThroughCode>,
    audit: &AuditGuard,
) {
    event.outcome = Some(ConnectionOutcome::Connected);
    event.resolved_ip = out.addr.map(|addr| addr.ip());
    event.upstream.clone_from(&out.hop);
    if let Some(code) = passed_through {
        event.reason = ConnectionReason::PassedThrough(code);
    }
    audit.snapshot(event);
}

/// Sends a refusal made before admission and returns the audit record that goes with it.
async fn refused(
    reader: &mut GuestReader,
    (refusal, event): (Refusal, ConnectionEvent),
) -> ConnectionEvent {
    refuse(reader.get_mut(), &refusal).await;
    event
}

/// Runs a decrypted connection and returns its record. A cut reads what the connection had
/// reached from the same handle, through the same mapping.
async fn terminate_connection(
    cx: Arc<terminate::Context>,
    guest: Opened<Counted<GuestStream>>,
    mut event: ConnectionEvent,
    audit: &AuditGuard,
) -> ConnectionEvent {
    let outcome = terminate::SharedOutcome::default();
    audit.on_cut({
        let outcome = outcome.clone();
        move |cut| terminated(cut, &outcome.snapshot())
    });
    terminate::run(cx, guest, &outcome).await;
    terminated(&mut event, &outcome.take());
    event
}

/// Puts what a decrypted connection's end says on its audit record.
fn terminated(event: &mut ConnectionEvent, done: &terminate::Outcome) {
    apply_reason(event, done);
    event.http.clone_from(&done.http);
    if let Some(refused) = &done.refused_by_rule {
        event.http = Some(refused.line.clone());
    }
    event.resolved_ip = done.resolved_ip;
    event.upstream.clone_from(&done.hop);
    event.outcome = done.connect;
    event.injected = done.injected;
    event.binding_id.clone_from(&done.binding_id);
    event
        .unswapped_stand_ins
        .clone_from(&done.unswapped_stand_ins);
    event
        .scrubbed_stand_ins
        .clone_from(&done.scrubbed_stand_ins);
    event
        .foreign_credentials
        .clone_from(&done.foreign_credentials);
    event
        .answer_credentials
        .clone_from(&done.answer_credentials);
    if done.ssh {
        note_block(event, BlockReason::SshUnsupported);
    }
}

/// Splices a `CONNECT` tunnel that is not decrypted, and puts on `event` what it saw.
async fn note_tunnel(
    proxy: &Proxy,
    guest: Opened<Counted<GuestStream>>,
    (stream, watch): (TcpStream, Option<RouteWatch>),
    request: &EgressRequest,
    splice: Splice,
    event: &mut ConnectionEvent,
) {
    let Splice {
        termination,
        git_ssh_name,
        ..
    } = splice;
    let kex = proxy.kex_watch(request, termination.as_deref());
    let end = tunnel(
        guest,
        stream,
        git_ssh_name.then_some(request),
        watch,
        termination,
        kex,
    )
    .await;
    event.http = end.http;
    if end.ssh {
        note_block(event, BlockReason::SshUnsupported);
    }
    if end.token_endpoint {
        event.decision = ConnectionDecision::Blocked;
        event.reason = ConnectionReason::Refused(token_gate::CODE);
    }
}
