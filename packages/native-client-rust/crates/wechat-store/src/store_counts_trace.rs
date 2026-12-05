//! The per-connection side of the store counters: what `Counted::attach`
//! installs on a connection (SQLite's profile trace, commit and rollback
//! hooks, and the client data that owns their state) and how it turns what
//! SQLite reports into counts. See the parent module for what is counted.
use super::*;
use rusqlite::{ffi, Connection};
use std::{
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

pub(super) fn first_word_is(sql: &[u8], candidates: &[&str]) -> bool {
    words(sql).next().is_some_and(|first| {
        candidates
            .iter()
            .any(|word| first.eq_ignore_ascii_case(word.as_bytes()))
    })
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
