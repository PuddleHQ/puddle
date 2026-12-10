// SPDX-License-Identifier: AGPL-3.0-or-later
//! Where the app is between start and quit: what a second launch is told when there is no window to
//! bring forward, and whether the quit is hurried (a signal or the end of the user's session, when
//! the system gives the process seconds, not minutes).

use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::notify::Notice;

/// How long the quit waits for the guests to end their extension hosts: the agent answers within
/// about 4 s, and a guest that does not must not hold up the stop.
pub(crate) const QUIT_CLEANUP_WAIT: Duration = Duration::from_secs(10);

/// The period of the app's life a second launch lands in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Phase {
    /// The host is starting; no window exists yet.
    #[default]
    Starting,
    /// The host runs.
    Running,
    /// The exit hook runs: the windows are gone and the workspaces are being stopped.
    Quitting,
}

impl Phase {
    /// What to tell the user about a second launch that found no main window to bring forward.
    /// `None` while running: a missing window then has another cause and the launch stays quiet.
    pub(crate) fn second_start_notice(self) -> Option<Notice> {
        let (title, body) = match self {
            Self::Starting => (
                "Puddle is starting",
                "The window opens as soon as Puddle is ready.",
            ),
            Self::Quitting => (
                "Puddle is still quitting",
                "It is stopping your workspaces. Start Puddle again once it has closed.",
            ),
            Self::Running => return None,
        };
        Some(Notice {
            title: title.to_owned(),
            body: body.to_owned(),
            request: None,
            workspace: None,
        })
    }
}

/// The phase and the hurry flag, kept as managed app state.
#[derive(Debug, Default)]
pub(crate) struct Quit {
    phase: Mutex<Phase>,
    hurried: AtomicBool,
}

impl Quit {
    pub(crate) fn phase(&self) -> Phase {
        *self.phase.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn set_phase(&self, phase: Phase) {
        *self.phase.lock().unwrap_or_else(PoisonError::into_inner) = phase;
    }

    /// A signal asked for the quit: the system will not wait long for it.
    pub(crate) fn hurry(&self) {
        self.hurried.store(true, Ordering::SeqCst);
    }

    pub(crate) fn is_hurried(&self) -> bool {
        self.hurried.load(Ordering::SeqCst)
    }
}

/// How long the quit waits for the guests' extension hosts: not at all when hurried, because
/// the workspaces' trim and stop need the time the system gives.
pub(crate) fn extension_host_wait(hurried: bool) -> Duration {
    if hurried {
        Duration::ZERO
    } else {
        QUIT_CLEANUP_WAIT
    }
}

/// Whether Windows is ending this user's session (logoff or shutdown). tao calls the exit hook
/// from inside `WM_ENDSESSION`, so this is the only sign that the quit has seconds.
#[cfg(windows)]
pub(crate) fn session_ending() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};
    #[expect(unsafe_code, reason = "Win32 call with no safe wrapper")]
    // SAFETY: `GetSystemMetrics` takes a constant and reads no memory of ours.
    let shutting_down = unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) };
    shutting_down != 0
}

#[cfg(not(windows))]
pub(crate) fn session_ending() -> bool {
    false
}

#[cfg(test)]
mod tests;
