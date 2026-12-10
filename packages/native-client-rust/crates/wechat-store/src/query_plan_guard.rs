//! `EXPLAIN QUERY PLAN` guard for every SQL statement executed on `control.sqlite`
//! and `registry.sqlite`.
//!
//! The `#960` trace hook (`store_counts_trace.rs`) records each distinct
//! `(label, sql)` executed on counted connections. Passing those statements to
//! [`check_query_plans`] runs `EXPLAIN QUERY PLAN` against a fresh migrated
//! schema with no `ANALYZE` statistics (so plans are deterministic) and fails
//! on:
//! - `SCAN <table>` for any table not in [`TINY_TABLES`],
//! - any `AUTOMATIC ... INDEX`,
//! - `USE TEMP B-TREE` on queries that touch non-tiny tables, unless the query
//!   is explicitly allowlisted with a documented reason.
use crate::{Database, ExecutedSql, Store};
use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
};

#[path = "query_plan_allowlist.rs"]
mod allowlist;
pub use allowlist::{QueryPlanException, QUERY_PLAN_EXCEPTIONS, TINY_TABLES};

/// One observed SQL statement paired with the database and caller label that
/// executed it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObservedQuery {
    pub database: String,
    pub label: String,
    pub sql: String,
}

impl From<&ExecutedSql> for ObservedQuery {
    fn from(value: &ExecutedSql) -> Self {
        Self {
            database: value.label.database.to_string(),
            label: value.label.to_string(),
            sql: value.sql.clone(),
        }
    }
}

/// One disallowed query plan found by [`check_query_plans`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanFinding {
    pub database: String,
    pub function: String,
    pub label: String,
    pub table: String,
    pub issue: String,
    pub plan: String,
    pub sql: String,
}

impl std::fmt::Display for PlanFinding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "[{}] {} table `{}` in `{}` ({})\n  plan: {}\n  sql:  {}",
            self.issue, self.database, self.table, self.function, self.label, self.plan, self.sql
        )
    }
}

