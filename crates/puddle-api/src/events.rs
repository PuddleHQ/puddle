// SPDX-License-Identifier: AGPL-3.0-or-later
//! The event hub: Puddle's components emit [`Event`]s into it ([`EventSink`]), and every SSE
//! subscriber gets a copy.

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use axum::response::sse;
use futures_util::{Stream, StreamExt};
use puddle_store::{Role, Store, UserId};
use puddle_types::{Event, EventSink, WorkspaceId};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, mpsc, watch};
use utoipa::ToSchema;

use crate::authz::Principal;

/// Events buffered per subscriber before the slowest one starts missing some.
pub const DEFAULT_EVENT_BUFFER: usize = 1024;

/// Fans events out to SSE subscribers. Emitting never blocks: with no subscriber the event is
/// dropped, and a subscriber that falls more than the buffer behind gets a [`Lagged`] notice
/// instead of the events it missed.
#[derive(Debug)]
pub struct EventHub {
    tx: broadcast::Sender<Event>,
    /// Receivers the server itself holds, which are not streams.
    taps: Arc<AtomicUsize>,
    /// The server's own lossless feeds ([`EventHub::follow`]), each with the events it wants.
    followers: Mutex<Vec<Follower>>,
}

/// One feed of [`EventHub::follow`].
#[derive(Debug)]
struct Follower {
    wanted: fn(&Event) -> bool,
    tx: mpsc::UnboundedSender<Event>,
}

/// Keeps a tap from being counted as a stream while it lives.
pub(crate) struct Tap(Arc<AtomicUsize>);

impl Drop for Tap {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl EventHub {
    /// A hub buffering `capacity` events per subscriber (at least 1).
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(capacity.max(1));
        Self {
            tx,
            taps: Arc::new(AtomicUsize::new(0)),
            followers: Mutex::new(Vec::new()),
        }
    }

    /// How many SSE streams are open (the server's own taps, `EventHub::tap`, are not).
    #[must_use]
    pub fn subscribers(&self) -> usize {
        self.tx
            .receiver_count()
            .saturating_sub(self.taps.load(Ordering::SeqCst))
    }

    /// A receiver for the server's own use; it does not count in [`EventHub::subscribers`] while
    /// the returned [`Tap`] lives.
    pub(crate) fn tap(&self) -> (broadcast::Receiver<Event>, Tap) {
        self.taps.fetch_add(1, Ordering::SeqCst);
        (self.tx.subscribe(), Tap(self.taps.clone()))
    }

    /// A receiver of every event emitted from now on. One that falls behind by more than the
    /// buffer is told how many it missed (`RecvError::Lagged`) and should look at the state again.
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.tx.subscribe()
    }

    /// Every event `wanted` picks, from now on, none ever dropped: for the server's own work
    /// that must see each change (a stream only needs to know that it missed some, and refetches).
    /// The feed holds what its reader has not taken yet, so `wanted` should pick few kinds and the
    /// reader take them as they come. It is not a stream and does not count in
    /// [`EventHub::subscribers`]; dropping the receiver ends it.
    #[must_use]
    pub fn follow(&self, wanted: fn(&Event) -> bool) -> mpsc::UnboundedReceiver<Event> {
        let (tx, rx) = mpsc::unbounded_channel();
        self.followers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Follower { wanted, tx });
        rx
    }
}

impl Default for EventHub {
    fn default() -> Self {
        Self::new(DEFAULT_EVENT_BUFFER)
    }
}

impl EventSink for EventHub {
    fn emit(&self, event: Event) {
        // A follower whose receiver is gone is forgotten.
        self.followers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|f| !(f.wanted)(&event) || f.tx.send(event.clone()).is_ok());
        // `send` fails only when nobody subscribes; then there is nobody to tell.
        let _ = self.tx.send(event);
    }
}

/// Sent on the event stream as `event: lagged` when a subscriber fell behind and events were
/// dropped for it. The client should refetch the state it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Lagged {
    /// How many events were dropped.
    pub missed: u64,
}

/// Whether a subscriber filtering on `filter` gets `event`. Global events (no workspace) go to
/// every subscriber.
pub(crate) fn wanted(event: &Event, filter: Option<&WorkspaceId>) -> bool {
    wanted_for(event.workspace(), filter)
}

fn wanted_for(workspace: Option<&WorkspaceId>, filter: Option<&WorkspaceId>) -> bool {
    match (filter, workspace) {
        (None, _) | (_, None) => true,
        (Some(want), Some(got)) => want == got,
    }
}

/// Who one stream is for: the events of the principal's own workspaces, their own audit records,
/// the signals that carry nothing (rules, identities, the global environment or problems
/// changed), and the install's other events (the network, sign-ins) for the owner only.
pub(crate) struct Audience {
    user: UserId,
    role: Role,
    store: Arc<Store>,
    /// Each workspace's user as first looked up; it never changes.
    known: HashMap<WorkspaceId, UserId>,
}

