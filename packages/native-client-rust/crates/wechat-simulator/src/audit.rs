//! Read-only storage audit and simulated-time retention runner for stopped
//! `wx-dev` hub workspaces.
use anyhow::{Context, Result};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
};
use wechat_core::Core;
use wechat_simulator::{adapter::SimulatorUpstream, workspace};
use wechat_store::runtime_keys::Growth;

const DAY_SECONDS: i64 = 86_400;

/// Reads each account's `control.sqlite`. Run only while the hub is stopped.
pub(crate) fn audit(root: &Path) -> Result<()> {
    let hub = root.join("hub");
    let (mut admission, mut recovery) = (vec![], vec![]);
    let mut accounts = serde_json::Map::new();
    if hub.is_dir() {
        collect_leftovers(&hub, &mut admission, &mut recovery)?;
        for (id, agent) in account_agent_dirs(&hub)? {
            collect_leftovers(&agent, &mut admission, &mut recovery)?;
            accounts.insert(id, audit_account(&agent)?);
        }
    }
    admission.sort();
    recovery.sort();
    println!(
        "{}",
        json!({
            "accounts": accounts,
            "leftovers": { "admission": admission, "recovery": recovery },
        })
    );
    Ok(())
}

/// Runs bounded retention passes across simulated future day offsets on a
/// stopped hub store, reporting the full audit after each offset.
pub(crate) fn retain(root: &Path, advance_days: &[i64]) -> Result<()> {
    let hub = root.join("hub");
    let mut accounts = serde_json::Map::new();
    if hub.is_dir() {
        let base = wechat_store::unix_seconds();
        for (id, agent) in account_agent_dirs(&hub)? {
            let mut passes = Vec::with_capacity(advance_days.len());
            for &days in advance_days {
                let now = base + days.saturating_mul(DAY_SECONDS);
                let (step, steps, finished, compacted) = run_pass(&hub, &id, now)?;
                let report = audit_account(&agent)?;
                passes.push(json!({
                    "days": days,
                    "finished": finished,
                    "steps": steps,
                    "compacted": compacted,
                    "step": step,
                    "audit": report,
                }));
            }
            accounts.insert(id, Value::Array(passes));
        }
    }
    println!("{}", json!({ "accounts": accounts }));
    Ok(())
}

/// Prints, as JSON by account, the runtime notes and sync replies each account
/// of a running hub still has queued: rows per kind of note that is removed when
/// its work finishes, and staged sync replies not yet applied under
/// `stagedSync`. An account with none has an empty object. Reads as a second
/// process, like `wal-probe`, and writes nothing.
pub(crate) fn queued(root: &Path) -> Result<()> {
    println!("{}", json!(queued_work(root)?));
    Ok(())
}

fn queued_work(root: &Path) -> Result<BTreeMap<String, BTreeMap<String, u64>>> {
    let mut accounts = BTreeMap::new();
    for (id, agent) in account_agent_dirs(&root.join("hub"))? {
        let db = open_read_only(&agent.join("control.sqlite"), "mode=ro")?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        // One read transaction, so a reply that turns into a note between the
        // two reads can't be missing from both.
        let snapshot = db.unchecked_transaction()?;
        let mut work: BTreeMap<String, u64> = wechat_store::audit_runtime(&snapshot)?
            .families
            .into_iter()
            .filter(|(_, usage)| usage.growth == Growth::PerJob.label())
            .map(|(kind, usage)| (kind, usage.rows))
            .collect();
        let staged = staged_sync(&snapshot)?;
        if staged > 0 {
            work.insert("stagedSync".to_owned(), staged);
        }
        accounts.insert(id, work);
    }
    Ok(accounts)
}

fn run_pass(
    hub: &Path,
    account: &str,
    now: i64,
) -> Result<(wechat_store::RetentionStep, usize, bool, bool)> {
    let store = Arc::new(wechat_store::Store::open_existing(hub)?);
    // Offline retention never talks to upstream, but simulator stores require
    // the dev upstream adapter and profile format key to open Core.
    let offline_upstream = Arc::new(SimulatorUpstream::new(
        SocketAddr::from(([127, 0, 0, 1], 1)),
        "offline-retain-unused-token-00000000".into(),
    )?);
    let core = Core::with_upstream(store.clone(), None, offline_upstream)?;
    core.configure_profile_format_key(&[9; 16])?;
    let result = core.run_retention_pass_at(account, now)?;
    drop(core);
    store.close()?;
    Ok(result)
}

