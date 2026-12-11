// SPDX-License-Identifier: AGPL-3.0-or-later
//! [`CallHold`]: the test's handle on a call held by [`super::FakeRuntime::hold_next_call`].

/// How long a held call waits for the test's word before it goes on.
pub const HOLD_CAP: std::time::Duration = std::time::Duration::from_secs(20);

/// The runtime's side of [`super::FakeRuntime::hold_next_call`]: it says when it is reached and waits
/// for the test's word.
pub(super) struct HeldCall {
    pub(super) reached: tokio::sync::oneshot::Sender<()>,
    /// A word on it says the host died at the call.
    pub(super) died: tokio::sync::oneshot::Receiver<()>,
}

/// The test's side of [`super::FakeRuntime::hold_next_call`].
#[derive(Debug)]
pub struct CallHold {
    pub(super) reached: tokio::sync::oneshot::Receiver<()>,
    pub(super) died: tokio::sync::oneshot::Sender<()>,
}

impl CallHold {
    /// Waits until the held call has been made (at most [`HOLD_CAP`]).
    ///
    /// # Panics
    ///
    /// When no call of the held operation arrives in time.
    pub async fn wait_reached(&mut self) {
        let reached = tokio::time::timeout(HOLD_CAP, &mut self.reached).await;
        assert!(
            matches!(reached, Ok(Ok(()))),
            "the held runtime call never ran"
        );
    }

    /// Whether the held call has been made by now, without waiting for it.
    pub fn is_reached(&mut self) -> bool {
        matches!(self.reached.try_recv(), Ok(()))
    }

    /// Whether the code that made the held call is gone: its task was aborted or dropped while
    /// the call waited, or the call went on after [`HOLD_CAP`].
    #[must_use]
    pub fn caller_is_gone(&self) -> bool {
        self.died.is_closed()
    }

    /// Ends the host's work at the held call the way a killed process ends: the call and the
    /// code waiting for it never go on.
    pub fn kill(self) {
        let _ignored = self.died.send(());
    }
}
