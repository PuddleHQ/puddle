// SPDX-License-Identifier: AGPL-3.0-or-later
//! The SQLite-backed store: rules, pending requests, audit, sweeper work.
//!
//! Decisions read an in-memory rule index snapshot (rules, rule set entries and switches)
//! without touching SQLite unless nothing matches. Every change commits to SQLite first and then swaps in a new snapshot built inside
//! the same transaction (R-8). Lock order, where two are held: `conn`, then `workspaces`.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};
use std::time::Duration;

use puddle_types::{
    ConnectionOrigin, Decision, EgressRequest, Event, EventSink, NullSink, PendingId,
    PendingOutcome, PendingSummary, Policy, PolicyError, Program, RuleId, SuffixAllows,
    WorkspaceId,
};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};

use crate::audit::{
    AuditOutcome, AuditRecord, ConnectionWindow, PendingWire, WorkspaceOpKind, WorkspaceOpOutcome,
};
use crate::clock::Clock;
use crate::engine::{Hit, RuleIndex};
use crate::error::StoreError;
use crate::pattern::{Pattern, registrable_domain, suffix_offer_accepted};
use crate::pending::{
    Decided, InboxGroup, PatternChoice, PendingRow, PendingState, Resolution, ScopeChoice,
};
use crate::rule::{Actor, Effect, NewRule, Rule, Scope};
use crate::schema;
use crate::users::UserId;

mod admin;
mod audit;
mod audit_retention;
mod devices;
pub(crate) use devices::{insert_device, revoke_devices_in};
#[cfg(test)]
mod decision_tests;
mod environment;
#[cfg(test)]
mod failure_tests;
mod identities;
mod interception;
mod learned;
mod pending_requests;
mod ports;
mod request_rules;
mod rows;
mod rules;
mod scoped;
mod sets;
mod shell_init;
mod ssh_agent;
mod ssh_agent_asks;
#[cfg(test)]
mod test_fixtures;
pub(crate) mod users;
mod workspace_git;
mod workspaces;

use audit::{append, append_for, appended_since, audit_head};
use rows::{
    PENDING_COLUMNS, close_decided_rows, corrupt, decide_row, decide_row_by, insert_rule,
    load_pending, load_rules, pending_from_raw, raw_pending, stored_ts,
};

pub use audit_retention::{
    AuditPrune, AuditStats, DEFAULT_AUDIT_RETENTION_DAYS, MAX_AUDIT_RETENTION_DAYS,
};
pub use interception::{
    DEFAULT_LEARNED_CAP, DEFAULT_LEARNED_TTL_SECS, InterceptionSettings, LearnedLimits,
    WorkspaceInterception,
};
pub use learned::LearnedRow;
pub use pending_requests::{MAX_REQUEST_GROUPS, PendingRequestGroup, PendingRequests};
pub use ports::PinnedPort;
pub use request_rules::{MAX_REQUEST_RULES, NewRequestRule, RequestRule};
pub use scoped::UserStore;
pub use sets::{
    ENTRY_PAGE, EntryPage, RuleSetEntryInfo, RuleSetInfo, SystemHost, SystemPlan, parse_rule_set,
};
pub use ssh_agent::{HostKeyPin, MAX_SSH_AGENT_HOSTS, MAX_SSH_AGENT_KEYS, SshAgentHost};
pub use ssh_agent_asks::{
    MAX_OPEN_SSH_AGENT_ASKS, SshAgentAnswer, SshAgentAsk, SshAgentAskStart, SshAgentAskState,
};
pub use users::{AllUsers, WorkspaceOwners};

/// Tunable limits. The defaults are the spec's *(default)* values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    /// Most open pending rows per workspace (R-45). A request for a new host past it gets no
    /// row of its own and is answered like any waiting one; it is listed once room is made.
    pub max_open_rows: u64,
    /// The audit is only warned about when the database file (less its free pages) exceeds this
    /// many bytes: nothing is deleted for size, because a workspace could then flood out its own records. Records go by age
    /// ([`Store::audit_retention_days`]).
    pub audit_warn_bytes: u64,
    /// `connection` records per workspace per second (R-26).
    pub connection_records_per_second: u32,
    /// Most `connection` records written while a request waited (decision `pending`) kept per
    /// workspace; the sweeper merges the oldest ones past it into one summary record (R-26).
    pub max_waiting_connection_records: u64,
}

impl Default for Limits {
    fn default() -> Self {
        const GIB: u64 = 1024 * 1024 * 1024;
        Self {
            max_open_rows: 1000,
            audit_warn_bytes: 2 * GIB,
            connection_records_per_second: 200,
            max_waiting_connection_records: 5000,
        }
    }
}

