// SPDX-License-Identifier: AGPL-3.0-or-later
//! A terminated-connection [`Context`] for unit tests that run one step of it.

use std::sync::Arc;

use puddle_ca::CaBuilder;
use puddle_types::{Host, NullSink, WorkspaceId};
use puddle_upstream::TlsClient;

use super::session::Context;
use super::{Mode, NoInjection, Termination, TerminationSet};
use crate::proxy::Proxy;
use crate::request_target::Target;
use crate::testing::{AnyAddress, StaticPolicy};
use crate::upstream::Admitted;

/// A bound-host context for `bound.test:443` with no injector, no rule and `limit` connections.
pub(crate) fn context(limit: usize) -> Context {
    with_termination(limit, |termination| termination)
}

/// As [`context`], with `adjust` applied to its [`Termination`].
pub(crate) fn with_termination(
    limit: usize,
    adjust: impl FnOnce(Termination) -> Termination,
) -> Context {
    let ca = Arc::new(CaBuilder::new("test").build().unwrap());
    let termination = adjust(Termination::new(
        TerminationSet::parse(["bound.test"]).unwrap(),
        ca,
        Arc::new(NoInjection),
    ));
    let proxy = Proxy::new(Arc::new(StaticPolicy::new()), Arc::new(NullSink))
        .with_address_check(Arc::new(AnyAddress));
    Context {
        proxy: Arc::new(proxy),
        termination: Arc::new(termination),
        mode: Mode::Bound,
        tls: TlsClient::new([]).unwrap(),
        workspace: WorkspaceId::new("box").unwrap(),
        target: Target {
            host: Host::parse_normalised("bound.test").unwrap(),
            port: 443,
        },
        admitted: Admitted::checked(Vec::new(), true),
        connections: Arc::new(tokio::sync::Semaphore::new(limit)),
        streams: Arc::new(tokio::sync::Semaphore::new(8)),
    }
}
