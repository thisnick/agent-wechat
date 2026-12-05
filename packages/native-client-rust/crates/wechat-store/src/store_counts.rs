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
//! that exists), counts as no transaction at all.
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
//! - Setting rusqlite's own commit or rollback hook on a counted connection
//!   would replace these hooks and stop the transaction counts.
use crate::{event_counts::EventCounts, Store};
use rusqlite::{ffi, Connection};
use std::{
    cell::Cell,
    collections::BTreeMap,
    ffi::{c_int, c_uint, c_void, CStr},
    fmt,
    marker::PhantomData,
    panic::{catch_unwind, AssertUnwindSafe, Location},
    sync::{Arc, Mutex, PoisonError},
};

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

/// A copy of a store's counts, by label. Take one before and one after an
/// operation and subtract them with [`StoreCounts::since`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StoreCounts {
    /// Connections opened.
    pub opens: BTreeMap<Label, u64>,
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
}

impl StoreCounts {
    /// The counts added after `before` was taken.
    pub fn since(&self, before: &Self) -> Self {
        use crate::event_counts::counts_since as since;
        Self {
            opens: since(&self.opens, &before.opens),
            closes: since(&self.closes, &before.closes),
            statements: since(&self.statements, &before.statements),
            transactions: since(&self.transactions, &before.transactions),
            rows_changed: since(&self.rows_changed, &before.rows_changed),
            empty_writes: since(&self.empty_writes, &before.empty_writes),
            rollbacks: since(&self.rollbacks, &before.rollbacks),
            abandoned: since(&self.abandoned, &before.abandoned),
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
            ("closes", describe(&self.closes)),
            ("transactions", describe(&self.transactions)),
            ("rows changed", describe(&self.rows_changed)),
            ("empty write transactions", describe(&self.empty_writes)),
            ("rollbacks", describe(&self.rollbacks)),
            ("abandoned transactions", describe(&self.abandoned)),
            ("statements", describe(&self.statements)),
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
    closes: EventCounts<Label>,
    statements: EventCounts<Label>,
    transactions: EventCounts<TransactionLabel>,
    rows_changed: EventCounts<Label>,
    empty_writes: EventCounts<Label>,
    rollbacks: EventCounts<Label>,
    abandoned: EventCounts<Label>,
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
    fn snapshot(&self) -> StoreCounts {
        StoreCounts {
            opens: self.opens.snapshot(),
            closes: self.closes.snapshot(),
            statements: self.statements.snapshot(),
            transactions: self.transactions.snapshot(),
            rows_changed: self.rows_changed.snapshot(),
            empty_writes: self.empty_writes.snapshot(),
            rollbacks: self.rollbacks.snapshot(),
            abandoned: self.abandoned.snapshot(),
        }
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

    /// Counts a connection this store opens on `database`.
    pub(crate) fn counted(&self, database: Database) -> Counted {
        Counted::new(self.counters.clone(), database)
    }
}

thread_local! {
    static SCOPE: Cell<Option<Caller>> = const { Cell::new(None) };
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
}

/// The name of the client data that holds a connection's [`ConnectionTrace`].
const CLIENT_DATA: &CStr = c"agent-wechat-store-counts";

impl Counted {
    pub(crate) fn new(counters: Arc<Counters>, database: Database) -> Self {
        Self { counters, database }
    }

    fn label(&self) -> Label {
        Label {
            database: self.database,
            caller: SCOPE.try_with(Cell::get).ok().flatten(),
        }
    }

    /// Count `db` as opened now, and its statements, transactions and close
    /// from now on. Call it once, right after opening.
    pub(crate) fn attach(&self, db: &Connection) {
        self.counters.opens.record(self.label());
        // SAFETY: `db` is open for the whole call, so its handle is valid.
        unsafe {
            let handle = db.handle();
            let trace = Box::new(ConnectionTrace {
                counted: self.clone(),
                handle,
                state: Mutex::new(TraceState::new(progress(handle))),
            });
            let context = Box::into_raw(trace).cast::<c_void>();
            // SQLite owns `context` from here and passes it to `release`
            // once: when the connection closes, or at once if it could not
            // store it. `release` removes the trace and hooks first.
            let stored =
                ffi::sqlite3_set_clientdata(handle, CLIENT_DATA.as_ptr(), context, Some(release));
            if stored == ffi::SQLITE_OK {
                let event = ffi::SQLITE_TRACE_PROFILE as c_uint;
                ffi::sqlite3_trace_v2(handle, event, Some(profiled), context);
                ffi::sqlite3_commit_hook(handle, Some(committed), context);
                ffi::sqlite3_rollback_hook(handle, Some(rolled_back), context);
            }
        }
    }
}

/// Rows changed (`sqlite3_total_changes64`) and pages written so far on a
/// connection.
#[derive(Clone, Copy, Default)]
struct Progress {
    rows: i64,
    pages: i64,
}

/// # Safety
/// `handle` must be an open connection.
unsafe fn progress(handle: *mut ffi::sqlite3) -> Progress {
    let (mut pages, mut highest) = (0, 0);
    let status = ffi::SQLITE_DBSTATUS_CACHE_WRITE;
    // SAFETY: the caller passes an open connection.
    unsafe {
        ffi::sqlite3_db_status(handle, status, &mut pages, &mut highest, 0);
        Progress {
            rows: ffi::sqlite3_total_changes64(handle),
            pages: i64::from(pages),
        }
    }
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

/// A counted connection's state, owned by SQLite as client data and freed
/// when the connection closes.
struct ConnectionTrace {
    counted: Counted,
    /// The connection, for `release` to remove the trace and hooks.
    handle: *mut ffi::sqlite3,
    state: Mutex<TraceState>,
}

struct TraceState {
    /// The connection's progress when the previous statement finished.
    last: Progress,
    open: Option<OpenTransaction>,
    /// Set by the commit hook while the current statement runs: a
    /// transaction that took the write lock committed.
    committed: bool,
    /// Set by the rollback hook while the current statement runs: a
    /// transaction was rolled back in full.
    rolled_back: bool,
}

impl TraceState {
    fn new(last: Progress) -> Self {
        Self {
            last,
            open: None,
            committed: false,
            rolled_back: false,
        }
    }
}

/// An explicit transaction that has begun and not yet ended.
struct OpenTransaction {
    label: Label,
    immediate: bool,
    wrote: bool,
    change: Change,
    /// The savepoint that began the transaction, if a `SAVEPOINT` did.
    savepoint: Option<Vec<u8>>,
    /// Everything was rolled back to that savepoint, and `change` counts
    /// from there.
    undone: bool,
}

impl OpenTransaction {
    fn began(label: Label, statement: &Finished<'_>, change: Change) -> Self {
        let mut words = words(statement.sql);
        let savepoint = match words.next() {
            Some(word) if word.eq_ignore_ascii_case(b"SAVEPOINT") => words.next(),
            _ => None,
        };
        Self {
            label,
            immediate: begins_immediately(statement.sql),
            wrote: statement.write_lock,
            change,
            savepoint: savepoint.map(<[u8]>::to_vec),
            undone: false,
        }
    }

    fn kind(&self) -> TransactionKind {
        if self.immediate {
            TransactionKind::Immediate
        } else if self.wrote {
            TransactionKind::DeferredWrite
        } else {
            TransactionKind::DeferredRead
        }
    }
}

/// What SQLite reports about a statement that just finished.
struct Finished<'a> {
    sql: &'a [u8],
    /// `sqlite3_txn_state` is `SQLITE_TXN_WRITE`: the connection holds the
    /// write lock in an open transaction after the statement.
    write_lock: bool,
    /// `sqlite3_get_autocommit`: true when no explicit transaction is open
    /// after the statement.
    autocommit: bool,
    progress: Progress,
}

impl ConnectionTrace {
    fn state(&self) -> std::sync::MutexGuard<'_, TraceState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn finished(&self, statement: Finished<'_>) {
        let label = self.counted.label();
        let counters = &self.counted.counters;
        counters.statements.record(label);
        let mut state = self.state();
        let change = Change {
            rows: statement.progress.rows - state.last.rows,
            pages: statement.progress.pages != state.last.pages,
        };
        state.last = statement.progress;
        let committed = std::mem::take(&mut state.committed);
        let rolled_back = std::mem::take(&mut state.rolled_back);
        let Some(mut open) = state.open.take() else {
            if !statement.autocommit {
                // `BEGIN` or an outermost `SAVEPOINT` opened a transaction.
                state.open = Some(OpenTransaction::began(label, &statement, change));
            } else if rolled_back {
                // A write outside a transaction failed after taking the lock.
                let kind = TransactionKind::Autocommit;
                counters.ended(label, kind, change, Outcome::RolledBack);
            } else if committed {
                let kind = TransactionKind::Autocommit;
                counters.ended(label, kind, change, Outcome::Committed);
            }
            return;
        };
        open.wrote |= statement.write_lock || committed;
        let savepoint = open.savepoint.as_deref();
        if savepoint.is_some_and(|name| rolls_back_to(statement.sql, name)) {
            // Rolling back to the savepoint that began the transaction undoes
            // all of it so far.
            open.change = Change::default();
            open.undone = true;
        } else {
            open.change += change;
        }
        if !statement.autocommit {
            state.open = Some(open);
            return;
        }
        // `COMMIT`, `END`, `RELEASE` or `ROLLBACK` ended it, or an error
        // rolled it back. A savepoint that was rolled back and then released
        // with no row changed since committed nothing.
        let ends = first_word_is(statement.sql, &["COMMIT", "END", "RELEASE"]);
        let outcome = if rolled_back || !ends || (open.undone && open.change.rows == 0) {
            Outcome::RolledBack
        } else {
            Outcome::Committed
        };
        counters.ended(open.label, open.kind(), open.change, outcome);
    }

    /// The connection is closing: count its close, and its transaction if
    /// one is still open.
    fn closed(&self) {
        let counters = &self.counted.counters;
        if let Some(open) = self.state().open.take() {
            counters.ended(open.label, open.kind(), open.change, Outcome::Abandoned);
        }
        counters.closes.record(self.counted.label());
    }
}

/// The words of a statement, split at whitespace and semicolons.
fn words(sql: &[u8]) -> impl Iterator<Item = &[u8]> {
    sql.split(|byte| byte.is_ascii_whitespace() || *byte == b';')
        .filter(|word| !word.is_empty())
}

fn first_word_is(sql: &[u8], candidates: &[&str]) -> bool {
    words(sql).next().is_some_and(|first| {
        candidates
            .iter()
            .any(|word| first.eq_ignore_ascii_case(word.as_bytes()))
    })
}

/// `BEGIN IMMEDIATE` or `BEGIN EXCLUSIVE`, in any case.
fn begins_immediately(sql: &[u8]) -> bool {
    let mut words = words(sql);
    words
        .next()
        .is_some_and(|word| word.eq_ignore_ascii_case(b"BEGIN"))
        && words.next().is_some_and(|word| {
            word.eq_ignore_ascii_case(b"IMMEDIATE") || word.eq_ignore_ascii_case(b"EXCLUSIVE")
        })
}

/// `ROLLBACK [TRANSACTION] TO [SAVEPOINT] savepoint`, in any case.
fn rolls_back_to(sql: &[u8], savepoint: &[u8]) -> bool {
    let mut words = words(sql);
    if !words
        .next()
        .is_some_and(|word| word.eq_ignore_ascii_case(b"ROLLBACK"))
    {
        return false;
    }
    let mut word = words.next();
    if word.is_some_and(|word| word.eq_ignore_ascii_case(b"TRANSACTION")) {
        word = words.next();
    }
    if !word.is_some_and(|word| word.eq_ignore_ascii_case(b"TO")) {
        return false;
    }
    let mut word = words.next();
    if word.is_some_and(|word| word.eq_ignore_ascii_case(b"SAVEPOINT")) {
        word = words.next();
    }
    word.is_some_and(|word| word.eq_ignore_ascii_case(savepoint))
}

/// Called by SQLite with `SQLITE_TRACE_PROFILE` each time a statement on a
/// counted connection finishes, on the thread that ran it.
unsafe extern "C" fn profiled(
    event: c_uint,
    context: *mut c_void,
    statement: *mut c_void,
    _elapsed: *mut c_void,
) -> c_int {
    if event != ffi::SQLITE_TRACE_PROFILE as c_uint || context.is_null() || statement.is_null() {
        return 0;
    }
    // SAFETY: `context` is the `ConnectionTrace` that `attach` stored as this
    // connection's client data. SQLite frees it only when the connection
    // closes, through `release`, which removes this trace first; and
    // rusqlite closes with `sqlite3_close`, which refuses while any
    // statement is left.
    let trace = unsafe { &*context.cast::<ConnectionTrace>() };
    let statement = statement.cast::<ffi::sqlite3_stmt>();
    // SAFETY: SQLite keeps the statement, its SQL text and its connection
    // valid while this callback runs.
    let finished = unsafe {
        let sql = ffi::sqlite3_sql(statement);
        let handle = ffi::sqlite3_db_handle(statement);
        Finished {
            sql: if sql.is_null() {
                &[]
            } else {
                CStr::from_ptr(sql).to_bytes()
            },
            write_lock: ffi::sqlite3_txn_state(handle, std::ptr::null()) == ffi::SQLITE_TXN_WRITE,
            autocommit: ffi::sqlite3_get_autocommit(handle) != 0,
            progress: progress(handle),
        }
    };
    // Counting must never unwind into SQLite.
    let _ = catch_unwind(AssertUnwindSafe(|| trace.finished(finished)));
    0
}

/// Called by SQLite, while a statement runs, when a transaction that took
/// the write lock commits.
unsafe extern "C" fn committed(context: *mut c_void) -> c_int {
    // SAFETY: as in `profiled`; `release` removes this hook first.
    let trace = unsafe { &*context.cast::<ConnectionTrace>() };
    let _ = catch_unwind(AssertUnwindSafe(|| trace.state().committed = true));
    // Zero lets the commit go ahead.
    0
}

/// Called by SQLite, while a statement runs, when a transaction is rolled
/// back in full.
unsafe extern "C" fn rolled_back(context: *mut c_void) {
    // SAFETY: as in `profiled`; `release` removes this hook first.
    let trace = unsafe { &*context.cast::<ConnectionTrace>() };
    let _ = catch_unwind(AssertUnwindSafe(|| trace.state().rolled_back = true));
}

/// Called by SQLite once with a counted connection's client data, when the
/// connection closes.
unsafe extern "C" fn release(context: *mut c_void) {
    // SAFETY: `context` came from `Box::into_raw` in `attach`, and SQLite
    // passes it here once.
    let trace = unsafe { Box::from_raw(context.cast::<ConnectionTrace>()) };
    // SAFETY: SQLite frees client data while closing, with the handle still
    // open. It rolls back an open transaction after that, which would call
    // the rollback hook with this state freed, so remove the hooks first.
    unsafe {
        let none = std::ptr::null_mut();
        ffi::sqlite3_trace_v2(trace.handle, 0, None, none);
        ffi::sqlite3_commit_hook(trace.handle, None, none);
        ffi::sqlite3_rollback_hook(trace.handle, None, none);
    }
    let _ = catch_unwind(AssertUnwindSafe(|| trace.closed()));
}

#[cfg(test)]
#[path = "store_counts_tests.rs"]
mod tests;