/// A workspace operation to record ([`Store::record_workspace_op`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewWorkspaceOp {
    /// What was done.
    pub op: WorkspaceOpKind,
    /// The workspace it was done to; `None` for an identity change that belongs to none.
    pub workspace: Option<WorkspaceId>,
    /// Whose record it is when it names no workspace (`None`: the owner's). One that names a
    /// workspace is that workspace's user's.
    pub user: Option<UserId>,
    /// How it ended.
    pub outcome: WorkspaceOpOutcome,
    /// Who asked.
    pub actor: Actor,
    /// A short plain sentence (why it failed, or what it touched); never a secret.
    pub detail: Option<String>,
}

/// Which audit records to read. Every field left `None` matches everything; the set
/// ones all have to match.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuditFilter {
    /// Records of this user's workspaces and changes; every user's when `None`.
    pub user: Option<UserId>,
    /// Records about this workspace.
    pub workspace: Option<WorkspaceId>,
    /// Records of this `type` (one of [`AuditRecord::KINDS`]).
    pub kind: Option<&'static str>,
    /// Records with this outcome. Records that have none never match.
    pub outcome: Option<AuditOutcome>,
    /// `connection` records with this origin; other records have none and never match.
    pub origin: Option<ConnectionOrigin>,
    /// Records whose host (or a rule's pattern) contains this text, compared case-folded.
    pub host_contains: Option<String>,
    /// Records whose search text (host or a rule's pattern, method, path, reason; see
    /// [`AuditRecord::search_text`]) contains this text, compared case-folded (ASCII).
    pub q: Option<String>,
    /// `connection` records in this destination category (`company_network`, see
    /// `ConnectionRecord::category`); other records have none and never match.
    pub category: Option<&'static str>,
    /// Records at or after this epoch ms.
    pub from: Option<u64>,
    /// Records before this epoch ms.
    pub to: Option<u64>,
}

/// Where a page of audit records starts and which way it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditCursor {
    /// Oldest first, from the record after this id (for following the log's tail).
    After(i64),
    /// Newest first, from the record before this id, or from the newest (for paging back).
    Before(Option<i64>),
}

/// What one sweep did (R-19, R-22).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SweepReport {
    /// Expired rules deleted.
    pub rules_expired: u64,
    /// Audit records deleted for being older than the retention.
    pub audit_records_pruned: u64,
    /// Bytes the database file gave back to the disk.
    pub audit_file_shrunk_bytes: u64,
    /// Whether the audit's lines are over [`Limits::audit_warn_bytes`].
    pub audit_over_warn_size: bool,
    /// Records of waiting requests merged into summaries by the per-workspace cap.
    pub waiting_records_merged: u64,
    /// Revoked and expired devices deleted once they had been stopped for 30 days.
    pub devices_removed: u64,
}

/// What deleting a workspace removed (R-21).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorkspaceDeletion {
    /// Its rules, deleted.
    pub rules_deleted: u64,
    /// Its open pending rows, closed as expired.
    pub pending_expired: u64,
    /// The secrets it had of its own, by name and by the id of the value in the operating
    /// system's credential store (the values are not in the database, so the caller removes them
    /// there).
    pub secrets: Vec<(crate::EnvName, puddle_types::StoredId)>,
}

/// Per-workspace in-memory limits state (R-26). Lost on restart, which only resets the limits.
#[derive(Debug, Default)]
struct WorkspaceState {
    connections: ConnectionWindow,
    allowed: AllowedToday,
}

/// Milliseconds in a UTC day, the day [`AllowedToday`] counts in.
const DAY_MS: u64 = 86_400_000;

/// Connections a rule allowed in one UTC day, for the Inbox's quiet line. In memory like
/// [`ConnectionWindow`]: a restart starts it again at zero.
#[derive(Debug, Default)]
struct AllowedToday {
    /// Days since the epoch the count is for.
    day: u64,
    count: u64,
}

impl AllowedToday {
    fn bump(&mut self, now: u64) {
        let day = now / DAY_MS;
        if day != self.day {
            *self = Self { day, count: 0 };
        }
        self.count += 1;
    }

    fn on(&self, now: u64) -> u64 {
        if self.day == now / DAY_MS {
            self.count
        } else {
            0
        }
    }
}

#[cfg(test)]
impl Store {
    /// Makes every audit write of `kind` fail, as a full disk would, until
    /// [`Store::audit_writes_work_again`].
    pub(crate) fn fail_audit_writes(&self, kind: &str) {
        lock(&self.conn)
            .execute_batch(&format!(
                "CREATE TRIGGER audit_write_fails BEFORE INSERT ON audit WHEN NEW.type = '{kind}'
                 BEGIN SELECT RAISE(ABORT, 'disk full'); END"
            ))
            .unwrap();
    }

    pub(crate) fn audit_writes_work_again(&self) {
        lock(&self.conn)
            .execute_batch("DROP TRIGGER audit_write_fails")
            .unwrap();
    }

    /// Runs `sql` on the connection, to break something a test wants to see fail: a trigger that
    /// raises, or a table dropped.
    pub(crate) fn break_database(&self, sql: &str) {
        lock(&self.conn).execute_batch(sql).unwrap();
    }

