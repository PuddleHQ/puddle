// SPDX-License-Identifier: AGPL-3.0-or-later
//! Test rig for terminated connections: a fake TLS upstream with a recording handler, a workspace
//! proxy with a termination, and a guest that speaks TLS through the route.
#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "helpers outside #[test] functions fail the test by panicking"
)]

use puddle_agent_proto::origin::{CONTAINER, ORIGIN_HEADER};
use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures_util::StreamExt;
use puddle_agent_proto::tokio_yamux::{Control, Session, StreamHandle};
use puddle_agent_proto::yamux::client_config;
use puddle_ca::{CaBuilder, WorkspaceCa};
use puddle_ipc::IpcRoot;
use puddle_proxy::testing::{AnyAddress, CollectingConnectionLog, StaticPolicy};
use puddle_proxy::{
    AddressCheck, BoxFuture, InjectContext, InjectDecision, InjectRefusal, InjectedHeader,
    Injection, Injector, Interception, Proxy, ProxyConfig, RequestView, Resolver, Route,
    SecretValue, StandIns, Termination, TerminationSet, Terminations,
};
use puddle_types::{ConnectionEvent, DomainName, Host, ReasonCode, WorkspaceId};
use puddle_upstream::TlsClient;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_rustls::{TlsAcceptor, TlsConnector};

pub(crate) const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

/// The secret the test injector adds. Never expected anywhere but at the fake upstream.
pub(crate) const CANARY: &str = "canary-9f3a7c51e2b84d06";

#[expect(
    deprecated,
    reason = "ring-only tree; rustls 0.23.48 deprecates the ring provider"
)]
pub(crate) fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

// ---------------------------------------------------------------------------------------------
// PKI of the fake internet.

pub(crate) mod h2_rig;
mod pki;
pub(crate) use pki::*;
mod fake_server;
pub(crate) use fake_server::*;
mod injection;
pub(crate) use injection::*;
mod rig;
pub(crate) use rig::*;
mod guest;
pub(crate) use guest::*;
mod logs;
pub(crate) use logs::*;
mod guest_io;
pub(crate) use guest_io::*;
mod tls;
pub(crate) use tls::*;
