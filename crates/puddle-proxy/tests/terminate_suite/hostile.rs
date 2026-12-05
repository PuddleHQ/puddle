// SPDX-License-Identifier: AGPL-3.0-or-later
//! Hostile-guest and hostile-upstream cases for terminated connections (tier P): a guest that
//! lies about the host, smuggles requests, or sends malformed framing; an upstream with a bad
//! certificate, an oversized or slow response, or a response that is more than it should be.
//! In every case no credential may leave Puddle for the wrong place, and no other connection may
//! notice.
use crate::terminate_support;

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use puddle_netpolicy::{LocalAccess, NetPolicy};
use puddle_proxy::{AddressCheck, AddressVerdict, ProxyConfig};
use puddle_types::fixture;
use puddle_types::{
    BlockReason, ConnectionDecision, ConnectionReason, LocalCategory, ReasonCode, WorkspaceId,
};
use rustls::pki_types::ServerName;
use std::fmt::Write as _;
use std::net::SocketAddr;
use terminate_support::{
    CANARY, FakeServer, Flaw, Guest, Handler, Pki, Reply, RigBuilder, TestInjector, captured_logs,
    inject, refuse,
};

use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn ok_handler() -> Handler {
    Arc::new(|_| Reply::ok("hello"))
}

async fn upstream(pki: &Pki, handler: Handler) -> FakeServer {
    FakeServer::tls(pki.server_config("bound.test", Flaw::None), handler).await
}

fn quick() -> ProxyConfig {
    ProxyConfig::default()
        .with_head_timeout(Duration::from_millis(600))
        .with_terminate_timeouts(
            Duration::from_millis(600),
            Duration::from_millis(600),
            Duration::from_millis(600),
            Duration::from_millis(600),
        )
}

// The wrong host ------------------------------------------------------------------------

mod addresses;
mod request_checks;
mod upstream_answers;
