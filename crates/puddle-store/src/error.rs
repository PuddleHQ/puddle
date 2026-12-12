// SPDX-License-Identifier: AGPL-3.0-or-later
//! The store's error type.

use puddle_types::{PendingId, RuleId, WorkspaceId};

use crate::identity::{Collision, IdentityId};

use crate::audit::AuditError;
use crate::pattern::PatternError;
use crate::pending::PendingState;
use crate::users::UserId;

/// What went wrong in the store. Messages name ids and states, never secret values.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// SQLite failed.
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),
    /// SQLite found the database file corrupt or not a database at all; the file is left as it
    /// was, and the message names the newest backup and the way back.
    #[error("{}", crate::damaged::describe(path, backup.as_deref(), detail))]
    DatabaseDamaged {
        /// The damaged file.
        path: std::path::PathBuf,
        /// The newest copy of it Puddle made, if any is left.
        backup: Option<std::path::PathBuf>,
        /// What SQLite said.
        detail: String,
    },
    /// The database was written by a newer Puddle; it is never downgraded.
    #[error("database schema version {found} is newer than this Puddle supports ({supported})")]
    SchemaTooNew {
        /// The database's version.
        found: u32,
        /// The newest version this build knows.
        supported: u32,
    },
    /// A migration step left a row pointing at a parent that is gone, so it was rolled back.
    #[error("migration to schema version {version} left {table} rows without their {parent} row")]
    MigrationBrokeForeignKeys {
        /// The version the step was taking the database to.
        version: u32,
        /// The child table with the orphan.
        table: String,
        /// The parent table the orphan points at.
        parent: String,
    },
    /// The copy made before migrating could not be written or pruned.
    #[error("could not back up the database before migrating: {0}")]
    Backup(String),
    /// A file path SQLite takes as text is not valid UTF-8, so SQLite would open another file.
    #[error("the path {} is not valid UTF-8", .0.display())]
    PathNotUtf8(std::path::PathBuf),
    /// A stored row doesn't parse (edited by hand, or a bug).
    #[error("stored {table} row {id} is invalid: {reason}")]
    Corrupt {
        /// The table, such as `rules` or `pending`.
        table: &'static str,
        /// The row id.
        id: i64,
        /// What doesn't parse.
        reason: String,
    },
    /// No pending row has this id (R-17).
    #[error("no pending request {0}")]
    UnknownPending(PendingId),
    /// The pending row was already decided or expired (R-17).
    #[error("pending request {id} is already {}", state.as_str())]
    PendingNotOpen {
        /// The row.
        id: PendingId,
        /// Its current state.
        state: PendingState,
    },
    /// An allow for a row that only an exact allow decides came as a suffix or into a rule set
    /// (R-16).
    #[error(
        "pending request {0} needs an exact allow: a suffix or rule set allow would not admit it"
    )]
    ExactAllowOnly(PendingId),
    /// No rule has this id.
    #[error("no rule {0}")]
    UnknownRule(RuleId),
    /// A rule an absorb named is not one the covering rule makes redundant (any more) (R-72).
    #[error("rule {0} is not a rule this rule makes redundant; check its covered rules again")]
    NotRedundant(RuleId),
    /// An absorb named more rules than one audit record holds (R-72).
    #[error("remove at most {max} covered rules at once, not {0}", max = crate::covers::MAX_ABSORBED)]
    TooManyAbsorbed(usize),
    /// The pattern was refused.
    #[error(transparent)]
    Pattern(#[from] PatternError),
    /// A precedence outside 1 to 9 (R-59).
    #[error("precedence must be a whole number from 1 to 9, not {0}")]
    PrecedenceOutOfRange(i64),
    /// An expiry that is not in the future.
    #[error("expiry must be in the future")]
    ExpiryNotInFuture,
    /// Rules are made by a user (`cli`, `ui`, `api`), never by `system`.
    #[error("rules can only be created or changed by cli, ui or api")]
    SystemActor,
    /// No rule set has this id (`builtin:<slug>`, `user:<id>`).
    #[error("no rule set {0}")]
    UnknownRuleSet(String),
    /// System managed has no switch: it follows the user's setup (R-40).
    #[error(
        "System managed can't be switched; it follows your setup (add a deny rule to block one of its hosts)"
    )]
    NotSwitchable,
    /// A built-in set is hidden while the feature that needs it is off, so it can't be switched.
    #[error("rule set {0} is hidden while the feature it belongs to is off")]
    RuleSetHidden(String),
    /// A rule set's name is empty, too long, or already used by another set.
    #[error("rule set name: {0}")]
    RuleSetName(String),
    /// Approving into a set that is off for the request's workspace would not allow it (R-38).
    #[error("rule set {set} is off for {workspace}; switch it on there first")]
    RuleSetOff {
        /// The set.
        set: String,
        /// The workspace.
        workspace: String,
    },
    /// No identity has this id.
    #[error("no identity {0}")]
    UnknownIdentity(IdentityId),
    /// No repository row has this id on this workspace.
    #[error("no repository row {0}")]
    UnknownRepo(i64),
    /// An identity, credential, author or repository was refused; the text says why.
    #[error("{0}")]
    IdentityInvalid(String),
    /// Another identity has this label.
    #[error("another identity is already called {0}")]
    IdentityLabelTaken(String),
    /// Two identities on one workspace cover the same owner or both cover the rest of a host.
    #[error("{0}")]
    IdentityCollision(Collision),
    /// The identity is already on the workspace.
    #[error("{label} is already on this workspace")]
    IdentityAttached {
        /// Its label.
        label: String,
    },
    /// The repository is already in the workspace's table.
    #[error("{0} is already in the repository table")]
    RepoListed(String),
    /// An environment variable, secret or host was refused; the text says why.
    #[error("{0}")]
    EnvInvalid(String),
    /// No such variable in this scope.
    #[error("no variable {name} in {scope}")]
    UnknownEnv {
        /// The scope, in words.
        scope: String,
        /// The variable.
        name: String,
    },
    /// A shell init was refused; the text says why.
    #[error("{0}")]
    ShellInitInvalid(String),
    /// A rule on method and path was refused; the text says why.
    #[error("{0}")]
    RequestRuleInvalid(String),
    /// A workspace has the SSH agent on for as many hosts as it may.
    #[error("at most {0} hosts may use the SSH agent in one workspace")]
    TooManySshAgentHosts(usize),
    /// The keys given for an SSH agent host were refused; the text says why.
    #[error("{0}")]
    SshAgentKeys(String),
    /// A workspace has as many SSH agent questions open as it may.
    #[error("at most {0} SSH agent questions may wait in one workspace")]
    TooManySshAgentAsks(usize),
    /// No SSH agent question has this id in this workspace.
    #[error("no SSH agent question {0}")]
    UnknownSshAgentAsk(i64),
    /// The SSH agent question was already answered.
    #[error("the SSH agent question {id} is already {state}")]
    SshAgentAskNotOpen {
        /// The question.
        id: i64,
        /// Where it is.
        state: &'static str,
    },
    /// No rule on method and path has this id.
    #[error("no rule on method and path {0}")]
    UnknownRequestRule(i64),
    /// An audit record couldn't be written.
    #[error(transparent)]
    Audit(#[from] AuditError),
    /// No user has this id.
    #[error("no user {0}")]
    UnknownUser(UserId),
    /// The owner is never deleted.
    #[error("the owner can't be deleted")]
    OwnerKept,
    /// The days to keep the audit are not 1 to 3650.
    #[error("the audit is kept for 1 to 3650 days ({0} given)")]
    AuditRetention(u32),
    /// A user name was refused; the text says why.
    #[error("{0}")]
    NameRefused(String),
    /// No workspace of this user has this id (another user's reads the same).
    #[error("no workspace {0}")]
    UnknownWorkspace(WorkspaceId),
    /// The workspace already belongs to another user; a workspace's user never changes.
    #[error("workspace {0} already belongs to another user")]
    WorkspaceOwned(WorkspaceId),
    /// An invite's digest was refused (too short to be a hash).
    #[error("an invite digest must be at least 16 bytes")]
    InviteInvalid,
    /// A refresh token's digest was refused (too short to be a hash).
    #[error("a refresh token digest must be at least 16 bytes")]
    SessionDigestInvalid,
    /// A device name was refused; the text says why.
    #[error("{0}")]
    DeviceName(String),
    /// The owner account is already made: the first visitor's chance is gone.
    #[error("the owner account is already set up")]
    SetupDone,
    /// Turning a sign-in method off would leave none, or the method does not exist yet.
    #[error("{0}")]
    SignInMethod(String),
}
