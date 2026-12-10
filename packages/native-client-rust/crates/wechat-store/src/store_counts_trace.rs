//! The per-connection side of the store counters: what `Counted::attach`
//! installs on a connection (SQLite's profile trace, commit and rollback
//! hooks, and the client data that owns their state) and how it turns what
//! SQLite reports into counts. See the parent module for what is counted.
use super::*;
use rusqlite::{ffi, Connection};
use std::{
    collections::{HashMap, HashSet},
    ffi::{c_int, c_uint, c_void, CStr},
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{Mutex, PoisonError},
};

/// The name of the client data that holds a connection's [`ConnectionTrace`].
pub(super) const CLIENT_DATA: &CStr = c"agent-wechat-store-counts";

impl Counted {
    /// Count `db` as opened now, and its statements, transactions and close
    /// from now on. Call it once, right after opening.
    pub(crate) fn attach(&self, db: &Connection) {
        self.counters.opens.record(self.label());
        if self.snapshot {
            self.counters.snapshot_opens.record(self.label());
        }
        self.counters.connection_opened(self.path.as_deref());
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
                install(handle, context);
            }
        }
    }
}

/// Installs the trace and both hooks on `handle` with `context`.
///
/// # Safety
/// `handle` must be open and `context` its stored [`ConnectionTrace`].
unsafe fn install(handle: *mut ffi::sqlite3, context: *mut c_void) {
    let events = (ffi::SQLITE_TRACE_STMT | ffi::SQLITE_TRACE_PROFILE) as c_uint;
    // SAFETY: the caller passes an open handle and its own client data.
    let replaced = unsafe {
        ffi::sqlite3_trace_v2(handle, events, Some(traced), context);
        let commit = ffi::sqlite3_commit_hook(handle, Some(committed), context);
        let rollback = ffi::sqlite3_rollback_hook(handle, Some(rolled_back), context);
        let replaced = !commit.is_null() || !rollback.is_null();
        if replaced {
            // A hook was set before `attach`, with rusqlite's hook API for
            // instance. rusqlite frees whatever is in its hook slot as its
            // own closure when the connection closes, so leave nothing of
            // ours there, and this connection's transactions go uncounted.
            // SQLite hands back only the earlier hook's argument, not its
            // function, so that hook can't be put back.
            let none = std::ptr::null_mut();
            ffi::sqlite3_commit_hook(handle, None, none);
            ffi::sqlite3_rollback_hook(handle, None, none);
        }
        replaced
    };
    debug_assert!(
        !replaced,
        "attach a connection before setting a commit or rollback hook on it"
    );
}

