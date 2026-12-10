//! Counts of the work the store does on its own databases, `registry.sqlite`
//! and each account's `control.sqlite`: connections opened and closed,
//! transactions and the rows they changed, and statements run (#960). They are
//! kept in memory for each [`Store`] and its read snapshots, labelled with the
//! database and the store call that caused them, so tests can check how much
//! work an operation does and name the code when it does more. Nothing is
//! written to disk.
//!
//! Statements are counted with SQLite's profile trace
//! (`sqlite3_trace_v2` with `SQLITE_TRACE_PROFILE`), which SQLite calls each
//! time a statement on a counted connection finishes. It sees every statement,
//! whichever rusqlite call ran it (`execute_batch`, `pragma_update`, `BEGIN`
//! and `COMMIT` included), and changes nothing about what runs.
//!
//! A transaction is followed from the statement that begins it to the one
//! that ends it. SQLite's commit and rollback hooks say whether it took the
//! write lock and how it ended: SQLite calls the commit hook only when a
//! transaction that took the write lock commits, and the rollback hook when
//! one is rolled back in full. So a write statement that fails counts as a
//! rollback, and a `BEGIN IMMEDIATE` that could not take the lock, or DDL
//! that turns out to change nothing (`CREATE TABLE IF NOT EXISTS` on a table
//! that exists), counts as no transaction at all. `VACUUM` commits without
//! the commit hook; it counts as an autocommit write when it wrote pages,
//! which it does only when it succeeds.
//!
//! A statement reset or finalized before it ran to the end, such as a write
//! that returns a row read with `query_row`, or `PRAGMA journal_mode=WAL`
//! run by `execute_batch`, finishes and commits only after SQLite reports
//! it. Its transaction is counted when the next statement starts or the
//! connection closes, under the statement's own label.
//!
//! The counts do not see:
//!
//! - connections the store did not open through [`Counted::attach`], such as
//!   the official profile's databases in `wechat-profile`;
//! - statements SQLite runs for itself: loading a schema, the steps of a
//!   trigger and the inside of `VACUUM`;
//! - a statement that is prepared but never stepped.
//!
//! They are inexact in these cases:
//!
//! - `ROLLBACK TO` a savepoint nested inside a transaction undoes some of its
//!   rows, which still count as changed if the transaction commits. Rolling
//!   back to the savepoint that began the transaction, as rusqlite does when
//!   a `Savepoint` is dropped, is recognised: the transaction counts as
//!   rolled back unless a row changes after that. SQLite writes the restored
//!   pages again when the savepoint is released, so pages can't tell, and
//!   DDL alone after such a rollback is not seen.
//! - A statement that SQLite reprepares and reruns after another connection
//!   changed the schema counts twice, and its first run counts as a rollback
//!   if it had taken the write lock.
//! - Two statements whose runs overlap on one connection, such as an update
//!   made while a query is still being read, can be charged with each
//!   other's changes.
//! - Setting rusqlite's own commit or rollback hook on a counted connection
//!   after `Counted::attach` replaces these hooks and stops its transaction
//!   counts. A hook set before `attach` makes `attach` remove its own hooks,
//!   since rusqlite frees whatever is in its hook slot as its own closure at
//!   close; that connection's transactions then go uncounted, and debug
//!   builds panic.
use crate::{event_counts::EventCounts, Store};
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    fmt,
    marker::PhantomData,
    panic::Location,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

/// Upper bound on distinct `(label, sql)` entries kept in memory per store so
/// long-running daemons never accumulate unbounded SQL strings.
pub(crate) const MAX_EXECUTED_SQL: usize = 4_096;

/// One distinct SQL statement executed on a counted database under a caller label.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ExecutedSql {
    pub label: Label,
    pub sql: String,
}

/// The source location of the store call that caused an event.
type Caller = &'static Location<'static>;

/// One of the store's own databases.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Database {
    /// `registry.sqlite`: accounts, their settings and access tokens.
    Registry,
    /// An account's `agent/control.sqlite` sidecar.
    Control,
}

impl fmt::Display for Database {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Registry => "registry.sqlite",
            Self::Control => "control.sqlite",
        })
    }
}