    /// Makes every statement that calls the SQL function `name` fail to prepare.
    pub(crate) fn refuse_sql_function(&self, name: &'static str) {
        use rusqlite::hooks::{AuthAction, Authorization};
        lock(&self.conn)
            .authorizer(Some(
                move |context: rusqlite::hooks::AuthContext<'_>| match context.action {
                    AuthAction::Function { function_name } if function_name == name => {
                        Authorization::Deny
                    }
                    _ => Authorization::Allow,
                },
            ))
            .unwrap();
    }

    /// Makes every `PRAGMA name` statement fail to prepare.
    pub(crate) fn refuse_pragma(&self, name: &'static str) {
        use rusqlite::hooks::{AuthAction, Authorization};
        for conn in std::iter::once(&*self.conn).chain(self.checkpointer.as_ref()) {
            lock(conn)
                .authorizer(Some(
                    move |context: rusqlite::hooks::AuthContext<'_>| match context.action {
                        AuthAction::Pragma { pragma_name, .. } if pragma_name == name => {
                            Authorization::Deny
                        }
                        _ => Authorization::Allow,
                    },
                ))
                .unwrap();
        }
    }
}

#[cfg(feature = "testing")]
impl Store {
    /// Runs `sql` on the connection, for [`crate::testing::break_database`].
    pub(crate) fn run_sql_for_testing(&self, sql: &str) -> Result<(), rusqlite::Error> {
        lock(&self.conn).execute_batch(sql)
    }

    /// Holds the connection from another thread until the returned hold is dropped, as a backup
    /// or a long write does, for [`crate::testing::hold_connection`].
    pub(crate) fn hold_for_testing(self: &Arc<Self>) -> ConnectionHold {
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let conn = Arc::clone(&self.conn);
        std::thread::spawn(move || {
            let _held = lock(&conn);
            let _ = locked_tx.send(());
            let _ = released.recv();
        });
        let _ = locked_rx.recv();
        ConnectionHold { _release: release }
    }
}

/// The store's connection, held by another thread; released when this is dropped (the thread
/// wakes as the channel closes).
#[cfg(feature = "testing")]
pub struct ConnectionHold {
    _release: std::sync::mpsc::Sender<()>,
}

/// A finished second's excess of `connection` records that [`Store::flush_limits`] took out of
/// memory: the workspace (`None` for Puddle's own), its start and count.
struct Flushed(Option<WorkspaceId>, u64, u64);

/// Puddle's rules, pending requests and audit log, in one SQLite database.
pub struct Store {
    /// A second, read-only connection to the same file for the audit list and search, so a long
    /// scan never holds the writer's lock (WAL readers don't block the writer). `None` for an
    /// in-memory store, whose database exists only in `conn`.
    ///
    /// Declared before `conn` on purpose: fields drop in order, and SQLite deletes the write-ahead
    /// log only when the last connection closes and that connection can write. The reader that
    /// has read anything keeps the file open, so if the writer closed first the read-only reader
    /// would close last and leave `puddle.db-wal` behind.
    audit_reader: Option<Mutex<Connection>>,
    /// A read-only connection for the short lookups an API request makes before it can answer
    /// (whose a workspace is), so they never queue behind a write: on a disk that other programs
    /// keep busy, each commit of a connection record held `conn` for hundreds of milliseconds and
    /// a lookup waited for a row of them. Dropped before `conn`, as the audit reader is. `None`
    /// for an in-memory store.
    lookup_reader: Option<Mutex<Connection>>,
    /// A third connection that only checkpoints the write-ahead log, so the copy of the log into
    /// the file (which waits for the disk) never holds the writer's lock: a decision, an API
    /// request or an audit write waited out a 1.4 s checkpoint behind `conn` on a busy disk. It
    /// has no wait of its own: a checkpoint the log's users refuse is tried again at the next
    /// sweep. `None` for an in-memory store, which has no log.
    checkpointer: Option<Mutex<Connection>>,
    conn: Arc<Mutex<Connection>>,
    /// Whether [`Store::take_account_secrets`] has handed the sign-in secrets out.
    secrets_taken: AtomicBool,
    /// Whether [`Store::take_all_users`] has handed the reach across every user out.
    all_users_taken: AtomicBool,
    rules: RwLock<Arc<RuleIndex>>,
    workspaces: Mutex<HashMap<WorkspaceId, WorkspaceState>>,
    /// The connection limit of Puddle's own connections, which have no workspace.
    puddle_connections: Mutex<ConnectionWindow>,
    clock: Arc<dyn Clock>,
    limits: Limits,
    events: Arc<dyn EventSink>,
    /// When the sweeper last pruned the audit by age ([`audit_retention::NEVER`] before the
    /// first pass).
    last_audit_prune: AtomicU64,
    /// Set when a sweep's prune found that it would delete every record and waited; the next
    /// pass that still finds so deletes (RS-13).
    audit_wipe_deferred: AtomicBool,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store")
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

/// REPRO (scratch branch only): a store lock guard that logs a long wait and a long hold with
/// the call site and the thread.
pub(crate) struct Held<'a, T> {
    guard: MutexGuard<'a, T>,
    at: &'static std::panic::Location<'static>,
    since: std::time::Instant,
}