/// Check every observed query against a fresh migrated schema (no `ANALYZE`
/// stats) and return every disallowed `SCAN`, `AUTOMATIC INDEX`, or
/// `USE TEMP B-TREE`.
pub fn check_query_plans(queries: &[ObservedQuery]) -> Result<Vec<PlanFinding>> {
    let temp = wechat_platform::private_tempdir("query-plan-guard-")?;
    let hub = temp.path().join("hub");
    {
        let store = Store::open(&hub)?;
        store.create_account("plan-check")?;
        store.put_runtime("plan-check", "desired", b"connected")?;
        store.close()?;
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let registry_db = Connection::open_with_flags(hub.join("registry.sqlite"), flags)?;
    let control_db =
        Connection::open_with_flags(hub.join("accounts/plan-check/agent/control.sqlite"), flags)?;

    let registry_tables = schema_tables(&registry_db)?;
    let control_tables = schema_tables(&control_db)?;

    let mut source_cache: HashMap<PathBuf, Option<Vec<String>>> = HashMap::new();
    let mut findings = Vec::new();
    let mut seen = BTreeSet::new();

    for query in queries {
        let sql = strip_leading_comments(&query.sql).trim();
        if sql.is_empty() || is_non_query(sql) {
            continue;
        }
        if !seen.insert((query.database.clone(), query.label.clone(), sql.to_owned())) {
            continue;
        }
        let (db, tables) = match query.database.as_str() {
            "registry.sqlite" => (&registry_db, &registry_tables),
            "control.sqlite" => (&control_db, &control_tables),
            other => {
                findings.push(PlanFinding {
                    database: other.to_owned(),
                    function: resolve_function(&query.label, &mut source_cache),
                    label: query.label.clone(),
                    table: "-".into(),
                    issue: "UNKNOWN_DATABASE".into(),
                    plan: format!("unrecognized database `{other}`"),
                    sql: sql.to_owned(),
                });
                continue;
            }
        };
        let function = resolve_function(&query.label, &mut source_cache);
        let plan_rows = match explain_plan(db, sql) {
            Ok(rows) => rows,
            Err(error) => {
                findings.push(PlanFinding {
                    database: query.database.clone(),
                    function,
                    label: query.label.clone(),
                    table: "-".into(),
                    issue: "EXPLAIN_FAILED".into(),
                    plan: error.to_string(),
                    sql: sql.to_owned(),
                });
                continue;
            }
        };
        let aliases = extract_table_aliases(sql, tables);
        let referenced = referenced_tables(sql, tables);
        let all_tiny = !referenced.is_empty()
            && referenced
                .iter()
                .all(|table| is_tiny_table(&query.database, table));
        let full_plan = plan_rows.join(" | ");
        let mut emitted = BTreeSet::new();

        for detail in &plan_rows {
            if detail.contains("AUTOMATIC ") && detail.contains("INDEX") {
                let table =
                    extract_plan_table(detail, tables, &aliases).unwrap_or_else(|| "-".into());
                if emitted.insert(("AUTOMATIC_INDEX", table.clone())) {
                    findings.push(PlanFinding {
                        database: query.database.clone(),
                        function: function.clone(),
                        label: query.label.clone(),
                        table,
                        issue: "AUTOMATIC_INDEX".into(),
                        plan: full_plan.clone(),
                        sql: sql.to_owned(),
                    });
                }
                continue;
            }
            if let Some(scanned) = extract_scan_table(detail, tables, &aliases) {
                if !is_tiny_table(&query.database, &scanned)
                    && !is_allowlisted(&query.database, &function, "SCAN", sql)
                    && emitted.insert(("SCAN", scanned.clone()))
                {
                    findings.push(PlanFinding {
                        database: query.database.clone(),
                        function: function.clone(),
                        label: query.label.clone(),
                        table: scanned,
                        issue: "SCAN".into(),
                        plan: full_plan.clone(),
                        sql: sql.to_owned(),
                    });
                }
            }
            if detail.contains("USE TEMP B-TREE")
                && !all_tiny
                && !is_allowlisted(&query.database, &function, "USE_TEMP_BTREE", sql)
            {
                let table = referenced
                    .iter()
                    .find(|t| !is_tiny_table(&query.database, t))
                    .cloned()
                    .unwrap_or_else(|| "-".into());
                if emitted.insert(("USE_TEMP_BTREE", table.clone())) {
                    findings.push(PlanFinding {
                        database: query.database.clone(),
                        function: function.clone(),
                        label: query.label.clone(),
                        table,
                        issue: "USE_TEMP_BTREE".into(),
                        plan: full_plan.clone(),
                        sql: sql.to_owned(),
                    });
                }
            }
        }
    }
    Ok(findings)
}

/// Convenience helper for Rust store tests using [`crate::StoreCounts`].
pub fn check_executed_sql(executed: &BTreeSet<ExecutedSql>) -> Result<Vec<PlanFinding>> {
    let observed: Vec<ObservedQuery> = executed.iter().map(ObservedQuery::from).collect();
    check_query_plans(&observed)
}

/// Convert [`Database`] + caller into an [`ObservedQuery`].
pub fn observed_query(database: Database, label: &str, sql: &str) -> ObservedQuery {
    ObservedQuery {
        database: database.to_string(),
        label: label.to_owned(),
        sql: sql.to_owned(),
    }
}

fn schema_tables(db: &Connection) -> Result<HashSet<String>> {
    let mut stmt = db.prepare("SELECT name FROM sqlite_schema WHERE type='table'")?;
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<HashSet<_>>>()?;
    Ok(rows)
}

fn explain_plan(db: &Connection, sql: &str) -> Result<Vec<String>> {
    let mut stmt = db
        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .with_context(|| format!("prepare EXPLAIN QUERY PLAN for `{sql}`"))?;
    let nulls = vec![rusqlite::types::Value::Null; stmt.parameter_count()];
    let rows = stmt
        .query_map(rusqlite::params_from_iter(nulls), |r| r.get::<_, String>(3))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

fn is_tiny_table(database: &str, table: &str) -> bool {
    TINY_TABLES
        .iter()
        .any(|(db, name, _)| (*db == "*" || *db == database) && name.eq_ignore_ascii_case(table))
}

fn is_allowlisted(database: &str, function: &str, issue: &str, sql: &str) -> bool {
    QUERY_PLAN_EXCEPTIONS.iter().any(|entry| {
        (entry.database == "*" || entry.database == database)
            && (entry.function == "*" || entry.function == function)
            && entry.issue == issue
            && sql.contains(entry.sql_contains)
    })
}

fn strip_leading_comments(mut sql: &str) -> &str {
    loop {
        sql = sql.trim_start();
        if let Some(rest) = sql.strip_prefix("--") {
            sql = rest.split_once('\n').map_or("", |(_, tail)| tail);
        } else if let Some(rest) = sql.strip_prefix("/*") {
            sql = rest.split_once("*/").map_or("", |(_, tail)| tail);
        } else {
            return sql;
        }
    }
}

fn is_non_query(sql: &str) -> bool {
    let Some(first) = sql
        .split(|c: char| c.is_ascii_whitespace() || c == ';')
        .find(|w| !w.is_empty())
    else {
        return true;
    };
    matches!(
        first.to_ascii_uppercase().as_str(),
        "BEGIN"
            | "COMMIT"
            | "END"
            | "ROLLBACK"
            | "SAVEPOINT"
            | "RELEASE"
            | "PRAGMA"
            | "VACUUM"
            | "CREATE"
            | "ALTER"
            | "DROP"
            | "ANALYZE"
            | "EXPLAIN"
    )
}

/// Extract `alias -> real_table` mappings from `FROM <table> [AS] <alias>` and
/// `JOIN <table> [AS] <alias>` clauses so `SCAN <alias>` never hides a large table.
fn extract_table_aliases(sql: &str, tables: &HashSet<String>) -> BTreeMap<String, String> {
    let tokens = sql_ident_tokens(sql);
    let mut map = BTreeMap::new();
    let mut i = 0;
    while i < tokens.len() {
        let kw = tokens[i].to_ascii_uppercase();
        if matches!(kw.as_str(), "FROM" | "JOIN" | "UPDATE" | "INTO") && i + 1 < tokens.len() {
            let table = unquote(&tokens[i + 1]);
            if tables.contains(table) {
                let mut next = i + 2;
                if next < tokens.len() && tokens[next].eq_ignore_ascii_case("AS") {
                    next += 1;
                }
                if next < tokens.len() {
                    let candidate = unquote(&tokens[next]);
                    if !is_sql_clause_keyword(candidate) {
                        map.insert(candidate.to_owned(), table.to_owned());
                    }
                }
            }
        }
        i += 1;
    }
    map
}

fn referenced_tables(sql: &str, tables: &HashSet<String>) -> BTreeSet<String> {
    let tokens = sql_ident_tokens(sql);
    let mut found = BTreeSet::new();
    for pair in tokens.windows(2) {
        let kw = pair[0].to_ascii_uppercase();
        if matches!(kw.as_str(), "FROM" | "JOIN" | "UPDATE" | "INTO") {
            let candidate = unquote(&pair[1]);
            if tables.contains(candidate)
                || candidate.eq_ignore_ascii_case("sqlite_schema")
                || candidate.eq_ignore_ascii_case("sqlite_master")
            {
                found.insert(candidate.to_owned());
            }
        }
    }
    found
}

fn extract_scan_table(
    detail: &str,
    tables: &HashSet<String>,
    aliases: &BTreeMap<String, String>,
) -> Option<String> {
    let rest = detail.strip_prefix("SCAN ")?;
    if rest.starts_with("CONSTANT ROW") || rest.starts_with("SUBQUERY") {
        return None;
    }
    let token = rest.split_whitespace().next()?;
    let ident = unquote(token);
    if tables.contains(ident)
        || ident.eq_ignore_ascii_case("sqlite_schema")
        || ident.eq_ignore_ascii_case("sqlite_master")
    {
        return Some(ident.to_owned());
    }
    aliases.get(ident).cloned()
}

fn extract_plan_table(
    detail: &str,
    tables: &HashSet<String>,
    aliases: &BTreeMap<String, String>,
) -> Option<String> {
    let rest = detail
        .strip_prefix("SEARCH ")
        .or_else(|| detail.strip_prefix("SCAN "))?;
    let token = rest.split_whitespace().next()?;
    let ident = unquote(token);
    if tables.contains(ident) {
        return Some(ident.to_owned());
    }
    aliases.get(ident).cloned()
}

fn sql_ident_tokens(sql: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = sql.chars().peekable();
    while let Some(&ch) = chars.peek() {
        if ch == '\'' {
            chars.next();
            while let Some(c) = chars.next() {
                if c == '\'' {
                    if chars.peek() == Some(&'\'') {
                        chars.next();
                    } else {
                        break;
                    }
                }
            }
        } else if ch == '"' {
            let mut tok = String::new();
            tok.push(chars.next().unwrap());
            for c in chars.by_ref() {
                tok.push(c);
                if c == '"' {
                    break;
                }
            }
            out.push(tok);
        } else if ch.is_ascii_alphanumeric() || ch == '_' {
            let mut tok = String::new();
            while let Some(&c) = chars.peek() {
                if c.is_ascii_alphanumeric() || c == '_' {
                    tok.push(c);
                    chars.next();
                } else {
                    break;
                }
            }
            out.push(tok);
        } else {
            chars.next();
        }
    }
    out
}

fn unquote(token: &str) -> &str {
    token.trim_matches('"').trim_matches('`')
}

fn is_sql_clause_keyword(word: &str) -> bool {
    matches!(
        word.to_ascii_uppercase().as_str(),
        "WHERE"
            | "SET"
            | "ON"
            | "USING"
            | "JOIN"
            | "LEFT"
            | "RIGHT"
            | "INNER"
            | "OUTER"
            | "CROSS"
            | "ORDER"
            | "GROUP"
            | "LIMIT"
            | "VALUES"
            | "UNION"
            | "INTERSECT"
            | "EXCEPT"
            | "HAVING"
            | "RETURNING"
    )
}

/// Resolve the enclosing Rust `fn <name>` from a `#960` label such as
/// `control.sqlite from crates/wechat-store/src/operations.rs:515:9`.
pub fn resolve_function(label: &str, cache: &mut HashMap<PathBuf, Option<Vec<String>>>) -> String {
    let loc = label
        .strip_prefix("control.sqlite from ")
        .or_else(|| label.strip_prefix("registry.sqlite from "))
        .unwrap_or(label);
    let mut parts = loc.rsplitn(3, ':');
    let _col = parts.next();
    let Some(line_str) = parts.next() else {
        return label.to_owned();
    };
    let Some(path_str) = parts.next() else {
        return label.to_owned();
    };
    let Ok(line_no) = line_str.parse::<usize>() else {
        return label.to_owned();
    };
    let file = resolve_source_path(path_str);
    let lines = cache.entry(file.clone()).or_insert_with(|| {
        std::fs::read_to_string(&file)
            .ok()
            .map(|text| text.lines().map(str::to_owned).collect())
    });
    let Some(lines) = lines.as_ref() else {
        return label.to_owned();
    };
    if line_no == 0 || line_no > lines.len() {
        return label.to_owned();
    }
    for line in lines[..line_no].iter().rev() {
        if let Some(name) = extract_fn_name(line) {
            return name.to_owned();
        }
    }
    label.to_owned()
}

fn resolve_source_path(path_str: &str) -> PathBuf {
    let path = Path::new(path_str);
    if path.is_absolute() && path.exists() {
        return path.to_owned();
    }
    let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")));
    workspace_root.join(path)
}

fn extract_fn_name(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    if trimmed.starts_with("//") {
        return None;
    }
    let idx = trimmed.find("fn ")?;
    if idx > 0 {
        let prev = trimmed.as_bytes()[idx - 1];
        if prev.is_ascii_alphanumeric() || prev == b'_' {
            return None;
        }
    }
    let rest = &trimmed[idx + 3..];
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(rest.len());
    (end > 0).then_some(&rest[..end])
}
