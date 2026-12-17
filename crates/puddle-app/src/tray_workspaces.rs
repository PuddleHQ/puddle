// SPDX-License-Identifier: AGPL-3.0-or-later
//! The workspaces in the tray menu: which ones are listed, what each one's submenu offers, and what
//! choosing an entry does.
//!
//! [`groups`] is the menu as data: up to [`MAX_LISTED`] workspaces, running ones first and then by
//! name, each with the entries its state allows. [`Control`] is what the menu reads the list from
//! and acts through; the host's is the workspace service the API routes call, so an entry does what
//! the matching button in the window does. [`follow`] keeps the menu in step with the list.

use std::sync::Arc;
use std::time::Duration;

use futures_util::future::BoxFuture;
use puddle_services::owned::OwnedWorkspace;
use puddle_services::workspaces::{AttachMode, WorkspaceError, WorkspaceRecord, WorkspaceService};
use puddle_store::UserId;
use puddle_types::{Event, WorkspaceId, WorkspaceStatus, WorkspaceStep};
use tauri::{AppHandle, Runtime};
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::RecvError;
use url::Url;

use crate::desktop::{self, Opens};
use crate::notify::{self, Notice};
use crate::tray::Tray;

/// The most workspaces the menu lists; a longer list is for the window.
pub const MAX_LISTED: usize = 8;

/// How often the list is read while no event says it changed, in case an event was missed.
const REREAD: Duration = Duration::from_secs(10);

/// What a workspace is doing, as far as the menu cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Up and ready: its editor can open and it can stop.
    Running,
    /// Down: it can start.
    Stopped,
    /// In the middle of something (starting, stopping, creating, deleting): nothing but its page.
    Busy,
}

/// One workspace as the menu sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    /// The workspace.
    pub id: WorkspaceId,
    /// What the user calls it.
    pub name: String,
    /// What it is doing.
    pub state: State,
}

impl Listed {
    /// The workspace in `record` as the menu sees it.
    #[must_use]
    pub fn of(record: &WorkspaceRecord) -> Self {
        let state = if record.busy.is_some() {
            State::Busy
        } else if record.status == WorkspaceStatus::Running {
            State::Running
        } else if record.status.is_down() {
            State::Stopped
        } else {
            State::Busy
        };
        Self {
            id: record.id.clone(),
            name: record.label().to_owned(),
            state,
        }
    }
}

/// What a menu entry does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// Open the workspace's editor in its window.
    OpenEditor,
    /// Show the workspace's page in the main window.
    OpenPage,
    /// Start the workspace.
    Start,
    /// Stop the workspace.
    Stop,
}

impl Act {
    /// The words on the entry.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::OpenEditor => "Open editor",
            Self::OpenPage => "Open page",
            Self::Start => "Start",
            Self::Stop => "Stop",
        }
    }

    fn word(self) -> &'static str {
        match self {
            Self::OpenEditor => "editor",
            Self::OpenPage => "page",
            Self::Start => "start",
            Self::Stop => "stop",
        }
    }

    fn from_word(word: &str) -> Option<Self> {
        [Self::OpenEditor, Self::OpenPage, Self::Start, Self::Stop]
            .into_iter()
            .find(|act| act.word() == word)
    }
}

/// One workspace's submenu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    /// The workspace.
    pub id: WorkspaceId,
    /// The submenu's title: its name and what it is doing.
    pub title: String,
    /// The entries, in order.
    pub acts: Vec<Act>,
}

/// The menu for `list`: running workspaces first, then the rest, each by name; at most
/// [`MAX_LISTED`].
#[must_use]
pub fn groups(mut list: Vec<Listed>) -> Vec<Group> {
    list.sort_by(|a, b| {
        let up = |l: &Listed| l.state != State::Running;
        up(a)
            .cmp(&up(b))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.id.as_str().cmp(b.id.as_str()))
    });
    list.into_iter()
        .take(MAX_LISTED)
        .map(|listed| {
            let (words, acts) = match listed.state {
                State::Running => ("running", vec![Act::OpenEditor, Act::OpenPage, Act::Stop]),
                State::Stopped => ("stopped", vec![Act::OpenPage, Act::Start]),
                State::Busy => ("busy", vec![Act::OpenPage]),
            };
            Group {
                title: format!("{} - {words}", listed.name),
                id: listed.id,
                acts,
            }
        })
        .collect()
}