/// Where an event happened: the database and the store call that caused it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Label {
    pub database: Database,
    /// The outermost store call running on the thread at the time, such as
    /// the line in a `Store` method that called `Store::control`; `None`
    /// outside any store call.
    pub caller: Option<&'static Location<'static>>,
}

impl fmt::Display for Label {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.caller {
            Some(caller) => write!(f, "{} from {caller}", self.database),
            None => write!(f, "{} outside a store call", self.database),
        }
    }
}

/// Whether and when a transaction took SQLite's write lock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TransactionKind {
    /// `BEGIN`, `BEGIN DEFERRED` or an outermost `SAVEPOINT` that only read.
    DeferredRead,
    /// `BEGIN`, `BEGIN DEFERRED` or an outermost `SAVEPOINT` whose first
    /// write statement took the write lock.
    DeferredWrite,
    /// `BEGIN IMMEDIATE` or `BEGIN EXCLUSIVE`, which takes the write lock at
    /// once.
    Immediate,
    /// A write statement outside an explicit transaction, which SQLite runs
    /// and commits as a transaction of its own.
    Autocommit,
}

impl TransactionKind {
    /// Whether the transaction took the write lock.
    pub fn writes(self) -> bool {
        !matches!(self, Self::DeferredRead)
    }
}

impl fmt::Display for TransactionKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::DeferredRead => "deferred read",
            Self::DeferredWrite => "deferred write",
            Self::Immediate => "immediate",
            Self::Autocommit => "autocommit write",
        })
    }
}

/// A transaction's kind and the label of the statement that began it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TransactionLabel {
    pub label: Label,
    pub kind: TransactionKind,
}

impl fmt::Display for TransactionLabel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} on {}", self.kind, self.label)
    }
}

/// Admission and raw-descriptor work on the store's own databases, by label.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AdmissionCounts {
    /// Raw OS descriptors opened on live store database family files (`""`,
    /// `"-wal"`, `"-shm"`, `"-journal"`).
    pub raw_fd_opens: BTreeMap<Label, u64>,
    /// Raw OS descriptors closed on POSIX-locked database family members (`""`,
    /// `"-shm"`) while at least one tracked SQLite connection on that database
    /// was open in this store. Must stay zero on Unix (#1209).
    pub raw_fd_closes_while_open: BTreeMap<Label, u64>,
    /// Times `open_prepared` entered the 2x copy-validation path.
    pub validation_copies: BTreeMap<Label, u64>,
    /// Times a cached `control.sqlite` connection was evicted (family change,
    /// cache cap, or error).
    pub control_evictions: BTreeMap<Label, u64>,
}

impl AdmissionCounts {
    /// The admission counts added after `before` was taken.
    pub fn since(&self, before: &Self) -> Self {
        use crate::event_counts::counts_since as since;
        Self {
            raw_fd_opens: since(&self.raw_fd_opens, &before.raw_fd_opens),
            raw_fd_closes_while_open: since(
                &self.raw_fd_closes_while_open,
                &before.raw_fd_closes_while_open,
            ),
            validation_copies: since(&self.validation_copies, &before.validation_copies),
            control_evictions: since(&self.control_evictions, &before.control_evictions),
        }
    }
}

/// A copy of a store's counts, by label. Take one before and one after an
/// operation and subtract them with [`StoreCounts::since`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StoreCounts {
    /// Connections opened.
    pub opens: BTreeMap<Label, u64>,
    /// Connections opened for read snapshots, which a request opens on
    /// purpose and closes when it ends. Also counted in `opens`.
    pub snapshot_opens: BTreeMap<Label, u64>,
    /// Connections closed.
    pub closes: BTreeMap<Label, u64>,
    /// Statements that finished, `BEGIN`, `COMMIT` and `PRAGMA` included.
    pub statements: BTreeMap<Label, u64>,
    /// Transactions that ended, under the label of the statement that began
    /// them.
    pub transactions: BTreeMap<TransactionLabel, u64>,
    /// Rows that committed transactions inserted, updated or deleted,
    /// triggers included.
    pub rows_changed: BTreeMap<Label, u64>,
    /// Write transactions that committed without changing a row or writing a
    /// page: they took the write lock without needing it.
    pub empty_writes: BTreeMap<Label, u64>,
    /// Transactions rolled back, by `ROLLBACK` or after an error.
    pub rollbacks: BTreeMap<Label, u64>,
    /// Transactions still open when their connection closed, which SQLite
    /// rolls back. A read snapshot's transaction ends this way.
    pub abandoned: BTreeMap<Label, u64>,
    /// Rows stepped in full-table scans (`SQLITE_STMTSTATUS_FULLSCAN_STEP`),
    /// reset per statement finish and summed by caller label.
    pub fullscan_steps: BTreeMap<Label, u64>,
    /// Rows inserted into transient automatic indexes
    /// (`SQLITE_STMTSTATUS_AUTOINDEX`), reset per statement finish and summed
    /// by caller label.
    pub autoindex_rows: BTreeMap<Label, u64>,
    /// Admission descriptor opens/closes, validation copies and cached-control evictions.
    pub admission: AdmissionCounts,
}

