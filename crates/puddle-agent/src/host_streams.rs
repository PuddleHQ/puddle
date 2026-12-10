// SPDX-License-Identifier: AGPL-3.0-or-later
//! The streams the host opens to the agent, told apart by their preamble
//! ([`puddle_agent_proto::kind`]): `forward` (a connection to a guest port, [`crate::forward`]),
//! `host-control` (a message to act on, [`crate::host_control`]) and `editor` (the editor server,
//! [`crate::editor_stream`]) and `upload` (a file to store, [`crate::upload`]). Anything else is dropped.

use std::path::PathBuf;
use std::sync::Arc;

use puddle_agent_proto::forward::{ANSWER_TIMEOUT, read_line_exact};
use puddle_agent_proto::kind::{MAX_PREAMBLE, StreamKind, parse_preamble};
use tokio_yamux::StreamHandle;

use crate::editor::Control;
use crate::editor_stream::{self, EditorAccess};
use crate::forward::Forwards;
use crate::host_control;

/// What serves the host's streams.
#[derive(Debug)]
pub struct HostStreams {
    forwards: Arc<Forwards>,
    /// The folders of the editor servers whose extension hosts a `host-control` message may end.
    servers: Vec<PathBuf>,
    /// The editor server the host may connect to, `None` while the agent runs none.
    editor: Option<EditorAccess>,
    /// What a `host-control` message reaches of the editor server, `None` while the agent runs none.
    control: Option<Arc<Control>>,
    /// The session user an uploaded file goes to, `None` for root.
    upload_user: Option<String>,
}

impl HostStreams {
    /// Serves forwards with `forwards`, ends the extension hosts of the servers in `servers`,
    /// lets the host reach `editor` and restart it onto a newer build through `control`.
    #[must_use]
    pub fn new(
        forwards: Arc<Forwards>,
        servers: Vec<PathBuf>,
        editor: Option<EditorAccess>,
        control: Option<Arc<Control>>,
        upload_user: Option<String>,
    ) -> Arc<Self> {
        Arc::new(Self {
            forwards,
            servers,
            editor,
            control,
            upload_user,
        })
    }

    /// Serves one stream the host opened, until it ends. A stream with another or no valid
    /// preamble is dropped.
    pub async fn serve(&self, mut stream: StreamHandle) {
        let preamble =
            tokio::time::timeout(ANSWER_TIMEOUT, read_line_exact(&mut stream, MAX_PREAMBLE)).await;
        let Ok(Ok(preamble)) = preamble else {
            tracing::debug!("a stream from the host sent no preamble in time and was dropped");
            return;
        };
        match parse_preamble(&preamble) {
            Ok((StreamKind::Forward, 1)) => self.forwards.serve(stream).await,
            Ok((StreamKind::HostControl, 1)) => {
                host_control::serve(stream, &self.servers, self.control.as_deref()).await;
            }
            Ok((StreamKind::Editor, 1)) => {
                editor_stream::serve(stream, self.editor.as_ref()).await;
            }
            Ok((StreamKind::Upload, 1)) => {
                crate::upload::serve(stream, self.upload_user.as_deref()).await;
            }
            _ => tracing::debug!("a stream from the host with an unusable preamble was dropped"),
        }
    }
}

#[cfg(test)]
mod tests;