/// Removes the trace and both hooks from `handle`. False when SQLite
/// refused, which, built with API armor as it is here, it does only for a
/// connection it no longer treats as open: the hooks may then still be set.
///
/// # Safety
/// `handle` must be a connection that has not been freed.
unsafe fn detach(handle: *mut ffi::sqlite3) -> bool {
    let none = std::ptr::null_mut();
    // SAFETY: the caller passes a connection that still exists. The hook
    // calls return the previous argument: this state, or null if rusqlite
    // already removed the hooks while closing.
    unsafe {
        let removed = ffi::sqlite3_trace_v2(handle, 0, None, none) == ffi::SQLITE_OK;
        ffi::sqlite3_commit_hook(handle, None, none);
        ffi::sqlite3_rollback_hook(handle, None, none);
        removed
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

/// The connection's state as SQLite reports it at one moment.
#[derive(Clone, Copy)]
struct Now {
    /// `sqlite3_txn_state` is `SQLITE_TXN_WRITE`: the connection holds the
    /// write lock in an open transaction.
    write_lock: bool,
    /// `sqlite3_get_autocommit`: no explicit transaction is open.
    autocommit: bool,
    progress: Progress,
}

/// # Safety
/// `handle` must be an open connection.
unsafe fn now(handle: *mut ffi::sqlite3) -> Now {
    // SAFETY: the caller passes an open connection.
    unsafe {
        let state = ffi::sqlite3_txn_state(handle, std::ptr::null());
        Now {
            write_lock: state == ffi::SQLITE_TXN_WRITE,
            autocommit: ffi::sqlite3_get_autocommit(handle) != 0,
            progress: progress(handle),
        }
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
    /// A statement reset or finalized before it ran to the end, such as a
    /// write that returns a row read with `query_row`. SQLite finishes it,
    /// and commits it if it wrote outside a transaction, only after
    /// reporting it, so it is settled when the next statement starts or the
    /// connection closes.
    pending: Option<Pending>,
    /// Distinct `(caller, sql)` already published to `Counters::executed_sql`
    /// from this connection, keyed by caller so steady-state checks use
    /// `HashSet::contains(&str)` without allocating a `String`.
    seen_sql: HashMap<Option<Caller>, HashSet<String>>,
    seen_sql_count: usize,
}

impl TraceState {
    fn new(last: Progress) -> Self {
        Self {
            last,
            open: None,
            committed: false,
            rolled_back: false,
            pending: None,
            seen_sql: HashMap::new(),
            seen_sql_count: 0,
        }
    }
}

/// A statement waiting to be settled, under the label it ran with.
struct Pending {
    label: Label,
    sql: Vec<u8>,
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
    fn began(label: Label, sql: &[u8], now: Now, change: Change) -> Self {
        let mut words = words(sql);
        let savepoint = match words.next() {
            Some(word) if word.eq_ignore_ascii_case(b"SAVEPOINT") => words.next(),
            _ => None,
        };
        Self {
            label,
            immediate: begins_immediately(sql),
            wrote: now.write_lock,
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

impl ConnectionTrace {
    fn state(&self) -> std::sync::MutexGuard<'_, TraceState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// SQLite reported a statement as finished. `early` when it was reset
    /// or finalized before it ran to the end (see [`TraceState::pending`]).
    fn finished(
        &self,
        sql: &[u8],
        now: Now,
        early: bool,
        fullscan_steps: u64,
        autoindex_rows: u64,
    ) {
        let label = self.counted.label();
        self.counted.counters.statements.record(label);
        if fullscan_steps > 0 {
            self.counted
                .counters
                .fullscan_steps
                .add(label, fullscan_steps);
        }
        if autoindex_rows > 0 {
            self.counted
                .counters
                .autoindex_rows
                .add(label, autoindex_rows);
        }
        let mut state = self.state();
        if !sql.is_empty()
            && !is_non_query_sql(sql)
            && !crate::store_counts::sql_suppressed()
            && state.seen_sql_count < MAX_EXECUTED_SQL
        {
            if let Ok(text) = std::str::from_utf8(sql) {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    let seen = state
                        .seen_sql
                        .get(&label.caller)
                        .is_some_and(|queries| queries.contains(trimmed));
                    if !seen {
                        state
                            .seen_sql
                            .entry(label.caller)
                            .or_default()
                            .insert(trimmed.to_owned());
                        state.seen_sql_count += 1;
                        self.counted.counters.record_sql(label, trimmed.to_owned());
                    }
                }
            }
        }
        // One left pending is normally settled as the next statement
        // starts; this one may have started before that statement was reset.
        if let Some(pending) = state.pending.take() {
            self.settle(&mut state, pending.label, &pending.sql, now);
        }
        if early {
            let sql = sql.to_vec();
            state.pending = Some(Pending { label, sql });
        } else {
            self.settle(&mut state, label, sql, now);
        }
    }

    /// A statement is starting: settle one that finished early, reading the
    /// connection's state with `now`.
    fn starting(&self, now: impl FnOnce() -> Now) {
        let mut state = self.state();
        if let Some(pending) = state.pending.take() {
            self.settle(&mut state, pending.label, &pending.sql, now());
        }
    }

    /// Count what a statement did, from the connection's state after it.
    fn settle(&self, state: &mut TraceState, label: Label, sql: &[u8], now: Now) {
        let counters = &self.counted.counters;
        let change = Change {
            rows: now.progress.rows - state.last.rows,
            pages: now.progress.pages != state.last.pages,
        };
        state.last = now.progress;
        let committed = std::mem::take(&mut state.committed);
        let rolled_back = std::mem::take(&mut state.rolled_back);
        let Some(mut open) = state.open.take() else {
            let kind = TransactionKind::Autocommit;
            if !now.autocommit {
                // `BEGIN` or an outermost `SAVEPOINT` opened a transaction.
                state.open = Some(OpenTransaction::began(label, sql, now, change));
            } else if rolled_back {
                // A write outside a transaction failed after taking the lock.
                counters.ended(label, kind, change, Outcome::RolledBack);
            } else if committed || (change.pages && first_word_is(sql, &["VACUUM"])) {
                // `VACUUM` commits by itself, without the commit hook, and
                // SQLite restores the change count after it. It writes pages
                // only if it succeeds.
                counters.ended(label, kind, change, Outcome::Committed);
            }
            return;
        };
        open.wrote |= now.write_lock || committed;
        let savepoint = open.savepoint.as_deref();
        if savepoint.is_some_and(|name| rolls_back_to(sql, name)) {
            // Rolling back to the savepoint that began the transaction undoes
            // all of it so far.
            open.change = Change::default();
            open.undone = true;
        } else {
            open.change += change;
        }
        if !now.autocommit {
            state.open = Some(open);
            return;
        }
        // `COMMIT`, `END`, `RELEASE` or `ROLLBACK` ended it, or an error
        // rolled it back. A savepoint that was rolled back and then released
        // with no row changed since committed nothing.
        let ends = first_word_is(sql, &["COMMIT", "END", "RELEASE"]);
        let outcome = if rolled_back || !ends || (open.undone && open.change.rows == 0) {
            Outcome::RolledBack
        } else {
            Outcome::Committed
        };
        counters.ended(open.label, open.kind(), open.change, outcome);
    }

    /// The connection is closing: settle a statement left pending, count
    /// the transaction still open, if any, and the close.
    fn closed(&self, now: Now) {
        let counters = &self.counted.counters;
        // Decrement before settling so even an unexpected panic in `settle` or
        // `ended` cannot leave `open_paths` stuck non-zero for the store's life.
        counters.connection_closed(self.counted.path.as_deref());
        let mut state = self.state();
        if let Some(pending) = state.pending.take() {
            self.settle(&mut state, pending.label, &pending.sql, now);
        }
        if let Some(open) = state.open.take() {
            counters.ended(open.label, open.kind(), open.change, Outcome::Abandoned);
        }
        drop(state);
        counters.closes.record(self.counted.label());
    }
}

/// The words of a statement, split at whitespace and semicolons.
fn words(sql: &[u8]) -> impl Iterator<Item = &[u8]> {
    sql.split(|byte| byte.is_ascii_whitespace() || *byte == b';')
        .filter(|word| !word.is_empty())
}

pub(super) fn first_word_is(sql: &[u8], candidates: &[&str]) -> bool {
    words(sql).next().is_some_and(|first| {
        candidates
            .iter()
            .any(|word| first.eq_ignore_ascii_case(word.as_bytes()))
    })
}

/// Statements that are transaction control, DDL or pragmas rather than queries
/// with an `EXPLAIN QUERY PLAN`.
fn is_non_query_sql(sql: &[u8]) -> bool {
    first_word_is(
        sql,
        &[
            "BEGIN",
            "COMMIT",
            "END",
            "ROLLBACK",
            "SAVEPOINT",
            "RELEASE",
            "PRAGMA",
            "VACUUM",
            "CREATE",
            "ALTER",
            "DROP",
            "ANALYZE",
            "EXPLAIN",
        ],
    )
}

/// `BEGIN IMMEDIATE` or `BEGIN EXCLUSIVE`, in any case.
pub(super) fn begins_immediately(sql: &[u8]) -> bool {
    let mut words = words(sql);
    words
        .next()
        .is_some_and(|word| word.eq_ignore_ascii_case(b"BEGIN"))
        && words.next().is_some_and(|word| {
            word.eq_ignore_ascii_case(b"IMMEDIATE") || word.eq_ignore_ascii_case(b"EXCLUSIVE")
        })
}

/// `ROLLBACK [TRANSACTION] TO [SAVEPOINT] savepoint`, in any case.
pub(super) fn rolls_back_to(sql: &[u8], savepoint: &[u8]) -> bool {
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

/// Called by SQLite on the thread that runs a statement on a counted
/// connection: with `SQLITE_TRACE_STMT` as the statement starts, and with
/// `SQLITE_TRACE_PROFILE` as it finishes or is reset.
unsafe extern "C" fn traced(
    event: c_uint,
    context: *mut c_void,
    statement: *mut c_void,
    _: *mut c_void,
) -> c_int {
    if context.is_null() || statement.is_null() {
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
    // valid while this callback runs. Counting must never unwind into it.
    unsafe {
        let handle = ffi::sqlite3_db_handle(statement);
        if event == ffi::SQLITE_TRACE_STMT as c_uint {
            let _ = catch_unwind(AssertUnwindSafe(|| trace.starting(|| now(handle))));
        } else if event == ffi::SQLITE_TRACE_PROFILE as c_uint {
            let sql = ffi::sqlite3_sql(statement);
            let sql = if sql.is_null() {
                &[][..]
            } else {
                CStr::from_ptr(sql).to_bytes()
            };
            // Still running: reset or finalized before it reached the end.
            let early = ffi::sqlite3_stmt_busy(statement) != 0;
            // Read and reset per-statement scan/autoindex counters so reused
            // prepared statements are never double-counted across executions.
            let fullscan_steps = ffi::sqlite3_stmt_status(
                statement,
                rusqlite::StatementStatus::FullscanStep as c_int,
                1,
            )
            .max(0) as u64;
            let autoindex_rows = ffi::sqlite3_stmt_status(
                statement,
                rusqlite::StatementStatus::AutoIndex as c_int,
                1,
            )
            .max(0) as u64;
            let now = now(handle);
            let _ = catch_unwind(AssertUnwindSafe(|| {
                trace.finished(sql, now, early, fullscan_steps, autoindex_rows)
            }));
        }
    }
    0
}

/// Called by SQLite, while a statement runs, when a transaction that took
/// the write lock commits.
unsafe extern "C" fn committed(context: *mut c_void) -> c_int {
    // SAFETY: as in `traced`; `release` removes this hook first.
    let trace = unsafe { &*context.cast::<ConnectionTrace>() };
    let _ = catch_unwind(AssertUnwindSafe(|| trace.state().committed = true));
    // Zero lets the commit go ahead.
    0
}

/// Called by SQLite, while a statement runs, when a transaction is rolled
/// back in full.
unsafe extern "C" fn rolled_back(context: *mut c_void) {
    // SAFETY: as in `traced`; `release` removes this hook first.
    let trace = unsafe { &*context.cast::<ConnectionTrace>() };
    let _ = catch_unwind(AssertUnwindSafe(|| trace.state().rolled_back = true));
}

/// Called by SQLite once with a counted connection's client data, when the
/// connection closes.
unsafe extern "C" fn release(context: *mut c_void) {
    // SAFETY: `context` came from `Box::into_raw` in `attach`, and SQLite
    // passes it here once.
    let trace = unsafe { Box::from_raw(context.cast::<ConnectionTrace>()) };
    // SAFETY: SQLite 3.45 frees client data while closing, with the handle
    // still open. It rolls back an open transaction after that, which would
    // call the rollback hook with this state freed, so remove the hooks
    // first. The documentation doesn't promise that order, hence the check.
    let (now, detached) = unsafe { (now(trace.handle), detach(trace.handle)) };
    let _ = catch_unwind(AssertUnwindSafe(|| trace.closed(now)));
    if !detached {
        // SQLite refused to remove the trace and hooks, so they may still
        // point at this state: keep it rather than free it.
        let _kept: &mut ConnectionTrace = Box::leak(trace);
    }
}