impl Audience {
    pub(crate) fn new(principal: Principal, store: Arc<Store>) -> Self {
        Self {
            user: principal.user,
            role: principal.role,
            store,
            known: HashMap::new(),
        }
    }

    /// Whether the stream may carry `event`. A user that can't be looked up gets nothing.
    async fn sees(&mut self, event: &Event) -> bool {
        if let Event::AuditAppended { user, .. } = event {
            return *user == self.user.get();
        }
        let Some(workspace) = event.workspace() else {
            // Signals that carry nothing go to everyone, who refetch what they may see.
            return self.role == Role::Owner
                || matches!(
                    event,
                    Event::RulesChanged {}
                        | Event::RequestRulesChanged {}
                        | Event::ProblemsChanged {}
                        | Event::IdentitiesChanged {}
                        | Event::GlobalEnvChanged {}
                        | Event::RepoListsChanged {}
                );
        };
        let user = if let Some(user) = self.known.get(workspace) {
            *user
        } else {
            let store = self.store.clone();
            let id = workspace.clone();
            // A workspace with no recorded user is nobody's: its events reach no one (and are not
            // remembered, as a user is recorded before anything about a workspace is announced).
            match puddle_services::error::blocking(move || Ok(store.workspace_owner(&id)?)).await {
                Ok(Some(user)) => *self.known.entry(workspace.clone()).or_insert(user),
                Ok(None) | Err(_) => return false,
            }
        };
        user == self.user
    }
}

fn to_sse(event: &Event) -> sse::Event {
    sse::Event::default()
        .json_data(event)
        .unwrap_or_else(|err| {
            // An `Event` always serialises; if that ever breaks, say so on the stream rather than
            // ending it.
            tracing::error!(error = %err, "event did not serialise");
            sse::Event::default()
                .event("error")
                .data("event did not serialise")
        })
}

fn lagged(missed: u64) -> sse::Event {
    sse::Event::default()
        .event("lagged")
        .json_data(Lagged { missed })
        .unwrap_or_else(|_| sse::Event::default().event("lagged").data("{}"))
}

/// The most event streams one user may hold open at once.
pub(crate) const MAX_STREAMS_PER_USER: usize = 16;

/// How many event streams each user holds open. A stream keeps a connection for as long as it
/// lives, so without a cap per user one user's streams take every connection.
#[derive(Debug, Default)]
pub(crate) struct StreamBudget {
    open: Mutex<HashMap<UserId, usize>>,
}

/// A place among a user's open streams; the place frees when this is dropped.
#[derive(Debug)]
pub(crate) struct StreamPlace {
    budget: Arc<StreamBudget>,
    user: UserId,
}

impl StreamBudget {
    /// A place for one more stream of `user`, or `None` at [`MAX_STREAMS_PER_USER`].
    pub(crate) fn take(self: &Arc<Self>, user: UserId) -> Option<StreamPlace> {
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        let count = open.entry(user).or_default();
        if *count >= MAX_STREAMS_PER_USER {
            return None;
        }
        *count += 1;
        Some(StreamPlace {
            budget: self.clone(),
            user,
        })
    }
}

impl Drop for StreamPlace {
    fn drop(&mut self) {
        let mut open = self
            .budget
            .open
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = open.get_mut(&self.user) {
            *count -= 1;
            if *count == 0 {
                open.remove(&self.user);
            }
        }
    }
}

/// The SSE stream for one subscriber. It ends when the hub is dropped, the server shuts down or
/// `ended` completes (the subscriber's device was revoked).
pub(crate) fn stream(
    rx: broadcast::Receiver<Event>,
    audience: Audience,
    filter: Option<WorkspaceId>,
    mut shutdown: watch::Receiver<bool>,
    ended: impl Future<Output = ()> + Send + 'static,
) -> impl Stream<Item = Result<sse::Event, Infallible>> {
    let events = futures_util::stream::unfold((rx, audience), move |(mut rx, mut audience)| {
        let filter = filter.clone();
        async move {
            loop {
                match rx.recv().await {
                    Ok(event) if wanted(&event, filter.as_ref()) && audience.sees(&event).await => {
                        return Some((Ok(to_sse(&event)), (rx, audience)));
                    }
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(missed)) => {
                        return Some((Ok(lagged(missed)), (rx, audience)));
                    }
                    Err(broadcast::error::RecvError::Closed) => return None,
                }
            }
        }
    });
    events.take_until(async move {
        tokio::select! {
            // A dropped sender also means "shut down".
            _ = shutdown.wait_for(|stop| *stop) => {}
            // Or the browser the stream is for was signed out.
            () = ended => {}
        }
    })
}

#[cfg(test)]
mod tests;
