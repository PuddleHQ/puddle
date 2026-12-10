// SPDX-License-Identifier: AGPL-3.0-or-later
//! The wire protocol between the guest agent (`puddle-agent`) and the host.
//!
//! One workspace reaches the host over a vsock route (a Unix socket or named pipe on the host).
//! The agent opens a few connections on it, and each carries one **yamux session**. The agent
//! opens every yamux stream except the `forward` ones, which the host opens to reach a guest port.
//!
//! | First bytes of a stream | Stream kind | Host side |
//! |---|---|---|
//! | a [`kind`] preamble `\0puddle-control/1\n` | the **control stream**: newline-delimited JSON [`AgentMessage`]s, guest → host only | [`host::serve_session`] turns them into [`puddle_types::Event`]s |
//! | a [`kind`] preamble `\0puddle-resolve/1\n` | one name lookup for the guest's stub DNS ([`resolve`]) | [`host::StreamHandler::resolve`] |
//! | a [`kind`] preamble `\0puddle-forward/1\n`, opened by the **host** | one connection to a port on the guest's loopback ([`forward`]) | [`host::StreamHandler::guest_link`] hands out the way to open it |
//! | a [`kind`] preamble `\0puddle-editor/1\n`, opened by the **host** | one connection to the guest's editor server, or its password ([`editor_stream`]) | [`host::StreamHandler::guest_link`] hands out the way to open it |
//! | a [`kind`] preamble `\0puddle-upload/1\n`, opened by the **host** | one file written into a folder of the guest ([`upload`]) | the agent serves it; the host sends it with [`forward::GuestLink::upload`] |
//! | a [`kind`] preamble `\0puddle-ssh-agent/1\n` | one client of the guest's SSH agent socket, the agent protocol both ways ([`host::AgentStream`]) | [`host::StreamHandler::ssh_agent`] |
//! | a [`kind`] preamble `\0puddle-host-control/1\n`, opened by the **host** | one [`host_control::HostMessage`] line, one reply line ([`host_control`]) | the agent serves it; the host sends it with [`forward::GuestLink::send`] |
//! | another [`kind`] preamble (`connect`: reserved) or an unknown one | — | closed with a logged reason |
//! | anything else (an HTTP request line) | one proxied guest connection: `CONNECT host:port` or an absolute-form request | handed to the caller's [`host::StreamHandler`] (the proxy) |
//!
//! [`ssh`] recognises an SSH client by its identification line, which the proxy refuses. [`origin`]
//! marks a connection from a container, which the proxy does not decrypt. [`program`] names the
//! guest process that opened a connection, as a display hint for the Inbox.
//!
//! Both sides use [`yamux::client_config`] / [`yamux::server_config`], and both splice a guest
//! connection with [`relay::splice`], which passes an abort on as a TCP reset instead of a clean
//! close.
//!
//! Everything the guest sends is untrusted: the host bounds line lengths, rate-limits control
//! messages, cleans process names ([`puddle_types::Event::oom_kill`]) and ignores message types it
//! doesn't know.
//!
//! # Features
//!
//! - `testing`: [`testing::AllowAll`], a [`host::StreamHandler`] that serves every `CONNECT`
//!   without a policy, for integration tests of the agent. Never use it in product code.
//! - `fuzzing`: the lookup lines the host reads from the guest, behind an entry point that checks
//!   its own invariants (the `fuzzing` module), for the cargo-fuzz targets. Never use it in product code.
#![forbid(unsafe_code)]

pub mod control;
pub mod editor;
pub mod editor_stream;
pub mod forward;
#[cfg(feature = "fuzzing")]
pub mod fuzzing;
pub mod host;
pub mod host_control;
pub mod kind;
pub mod origin;
pub mod program;
pub mod relay;
pub mod resolve;
pub mod ssh;
#[cfg(feature = "testing")]
pub mod testing;
pub mod upload;
pub mod yamux;

pub use control::{AgentMessage, EditorProblemKind, StubDnsTrouble};

/// Whether `c` must not reach a log line or a problem shown to the user when a guest wrote it:
/// a control character, or one that hides or reorders text (the bidirectional controls and the
/// zero-width characters).
#[must_use]
pub fn is_hostile_text_char(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{061c}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{2069}'
                | '\u{feff}'
        )
}

/// The yamux crate both sides use, so callers name the same types.
pub use tokio_yamux;