impl StoreCounts {
    /// The counts added after `before` was taken.
    pub fn since(&self, before: &Self) -> Self {
        use crate::event_counts::counts_since as since;
        Self {
            opens: since(&self.opens, &before.opens),
            snapshot_opens: since(&self.snapshot_opens, &before.snapshot_opens),
            closes: since(&self.closes, &before.closes),
            statements: since(&self.statements, &before.statements),
            transactions: since(&self.transactions, &before.transactions),
            rows_changed: since(&self.rows_changed, &before.rows_changed),
            empty_writes: since(&self.empty_writes, &before.empty_writes),
            rollbacks: since(&self.rollbacks, &before.rollbacks),
            abandoned: since(&self.abandoned, &before.abandoned),
            fullscan_steps: since(&self.fullscan_steps, &before.fullscan_steps),
            autoindex_rows: since(&self.autoindex_rows, &before.autoindex_rows),
            admission: self.admission.since(&before.admission),
        }
    }

    /// Connections opened on `database`.
    pub fn opens_of(&self, database: Database) -> u64 {
        self.opens
            .iter()
            .filter(|(label, _)| label.database == database)
            .map(|(_, count)| count)
            .sum()
    }

    /// Transactions that took the write lock, by label.
    pub fn write_transactions(&self) -> BTreeMap<TransactionLabel, u64> {
        let mut writes = self.transactions.clone();
        writes.retain(|label, _| label.kind.writes());
        writes
    }

    /// How many transactions took the write lock.
    pub fn write_transaction_count(&self) -> u64 {
        self.write_transactions().values().sum()
    }

    /// How many statements finished.
    pub fn statement_count(&self) -> u64 {
        self.statements.values().sum()
    }

    /// How many write transactions committed without changing anything.
    pub fn empty_write_count(&self) -> u64 {
        self.empty_writes.values().sum()
    }