impl<T> std::ops::Deref for Held<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.guard
    }
}

impl<T> std::ops::DerefMut for Held<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.guard
    }
}

impl<T> Drop for Held<'_, T> {
    fn drop(&mut self) {
        let held = self.since.elapsed();
        if held > Duration::from_millis(100) {
            let thread = std::thread::current();
            tracing::warn!(held_ms = held.as_millis() as u64, at = %self.at, thread = thread.name().unwrap_or("?"), "REPRO store lock held long");
        }
    }
}

#[track_caller]
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> Held<'_, T> {
    // A panic while holding the lock can't leave SQLite half-written (the transaction rolls
    // back on drop), and the other guarded state is counters, so carry on.
    let at = std::panic::Location::caller();
    let from = std::time::Instant::now();
    let guard = mutex.lock().unwrap_or_else(PoisonError::into_inner);
    let waited = from.elapsed();
    if waited > Duration::from_millis(100) {
        let thread = std::thread::current();
        tracing::warn!(waited_ms = waited.as_millis() as u64, at = %at, thread = thread.name().unwrap_or("?"), "REPRO store lock waited long");
    }
    Held { guard, at, since: std::time::Instant::now() }
}

impl Store {
    /// The connection the audit list and search read through: the read-only one for a file store,
    /// the only one for an in-memory store.
    #[track_caller]
    pub(crate) fn audit_read(&self) -> Held<'_, Connection> {
        lock(self.audit_reader.as_ref().unwrap_or(&self.conn))
    }

    /// The connection request-path lookups read through: the read-only one for a file store,
    /// the only one for an in-memory store.
    #[track_caller]
    pub(crate) fn lookup_read(&self) -> Held<'_, Connection> {
        lock(self.lookup_reader.as_ref().unwrap_or(&self.conn))
    }
}

/// How the audit reader opens the file: it can never write.
const READ_ONLY: OpenFlags =
    OpenFlags::SQLITE_OPEN_READ_ONLY.union(OpenFlags::SQLITE_OPEN_NO_MUTEX);

/// Starts a transaction that holds the write lock from its first statement. Every write here begins
/// with a read (`audit_head`), and a plain `BEGIN` that reads first and writes later fails the moment
/// another connection to the file (the CLI, a second host start) holds the write lock: SQLite does not
/// call the busy handler for a read that must become a write, so the 5 s wait never starts.
pub(crate) fn write_tx(conn: &mut Connection) -> Result<Transaction<'_>, rusqlite::Error> {
    conn.transaction_with_behavior(TransactionBehavior::Immediate)
}

/// Epoch ms as SQLite stores it. Times past year 292 million saturate.
pub(crate) fn sql_ts(ms: u64) -> i64 {
    i64::try_from(ms).unwrap_or(i64::MAX)
}

