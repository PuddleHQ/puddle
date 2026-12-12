// SPDX-License-Identifier: AGPL-3.0-or-later
//! Storage and rules engine: SQLite schema and migrations, rules with expiry, pending requests,
//! the audit log and the sweeper. The behaviour is specified rule by rule in
//! `docs/spec/rules.md`; the tests named `rNN_*` pin each rule.
//!
//! The proxy asks for decisions through [`puddle_types::Policy`], which [`Store`] implements.
#![forbid(unsafe_code)]

mod account_secrets;
mod admin;
mod audit;
mod backup;
mod catalogue;
mod clock;
mod covers;
mod damaged;
mod engine;
mod environment;
mod error;
mod identity;
mod pattern;
mod pending;
mod recorder;
mod restore;
mod rule;
mod schema;
mod shell_init;
mod ssh_address;
mod store;
mod sweeper;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod users;
mod workspace_git;

pub use account_secrets::{AccountSecrets, CheckedPassword, MIN_INVITE_DIGEST_BYTES};
pub use admin::{AdminAction, AdminAuditEntry, MAX_ADMIN_AUDIT_LINES, UserFacts};
pub use audit::{
    AbsorbedRuleWire, ActorWire, AuditError, AuditOutcome, AuditRecord, ConnectionRecord,
    MAX_FIELD_BYTES, MAX_LINE_BYTES, PendingExpiryReason, PendingWire, RequestRuleWire,
    RequestRuleWireScope, RuleDeleteReason, RuleSetWire, RuleSwitchKind, RuleWire,
    RuleWirePatternKind, RuleWireScope, WorkspaceOpKind, WorkspaceOpOutcome,
};
pub use backup::{BackupInfo, backup_database};
pub use catalogue::{
    BUILT_IN_SETS, BuiltInSet, CatalogueEntry, MISE_TOOLS_SLUG, SystemReason, built_in,
    host_purpose,
};
pub use clock::{Clock, ManualClock, SystemClock};
pub use covers::{Cover, Covered, MAX_ABSORBED};
pub use environment::{
    EnvChange, EnvDraft, EnvEntry, EnvName, EnvRow, EnvScope, EnvSecret, EnvValue,
    MAX_ENTRIES_PER_SCOPE, MAX_NAME_LEN, MAX_PLAIN_VALUE_BYTES, MAX_SCOPE_BYTES, MAX_SECRET_HOSTS,
    MAX_SECRET_VALUE_CHARS, MintError, PUDDLE_OWNED_NAMES, SecretHost, SecretPlace, StartValue,
    StartVar, check_secret_value,
};
pub use error::StoreError;
pub use identity::{
    Author, Collision, CollisionWhat, Coverage, CredentialBinding, CredentialChoice, Identity,
    IdentityDraft, IdentityId, MAX_CREDENTIALS, Owner, Signing, check_attachable, collision,
    resolve,
};
pub use pattern::{
    Pattern, PatternError, SuffixPattern, registrable_domain, suffix_offer_accepted,
};
pub use pending::{
    Decided, InboxGroup, PatternChoice, PendingRow, PendingState, Resolution, ScopeChoice,
};
pub use recorder::{ConnectionRecorder, RECORD_PROBLEM};
pub use restore::{
    DatabasePreview, DatabaseRefusal, IdentityToken, PartCounts, RestoreMode, RestoredDatabase,
    SecretEnv, StagedDatabase, check_staged_database, migrate_database, preview_merge,
    restore_database,
};
pub use rule::{Actor, Effect, NewRule, Precedence, Rule, RuleEdit, Scope};
pub use schema::SCHEMA_VERSION;
pub use shell_init::{MAX_SHELL_INIT_BYTES, ShellInit, ShellInitText};
pub use ssh_address::{SshAddressError, looks_like_ssh, ssh_address_as_https};
pub use store::{
    AllUsers, AuditCursor, AuditFilter, AuditPrune, AuditStats, DEFAULT_AUDIT_RETENTION_DAYS,
    DEFAULT_LEARNED_CAP, DEFAULT_LEARNED_TTL_SECS, ENTRY_PAGE, EntryPage, HostKeyPin,
    InterceptionSettings, LearnedLimits, LearnedRow, Limits, MAX_AUDIT_RETENTION_DAYS,
    MAX_OPEN_SSH_AGENT_ASKS, MAX_REQUEST_GROUPS, MAX_REQUEST_RULES, MAX_SSH_AGENT_HOSTS,
    MAX_SSH_AGENT_KEYS, NewRequestRule, NewWorkspaceOp, PendingRequestGroup, PendingRequests,
    PinnedPort, RequestRule, RuleSetEntryInfo, RuleSetInfo, SshAgentAnswer, SshAgentAsk,
    SshAgentAskStart, SshAgentAskState, SshAgentHost, Store, SweepReport, SystemHost, SystemPlan,
    UserStore, WorkspaceDeletion, WorkspaceInterception, WorkspaceOwners, parse_rule_set,
};
pub use sweeper::{AUDIT_SIZE_PROBLEM, DEFAULT_SWEEP_PERIOD, SWEEP_PROBLEM, Sweeper};
pub use users::{
    Device, DeviceId, DeviceSession, MAX_DEVICE_NAME_CHARS, MAX_USER_NAME_CHARS, Role,
    SignInMethod, User, UserId, UserName, device_name,
};
pub use workspace_git::{
    GitDefaults, GitStart, PushBlock, RepoEntry, RepoGitRequest, RepoRef, RepoToggles, StartBasis,
    SwitchChange, SwitchSource, WorkspaceGit, is_bare_user,
};
