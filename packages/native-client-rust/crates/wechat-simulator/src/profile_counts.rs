//! What the hub reads and writes in official-format profile databases, by SQL
//! statement, for `/wx-dev/counts`.
//!
//! `wechat-profile` opens those databases itself, and as a published crate it
//! carries no counters. So `wx-dev hub` calls [`install`], which has SQLite
//! attach a trace to every connection the process opens on a database other
//! than the hub's own stores, which count their own work (`wechat_store`).
use anyhow::{ensure, Result};
use rusqlite::ffi;
use std::{
    collections::{BTreeMap, HashMap},
    ffi::{c_char, c_int, c_uint, c_void, CStr},
    panic::{catch_unwind, AssertUnwindSafe},
    path::Path,
    sync::{Mutex, MutexGuard, PoisonError},
};

/// The hub's own databases, whose stores count their work.
const OWN_STORES: [&str; 2] = ["control.sqlite", "registry.sqlite"];
const CLIENT_DATA: &CStr = c"agent-wechat-profile-counts";
/// Longest statement text in a label.
const MAX_SQL: usize = 400;

/// What one statement has done since the hub started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StatementReads {
    /// Times it ran.
    pub runs: u64,
    /// Rows it returned.
    pub rows: u64,
    /// Rows a full table scan stepped over (`SQLITE_STMTSTATUS_FULLSCAN_STEP`).
    pub fullscan_steps: u64,
    /// SQLite's virtual machine operations (`SQLITE_STMTSTATUS_VM_STEP`). They
    /// also grow with rows read through an index and dropped by a filter, a
    /// sort or an aggregate, which the other counts don't show.
    pub vm_steps: u64,
}

/// Statements by label, `<database file>: <SQL>`, and opened connections by
/// database file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileCounts {
    pub opens: BTreeMap<String, u64>,
    pub statements: BTreeMap<String, StatementReads>,
}

static COUNTS: Mutex<ProfileCounts> = Mutex::new(ProfileCounts {
    opens: BTreeMap::new(),
    statements: BTreeMap::new(),
});

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Count every connection this process opens from now on.
pub fn install() -> Result<()> {
    // SAFETY: `attach` has the signature SQLite calls automatic extensions
    // with, and stays valid for the life of the process.
    let code = unsafe { ffi::sqlite3_auto_extension(Some(attach)) };
    ensure!(
        code == ffi::SQLITE_OK,
        "SQLite refused the profile counters"
    );
    Ok(())
}

/// Everything counted so far.
pub fn snapshot() -> ProfileCounts {
    lock(&COUNTS).clone()
}

struct Trace {
    counts: &'static Mutex<ProfileCounts>,
    database: String,
    /// Rows returned so far by each statement under way.
    rows: Mutex<HashMap<usize, u64>>,
    /// Labels by SQL text, so that a repeated statement isn't normalized again.
    labels: Mutex<HashMap<String, String>>,
}

impl Trace {
    fn finished(&self, statement: usize, sql: &str, mut reads: StatementReads) {
        reads.runs = 1;
        reads.rows = lock(&self.rows).remove(&statement).unwrap_or(0);
        let label = lock(&self.labels)
            .entry(sql.to_owned())
            .or_insert_with(|| format!("{}: {}", self.database, normalized(sql)))
            .clone();
        let mut counts = lock(self.counts);
        let total = counts.statements.entry(label).or_default();
        total.runs += reads.runs;
        total.rows += reads.rows;
        total.fullscan_steps += reads.fullscan_steps;
        total.vm_steps += reads.vm_steps;
    }
}

/// One text for statements that differ only in the chat's table, the number of
/// parameters in a list, or line breaks.
fn normalized(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len().min(MAX_SQL));
    for word in sql.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    let out = without_table_hashes(&out);
    let out = without_parameter_runs(&out);
    match out.char_indices().nth(MAX_SQL) {
        Some((end, _)) => format!("{}…", &out[..end]),
        None => out,
    }
}