    /// Every count that is not zero, with its label, for a test's failure
    /// message.
    pub fn describe(&self) -> String {
        use crate::event_counts::describe_counts as describe;
        let parts = [
            ("opens", describe(&self.opens)),
            ("read snapshot opens", describe(&self.snapshot_opens)),
            ("closes", describe(&self.closes)),
            ("transactions", describe(&self.transactions)),
            ("rows changed", describe(&self.rows_changed)),
            ("empty write transactions", describe(&self.empty_writes)),
            ("rollbacks", describe(&self.rollbacks)),
            ("abandoned transactions", describe(&self.abandoned)),
            ("statements", describe(&self.statements)),
            ("fullscan steps", describe(&self.fullscan_steps)),
            ("autoindex rows", describe(&self.autoindex_rows)),
            ("raw fd opens", describe(&self.admission.raw_fd_opens)),
            (
                "raw fd closes while open",
                describe(&self.admission.raw_fd_closes_while_open),
            ),
            (
                "validation copies",
                describe(&self.admission.validation_copies),
            ),
            (
                "control evictions",
                describe(&self.admission.control_evictions),
            ),
        ];
        parts
            .into_iter()
            .map(|(name, counts)| format!("{name}: {counts}"))
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// A store's live counts, shared by the store, its read snapshots and every
/// connection they opened.
#[derive(Default)]
pub(crate) struct Counters {
    opens: EventCounts<Label>,
    snapshot_opens: EventCounts<Label>,
    closes: EventCounts<Label>,
    statements: EventCounts<Label>,
    transactions: EventCounts<TransactionLabel>,
    rows_changed: EventCounts<Label>,
    empty_writes: EventCounts<Label>,
    rollbacks: EventCounts<Label>,
    abandoned: EventCounts<Label>,
    fullscan_steps: EventCounts<Label>,
    autoindex_rows: EventCounts<Label>,
    executed_sql: Mutex<BTreeSet<ExecutedSql>>,
    raw_fd_opens: EventCounts<Label>,
    raw_fd_closes_while_open: EventCounts<Label>,
    validation_copies: EventCounts<Label>,
    control_evictions: EventCounts<Label>,
    /// Currently open tracked SQLite connections per canonical database path.
    open_paths: Mutex<BTreeMap<PathBuf, usize>>,
}

/// What one statement or transaction changed.
#[derive(Clone, Copy, Default)]
struct Change {
    rows: i64,
    /// Whether it wrote any page, to the WAL or the database file.
    pages: bool,
}

impl Change {
    fn is_empty(self) -> bool {
        self.rows == 0 && !self.pages
    }
}

impl std::ops::AddAssign for Change {
    fn add_assign(&mut self, other: Self) {
        self.rows += other.rows;
        self.pages |= other.pages;
    }
}

/// How a transaction ended.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Committed,
    RolledBack,
    /// Still open when its connection closed.
    Abandoned,
}

impl Counters {
    pub(crate) fn record_sql(&self, label: Label, sql: String) {
        let mut guard = self
            .executed_sql
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if guard.len() < MAX_EXECUTED_SQL {
            guard.insert(ExecutedSql { label, sql });
        }
    }

    fn snapshot(&self) -> StoreCounts {
        StoreCounts {
            opens: self.opens.snapshot(),
            snapshot_opens: self.snapshot_opens.snapshot(),
            closes: self.closes.snapshot(),
            statements: self.statements.snapshot(),
            transactions: self.transactions.snapshot(),
            rows_changed: self.rows_changed.snapshot(),
            empty_writes: self.empty_writes.snapshot(),
            rollbacks: self.rollbacks.snapshot(),
            abandoned: self.abandoned.snapshot(),
            fullscan_steps: self.fullscan_steps.snapshot(),
            autoindex_rows: self.autoindex_rows.snapshot(),
            admission: AdmissionCounts {
                raw_fd_opens: self.raw_fd_opens.snapshot(),
                raw_fd_closes_while_open: self.raw_fd_closes_while_open.snapshot(),
                validation_copies: self.validation_copies.snapshot(),
                control_evictions: self.control_evictions.snapshot(),
            },
        }
    }

    fn executed_sql_snapshot(&self) -> BTreeSet<ExecutedSql> {
        self.executed_sql
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(super) fn connection_opened(&self, path: Option<&Path>) {
        if let Some(path) = path {
            let mut open = self
                .open_paths
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *open.entry(path.to_owned()).or_default() += 1;
        }
    }

    pub(super) fn connection_closed(&self, path: Option<&Path>) {
        if let Some(path) = path {
            let mut open = self
                .open_paths
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(count) = open.get_mut(path) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    open.remove(path);
                }
            }
        }
    }

    fn has_open_connection(&self, path: &Path) -> bool {
        let open = self
            .open_paths
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        open.get(path).copied().unwrap_or(0) > 0
    }

    fn ended(&self, label: Label, kind: TransactionKind, change: Change, outcome: Outcome) {
        self.transactions.record(TransactionLabel { label, kind });
        match outcome {
            Outcome::Committed => {
                if let Ok(rows @ 1..) = u64::try_from(change.rows) {
                    self.rows_changed.add(label, rows);
                }
                if kind.writes() && change.is_empty() {
                    self.empty_writes.record(label);
                }
            }
            Outcome::RolledBack => self.rollbacks.record(label),
            Outcome::Abandoned => self.abandoned.record(label),
        }
    }
}

impl Store {
    /// Everything this store and its read snapshots have counted so far.
    pub fn counts(&self) -> StoreCounts {
        self.counters.snapshot()
    }