/// The menu id of `act` on `workspace`.
#[must_use]
pub fn entry_id(act: Act, workspace: &WorkspaceId) -> String {
    format!("ws:{}:{workspace}", act.word())
}

/// The act and workspace a menu id names; `None` for any other id.
#[must_use]
pub fn parse_entry_id(id: &str) -> Option<(Act, WorkspaceId)> {
    let mut parts = id.splitn(3, ':');
    (parts.next()? == "ws").then_some(())?;
    let act = Act::from_word(parts.next()?)?;
    let workspace = WorkspaceId::new(parts.next()?).ok()?;
    Some((act, workspace))
}

/// Why an entry did nothing. It displays as the words for the log.
#[derive(Debug, thiserror::Error)]
pub enum ActError {
    /// The host is shutting down.
    #[error("the app is closing")]
    Closing,
    /// The workspace is gone, or is not the user's.
    #[error("no such workspace")]
    NoSuchWorkspace,
    /// The entry is not the service's to do: the window shows pages.
    #[error("a page is shown by the window")]
    NotTheService,
    /// The service refused.
    #[error(transparent)]
    Service(#[from] WorkspaceError),
}

/// What the menu reads the list from and acts through.
pub trait Control: Send + Sync {
    /// The user's workspaces; empty when they cannot be read.
    fn list(&self) -> BoxFuture<'_, Vec<Listed>>;
    /// Does `act` (not [`Act::OpenPage`], which the window does) on `workspace`. The error is
    /// for the log.
    fn act(&self, act: Act, workspace: WorkspaceId) -> BoxFuture<'_, Result<(), ActError>>;
}

/// The user's workspaces as the menu lists them; empty (and logged) when the service refuses.
pub async fn list_of(service: &dyn WorkspaceService, user: UserId) -> Vec<Listed> {
    match service.list(user).await {
        Ok(records) => records.iter().map(Listed::of).collect(),
        Err(err) => {
            tracing::debug!(%err, "the tray could not list the workspaces");
            Vec::new()
        }
    }
}

/// Does `act` on `workspace` through the same service calls the API routes make.
///
/// # Errors
///
/// [`ActError::Service`] with what the service says, and [`ActError::NotTheService`] for
/// [`Act::OpenPage`].
pub async fn run(
    service: &dyn WorkspaceService,
    workspace: &OwnedWorkspace,
    act: Act,
) -> Result<(), ActError> {
    match act {
        Act::Start => service.start(workspace).await.map(drop),
        Act::Stop => service.stop(workspace).await.map(drop),
        Act::OpenEditor => service
            .attach(workspace, AttachMode::Browser)
            .await
            .map(drop),
        Act::OpenPage => return Err(ActError::NotTheService),
    }?;
    Ok(())
}

/// What the tray's entries need once they are chosen; kept in the app's state.
pub struct Choices {
    control: Arc<dyn Control>,
    base: Url,
}

impl Choices {
    /// Choices that act through `control` and show pages of the window served at `base`.
    #[must_use]
    pub fn new(control: Arc<dyn Control>, base: Url) -> Self {
        Self { control, base }
    }
}

/// An entry of the tray menu was chosen.
pub fn chosen<R: Runtime>(app: &AppHandle<R>, choices: &Choices, act: Act, workspace: WorkspaceId) {
    if act == Act::OpenPage {
        desktop::open_notice(app, &choices.base, Opens::Workspace(workspace.to_string()));
        return;
    }
    let control = choices.control.clone();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Some(notice) = perform(control.as_ref(), act, workspace).await {
            notify::show(&app, &notice, false);
        }
    });
}