fn plus(now: u64, duration: Duration) -> u64 {
    now.saturating_add(u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
}

impl Store {
    /// Opens (creating if needed) the database at `path` and migrates it.
    ///
    /// # Errors
    /// [`StoreError`] if the file can't be opened, is from a newer Puddle, or holds invalid rows;
    /// [`StoreError::DatabaseDamaged`] when SQLite finds the file corrupt or not a database (the
    /// file is left as it was).
    pub fn open(path: &Path, clock: Arc<dyn Clock>, limits: Limits) -> Result<Self, StoreError> {
        Self::open_file(path, clock, limits).map_err(|err| crate::damaged::classify(path, err))
    }

    fn open_file(path: &Path, clock: Arc<dyn Clock>, limits: Limits) -> Result<Self, StoreError> {
        schema::remove_stale_partial_copies(path);
        let conn = Connection::open(path)?;
        // A new file frees its pages in small steps (`Store::shrink_audit_file`); the mode cannot
        // be changed on a file that has tables without rebuilding it, so an older file is rebuilt
        // once, here, when it first has space to give back.
        let pages: i64 = conn.pragma_query_value(None, "page_count", |row| row.get(0))?;
        if pages == 0 {
            conn.pragma_update(None, "auto_vacuum", 2)?;
        }
        conn.pragma_update(None, "journal_mode", "wal")?;
        conn.pragma_update(None, "synchronous", "normal")?;
        conn.pragma_update(None, "journal_size_limit", audit_retention::WAL_LIMIT_BYTES)?;
        let mut store = Self::init(conn, clock, limits)?;
        // Before anything is served, so no decision waits on the rebuild.
        audit_retention::rebuild_older_file_on_open(&lock(&store.conn));
        // After `init`: the file is migrated and in WAL mode by now.
        let reader = Connection::open_with_flags(path, READ_ONLY)?;
        reader.busy_timeout(Duration::from_secs(5))?;
        store.audit_reader = Some(Mutex::new(reader));
        let lookups = Connection::open_with_flags(path, READ_ONLY)?;
        lookups.busy_timeout(Duration::from_secs(5))?;
        store.lookup_reader = Some(Mutex::new(lookups));
        let checkpointer = Connection::open(path)?;
        checkpointer.busy_timeout(Duration::ZERO)?;
        store.checkpointer = Some(Mutex::new(checkpointer));
        Ok(store)
    }

    /// An in-memory store, for tests.
    ///
    /// # Errors
    /// [`StoreError`] if SQLite can't create it.
    pub fn open_in_memory(clock: Arc<dyn Clock>, limits: Limits) -> Result<Self, StoreError> {
        Self::init(Connection::open_in_memory()?, clock, limits)
    }

    fn init(
        mut conn: Connection,
        clock: Arc<dyn Clock>,
        limits: Limits,
    ) -> Result<Self, StoreError> {
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "foreign_keys", true)?;
        schema::migrate(&mut conn)?;
        sets::note_built_in_changes(&mut conn, clock.now_ms())?;
        let rules = sets::load_index(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            audit_reader: None,
            lookup_reader: None,
            checkpointer: None,
            secrets_taken: AtomicBool::new(false),
            all_users_taken: AtomicBool::new(false),
            rules: RwLock::new(Arc::new(rules)),
            workspaces: Mutex::new(HashMap::new()),
            puddle_connections: Mutex::new(ConnectionWindow::default()),
            clock,
            limits,
            events: Arc::new(NullSink),
            last_audit_prune: AtomicU64::new(audit_retention::NEVER),
            audit_wipe_deferred: AtomicBool::new(false),
        })
    }

    /// Sends the events of every change (pending requests opened, updated and closed, rules
    /// changed, audit records appended) to `sink`, after the change has
    /// committed. Nothing is emitted by default. Events carry ids, not decisions: a client that
    /// misses one refetches.
    #[must_use]
    pub fn with_events(mut self, sink: Arc<dyn EventSink>) -> Self {
        self.events = sink;
        self
    }

    fn snapshot(&self) -> Arc<RuleIndex> {
        Arc::clone(&self.rules.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// Every rule of every user, including expired ones the sweeper hasn't removed yet, and the
    /// entries of the rule sets users made (scope [`Scope::Set`]). For the install's own jobs
    /// (backups, checks); what a user is shown comes from [`Store::rules`].
    #[must_use]
    pub fn rules_every_user(&self, _: &AllUsers) -> Vec<Rule> {
        self.snapshot().rules().to_vec()
    }

    /// Whose rule `id` is, or `None` when there is no such rule.
    #[must_use]
    pub fn rule_owner(&self, id: RuleId) -> Option<UserId> {
        self.snapshot()
            .rules()
            .iter()
            .find(|rule| rule.id == id)
            .map(|rule| rule.user)
    }

    /// The rules of `user`, as [`Store::rules_every_user`] lists them.
    #[must_use]
    pub fn rules(&self, user: UserId) -> Vec<Rule> {
        self.snapshot()
            .rules()
            .iter()
            .filter(|rule| rule.user == user)
            .cloned()
            .collect()
    }

    /// The most open rows kept per workspace (R-45).
    #[must_use]
    pub fn max_open_rows(&self) -> u64 {
        self.limits.max_open_rows
    }

    /// Decides one request (R-5 to R-12): the deciding rule, or a pending outcome.
    ///
    /// # Errors
    /// [`StoreError::UnknownWorkspace`] for a workspace that is nobody's, or [`StoreError`] if
    /// the pending row can't be written. The caller fails closed.
    pub fn decide(
        &self,
        request: &EgressRequest,
        suffix_allows: SuffixAllows,
    ) -> Result<Decision, StoreError> {
        let now = self.clock.now_ms();
        if let Some(decision) = self.match_rules(request, now, suffix_allows)? {
            return Ok(decision);
        }
        self.decide_locked(&mut lock(&self.conn), request, now, suffix_allows)
    }

    /// The part of [`Store::decide`] that runs with `conn` held.
    fn decide_locked(
        &self,
        conn: &mut Connection,
        request: &EgressRequest,
        now: u64,
        suffix_allows: SuffixAllows,
    ) -> Result<Decision, StoreError> {
        // Snapshots are only swapped under `conn`; look again so a rule committed while we
        // waited for the lock decides instead of a new pending row.
        if let Some(decision) = self.match_rules(request, now, suffix_allows)? {
            return Ok(decision);
        }
        let tx = write_tx(conn)?;
        let head = audit_head(&tx)?;
        let mut fx = Vec::new();
        let outcome = self.record_pending(&tx, request, now, suffix_allows, &mut fx)?;
        self.commit(tx, head, fx)?;
        Ok(Decision::Pending(outcome))
    }

    /// What the rules of the workspace's user say about `request`, or `None` when none decides.
    ///
    /// # Errors
    /// [`StoreError::UnknownWorkspace`] for a workspace that is nobody's: it has no rules, and a
    /// pending row for it would reach no one.
    fn match_rules(
        &self,
        request: &EgressRequest,
        now: u64,
        suffix_allows: SuffixAllows,
    ) -> Result<Option<Decision>, StoreError> {
        let index = self.snapshot();
        let user = index
            .owner_of(&request.workspace)
            .ok_or_else(|| StoreError::UnknownWorkspace(request.workspace.clone()))?;
        Ok(index
            .decide_as(user, &request.workspace, &request.host, now, suffix_allows)
            .map(Hit::decision))
    }

    /// Opens a row for `request`, or counts another try of its open row. A row asked for with
    /// [`SuffixAllows::Ignore`] needs an exact allow from then on (R-14), so the rule and set
    /// changes that close waiting rows never close it with a suffix allow.
    fn record_pending(
        &self,
        tx: &Transaction<'_>,
        request: &EgressRequest,
        now: u64,
        suffix_allows: SuffixAllows,
        fx: &mut Vec<Event>,
    ) -> Result<PendingOutcome, StoreError> {
        let (workspace, host) = (request.workspace.as_str(), request.host.to_string());
        let exact_only = suffix_allows == SuffixAllows::Ignore;
        let program = request.program.as_ref().map(Program::as_str);
        let existing: Option<i64> = tx
            .query_row(
                "SELECT id FROM pending
                 WHERE workspace_id = ?1 AND host = ?2 AND port = ?3 AND state = 'requested'",
                params![workspace, host, request.port],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(id) = existing {
            let (attempts, last_seen): (i64, i64) = tx.query_row(
                "UPDATE pending SET last_seen = max(last_seen, ?1), attempts = attempts + 1,
                                    exact_only = max(exact_only, ?3),
                                    program = coalesce(program, ?4)
                 WHERE id = ?2 RETURNING attempts, last_seen",
                params![sql_ts(now), id, exact_only, program],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            fx.push(Event::PendingUpdated {
                workspace: request.workspace.clone(),
                id,
                attempts: stored_ts("pending", id, attempts)?,
                last_seen: stored_ts("pending", id, last_seen)?,
            });
            return Ok(PendingOutcome::Repeat(PendingId::from_stored(id)));
        }
        let open: i64 = tx.query_row(
            "SELECT count(*) FROM pending WHERE workspace_id = ?1 AND state = 'requested'",
            [workspace],
            |row| row.get(0),
        )?;
        if u64::try_from(open).unwrap_or(u64::MAX) >= self.limits.max_open_rows {
            tracing::debug!(
                workspace = workspace,
                open,
                "open requests at the cap; this host gets no row until room is made"
            );
            return Ok(PendingOutcome::Unlisted);
        }
        tx.execute(
            "INSERT INTO pending (workspace_id, host, port, first_seen, last_seen, exact_only, program)
             VALUES (?1, ?2, ?3, ?4, ?4, ?5, ?6)",
            params![
                workspace,
                host,
                request.port,
                sql_ts(now),
                exact_only,
                program
            ],
        )?;
        let id = PendingId::from_stored(tx.last_insert_rowid());
        let row = load_pending(tx, id)?;
        append(
            tx,
            &AuditRecord::PendingCreated {
                ts: now,
                pending: PendingWire::from(&row),
            },
        )?;
        fx.push(Event::PendingOpened {
            request: PendingSummary {
                id: id.get(),
                workspace: row.workspace.clone(),
                host: row.host.to_string(),
                registrable_domain: registrable_domain(&row.host),
                port: row.port,
                first_seen: row.first_seen,
                last_seen: row.last_seen,
                attempts: row.attempts,
                suffix_offer_accepted: suffix_offer_accepted(&row.host),
            },
        });
        Ok(PendingOutcome::New(id))
    }

    /// Commits `tx`, then emits `fx` and, if the transaction appended audit records (the audit's
    /// newest id passed `head`), one [`Event::AuditAppended`] for each user the records belong
    /// to. Called with `conn` held, so events leave in commit order.
    fn commit(&self, tx: Transaction<'_>, head: i64, fx: Vec<Event>) -> Result<(), StoreError> {
        let appended = appended_since(&tx, head)?;
        tx.commit()?;
        self.emit_all(fx, &appended);
        Ok(())
    }

    fn emit_all(&self, fx: Vec<Event>, appended: &[(UserId, i64)]) {
        for event in fx {
            self.events.emit(event);
        }
        for (user, id) in appended {
            self.events.emit(Event::AuditAppended {
                id: *id,
                user: user.get(),
            });
        }
    }

    /// Runs `change` in one transaction, then swaps in the rule set as committed (R-8). The
    /// closure pushes the events its change deserves; they are emitted after the commit.
    fn change<T>(
        &self,
        change: impl FnOnce(&Transaction<'_>, u64, &mut Vec<Event>) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let mut conn = lock(&self.conn);
        let now = self.clock.now_ms();
        let tx = write_tx(&mut conn)?;
        let head = audit_head(&tx)?;
        let mut fx = Vec::new();
        let out = change(&tx, now, &mut fx)?;
        let set = sets::load_index(&tx)?;
        let appended = appended_since(&tx, head)?;
        tx.commit()?;
        *self.rules.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(set);
        self.emit_all(fx, &appended);
        Ok(out)
    }

    /// Approves or denies an open pending row (R-15 to R-17), in one transaction.
    ///
    /// # Errors
    /// [`StoreError::UnknownPending`] or [`StoreError::PendingNotOpen`] for a stale id (nothing
    /// changes), [`StoreError::Pattern`] for a suffix that doesn't cover the host or is a public
    /// suffix, [`StoreError::ExpiryNotInFuture`] for a zero duration,
    /// [`StoreError::ExactAllowOnly`] for a suffix or rule set allow of an `exact_only` row,
    /// [`StoreError::SystemActor`], or a database error.
    pub(super) fn resolve_pending_by(
        &self,
        user: UserId,
        id: PendingId,
        resolution: &Resolution,
        actor: Actor,
    ) -> Result<Decided, StoreError> {
        if actor == Actor::System {
            return Err(StoreError::SystemActor);
        }
        if resolution.expires_in.is_some_and(|d| d.is_zero()) {
            return Err(StoreError::ExpiryNotInFuture);
        }
        let decided = self.change(|tx, now, fx| {
            let row = load_pending(tx, id)?;
            // The rule is the user's whose workspace asked, global or not.
            let owner = users::owner_in(tx, &row.workspace)?;
            if owner != user {
                return Err(StoreError::UnknownPending(id));
            }
            if row.state != PendingState::Requested {
                return Err(StoreError::PendingNotOpen {
                    id,
                    state: row.state,
                });
            }
            if row.exact_only
                && resolution.effect == Effect::Allow
                && (matches!(resolution.pattern, PatternChoice::Suffix(_))
                    || matches!(resolution.scope, ScopeChoice::Set(_)))
            {
                return Err(StoreError::ExactAllowOnly(id));
            }
            let pattern = match &resolution.pattern {
                PatternChoice::Exact => Pattern::Exact(row.host.clone()),
                PatternChoice::Suffix(suffix) => Pattern::suffix_covering(&row.host, suffix)?,
            };
            let scope = match resolution.scope {
                ScopeChoice::Workspace => Scope::Workspace(row.workspace.clone()),
                ScopeChoice::Global => Scope::Global,
                ScopeChoice::Set(set) => {
                    sets::require_on(tx, set, &row.workspace)?;
                    Scope::Set(set)
                }
            };
            let new = NewRule {
                scope,
                pattern,
                effect: resolution.effect,
                expires_at: resolution.expires_in.map(|d| plus(now, d)),
                created_by: actor,
            };
            let rule = insert_rule(tx, user, &new, now, Some(id), None)?;
            decide_row(tx, &row, &rule, actor, now, fx)?;
            let also_closed = close_decided_rows(tx, &rule, Some(id), actor, now, fx)?;
            fx.push(Event::RulesChanged {});
            Ok(Decided {
                row: load_pending(tx, id)?,
                rule,
                also_closed,
            })
        })?;
        // Bound first: a call inside the macro is expanded twice (the log fallback copy never runs under a subscriber).
        let effect = decided.rule.effect.as_str();
        tracing::info!(
            pending = %id,
            workspace = %decided.row.workspace,
            host = %decided.row.host,
            rule = %decided.rule.id,
            effect,
            "pending request decided"
        );
        Ok(decided)
    }

    /// One pending row of any user, for a test.
    ///
    /// # Errors
    /// [`StoreError::UnknownPending`] or a database error.
    #[cfg(any(test, feature = "testing"))]
    pub fn pending(&self, id: PendingId) -> Result<PendingRow, StoreError> {
        load_pending(&lock(&self.conn), id)
    }

    /// Whose workspace asked the pending row `id`, or `None` when there is no such row or its
    /// workspace is nobody's.
    ///
    /// # Errors
    /// A database error.
    pub fn pending_owner(&self, id: PendingId) -> Result<Option<UserId>, StoreError> {
        let user: Option<i64> = lock(&self.conn)
            .query_row(
                "SELECT o.user_id FROM pending p
                   JOIN workspace_owners o ON o.workspace_id = p.workspace_id
                  WHERE p.id = ?1",
                [id.get()],
                |r| r.get(0),
            )
            .optional()?;
        Ok(user.map(UserId::from_stored))
    }

    /// Open (`requested`) rows of every user's workspaces, of one workspace or all, most recent
    /// first. For the install's own jobs; what a user is shown comes from [`Store::open_pending`].
    ///
    /// # Errors
    /// A database error, or [`StoreError::Corrupt`].
    pub fn open_pending_every_user(
        &self,
        _: &AllUsers,
        workspace: Option<&WorkspaceId>,
    ) -> Result<Vec<PendingRow>, StoreError> {
        self.open_pending_where(None, workspace)
    }

    /// Open (`requested`) rows of `user`'s workspaces, of one of them or all, most recent first.
    /// A workspace with no recorded user is nobody's, so its rows are in no user's list.
    ///
    /// # Errors
    /// A database error, or [`StoreError::Corrupt`].
    pub fn open_pending(
        &self,
        user: UserId,
        workspace: Option<&WorkspaceId>,
    ) -> Result<Vec<PendingRow>, StoreError> {
        self.open_pending_where(Some(user), workspace)
    }

    fn open_pending_where(
        &self,
        user: Option<UserId>,
        workspace: Option<&WorkspaceId>,
    ) -> Result<Vec<PendingRow>, StoreError> {
        let conn = lock(&self.conn);
        let mut stmt = conn.prepare(&open_pending_sql())?;
        let args = params![workspace.map(WorkspaceId::as_str), user.map(UserId::get)];
        let rows = stmt.query_map(args, raw_pending)?;
        rows.map(|raw| pending_from_raw(&raw?)).collect()
    }

    /// How many SQLite virtual-machine steps [`Store::open_pending_every_user`] takes, rows
    /// included. A step count does not move with the machine's load, so a test can put a bar on
    /// the work the read does (a per-row rescan multiplies it) instead of on a clock.
    ///
    /// # Errors
    /// A database error.
    pub fn open_pending_steps(
        &self,
        _: &AllUsers,
        workspace: Option<&WorkspaceId>,
    ) -> Result<i32, StoreError> {
        let conn = lock(&self.conn);
        let mut stmt = conn.prepare(&open_pending_sql())?;
        let args = params![workspace.map(WorkspaceId::as_str), None::<i64>];
        let mut rows = stmt.query(args)?;
        while rows.next()?.is_some() {}
        drop(rows);
        Ok(stmt.get_status(rusqlite::StatementStatus::VmStep))
    }

    /// [`Store::inbox`] over every user's workspaces, for the install's own jobs.
    ///
    /// # Errors
    /// As [`Store::open_pending`].
    pub fn inbox_every_user(&self, _: &AllUsers) -> Result<Vec<InboxGroup>, StoreError> {
        Ok(group_by_domain(self.open_pending_where(None, None)?))
    }

    /// The open rows of `user`'s workspaces grouped by registrable domain for the inbox (R-18),
    /// most recent group first. Grouping is for display only and decides nothing.
    ///
    /// # Errors
    /// As [`Store::open_pending`].
    pub fn inbox(&self, user: UserId) -> Result<Vec<InboxGroup>, StoreError> {
        Ok(group_by_domain(self.open_pending(user, None)?))
    }
}

/// The open-rows read: `?1` a workspace or null, `?2` a user or null.
fn open_pending_sql() -> String {
    format!(
        "SELECT {PENDING_COLUMNS} FROM pending
         WHERE state = 'requested' AND (?1 IS NULL OR workspace_id = ?1)
           AND (?2 IS NULL OR workspace_id IN
                (SELECT workspace_id FROM workspace_owners WHERE user_id = ?2))
         ORDER BY last_seen DESC, id DESC"
    )
}

/// Open rows, most recent first, grouped by registrable domain in that order.
fn group_by_domain(rows: Vec<PendingRow>) -> Vec<InboxGroup> {
    // Per domain, the rows in order; `order` keeps the domains by their first row.
    let mut by_domain: HashMap<String, Vec<PendingRow>> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    for row in rows {
        let domain = registrable_domain(&row.host);
        match by_domain.entry(domain) {
            Entry::Occupied(mut group) => group.get_mut().push(row),
            Entry::Vacant(slot) => {
                order.push(slot.key().clone());
                slot.insert(vec![row]);
            }
        }
    }
    order
        .into_iter()
        .filter_map(|domain| {
            by_domain.remove(&domain).map(|rows| InboxGroup {
                registrable_domain: domain,
                rows,
            })
        })
        .collect()
}

impl Policy for Store {
    fn decide(
        &self,
        request: &EgressRequest,
        suffix_allows: SuffixAllows,
    ) -> Result<Decision, PolicyError> {
        Self::decide(self, request, suffix_allows).map_err(|err| PolicyError {
            reason: err.to_string(),
        })
    }

    fn lookup(
        &self,
        request: &EgressRequest,
        suffix_allows: SuffixAllows,
    ) -> Result<Option<Decision>, PolicyError> {
        self.match_rules(request, self.clock.now_ms(), suffix_allows)
            .map_err(|err| PolicyError {
                reason: err.to_string(),
            })
    }

    fn workspace_name(&self, workspace: &WorkspaceId) -> Option<String> {
        self.current_workspace_name(workspace)
    }
}

#[cfg(test)]
mod tests;
