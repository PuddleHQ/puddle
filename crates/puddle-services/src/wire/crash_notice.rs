// SPDX-License-Identifier: AGPL-3.0-or-later
//! The notice the main window shows after Puddle crashed or did not start.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// What went wrong on the launch the notice is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CrashNoticeKind {
    /// Puddle crashed and left a crash file.
    Crash,
    /// Puddle did not start and left a start-up error file.
    StartupError,
}

/// The newest crash or failed start the user has not been told about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CrashNotice {
    /// Whether Puddle crashed or did not start.
    pub kind: CrashNoticeKind,
    /// When it happened, in milliseconds since 1970. `dismiss` takes this value back.
    pub at_ms: u64,
    /// For a failed start, the first line of the reason, with secrets cut out.
    #[schema(required = true)]
    pub detail: Option<String>,
}

/// The answer of `GET /api/crash-notice`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CrashNoticeState {
    /// The notice to show, `null` when there is none (or the user dismissed it).
    #[schema(required = true)]
    pub notice: Option<CrashNotice>,
}

/// What a dismiss says it has seen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DismissCrashNotice {
    /// The `at_ms` of the notice the user dismissed: a crash that came after it stays announced.
    pub at_ms: u64,
}