/// `Msg_<md5>` as `Msg_*`.
fn without_table_hashes(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    let mut rest = sql;
    while let Some(at) = rest.find("Msg_") {
        let (before, after) = rest.split_at(at + "Msg_".len());
        out.push_str(before);
        let hash = after
            .bytes()
            .take_while(|b| b.is_ascii_hexdigit())
            .take(32)
            .count();
        if hash == 32 {
            out.push('*');
            rest = &after[32..];
        } else {
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// `?,?,?` and `?1,?2,?3` as `?…`.
fn without_parameter_runs(sql: &str) -> String {
    let parts: Vec<&str> = sql.split(',').collect();
    let parameter = |text: &str| {
        text.strip_prefix('?')
            .is_some_and(|number| number.bytes().all(|b| b.is_ascii_digit()))
    };
    let mut out = String::with_capacity(sql.len());
    let mut elided = false;
    for (index, part) in parts.iter().enumerate() {
        // Whole parameters between two others stand for the run.
        let inner = index > 0 && index + 1 < parts.len() && parameter(part.trim());
        if inner {
            elided = true;
            continue;
        }
        if index > 0 {
            out.push_str(if elided { ",…," } else { "," });
        }
        elided = false;
        out.push_str(part);
    }
    out
}

/// Called by SQLite for each connection as it is opened.
unsafe extern "C" fn attach(
    db: *mut ffi::sqlite3,
    _: *mut *mut c_char,
    _: *const ffi::sqlite3_api_routines,
) -> c_int {
    // SAFETY: SQLite passes the connection it has just opened.
    unsafe { attach_to(db, &COUNTS) };
    ffi::SQLITE_OK
}

/// Counts what the connection does from now on in `counts`.
///
/// # Safety
/// `db` must be an open connection.
unsafe fn attach_to(db: *mut ffi::sqlite3, counts: &'static Mutex<ProfileCounts>) {
    // SAFETY: the caller passes an open connection. Its file name stays valid
    // while it is open, and is copied here.
    unsafe {
        let name = ffi::sqlite3_db_filename(db, c"main".as_ptr());
        if name.is_null() {
            return;
        }
        let path = CStr::from_ptr(name).to_string_lossy().into_owned();
        let Some(database) = Path::new(&path).file_name().and_then(|name| name.to_str()) else {
            return; // In memory or temporary.
        };
        if OWN_STORES.contains(&database) {
            return;
        }
        *lock(counts).opens.entry(database.to_owned()).or_default() += 1;
        let context = Box::into_raw(Box::new(Trace {
            counts,
            database: database.to_owned(),
            rows: Mutex::default(),
            labels: Mutex::default(),
        }))
        .cast::<c_void>();
        // SQLite owns `context` from here and passes it to `release` once:
        // when the connection closes, or at once if it could not store it.
        let stored = ffi::sqlite3_set_clientdata(db, CLIENT_DATA.as_ptr(), context, Some(release));
        if stored == ffi::SQLITE_OK {
            let events = (ffi::SQLITE_TRACE_ROW | ffi::SQLITE_TRACE_PROFILE) as c_uint;
            ffi::sqlite3_trace_v2(db, events, Some(traced), context);
        }
    }
}

/// Called by SQLite for each row a statement returns and as it finishes.
unsafe extern "C" fn traced(
    event: c_uint,
    context: *mut c_void,
    statement: *mut c_void,
    _: *mut c_void,
) -> c_int {
    if context.is_null() || statement.is_null() {
        return 0;
    }
    // SAFETY: `context` is the `Trace` stored as the connection's client data,
    // which SQLite frees only when the connection closes, after its last
    // statement. SQLite keeps the statement and its text valid during the call.
    // Counting must never unwind into SQLite.
    unsafe {
        let trace = &*context.cast::<Trace>();
        let handle = statement.cast::<ffi::sqlite3_stmt>();
        let id = statement as usize;
        if event == ffi::SQLITE_TRACE_ROW as c_uint {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                *lock(&trace.rows).entry(id).or_default() += 1;
            }));
            return 0;
        }
        // Read and reset, so a reused statement isn't counted twice.
        let status = |counter: c_int| {
            u64::from(ffi::sqlite3_stmt_status(handle, counter, 1).unsigned_abs())
        };
        let reads = StatementReads {
            fullscan_steps: status(ffi::SQLITE_STMTSTATUS_FULLSCAN_STEP),
            vm_steps: status(ffi::SQLITE_STMTSTATUS_VM_STEP),
            ..StatementReads::default()
        };
        let sql = ffi::sqlite3_sql(handle);
        if !sql.is_null() {
            let sql = CStr::from_ptr(sql).to_string_lossy();
            let _ = catch_unwind(AssertUnwindSafe(|| trace.finished(id, &sql, reads)));
        }
    }
    0
}