    /// Distinct query SQL texts seen on counted connections, paired with the
    /// caller label that ran them, for `EXPLAIN QUERY PLAN` validation.
    pub fn executed_sql(&self) -> BTreeSet<ExecutedSql> {
        self.counters.executed_sql_snapshot()
    }

    /// Counts a connection this store opens on `database`.
    pub(crate) fn counted(&self, database: Database) -> Counted {
        Counted::new(self.counters.clone(), database)
    }
}

thread_local! {
    static SCOPE: Cell<Option<Caller>> = const { Cell::new(None) };
    static SUPPRESS_SQL: Cell<usize> = const { Cell::new(0) };
}

/// Suppresses `executed_sql` capture on the current thread while one-time
/// schema migrations run (historical migrations may reference dropped temporary
/// tables that no longer exist in the final schema).
pub(crate) struct SqlSuppression {
    _thread: PhantomData<*const ()>,
}

pub(crate) fn suppress_sql() -> SqlSuppression {
    let _ = SUPPRESS_SQL.try_with(|depth| depth.set(depth.get() + 1));
    SqlSuppression {
        _thread: PhantomData,
    }
}

pub(crate) fn sql_suppressed() -> bool {
    SUPPRESS_SQL
        .try_with(|depth| depth.get() > 0)
        .unwrap_or(false)
}

impl Drop for SqlSuppression {
    fn drop(&mut self) {
        let _ = SUPPRESS_SQL.try_with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}

/// The store call running on this thread, for labels. Only the outermost call
/// on a thread sets it, so everything one `Store` method does, its registry
/// lookups included, is counted under that method.
pub(crate) struct Scope {
    set: bool,
    /// Dropped on the thread that set it.
    _thread: PhantomData<*const ()>,
}

/// Count what this thread does under `caller` until the returned scope is
/// dropped, unless an outer store call already set one.
pub(crate) fn scope(caller: &'static Location<'static>) -> Scope {
    let set = SCOPE
        .try_with(|scope| scope.get().is_none() && scope.replace(Some(caller)).is_none())
        .unwrap_or(false);
    Scope {
        set,
        _thread: PhantomData,
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        if self.set {
            let _ = SCOPE.try_with(|scope| scope.set(None));
        }
    }
}

/// What a new connection counts into: the store's counters and the database
/// it opens.
#[derive(Clone)]
pub(crate) struct Counted {
    counters: Arc<Counters>,
    database: Database,
    /// Whether the connection belongs to a read snapshot.
    snapshot: bool,
    /// Canonical database path for tracking open SQLite connections per file.
    pub(super) path: Option<PathBuf>,
}

impl Counted {
    pub(crate) fn new(counters: Arc<Counters>, database: Database) -> Self {
        Self {
            counters,
            database,
            snapshot: false,
            path: None,
        }
    }

    /// The same, for a read snapshot's connection.
    pub(crate) fn for_snapshot(self) -> Self {
        Self {
            snapshot: true,
            ..self
        }
    }

    /// Associates this counter handle with a specific database path so raw
    /// descriptor closes can detect whether a SQLite connection on the same
    /// file is currently open.
    pub(crate) fn for_path(&self, path: &Path) -> Self {
        Self {
            path: Some(path.to_owned()),
            ..self.clone()
        }
    }

    pub(crate) fn has_open_connection(&self, path: &Path) -> bool {
        self.counters.has_open_connection(path)
    }

    pub(crate) fn record_raw_fd_open(&self) {
        self.counters.raw_fd_opens.record(self.label());
    }

    pub(crate) fn record_raw_fd_close_while_open(&self) {
        self.counters.raw_fd_closes_while_open.record(self.label());
    }

    pub(crate) fn record_validation_copy(&self) {
        self.counters.validation_copies.record(self.label());
    }

    pub(crate) fn record_control_eviction(&self) {
        self.counters.control_evictions.record(self.label());
    }

    fn label(&self) -> Label {
        Label {
            database: self.database,
            caller: SCOPE.try_with(Cell::get).ok().flatten(),
        }
    }
}

#[path = "store_counts_trace.rs"]
mod trace;

#[cfg(test)]
#[path = "store_counts_tests.rs"]
mod tests;