/// Does `act` through `control` and logs how it went. When it failed, the notice that says so: the
/// tray has no window, so a log line alone would leave the click looking like it did nothing.
pub async fn perform(control: &dyn Control, act: Act, workspace: WorkspaceId) -> Option<Notice> {
    match control.act(act, workspace.clone()).await {
        Ok(()) => {
            tracing::info!(%workspace, act = act.word(), "the tray did it");
            None
        }
        Err(reason) => {
            tracing::warn!(%workspace, act = act.word(), %reason, "the tray could not do it");
            let name = control
                .list()
                .await
                .into_iter()
                .find(|listed| listed.id == workspace)
                .map_or_else(|| workspace.to_string(), |listed| listed.name);
            Some(failure_notice(act, &name, &reason, &workspace))
        }
    }
}

/// The notice for an entry that did nothing: the workspace's name and the reason in plain words. A
/// click opens the workspace's page.
#[must_use]
pub fn failure_notice(act: Act, name: &str, reason: &ActError, workspace: &WorkspaceId) -> Notice {
    let name = notify::clean(name);
    let title = match act {
        Act::OpenEditor => format!("Could not open the editor for {name}"),
        Act::OpenPage => format!("Could not open {name}"),
        Act::Start => format!("Could not start {name}"),
        Act::Stop => format!("Could not stop {name}"),
    };
    let body = match reason {
        ActError::Closing => "Puddle is closing.".to_owned(),
        ActError::NoSuchWorkspace => "It no longer exists.".to_owned(),
        ActError::NotTheService => "Open its page from the Puddle window.".to_owned(),
        ActError::Service(WorkspaceError::Internal(_)) => "Internal error. See the log.".to_owned(),
        ActError::Service(other) => sentence(&notify::clean(&other.to_string())),
    };
    Notice {
        title,
        body,
        request: None,
        workspace: Some(workspace.to_string()),
    }
}

/// `text` as a sentence: first letter capital, a full stop at the end.
fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out: String = first.to_uppercase().chain(chars).collect();
    if !out.ends_with(['.', '…']) {
        out.push('.');
    }
    out
}

/// Whether `event` can change the list or a workspace's state.
///
/// A step of an operation that keeps a workspace busy without a status change (a reclaim, a clone
/// into it, a root-disk reset) is not one: the menu learns of it at the next re-read, at most
/// [`REREAD`] later, and a chosen entry the service then refuses ends in a notice (APP-14). The tray
/// phase of `crates/puddle-app/e2e/usable.mjs` relies on that gap.
#[must_use]
pub fn changes_list(event: &Event) -> bool {
    matches!(
        event,
        Event::StatusChanged { .. }
            | Event::WorkspaceProgress {
                step: WorkspaceStep::Done | WorkspaceStep::Failed,
                ..
            }
    )
}

/// Reads the list and shows it when it is not what `shown` holds.
pub async fn refresh(control: &dyn Control, shown: &mut Vec<Group>, show: impl FnOnce(&[Group])) {
    let now = groups(control.list().await);
    if now != *shown {
        show(&now);
        *shown = now;
    }
}

/// Keeps `tray`'s workspaces as the list is: read now, at each event that can change it, and every
/// few seconds. Ends when the event hub is gone.
pub fn follow<R: Runtime>(tray: Arc<Tray<R>>, control: Arc<dyn Control>, stream: Receiver<Event>) {
    follow_with(move |now| tray.set_workspaces(now), control, stream);
}

/// [`follow`] with any way to show the list.
fn follow_with(
    show: impl Fn(&[Group]) + Send + Sync + 'static,
    control: Arc<dyn Control>,
    mut stream: Receiver<Event>,
) {
    tauri::async_runtime::spawn(async move {
        let mut shown = Vec::new();
        let mut poll = tokio::time::interval(REREAD);
        loop {
            refresh(control.as_ref(), &mut shown, &show).await;
            loop {
                tokio::select! {
                    received = stream.recv() => match received {
                        Ok(event) if changes_list(&event) => break,
                        Ok(_) => {}
                        Err(RecvError::Lagged(_)) => break,
                        Err(RecvError::Closed) => return,
                    },
                    _ = poll.tick() => break,
                }
            }
        }
    });
}

#[cfg(test)]
mod tests;