fn account_agent_dirs(hub: &Path) -> Result<Vec<(String, PathBuf)>> {
    let directory = hub.join("accounts");
    let mut out = Vec::new();
    if !directory.is_dir() {
        return Ok(out);
    }
    for entry in std::fs::read_dir(&directory)? {
        let entry = entry?;
        let agent = entry.path().join("agent");
        if agent.join("control.sqlite").is_file() {
            out.push((entry.file_name().to_string_lossy().into_owned(), agent));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

fn collect_leftovers(
    directory: &Path,
    admission: &mut Vec<String>,
    recovery: &mut Vec<String>,
) -> Result<()> {
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path().display().to_string();
        if name.starts_with(".sqlite-admission-") {
            admission.push(path);
        } else if name.starts_with(".sqlite-recovery-") {
            recovery.push(path);
        }
    }
    Ok(())
}

fn open_read_only(database: &Path, mode: &str) -> Result<Connection> {
    Ok(Connection::open_with_flags(
        format!("file:{}?{mode}", uri_path(database)),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
            | rusqlite::OpenFlags::SQLITE_OPEN_URI
            | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?)
}

fn staged_sync(db: &Connection) -> Result<u64> {
    Ok(db.query_row(
        "SELECT count(*) FROM apply_intents WHERE state!='projected'",
        [],
        |r| r.get(0),
    )?)
}

fn audit_account(agent: &Path) -> Result<Value> {
    let database = agent.join("control.sqlite");
    let size = |suffix: &str| {
        std::fs::metadata(agent.join(format!("control.sqlite{suffix}"))).map_or(0, |m| m.len())
    };
    let (wal, journal) = (size("-wal"), size("-journal"));
    // With nothing to replay, `immutable` opens without locks or a WAL index.
    // Otherwise read normally so committed log frames count.
    let mode = if wal == 0 && journal == 0 {
        "immutable=1"
    } else {
        "mode=ro"
    };
    let db = open_read_only(&database, mode)?;
    let mut report = serde_json::to_value(wechat_store::audit_runtime(&db)?)?;
    report["fileBytes"] = json!(std::fs::metadata(&database)?.len());
    report["walBytes"] = json!(wal);
    report["journalBytes"] = json!(journal);
    // Staged sync replies, of messages and of Moments, not yet applied.
    report["pendingSync"] = json!(staged_sync(&db)?);
    report["storage"] = serde_json::to_value(wechat_store::read_storage_usage(&db)?)?;
    report["unknownByFamily"] = unknown_by_family(&db)?;
    report["tableBreakdown"] = table_breakdown(&db)?;
    Ok(report)
}

fn unknown_by_family(db: &Connection) -> Result<Value> {
    let mut query = db.prepare("SELECT key, length(key)+length(value) FROM runtime")?;
    let mut rows = query.query([])?;
    let mut grouped: BTreeMap<String, (usize, usize, String)> = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let key: String = row.get(0)?;
        let bytes: i64 = row.get(1)?;
        if matches!(
            wechat_store::runtime_keys::runtime_kind(&key),
            wechat_store::runtime_keys::RuntimeLookup::Unknown
        ) {
            let family = wechat_store::runtime_family_name(&key);
            let entry = grouped.entry(family).or_insert_with(|| (0, 0, key.clone()));
            entry.0 += 1;
            entry.1 += bytes.max(0) as usize;
        }
    }
    let out: BTreeMap<String, Value> = grouped
        .into_iter()
        .map(|(family, (count, bytes, sample))| {
            (
                family,
                json!({ "rows": count, "bytes": bytes, "sample": sample }),
            )
        })
        .collect();
    Ok(json!(out))
}

fn table_breakdown(db: &Connection) -> Result<Value> {
    let media_assets = {
        let mut q = db.prepare(
            "SELECT kind, variant, coalesce(json_extract(metadata_json,'$.state'),''), \
                    CASE WHEN profile_key IS NOT NULL THEN 'profile' \
                         WHEN payload_file IS NOT NULL THEN 'file' \
                         WHEN payload IS NOT NULL THEN 'blob' \
                         ELSE 'none' END, \
                    coalesce(json_extract(metadata_json,'$.officialWriteback'),''), \
                    message_id IS NOT NULL, \
                    count(*), \
                    coalesce(sum(length(metadata_json)+length(plan)+coalesce(length(payload),0)),0) \
             FROM media_assets \
             GROUP BY 1,2,3,4,5,6 ORDER BY 7 DESC, 1, 2",
        )?;
        let rows = q.query_map([], |r| {
            Ok(json!({
                "kind": r.get::<_, String>(0)?,
                "variant": r.get::<_, String>(1)?,
                "state": r.get::<_, String>(2)?,
                "storage": r.get::<_, String>(3)?,
                "officialWriteback": r.get::<_, String>(4)?,
                "hasMessage": r.get::<_, bool>(5)?,
                "rows": r.get::<_, i64>(6)?,
                "bytes": r.get::<_, i64>(7)?,
            }))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let media_jobs = {
        let mut q = db.prepare(
            "SELECT kind, state, count(*), coalesce(sum(length(payload)+length(data_json)),0) \
             FROM media_jobs GROUP BY 1,2 ORDER BY 3 DESC, 1, 2",
        )?;
        let rows = q.query_map([], |r| {
            Ok(json!({
                "kind": r.get::<_, String>(0)?,
                "state": r.get::<_, String>(1)?,
                "rows": r.get::<_, i64>(2)?,
                "bytes": r.get::<_, i64>(3)?,
            }))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let operations = {
        let mut q = db.prepare(
            "SELECT kind, state, count(*), coalesce(sum(length(result_json)),0) \
             FROM operations GROUP BY 1,2 ORDER BY 3 DESC, 1, 2",
        )?;
        let rows = q.query_map([], |r| {
            Ok(json!({
                "kind": r.get::<_, String>(0)?,
                "state": r.get::<_, String>(1)?,
                "rows": r.get::<_, i64>(2)?,
                "bytes": r.get::<_, i64>(3)?,
            }))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    Ok(json!({
        "mediaAssets": media_assets,
        "mediaJobs": media_jobs,
        "operations": operations,
    }))
}

/// Run `EXPLAIN QUERY PLAN` guard on JSON-encoded observed queries from `/wx-dev/counts`.
pub(crate) fn check_plans(file: &Path) -> Result<()> {
    let raw = fs::read_to_string(file)
        .with_context(|| format!("failed to read observed queries from {}", file.display()))?;
    let queries: Vec<wechat_store::query_plan_guard::ObservedQuery> = serde_json::from_str(&raw)?;
    let findings = wechat_store::query_plan_guard::check_query_plans(&queries)?;
    println!(
        "{}",
        serde_json::to_string(&json!({
            "checked": queries.len(),
            "findings": findings,
        }))?
    );
    if !findings.is_empty() {
        let report = findings
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        anyhow::bail!("disallowed SQLite query plan(s):\n{report}");
    }
    Ok(())
}

/// Seed a stopped account's `control.sqlite` with synthetic `#1209`-scale rows
/// across `runtime`, `media_assets`, `media_jobs`, `media_sources`,
/// `apply_intents`, and `operations` so the large-store soak verifies indexed
/// queries under realistic table sizes, and fill the profile's message
/// sync position store of `username`.
pub(crate) fn seed_large(
    root: &Path,
    account: &str,
    username: &str,
    runtime_rows: usize,
    media_rows: usize,
) -> Result<()> {
    let _lease = workspace::lease(root, "hub")?;
    let hub = workspace::hub_directory(root)?;
    let db_path = hub
        .join("accounts")
        .join(account)
        .join("agent/control.sqlite");
    anyhow::ensure!(
        db_path.exists(),
        "account control database not found at {}",
        db_path.display()
    );
    let mut db = Connection::open(&db_path)?;
    // Use a future timestamp so retention passes during the large-store soak
    // leave the seeded backlog intact while normal activity runs against it.
    let now = "2099-01-01T00:00:00+00:00";
    let tx = db.transaction()?;
    {
        let mut ins_rt = tx.prepare("INSERT OR IGNORE INTO runtime(key,value) VALUES(?1,?2)")?;
        let payload = [b'x'; 48];
        for i in 0..runtime_rows {
            let key = match i % 5 {
                0 => format!("projected:seed-{i:07}:0"),
                1 => format!("event:message:seed-{i:07}"),
                2 => format!("incoming-group-receipt:{i:064x}"),
                3 => format!("metadata-wire:{i:064x}"),
                _ => format!("sync-control:projected:seed-{i:07}:0"),
            };
            ins_rt.execute(rusqlite::params![key, payload.as_slice()])?;
        }
        let mut ins_ma = tx.prepare(
            "INSERT OR IGNORE INTO media_assets(\
                id,message_id,variant,kind,metadata_json,plan,payload,\
                updated_at,payload_file,profile_key\
             ) VALUES(?1,?2,'original','image',?3,x'01',NULL,?4,NULL,'seed-profile')",
        )?;
        let mut ins_mj = tx.prepare(
            "INSERT OR IGNORE INTO media_jobs(\
                id,idempotency_key,request_hash,kind,state,phase,attempts,\
                cancel_requested,retryable,error_code,data_json,payload,\
                created_at,updated_at\
             ) VALUES(?1,?2,'seed-hash','download','available','done',1,0,0,NULL,'{}',x'01',?3,?3)",
        )?;
        let mut ins_ai = tx.prepare(
            "INSERT OR IGNORE INTO apply_intents(id,payload,state,created_at,stream) \
             VALUES(?1,x'','projected',?2,'message')",
        )?;
        for i in 0..media_rows {
            let id = format!("seed_asset_{i:016x}");
            let msg = format!("seed_msg_{i:016x}");
            let meta = format!(
                r#"{{"id":"{id}","accountId":"{account}","messageId":"{msg}","kind":"image","variant":"original","state":"available","officialWriteback":"complete"}}"#
            );
            ins_ma.execute(rusqlite::params![id, msg, meta, now])?;
            ins_mj.execute(rusqlite::params![
                format!("seed_job_{i:016x}"),
                format!("download:{id}"),
                now
            ])?;
            ins_ai.execute(rusqlite::params![format!("seed_batch_{i:016x}"), now])?;
        }
        let op_rows = media_rows / 2;
        let mut ins_op = tx.prepare(
            "INSERT OR IGNORE INTO operations(id,kind,state,result_json,created_at,updated_at) \
             VALUES(?1,'sync','succeeded','{}',?2,?2)",
        )?;
        for i in 0..op_rows {
            ins_op.execute(rusqlite::params![format!("seed_op_{i:016x}"), now])?;
        }
        let src_rows = (media_rows / 4).max(1_000);
        let mut ins_ms = tx.prepare(
            "INSERT OR IGNORE INTO media_sources(\
                id,name,media_type,byte_length,sha256,payload,created_at,payload_file\
             ) VALUES(?1,'seed.bin','application/octet-stream',0,'',x'',?2,'seed.bin')",
        )?;
        for i in 0..src_rows {
            ins_ms.execute(rusqlite::params![format!("seed-src:{i:016x}"), now])?;
        }
    }
    tx.commit()?;
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
    drop(db);
    crate::position_seed::fill(&hub, account, username)?;
    println!(
        "{}",
        json!({
            "account": account,
            "runtimeRows": runtime_rows,
            "mediaRows": media_rows,
        })
    );
    Ok(())
}

/// Percent-encodes the characters a SQLite URI path treats specially.
fn uri_path(path: &Path) -> String {
    let mut out = String::new();
    for c in path.display().to_string().chars() {
        match c {
            '%' | '?' | '#' | ' ' => out.push_str(&format!("%{:02X}", c as u32)),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `scripts/smoke/soak.mjs` waits for this kind by name (`GROUP_REFRESH`),
    /// and a renamed kind would make that wait pass at once.
    #[test]
    fn queued_names_a_waiting_group_refresh_and_leaves_out_finished_work() {
        let temp = wechat_platform::private_tempdir("wx-dev-queued-").unwrap();
        let store = wechat_store::Store::open(&temp.path().join("hub")).unwrap();
        store.create_account("one").unwrap();
        let hash = "ab".repeat(32);
        let pending = format!("incoming-group-pending:{hash}");
        let superseded = format!("incoming-group-superseded:{hash}:1");
        store.put_runtime("one", &superseded, b"{}").unwrap();
        assert!(queued_work(temp.path()).unwrap()["one"].is_empty());

        store.put_runtime("one", &pending, b"{}").unwrap();
        let work = queued_work(temp.path()).unwrap();
        let expected = BTreeMap::from([("incoming-group-pending:<sha256>".to_owned(), 1)]);
        assert_eq!(work["one"], expected);
    }
}
