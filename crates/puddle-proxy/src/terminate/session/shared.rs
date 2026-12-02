// SPDX-License-Identifier: AGPL-3.0-or-later
//! The [`Outcome`] of a connection, held where the audit record can read it however the
//! connection ends.

use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use puddle_types::LimitCode;

use super::Outcome;
use crate::terminate::stand_in::{AnswerReport, ScrubNotes};

/// What a terminated connection did, shared between the code that serves it and the audit guard
/// that writes its record. A connection that is cut (its task aborted, or panicking) never returns
/// its [`Outcome`]; the guard reads this handle instead, so the record keeps the refusal, the
/// limit, the connect result and the credentials the connection had reached.
#[derive(Clone, Default)]
pub(crate) struct SharedOutcome(Arc<Shared>);

#[derive(Default)]
struct Shared {
    outcome: Mutex<Outcome>,
    /// What the answers' scrub and scan noted; they join the outcome whenever it is read.
    notes: OnceLock<(Arc<ScrubNotes>, Arc<AnswerReport>)>,
    /// The first limit that ended the connection or cut one of its streams.
    limit: OnceLock<Arc<OnceLock<LimitCode>>>,
}

impl SharedOutcome {
    /// Runs `change` on the outcome.
    pub(crate) fn with<R>(&self, change: impl FnOnce(&mut Outcome) -> R) -> R {
        change(
            &mut self
                .0
                .outcome
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }

    /// Makes the notes of the answers part of the outcome. Set once; later calls change nothing.
    pub(crate) fn attach_notes(&self, scrubbed: Arc<ScrubNotes>, unknown: Arc<AnswerReport>) {
        let _ = self.0.notes.set((scrubbed, unknown));
    }

    /// Makes the first limit that ended the connection part of the outcome. Set once.
    pub(crate) fn attach_limit(&self, limit: Arc<OnceLock<LimitCode>>) {
        let _ = self.0.limit.set(limit);
    }

    /// The outcome so far, with the attached notes and limit folded in.
    pub(crate) fn snapshot(&self) -> Outcome {
        self.with(|outcome| {
            self.fold(outcome);
            outcome.clone()
        })
    }

    /// The outcome, with the attached notes and limit folded in, leaving the default behind.
    pub(crate) fn take(&self) -> Outcome {
        self.with(|outcome| {
            self.fold(outcome);
            std::mem::take(outcome)
        })
    }

    fn fold(&self, outcome: &mut Outcome) {
        if let Some((scrubbed, unknown)) = self.0.notes.get() {
            outcome.record_scrubbed(scrubbed);
            outcome.record_unknown_tokens(unknown);
        }
        if let Some(code) = self.0.limit.get().and_then(|limit| limit.get()) {
            outcome.ended = Some(*code);
        }
    }
}
