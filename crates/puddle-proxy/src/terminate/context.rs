// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a terminated connection runs on.

use std::sync::Arc;

use puddle_types::WorkspaceId;
use puddle_upstream::TlsClient;

use super::{Mode, Termination};
use crate::proxy::Proxy;
use crate::request_target::Target;
use crate::upstream::Admitted;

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