/// Called by SQLite once, when a counted connection closes.
unsafe extern "C" fn release(context: *mut c_void) {
    // SAFETY: `context` came from `Box::into_raw` in `attach_to`, and SQLite
    // passes it here once. No statement is left to trace.
    drop(unsafe { Box::from_raw(context.cast::<Trace>()) });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn labels_leave_out_chats_and_parameter_counts() {
        let hash = "0123456789abcdef0123456789abcdef";
        assert_eq!(
            normalized(&format!("SELECT a,\n  b FROM Msg_{hash} WHERE c IN (?1,?2,?3,?4)")),
            "SELECT a, b FROM Msg_* WHERE c IN (?1,…,?4)"
        );
        assert_eq!(normalized("SELECT 1 FROM Msg_x"), "SELECT 1 FROM Msg_x");
    }

    /// The counts of a scan follow the table's size and those of a lookup
    /// don't, and the hub's own stores aren't counted.
    #[test]
    fn a_scan_counts_the_rows_it_steps_over() {
        // Its own counts: other tests of this process read the shared ones.
        static OF_THIS_TEST: Mutex<ProfileCounts> = Mutex::new(ProfileCounts {
            opens: BTreeMap::new(),
            statements: BTreeMap::new(),
        });
        let temp = wechat_platform::private_tempdir("profile-counts-").unwrap();
        let fill = |name: &str| {
            let db = Connection::open(temp.path().join(name)).unwrap();
            // SAFETY: the connection is open.
            unsafe { attach_to(db.handle(), &OF_THIS_TEST) };
            db.execute_batch(
                "CREATE TABLE t(id INTEGER PRIMARY KEY, name TEXT);
                 WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<1000)
                 INSERT INTO t(id,name) SELECT i,'name'||i FROM n;",
            )
            .unwrap();
            db
        };
        let db = fill("contact.db");
        let lookup = "SELECT id FROM t WHERE id=?1";
        let scan = "SELECT id FROM t WHERE name=?1";
        for sql in [lookup, scan] {
            let mut statement = db.prepare(sql).unwrap();
            let value: i64 = if sql == lookup {
                statement.query_row([7], |row| row.get(0)).unwrap()
            } else {
                statement.query_row(["name7"], |row| row.get(0)).unwrap()
            };
            assert_eq!(value, 7);
        }
        let count: i64 = db
            .query_row("SELECT count(*) FROM t WHERE name>''", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1000);
        drop(fill("control.sqlite"));

        let counts = lock(&OF_THIS_TEST).clone();
        assert_eq!(counts.opens["contact.db"], 1);
        assert!(!counts.opens.contains_key("control.sqlite"));
        let of = |sql: &str| counts.statements[&format!("contact.db: {sql}")];
        assert_eq!((of(lookup).runs, of(lookup).rows), (1, 1));
        assert_eq!(of(lookup).fullscan_steps, 0);
        assert!(of(lookup).vm_steps < 50);
        let counted = of("SELECT count(*) FROM t WHERE name>''");
        assert_eq!((counted.runs, counted.rows), (1, 1));
        assert_eq!(counted.fullscan_steps, 999);
        assert!(counted.vm_steps > 1000);
    }
}
