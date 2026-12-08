use super::*;
use rusqlite::OptionalExtension;
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};
use wechat_error::codes;
#[path = "logout.rs"]
mod logout;

pub(crate) fn migrate(db: &mut Connection) -> Result<()> {
    let tx = db.transaction()?;
    tx.execute_batch(include_str!(
        "../migrations/registry/V002__account_settings_tokens.sql"
    ))?;
    tx.commit()?;
    Ok(())
}
/// The account `control.sqlite` schema version after every migration.
pub const ACCOUNT_SCHEMA_VERSION: i64 = 16;
/// One sync batch to stage, and where it came from.
struct SyncStage<'a> {
    id: &'a str,
    payload: &'a [u8],
    received_cursor: &'a [u8],
    stream: &'a str,
    /// Live or catchup, for a message batch fresh in this call.
    origin: Option<&'a str>,
}
pub fn unix_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub cursor: String,
    pub kind: String,
    pub data: Value,
    pub created_at: String,
}
fn event_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Event> {
    let raw: String = r.get(2)?;
    Ok(Event {
        cursor: r.get::<_, i64>(0)?.to_string(),
        kind: r.get(1)?,
        data: serde_json::from_str(&raw).unwrap_or(Value::Null),
        created_at: r.get(3)?,
    })
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Operation {
    pub id: String,
    pub account_id: String,
    pub kind: String,
    pub state: String,
    pub result: Value,
    pub created_at: String,
    pub updated_at: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendIntent {
    pub id: String,
    pub account_id: String,
    pub destination: String,
    pub state: String,
    pub client_id: String,
    pub server_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_message_id: Option<String>,
    pub error_code: Option<String>,
    pub created_at: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessToken {
    pub id: String,
    pub name: String,
    #[serde(skip)]
    pub digest: String,
    pub accounts: Vec<String>,
    pub scopes: Vec<String>,
    pub expires_at: Option<i64>,
    pub revoked: bool,
}

impl Store {
    pub fn issue_token(
        &self,
        name: &str,
        digest: &str,
        accounts: &[String],
        scopes: &[String],
        expires_at: Option<i64>,
    ) -> Result<AccessToken> {
        if name.is_empty()
            || name.len() > 128
            || accounts.is_empty()
            || accounts.len() > 100
            || scopes.is_empty()
            || scopes.iter().any(|s| {
                !matches!(
                    s.as_str(),
                    "read" | "media" | "send" | "read-state" | "login" | "admin" | "calls"
                )
            })
        {
            bail!("invalid token grants");
        }
        if expires_at.is_some_and(|t| t <= unix_seconds()) {
            bail!("token expiry must be in the future");
        }
        for account in accounts {
            if account != "*" {
                self.account(account)?;
            }
        }
        let token = AccessToken {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.into(),
            digest: digest.into(),
            accounts: accounts.to_vec(),
            scopes: scopes.to_vec(),
            expires_at,
            revoked: false,
        };
        let db = self.registry()?;
        db.execute(
            "INSERT INTO access_tokens VALUES(?1,?2,?3,?4,?5,?6,0)",
            params![
                token.id,
                token.name,
                token.digest,
                serde_json::to_string(accounts)?,
                serde_json::to_string(scopes)?,
                expires_at
            ],
        )?;
        Ok(token)
    }
    pub fn access_tokens(&self) -> Result<Vec<AccessToken>> {
        let db = self.registry()?;
        let mut q=db.prepare("SELECT id,name,digest,accounts_json,scopes_json,expires_at,revoked FROM access_tokens ORDER BY id")?;
        let rows = q.query_map([], |r| {
            let a: String = r.get(3)?;
            let s: String = r.get(4)?;
            Ok(AccessToken {
                id: r.get(0)?,
                name: r.get(1)?,
                digest: r.get(2)?,
                accounts: serde_json::from_str(&a).unwrap_or_default(),
                scopes: serde_json::from_str(&s).unwrap_or_default(),
                expires_at: r.get(5)?,
                revoked: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn revoke_token(&self, id: &str) -> Result<bool> {
        let db = self.registry()?;
        Ok(db.execute("UPDATE access_tokens SET revoked=1 WHERE id=?1", [id])? > 0)
    }
    pub fn create_account(&self, id: &str) -> Result<Account> {
        self.create_account_with_alias(id, None)
    }
    pub fn create_account_with_alias(&self, id: &str, alias: Option<&str>) -> Result<Account> {
        let target = self.account_dir(id)?;
        let parent = target.parent().unwrap();
        private_dir(parent)?;
        let stage = wechat_platform::private_tempdir_in(parent, ".account-")?;
        private_dir(&stage.path().join("profile"))?;
        self.register(
            id,
            "managed",
            &target.join("profile"),
            Some((
                stage,
                copy::Manifest {
                    schema_version: 1,
                    entries: vec![],
                },
            )),
            alias,
        )
    }
    pub fn keys_file(&self, id: &str) -> Result<Option<PathBuf>> {
        let mut db = self.registry()?;
        db.require_registered(id)?;
        let mut stmt = db.prepare("SELECT keys_file FROM account_settings WHERE account_id=?1")?;
        let mut rows = stmt.query([id])?;
        Ok(rows
            .next()?
            .and_then(|r| r.get::<_, Option<String>>(0).ok().flatten())
            .map(PathBuf::from))
    }
    pub fn set_keys_file(&self, id: &str, path: &Path) -> Result<()> {
        self.account(id)?;
        let path = fs::canonicalize(path)?;
        let m = fs::symlink_metadata(&path)?;
        if !m.is_file() || !wechat_platform::private_path(&path)? {
            bail!("keys file must be an owner-only regular file");
        }
        let mut db = self.registry()?;
        db.require_registered(id)?;
        db.execute("INSERT INTO account_settings(account_id,keys_file) VALUES(?1,?2) ON CONFLICT(account_id) DO UPDATE SET keys_file=excluded.keys_file",params![id,path.to_str().context("keys path must be UTF-8")?])?;
        Ok(())
    }
    pub(crate) fn is_fatal_control_error(error: &anyhow::Error) -> bool {
        error.chain().any(|cause| {
            cause.is::<std::io::Error>()
                || matches!(
                    cause.downcast_ref::<rusqlite::Error>(),
                    Some(rusqlite::Error::SqliteFailure(err, _))
                        if matches!(
                            err.code,
                            rusqlite::ErrorCode::DatabaseCorrupt
                                | rusqlite::ErrorCode::NotADatabase
                                | rusqlite::ErrorCode::SystemIoFailure
                                | rusqlite::ErrorCode::DiskFull
                                | rusqlite::ErrorCode::CannotOpen
                                | rusqlite::ErrorCode::ReadOnly
                        )
                )
        })
    }
    #[track_caller]
    pub(crate) fn control<T>(
        &self,
        id: &str,
        f: impl FnOnce(&mut Connection) -> Result<T>,
    ) -> Result<T> {
        let _scope = crate::store_counts::scope(std::panic::Location::caller());
        if let Some((account, db)) = &self.snapshot {
            anyhow::ensure!(account == id, "read snapshot account mismatch");
            let mut guard = db
                .lock()
                .map_err(|_| anyhow::anyhow!("read snapshot unavailable"))?;
            let db = guard.as_mut().context("store is closed")?;
            return f(db);
        }
        // Serialize sidecar operations through the store lock as well as SQLite.
        let mut guard = self.registry()?;
        // Check under the registry lock, which `remove_account` holds from its
        // pending-work check to its commit, so a removal can't race this call.
        // It reads the copy of the active accounts kept in `registry`.
        guard.require_registered(id)?;
        let path = self.account_dir(id)?.join("agent/control.sqlite");
        let m = fs::symlink_metadata(&path)?;
        if !m.is_file() || !wechat_platform::private_path(&path)? {
            bail!("invalid account sidecar permissions");
        }
        let mut admitted = self
            .admitted
            .lock()
            .map_err(|_| anyhow::anyhow!("database admission lock poisoned"))?;
        let mut controls = self
            .controls
            .lock()
            .map_err(|_| anyhow::anyhow!("control connection cache lock poisoned"))?;
        let unchanged = admitted
            .get(&path)
            .and_then(|known| known.unchanged(&path).ok())
            .unwrap_or(false);
        let cached = if unchanged {
            controls.remove(&path)
        } else {
            admitted.remove(&path);
            if let Some(stale) = controls.remove(&path) {
                Self::close_without_checkpoint(stale);
            }
            None
        };
        let mut db = match cached {
            // The connection was prepared when it was opened. Only
            // `prepare_account` changes the schema version, and any change to
            // the file family since this connection's last call, from another
            // process or connection, would have failed the admission check
            // above and opened it again, so its schema is still current.
            Some(db) => db,
            None => {
                crate::admission::open_prepared(
                    &path,
                    &self.counted(crate::Database::Control),
                    Some(&admitted),
                    ACCOUNT_SCHEMA_VERSION,
                    Self::prepare_account,
                )?
                .0
            }
        };
        let result = f(&mut db);
        let keep = match &result {
            Ok(_) => true,
            Err(error) => db.is_autocommit() && !Self::is_fatal_control_error(error),
        };
        if keep {
            // Evict before `admission::remember` so the evicted account's admission
            // snapshot is still present for `Family::unchanged` verification.
            if controls.len() >= 64 && !controls.contains_key(&path) {
                if let Some((evicted_path, evicted)) = controls.pop_first() {
                    let _ = Self::close_cached_control(&evicted_path, evicted, &mut admitted);
                }
            }
            if let Err(error) = crate::admission::remember(&mut admitted, &path) {
                // On-disk family may have changed or vanished during the call; avoid
                // checkpointing or unlinking companions before closing.
                admitted.remove(&path);
                Self::close_without_checkpoint(db);
                if result.is_ok() {
                    return Err(error);
                }
                return result;
            }
            controls.insert(path, db);
        } else {
            admitted.remove(&path);
            // A SQLite/I/O error or open transaction may indicate corruption or
            // mid-call tampering; avoid checkpointing or unlinking companions.
            Self::close_without_checkpoint(db);
            if wechat_platform::use_current_user_default_owner().is_err() {
                let _ = crate::admission::reclaim_companions(&path);
            }
        }
        result
    }
    pub(crate) fn prepare_account(db: &mut Connection) -> Result<()> {
        db.busy_timeout(std::time::Duration::from_secs(2))?;
        let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if !(1..=ACCOUNT_SCHEMA_VERSION).contains(&version) {
            bail!("unsupported account sidecar schema");
        }
        if version == 1 {
            let tx = db.transaction()?;
            tx.execute_batch(include_str!("../migrations/account/V002__operations.sql"))?;
            tx.commit()?;
        }
        if version < 3 {
            let tx = db.transaction()?;
            tx.execute_batch(include_str!("../migrations/account/V003__media_jobs.sql"))?;
            tx.commit()?;
        }
        if version < 4 {
            let tx = db.transaction()?;
            tx.execute_batch(include_str!(
                "../migrations/account/V004__pagination_views.sql"
            ))?;
            tx.commit()?;
        }
        if version < 5 {
            let tx = db.transaction()?;
            tx.execute_batch(include_str!(
                "../migrations/account/V005__message_recalls.sql"
            ))?;
            tx.commit()?;
        }
        if version < 6 {
            let tx = db.transaction()?;
            tx.execute_batch(include_str!(
                "../migrations/account/V006__outgoing_recalls.sql"
            ))?;
            tx.commit()?;
        }
        if version < 7 {
            let tx = db.transaction()?;
            tx.execute_batch(include_str!(
                "../migrations/account/V007__group_mutations.sql"
            ))?;
            tx.commit()?;
        }
        if version < 8 {
            let tx = db.transaction()?;
            tx.execute_batch(include_str!("../migrations/account/V008__contact_sync.sql"))?;
            tx.commit()?;
        }
        if version < 9 {
            let tx = db.transaction()?;
            tx.execute_batch(include_str!("../migrations/account/V009__call_actions.sql"))?;
            tx.commit()?;
        }
        if version < 10 {
            let tx = db.transaction()?;
            tx.execute_batch(include_str!(
                "../migrations/account/V010__call_request_context.sql"
            ))?;
            tx.commit()?;
        }
        if version < 11 {
            let tx = db.transaction()?;
            tx.execute_batch(include_str!(
                "../migrations/account/V011__call_non_submission.sql"
            ))?;
            tx.commit()?;
        }
        if version < 12 {
            let tx = db.transaction()?;
            tx.execute_batch(include_str!(
                "../migrations/account/V012__call_local_closure.sql"
            ))?;
            tx.commit()?;
        }
        if version < 13 {
            let tx = db.transaction()?;
            tx.execute_batch(include_str!("../migrations/account/V013__media_files.sql"))?;
            tx.commit()?;
        }
        if version < 14 {
            let tx = db.transaction()?;
            tx.execute_batch(include_str!(
                "../migrations/account/V014__contact_mutations.sql"
            ))?;
            tx.commit()?;
        }
        if version < 15 {
            let tx = db.transaction()?;
            tx.execute_batch(include_str!("../migrations/account/V015__retired_keys.sql"))?;
            tx.commit()?;
        }
        if version < 16 {
            let tx = db.transaction()?;
            tx.execute_batch(include_str!(
                "../migrations/account/V016__message_forwards.sql"
            ))?;
            tx.commit()?;
        }
        Ok(())
    }
    pub fn protected_state_exists(&self) -> Result<bool> {
        for account in self.accounts()? {
            if self.control(&account.id,|db|Ok(db.query_row("SELECT (SELECT count(*) FROM runtime WHERE key NOT GLOB 'retention-day:*')+(SELECT count(*) FROM outbox)+(SELECT count(*) FROM apply_intents)+(SELECT count(*) FROM media_sources)+(SELECT count(*) FROM media_jobs)+(SELECT count(*) FROM media_assets)+(SELECT count(*) FROM pagination_views)+(SELECT count(*) FROM message_recalls)+(SELECT count(*) FROM outgoing_recalls)+(SELECT count(*) FROM group_mutations)+(SELECT count(*) FROM contact_mutations)+(SELECT count(*) FROM message_forwards)+(SELECT count(*) FROM call_sessions)+(SELECT count(*) FROM call_actions)",[],|r|r.get::<_,i64>(0))?>0))? {return Ok(true);}
        }
        Ok(false)
    }
    pub fn runtime(&self, id: &str, key: &str) -> Result<Option<Vec<u8>>> {
        self.control(id, |db| {
            let mut q = db.prepare("SELECT value FROM runtime WHERE key=?1")?;
            let mut rows = q.query([key])?;
            Ok(match rows.next()? {
                Some(r) => Some(r.get(0)?),
                None => None,
            })
        })
    }
    /// Read a page of operational markers in one account-local query.
    pub fn runtime_keys(
        &self,
        id: &str,
        keys: &[String],
    ) -> Result<std::collections::BTreeSet<String>> {
        anyhow::ensure!(
            keys.len() <= 500 && keys.iter().all(|key| key.len() <= 1024),
            codes::INVALID_RUNTIME_QUERY
        );
        if keys.is_empty() {
            return Ok(Default::default());
        }
        self.control(id, |db| {
            let placeholders = vec!["?"; keys.len()].join(",");
            let mut query = db.prepare(&format!(
                "SELECT key FROM runtime WHERE key IN ({placeholders})"
            ))?;
            let rows = query.query_map(rusqlite::params_from_iter(keys), |row| row.get(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }
    pub fn put_runtime(&self, id: &str, key: &str, value: &[u8]) -> Result<()> {
        // A key this long is a bug, such as a key that grows on each retry.
        anyhow::ensure!(
            key.len() <= crate::MAX_RUNTIME_KEY,
            codes::RUNTIME_KEY_TOO_LONG
        );
        self.control(id,|db|{db.execute("INSERT INTO runtime VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",params![key,value])?;Ok(())})
    }
    /// Remove a runtime note. Counted under the caller's line (#960). A note
    /// that isn't there takes no write lock (#988).
    #[track_caller]
    pub fn clear_runtime(&self, id: &str, key: &str) -> Result<()> {
        self.control(id, |db| {
            let sql = "SELECT EXISTS(SELECT 1 FROM runtime WHERE key=?1)";
            if db.query_row(sql, [key], |r| r.get(0))? {
                db.execute("DELETE FROM runtime WHERE key=?1", [key])?;
            }
            Ok(())
        })
    }
    pub fn runtime_prefix(
        &self,
        account: &str,
        prefix: &str,
        limit: usize,
    ) -> Result<Vec<(String, Vec<u8>)>> {
        anyhow::ensure!(
            !prefix.is_empty() && prefix.len() <= 100 && (1..=100).contains(&limit),
            codes::INVALID_RUNTIME_QUERY
        );
        self.control(account, |db| {
            let mut query = db.prepare("SELECT key,value FROM runtime WHERE substr(key,1,length(?1))=?1 ORDER BY key LIMIT ?2")?;
            let rows = query.query_map(params![prefix, limit as i64], |row| Ok((row.get(0)?, row.get(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }
    /// Queued BigXml expansion jobs, ordered oldest first, without starving behind backoff keys.
    pub fn big_xml_jobs(&self, account: &str) -> Result<Vec<(String, Vec<u8>)>> {
        self.control(account, |db| {
            let mut query = db.prepare(
                "SELECT key,value FROM runtime WHERE substr(key,1,15)='big-xml-expand:' ORDER BY rowid LIMIT 1000",
            )?;
            let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }
    pub fn append_event(&self, id: &str, kind: &str, data: &Value) -> Result<Event> {
        self.control(id, |db| {
            let tx = db.transaction()?;
            let seq: i64 =
                tx.query_row("SELECT COALESCE(MAX(sequence),0)+1 FROM events", [], |r| {
                    r.get(0)
                })?;
            let now = chrono::Utc::now().to_rfc3339();
            tx.execute(
                "INSERT INTO events VALUES(?1,?2,?3,?4)",
                params![seq, kind, serde_json::to_string(data)?, now],
            )?;
            crate::trim_events(&tx)?;
            tx.commit()?;
            Ok(Event {
                cursor: seq.to_string(),
                kind: kind.into(),
                data: data.clone(),
                created_at: now,
            })
        })
    }
    pub fn events(&self, id: &str, after: i64, limit: usize) -> Result<Vec<Event>> {
        self.control(id,|db|{
        if after<0 || !(1..=200).contains(&limit) {bail!("invalid event cursor/limit");}
        let earliest:Option<i64>=db.query_row("SELECT MIN(sequence) FROM events",[],|r|r.get(0))?;
        if earliest.is_some_and(|first|after<first-1) {bail!(codes::EVENT_CURSOR_EXPIRED);}
        let mut q=db.prepare("SELECT sequence,kind,data_json,created_at FROM events WHERE sequence>?1 ORDER BY sequence LIMIT ?2")?;
        let rows=q.query_map(params![after,limit as i64],event_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    })
    }
    /// The newest `limit` retained events, oldest first. It takes no cursor,
    /// so it reads the end of the log even when cursor 0 has expired.
    pub fn newest_events(&self, id: &str, limit: usize) -> Result<Vec<Event>> {
        self.control(id, |db| {
            if !(1..=200).contains(&limit) {
                bail!("invalid event cursor/limit");
            }
            let mut q = db.prepare(
                "SELECT sequence,kind,data_json,created_at FROM \
                 (SELECT * FROM events ORDER BY sequence DESC LIMIT ?1) ORDER BY sequence",
            )?;
            let rows = q.query_map([limit as i64], event_row)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }
    pub fn acknowledge(&self, id: &str, consumer: &str, cursor: i64) -> Result<()> {
        self.control(id,|db|{
        if consumer.is_empty() || consumer.len()>128 || cursor<0 {bail!("invalid consumer acknowledgement");}
        let latest:i64=db.query_row("SELECT COALESCE(MAX(sequence),0) FROM events",[],|r|r.get(0))?;
        if cursor>latest {bail!("cannot acknowledge a future cursor");}
        db.execute("INSERT INTO consumer_offsets VALUES(?1,?2) ON CONFLICT(consumer_id) DO UPDATE SET sequence=MAX(sequence,excluded.sequence)",params![consumer,cursor])?;Ok(())
    })
    }
    pub fn save_operation(&self, op: &Operation) -> Result<()> {
        self.control(&op.account_id,|db|{
            let tx=db.transaction()?;
            let changed=tx.execute("INSERT INTO operations VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(id) DO UPDATE SET state=excluded.state,result_json=excluded.result_json,updated_at=excluded.updated_at WHERE operations.state NOT IN ('cancelled','succeeded','failed','expired','rejected','needs_login','needs_review') OR operations.state=excluded.state",params![op.id,op.kind,op.state,serde_json::to_string(&op.result)?,op.created_at,op.updated_at])?;
            if changed==1 {
                tx.execute("INSERT INTO events(kind,data_json,created_at)VALUES('operation.updated',?1,?2)",params![serde_json::to_string(&serde_json::json!({"id":op.id,"state":op.state,"kind":op.kind}))?,op.updated_at])?;
                crate::trim_events(&tx)?;
            }
            tx.commit()?;Ok(())
        })
    }
    pub fn operation(&self, account: &str, id: &str) -> Result<Operation> {
        self.control(account,|db|{
        let row=db.query_row("SELECT kind,state,result_json,created_at,updated_at FROM operations WHERE id=?1",[id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?))).map_err(anyhow::Error::from);
        let (kind,state,result,created,updated)=crate::retention::expired_if_missing(db,crate::retention::OPERATION_ID,id,row)?;
        Ok(Operation {id:id.into(),account_id:account.into(),kind,state,result:serde_json::from_str(&result)?,created_at:created,updated_at:updated})
    })
    }
    /// A restarted owner cannot continue the previous process's network tasks.
    /// Staged profile receipts are recovered separately; no RPC is replayed here.
    pub fn recover_interrupted_operations(&self, account: &str) -> Result<usize> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            let rows = {
                let mut query = tx.prepare("SELECT id,kind FROM operations WHERE kind IN ('login','metadata','sync','media-writeback') AND state NOT IN ('cancelled','succeeded','failed','expired','rejected','needs_login','needs_review')")?;
                let rows = query.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            };
            let now = chrono::Utc::now().to_rfc3339();
            for (id, kind) in &rows {
                tx.execute("UPDATE operations SET state='failed',result_json=?1,updated_at=?2 WHERE id=?3", params![serde_json::to_string(&serde_json::json!({"code":"operation_interrupted","stagedDataRetained":true}))?,now,id])?;
                if kind == "login" {
                    tx.execute("DELETE FROM runtime WHERE key=?1", [format!("qr:{id}")])?;
                }
                tx.execute("INSERT INTO events(kind,data_json,created_at)VALUES('operation.updated',?1,?2)", params![serde_json::to_string(&serde_json::json!({"id":id,"kind":kind,"state":"failed"}))?,now])?;
            }
            tx.commit()?;
            Ok(rows.len())
        })
    }
    pub fn create_send(
        &self,
        account: &str,
        key: &str,
        destination: &str,
        hash: &str,
        encrypted: &[u8],
        client_id: &str,
    ) -> Result<(SendIntent, bool)> {
        self.control(account, |db| {
            if key.is_empty()
                || key.len() > 200
                || destination.is_empty()
                || destination.len() > 256
            {
                bail!("invalid send intent");
            }
            let tx = db.transaction()?;
            let media_conflict: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM media_jobs WHERE idempotency_key=?1)",
                [format!("send:{key}")],
                |r| r.get(0),
            )?;
            if media_conflict {
                bail!(codes::IDEMPOTENCY_CONFLICT);
            }
            let existing: Option<(String, String)> = {
                let mut q =
                    tx.prepare("SELECT id,payload_hash FROM outbox WHERE idempotency_key=?1")?;
                let mut r = q.query([key])?;
                match r.next()? {
                    Some(row) => Some((row.get(0)?, row.get(1)?)),
                    None => None,
                }
            };
            if let Some((id, old_hash)) = existing {
                if old_hash != hash {
                    bail!(codes::IDEMPOTENCY_CONFLICT);
                }
                let intent = read_send(&tx, account, &id)?;
                return Ok((intent, false));
            }
            crate::retention::ensure_key_live(&tx, crate::retention::SEND_KEY, key)?;
            crate::retention::ensure_key_live(
                &tx,
                crate::retention::MEDIA_KEY,
                &format!("send:{key}"),
            )?;
            let id = uuid::Uuid::new_v4().to_string();
            let now = chrono::Utc::now().to_rfc3339();
            tx.execute(
                "INSERT INTO outbox VALUES(?1,?2,?3,?4,?5,'queued',?6,NULL,NULL,?7)",
                params![id, key, hash, destination, encrypted, client_id, now],
            )?;
            let intent = read_send(&tx, account, &id)?;
            tx.execute(
                "INSERT INTO events(kind,data_json,created_at)VALUES('send.updated',?1,?2)",
                params![
                    serde_json::to_string(&intent)?,
                    chrono::Utc::now().to_rfc3339()
                ],
            )?;
            crate::trim_events(&tx)?;
            tx.commit()?;
            Ok((intent, true))
        })
    }
    pub fn send(&self, account: &str, id: &str) -> Result<SendIntent> {
        self.control(account, |db| {
            crate::retention::expired_if_missing(
                db,
                crate::retention::SEND_ID,
                id,
                read_send(db, account, id),
            )
        })
    }
    pub fn queued_sends(&self, account: &str) -> Result<Vec<String>> {
        self.control(account, |db| {
            let mut q = db.prepare(
                "SELECT id FROM outbox WHERE state='queued' ORDER BY created_at,id LIMIT 100",
            )?;
            let rows = q.query_map([], |r| r.get(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }
    pub fn send_payload(&self, account: &str, id: &str) -> Result<Vec<u8>> {
        self.control(account, |db| {
            Ok(db.query_row("SELECT payload FROM outbox WHERE id=?1", [id], |r| r.get(0))?)
        })
    }
    pub fn update_send(
        &self,
        account: &str,
        id: &str,
        state: &str,
        server_id: Option<&str>,
        error: Option<&str>,
    ) -> Result<SendIntent> {
        self.control(account,|db|{
            let tx=db.transaction()?;
            tx.execute("UPDATE outbox SET state=?2,server_id=COALESCE(?3,server_id),error_code=?4 WHERE id=?1 AND state!='cancelled'",params![id,state,server_id,error])?;
            let intent=read_send(&tx,account,id)?;
            tx.execute("INSERT INTO events(kind,data_json,created_at)VALUES('send.updated',?1,?2)",params![serde_json::to_string(&intent)?,chrono::Utc::now().to_rfc3339()])?;
            crate::trim_events(&tx)?;
            tx.commit()?;Ok(intent)
        })
    }
    pub fn recover_uncertain_sends(&self, account: &str) -> Result<usize> {
        self.control(account,|db| {
            let tx = db.transaction()?;
            let ids = {
                let mut query = tx.prepare("SELECT id FROM outbox WHERE state='submitting' ORDER BY created_at,id")?;
                let rows = query.query_map([],|row|row.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
                rows
            };
            // With nothing to recover, the transaction only reads (#988).
            if !ids.is_empty() {tx.execute("UPDATE outbox SET state='needs_review',error_code='restart_after_submission' WHERE state='submitting'",[])?;}
            for id in &ids {crate::outbox::event(&tx,&read_send(&tx,account,id)?)?;}
            tx.commit()?;
            Ok(ids.len())
        })
    }
    /// The received checkpoint means the original commands are recoverably
    /// staged, not that every official-file projection has completed.
    pub fn stage_sync(
        &self,
        account: &str,
        id: &str,
        payload: &[u8],
        received_cursor: &[u8],
    ) -> Result<()> {
        let staged = SyncStage {
            id,
            payload,
            received_cursor,
            stream: "message",
            origin: None,
        };
        self.stage_sync_stream(account, staged).map(|_| ())
    }
    /// Whether this exact owned message batch was inserted for the first time.
    /// A duplicate is not fresh notification evidence, regardless of a caller's
    /// later origin label. This never marks any projection as complete.
    /// `origin` (live or catchup) is recorded as `apply-origin:{id}` in the
    /// same transaction when the batch is fresh, so a batch staged just
    /// before a stop keeps it.
    pub fn stage_sync_if_new(
        &self,
        account: &str,
        id: &str,
        payload: &[u8],
        received_cursor: &[u8],
        origin: &str,
    ) -> Result<bool> {
        let staged = SyncStage {
            id,
            payload,
            received_cursor,
            stream: "message",
            origin: Some(origin),
        };
        self.stage_sync_stream(account, staged)
    }
    pub fn stage_contact_sync(
        &self,
        account: &str,
        id: &str,
        payload: &[u8],
        received_cursor: &[u8],
    ) -> Result<()> {
        let staged = SyncStage {
            id,
            payload,
            received_cursor,
            stream: "contact",
            origin: None,
        };
        self.stage_sync_stream(account, staged).map(|_| ())
    }
    fn stage_sync_stream(&self, account: &str, staged: SyncStage<'_>) -> Result<bool> {
        let SyncStage {
            id,
            payload,
            received_cursor,
            stream,
            origin,
        } = staged;
        let cursor_key = match stream {
            "contact" => "contact-received-cursor",
            "openim" => "openim-received-cursor",
            _ => "received-cursor",
        };
        self.control(account,|db|{
        let tx=db.transaction()?;let fresh=tx.execute("INSERT OR IGNORE INTO apply_intents(id,payload,state,created_at,stream) VALUES(?1,?2,'pending',?3,?4)",params![id,payload,chrono::Utc::now().to_rfc3339(),stream])? == 1;
        tx.execute("INSERT INTO runtime VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",params![cursor_key,received_cursor])?;
        if stream == "message" { tx.execute("INSERT INTO runtime VALUES('cursor-projection-needed',?1) ON CONFLICT(key)DO UPDATE SET value=excluded.value",[b"1".as_slice()])?; }
        if let Some(origin) = origin.filter(|_| fresh) {
            let key = format!("apply-origin:{id}");
            let sql = "INSERT INTO runtime(key,value) VALUES(?1,?2) \
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value";
            tx.execute(sql, params![key, origin.as_bytes()])?;
        }
        tx.commit()?;Ok(fresh)
    })
    }
    pub fn pending_reads(&self, account: &str) -> Result<usize> {
        self.control(account, |db| {
            Ok(db.query_row(
                "SELECT count(*) FROM runtime WHERE key LIKE 'read-pending:%'",
                [],
                |r| r.get::<_, i64>(0),
            )? as usize)
        })
    }
    pub fn pending_sync_count(&self, account: &str) -> Result<usize> {
        self.control(account, |db| {
            Ok(db.query_row(
                "SELECT count(*) FROM apply_intents WHERE state!='projected'",
                [],
                |r| r.get::<_, i64>(0),
            )? as usize)
        })
    }
    pub fn block_sync(&self, account: &str, id: &str) -> Result<()> {
        self.control(account, |db| {
            db.execute("UPDATE apply_intents SET state='blocked' WHERE id=?1", [id])?;
            Ok(())
        })
    }
    /// Sync batches held back by a command that couldn't be applied.
    pub fn blocked_sync_count(&self, account: &str) -> Result<usize> {
        self.control(account, |db| {
            Ok(db.query_row(
                "SELECT count(*) FROM apply_intents WHERE state='blocked'",
                [],
                |r| r.get::<_, i64>(0),
            )? as usize)
        })
    }
    /// Make blocked batches pending again. Counted under the caller's line.
    /// With none blocked it takes no write lock (#988).
    #[track_caller]
    pub fn retry_blocked(&self, account: &str) -> Result<()> {
        self.control(account, |db| {
            let sql = "SELECT EXISTS(SELECT 1 FROM apply_intents WHERE state='blocked')";
            if db.query_row(sql, [], |r| r.get(0))? {
                db.execute(
                    "UPDATE apply_intents SET state='pending' WHERE state='blocked'",
                    [],
                )?;
            }
            Ok(())
        })
    }
    pub fn pending_sync(&self, account: &str) -> Result<Vec<(String, Vec<u8>)>> {
        self.pending_sync_stream(account, "message")
    }
    /// Read an unfinished batch's stream and sealed payload without enabling a retry.
    pub fn retained_sync_batch(
        &self,
        account: &str,
        id: &str,
    ) -> Result<Option<(String, Vec<u8>)>> {
        self.control(account, |db| {
            Ok(db
                .query_row(
                    "SELECT stream,payload FROM apply_intents WHERE id=?1 AND state!='projected'",
                    [id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?)
        })
    }
    /// Pending pages of the contact drain and the WeCom reliable sync, as
    /// (stream, id, sealed payload), oldest first.
    pub fn pending_reliable_sync(&self, account: &str) -> Result<Vec<(String, String, Vec<u8>)>> {
        self.control(account, |db| {
            let mut q = db.prepare("SELECT stream,id,payload FROM apply_intents WHERE stream IN ('contact','openim') AND state='pending' ORDER BY created_at,id LIMIT 100")?;
            let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }
    /// Stage one WeCom reliable-sync reply (CGI 15031) with its received
    /// `sync_12` buffer, the same way [`Self::stage_contact_sync`] does.
    pub fn stage_openim_sync(
        &self,
        account: &str,
        id: &str,
        payload: &[u8],
        received_cursor: &[u8],
    ) -> Result<()> {
        let staged = SyncStage {
            id,
            payload,
            received_cursor,
            stream: "openim",
            origin: None,
        };
        self.stage_sync_stream(account, staged).map(|_| ())
    }
    pub fn pending_openim_sync_count(&self, account: &str) -> Result<usize> {
        self.control(account, |db| {
            Ok(db.query_row(
                "SELECT count(*) FROM apply_intents WHERE stream='openim' AND state!='projected'",
                [],
                |row| row.get::<_, i64>(0),
            )? as usize)
        })
    }
    pub fn pending_contact_sync_count(&self, account: &str) -> Result<usize> {
        self.control(account, |db| {
            Ok(db.query_row(
                "SELECT count(*) FROM apply_intents WHERE stream='contact' AND state!='projected'",
                [],
                |row| row.get::<_, i64>(0),
            )? as usize)
        })
    }
    fn pending_sync_stream(&self, account: &str, stream: &str) -> Result<Vec<(String, Vec<u8>)>> {
        self.control(account,|db|{
        let mut q=db.prepare("SELECT id,payload FROM apply_intents WHERE stream=?1 AND state='pending' ORDER BY created_at,id LIMIT 100")?;
        let rows=q.query_map([stream],|r|Ok((r.get(0)?,r.get(1)?)))?;Ok(rows.collect::<rusqlite::Result<_>>()?)
    })
    }
    pub fn read_version(&self, id: &str, thread: &str) -> Result<String> {
        let key = format!("read-version:{thread}");
        Ok(self
            .runtime(id, &key)?
            .and_then(|v| String::from_utf8(v).ok())
            .unwrap_or_else(|| "0".into()))
    }
    pub fn read_versions(
        &self,
        id: &str,
        threads: &[String],
    ) -> Result<std::collections::BTreeMap<String, String>> {
        anyhow::ensure!(threads.len() <= 200, codes::INVALID_READ_VERSION_QUERY);
        if threads.is_empty() {
            return Ok(Default::default());
        }
        let keys: Vec<_> = threads
            .iter()
            .map(|thread| format!("read-version:{thread}"))
            .collect();
        self.control(id, |db| {
            let placeholders = vec!["?"; keys.len()].join(",");
            let mut statement = db.prepare(&format!(
                "SELECT key,value FROM runtime WHERE key IN ({placeholders})"
            ))?;
            let rows = statement.query_map(rusqlite::params_from_iter(&keys), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
            })?;
            let mut versions = std::collections::BTreeMap::new();
            for row in rows {
                let (key, bytes) = row?;
                if let Some(thread) = key.strip_prefix("read-version:") {
                    versions.insert(
                        thread.into(),
                        String::from_utf8(bytes).unwrap_or_else(|_| "0".into()),
                    );
                }
            }
            Ok(versions)
        })
    }
    pub fn begin_read(
        &self,
        id: &str,
        thread: &str,
        expected: &str,
        intent: &Value,
    ) -> Result<String> {
        self.control(id, |db| {
            let tx = db.transaction()?;
            let key = format!("read-version:{thread}");
            let old = tx
                .query_row("SELECT value FROM runtime WHERE key=?1", [&key], |r| {
                    r.get::<_, Vec<u8>>(0)
                })
                .optional()?
                .and_then(|v| String::from_utf8(v).ok())
                .unwrap_or_else(|| "0".into());
            if old != expected {
                bail!(codes::READ_STATE_CONFLICT);
            }
            let pending = format!("read-pending:{thread}");
            let existing = tx
                .query_row("SELECT value FROM runtime WHERE key=?1", [&pending], |r| {
                    r.get::<_, Vec<u8>>(0)
                })
                .optional()?;
            let bytes = serde_json::to_vec(intent)?;
            if existing.as_ref().is_some_and(|v| v != &bytes) {
                bail!(codes::READ_STATE_CONFLICT);
            }
            let next = old
                .parse::<u64>()?
                .checked_add(1)
                .context("read version exhausted")?
                .to_string();
            tx.execute(
                "INSERT OR IGNORE INTO runtime VALUES(?1,?2)",
                params![pending, bytes],
            )?;
            tx.commit()?;
            Ok(next)
        })
    }
    pub fn finish_read(&self, id: &str, thread: &str, next: &str) -> Result<()> {
        self.control(id,|db|{
        let tx=db.transaction()?;tx.execute("INSERT INTO runtime VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",params![format!("read-version:{thread}"),next.as_bytes()])?;
        tx.execute("DELETE FROM runtime WHERE key=?1",[format!("read-pending:{thread}")])?;tx.commit()?;Ok(())
    })
    }
    pub fn finish_sync(&self, account: &str, id: &str) -> Result<()> {
        self.control(account, |db| {
            db.execute(
                "UPDATE apply_intents SET state='projected' WHERE id=?1",
                [id],
            )?;
            Ok(())
        })
    }
}
pub(crate) fn read_send(db: &Connection, account: &str, id: &str) -> Result<SendIntent> {
    let local: Option<Vec<u8>> = db
        .query_row(
            "SELECT value FROM runtime WHERE key=?1",
            [format!("send-projected:{id}")],
            |r| r.get(0),
        )
        .optional()?;
    let local_message_id = local
        .map(String::from_utf8)
        .transpose()
        .context("invalid text projection receipt")?;
    Ok(db.query_row("SELECT destination,state,client_id,server_id,error_code,created_at FROM outbox WHERE id=?1",[id],|r|Ok(SendIntent {id:id.into(),account_id:account.into(),destination:r.get(0)?,state:r.get(1)?,client_id:r.get(2)?,server_id:r.get(3)?,local_message_id,error_code:r.get(4)?,created_at:r.get(5)?}))?)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn setup() -> (tempfile::TempDir, Store) {
        let t = tempfile::tempdir().unwrap();
        let store = Store::open(&t.path().join("data")).unwrap();
        store.create_account("test").unwrap();
        (t, store)
    }
    #[test]
    fn durable_outbox_deduplicates_and_fences_uncertain_submissions() {
        let (_t, store) = setup();
        let (first, created) = store
            .create_send(
                "test",
                "key",
                "filehelper",
                "hash",
                b"synthetic encrypted payload",
                "4294967295",
            )
            .unwrap();
        assert!(created);
        let (second, created) = store
            .create_send(
                "test",
                "key",
                "filehelper",
                "hash",
                b"different encryption nonce",
                "4294967295",
            )
            .unwrap();
        assert!(!created);
        assert_eq!(first.id, second.id);
        assert!(store
            .create_send("test", "key", "other", "different hash", b"x", "1")
            .is_err());
        store
            .update_send("test", &first.id, "submitting", None, None)
            .unwrap();
        assert_eq!(store.recover_uncertain_sends("test").unwrap(), 1);
        assert_eq!(store.send("test", &first.id).unwrap().state, "needs_review");
        assert_eq!(store.recover_uncertain_sends("test").unwrap(), 0);
    }
    #[test]
    fn text_send_admission_and_restart_recovery_roll_back_when_event_commit_fails() {
        let (_temp, store) = setup();
        let reject = |db: &mut Connection| -> Result<()> {
            db.execute_batch("CREATE TRIGGER reject_send_event BEFORE INSERT ON events WHEN NEW.kind='send.updated' BEGIN SELECT RAISE(ABORT,'event unavailable'); END;")?;
            Ok(())
        };
        let restore = |db: &mut Connection| -> Result<()> {
            db.execute_batch("DROP TRIGGER reject_send_event;")?;
            Ok(())
        };
        store.control("test", reject).unwrap();
        assert!(store
            .create_send("test", "event-key", "peer", "hash", b"synthetic", "10")
            .is_err());
        assert!(store.send_by_key("test", "event-key").is_err());
        store.control("test", restore).unwrap();
        let (send, created) = store
            .create_send("test", "event-key", "peer", "hash", b"synthetic", "10")
            .unwrap();
        assert!(created);
        store.put_runtime("test", "desired", b"connected").unwrap();
        assert!(store.claim_send("test", &send.id).unwrap());
        store.control("test", reject).unwrap();
        assert!(store.recover_uncertain_sends("test").is_err());
        assert_eq!(store.send("test", &send.id).unwrap().state, "submitting");
        store.control("test", restore).unwrap();
        assert_eq!(store.recover_uncertain_sends("test").unwrap(), 1);
        let events = store.events("test", 0, 200).unwrap();
        let states = events
            .iter()
            .filter(|event| event.kind == "send.updated")
            .map(|event| event.data["state"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(states, vec!["queued", "submitting", "needs_review"]);
        assert_eq!(store.recover_uncertain_sends("test").unwrap(), 0);
        assert_eq!(store.events("test", 0, 200).unwrap().len(), events.len());
    }
    #[test]
    fn restart_interrupts_only_unfinished_network_operations_atomically() {
        let (_temp, store) = setup();
        for (id, kind, state) in [
            ("active-login", "login", "awaiting_approval"),
            ("active-sync", "sync", "running"),
            ("active-metadata", "metadata", "queued"),
            ("done", "metadata", "succeeded"),
            ("logout", "logout", "running"),
        ] {
            store
                .save_operation(&Operation {
                    id: id.into(),
                    account_id: "test".into(),
                    kind: kind.into(),
                    state: state.into(),
                    result: Value::Null,
                    created_at: "now".into(),
                    updated_at: "now".into(),
                })
                .unwrap();
        }
        store
            .put_runtime("test", "qr:active-login", b"sealed-qr")
            .unwrap();
        store.control("test", |db| { db.execute_batch("CREATE TRIGGER reject_restart_event BEFORE INSERT ON events WHEN NEW.kind='operation.updated' BEGIN SELECT RAISE(ABORT,'event unavailable'); END;")?; Ok(()) }).unwrap();
        assert!(store.recover_interrupted_operations("test").is_err());
        assert_eq!(
            store.operation("test", "active-sync").unwrap().state,
            "running"
        );
        assert!(store.runtime("test", "qr:active-login").unwrap().is_some());
        store
            .control("test", |db| {
                db.execute_batch("DROP TRIGGER reject_restart_event;")?;
                Ok(())
            })
            .unwrap();
        assert_eq!(store.recover_interrupted_operations("test").unwrap(), 3);
        assert_eq!(
            store.operation("test", "active-login").unwrap().result["code"],
            "operation_interrupted"
        );
        assert!(store.runtime("test", "qr:active-login").unwrap().is_none());
        assert_eq!(store.operation("test", "done").unwrap().state, "succeeded");
        assert_eq!(store.operation("test", "logout").unwrap().state, "running");
        assert_eq!(store.recover_interrupted_operations("test").unwrap(), 0);
    }
    #[test]
    fn staging_and_received_cursor_commit_without_claiming_projection() {
        let (_t, store) = setup();
        let stage = |payload: &[u8], origin| {
            store.stage_sync_if_new("test", "batch", payload, b"encrypted cursor", origin)
        };
        assert!(stage(b"encrypted original", "catchup").unwrap());
        assert_eq!(
            store.runtime("test", "received-cursor").unwrap().unwrap(),
            b"encrypted cursor"
        );
        assert_eq!(store.pending_sync("test").unwrap().len(), 1);
        // The batch's origin is staged with it, and a repeat leaves it.
        assert!(!stage(b"new nonce", "live").unwrap());
        let origin = store.runtime("test", "apply-origin:batch").unwrap();
        assert_eq!(origin.as_deref(), Some(b"catchup".as_slice()));
        assert_eq!(
            store.pending_sync("test").unwrap()[0].1,
            b"encrypted original"
        );
        store.finish_sync("test", "batch").unwrap();
        assert!(!stage(b"new nonce", "live").unwrap());
        assert!(store.pending_sync("test").unwrap().is_empty());
        // A batch staged just before a stop keeps its origin.
        stage_then_reopen_keeps_the_origin();
    }
    fn stage_then_reopen_keeps_the_origin() {
        let (t, store) = setup();
        assert!(store
            .stage_sync_if_new("test", "live", b"sealed", b"cursor", "live")
            .unwrap());
        drop(store);
        let store = Store::open_existing(&t.path().join("data")).unwrap();
        let origin = store.runtime("test", "apply-origin:live").unwrap();
        assert_eq!(origin.as_deref(), Some(b"live".as_slice()));
        assert_eq!(store.pending_sync("test").unwrap().len(), 1);
    }
    #[test]
    fn fresh_sync_admission_rolls_back_with_the_received_cursor() {
        let (_temp, store) = setup();
        store.control("test", |db| {
            db.execute_batch("CREATE TRIGGER reject_cursor BEFORE INSERT ON runtime WHEN NEW.key='received-cursor' BEGIN SELECT RAISE(ABORT,'cursor unavailable'); END;")?;
            Ok(())
        }).unwrap();
        assert!(store
            .stage_sync_if_new("test", "batch", b"encrypted", b"cursor", "live")
            .is_err());
        assert!(store.pending_sync("test").unwrap().is_empty());
        let origin = store.runtime("test", "apply-origin:batch").unwrap();
        assert!(origin.is_none());
        store
            .control("test", |db| {
                db.execute_batch("DROP TRIGGER reject_cursor;")?;
                Ok(())
            })
            .unwrap();
        assert!(store
            .stage_sync_if_new("test", "batch", b"encrypted", b"cursor", "live")
            .unwrap());
    }
    #[test]
    fn events_are_once_only_and_acknowledgements_are_separate() {
        let (_t, store) = setup();
        assert!(store
            .append_event_once(
                "test",
                "source",
                "message.committed",
                &serde_json::json!({"messageId":"synthetic"})
            )
            .unwrap()
            .is_some());
        assert!(store
            .append_event_once("test", "source", "message.committed", &Value::Null)
            .unwrap()
            .is_none());
        assert_eq!(store.events("test", 0, 100).unwrap().len(), 1);
        store.acknowledge("test", "consumer", 1).unwrap();
        store.acknowledge("test", "consumer", 0).unwrap();
        assert!(store.acknowledge("test", "consumer", 2).is_err());
        assert_eq!(store.read_version("test", "thread").unwrap(), "0");
    }
    #[test]
    fn newest_events_read_the_end_of_a_trimmed_log() {
        let (_t, store) = setup();
        assert!(store.newest_events("test", 1).unwrap().is_empty());
        let limit = crate::EVENT_LIMIT;
        store
            .control("test", |db| {
                let tx = db.transaction()?;
                for n in 1..=limit + 5 {
                    tx.execute(
                        "INSERT INTO events VALUES(?1,'account.push',?2,'2026-01-01T00:00:00+00:00')",
                        params![n, format!("{{\"n\":{n}}}")],
                    )?;
                }
                crate::trim_events(&tx)?;
                tx.commit()?;
                Ok(())
            })
            .unwrap();
        // The oldest kept event is 6, so cursor 0 has expired.
        let error = store.events("test", 0, 1).unwrap_err();
        assert_eq!(error.to_string(), "event_cursor_expired");
        assert_eq!(store.events("test", 5, 1).unwrap()[0].cursor, "6");
        let newest = store.newest_events("test", 3).unwrap();
        let cursors: Vec<_> = newest.iter().map(|e| e.cursor.as_str()).collect();
        let head = limit + 5;
        assert_eq!(
            cursors,
            [head - 2, head - 1, head].map(|n| n.to_string()),
            "newest events are returned oldest first"
        );
        assert_eq!(newest[2].data["n"], head);
        assert!(store.newest_events("test", 0).is_err());
        assert!(store.newest_events("test", 201).is_err());
    }
    #[test]
    fn read_generation_and_recovery_intent_are_compare_and_swap() {
        let (_t, store) = setup();
        let intent = serde_json::json!({"messageIds":["exact source"]});
        assert_eq!(
            store.begin_read("test", "thread", "0", &intent).unwrap(),
            "1"
        );
        assert_eq!(
            store.begin_read("test", "thread", "0", &intent).unwrap(),
            "1"
        );
        assert!(store
            .begin_read("test", "thread", "0", &Value::Null)
            .is_err());
        store.finish_read("test", "thread", "1").unwrap();
        assert!(store.begin_read("test", "thread", "0", &intent).is_err());
        assert_eq!(store.read_version("test", "thread").unwrap(), "1");
    }
    #[test]
    fn retained_sync_lookup_is_scoped_and_never_enables_blocked_work() {
        let (_t, store) = setup();
        store.create_account("other").unwrap();
        store
            .stage_sync("test", "message", b"sealed-message", b"cursor")
            .unwrap();
        store
            .stage_contact_sync("test", "contact", b"sealed-contact", b"cursor")
            .unwrap();
        store.block_sync("test", "message").unwrap();
        store.block_sync("test", "contact").unwrap();
        assert_eq!(
            store.retained_sync_batch("test", "message").unwrap(),
            Some(("message".into(), b"sealed-message".to_vec()))
        );
        assert_eq!(
            store.retained_sync_batch("test", "contact").unwrap(),
            Some(("contact".into(), b"sealed-contact".to_vec()))
        );
        assert!(store
            .retained_sync_batch("other", "message")
            .unwrap()
            .is_none());
        assert!(store
            .retained_sync_batch("test", "missing")
            .unwrap()
            .is_none());
        assert!(store.pending_sync("test").unwrap().is_empty());
        assert!(store.pending_reliable_sync("test").unwrap().is_empty());
        store.finish_sync("test", "message").unwrap();
        assert!(store
            .retained_sync_batch("test", "message")
            .unwrap()
            .is_none());
        assert_eq!(store.pending_sync_count("test").unwrap(), 1);
        store.retry_blocked("test").unwrap();
        assert_eq!(store.pending_reliable_sync("test").unwrap().len(), 1);
    }

    #[test]
    fn blocked_batches_are_retained_without_starving_later_work() {
        let (_t, store) = setup();
        for i in 0..101 {
            store
                .stage_sync("test", &format!("batch-{i:03}"), b"encrypted", b"cursor")
                .unwrap();
        }
        let initial = store.pending_sync("test").unwrap();
        assert_eq!(initial.len(), 100);
        for (id, _) in initial {
            store.block_sync("test", &id).unwrap();
        }
        assert_eq!(store.pending_sync_count("test").unwrap(), 101);
        let remaining = store.pending_sync("test").unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].0, "batch-100");
        store.finish_sync("test", &remaining[0].0).unwrap();
        assert_eq!(store.pending_sync_count("test").unwrap(), 100);
        store.retry_blocked("test").unwrap();
        assert_eq!(store.pending_sync("test").unwrap().len(), 100);
    }
    #[test]
    fn settings_and_token_grants_do_not_disclose_hashes() {
        let (_t, store) = setup();
        let grant = store
            .issue_token(
                "synthetic",
                "sha256",
                &["test".into()],
                &["calls".into()],
                None,
            )
            .unwrap();
        let json = serde_json::to_string(&grant).unwrap();
        assert!(!json.contains("sha256"));
        assert!(!json.contains("digest"));
        for scope in ["calls.observe", "calls.control", "calls.media"] {
            assert!(store
                .issue_token("retired", "hash", &["test".into()], &[scope.into()], None)
                .is_err());
        }
        assert!(store
            .issue_token("bad", "hash", &["test".into()], &["unknown".into()], None)
            .is_err());
        assert!(store.revoke_token(&grant.id).unwrap());
        assert!(store.access_tokens().unwrap()[0].revoked);
    }
}

#[cfg(test)]
mod runtime_prefix_tests {
    use super::*;
    #[test]
    fn read_version_batch_matches_individual_reads_and_keeps_accounts_separate() {
        let temporary = tempfile::tempdir().unwrap();
        let store = Store::open(&temporary.path().join("data")).unwrap();
        store.create_account("one").unwrap();
        store.create_account("two").unwrap();
        store.put_runtime("one", "read-version:peer", b"3").unwrap();
        store
            .put_runtime("one", "read-version:invalid", &[255])
            .unwrap();
        store.put_runtime("two", "read-version:peer", b"9").unwrap();
        let threads = vec!["peer".into(), "invalid".into(), "missing".into()];
        let versions = store.read_versions("one", &threads).unwrap();
        for thread in &threads {
            assert_eq!(
                versions.get(thread).map(String::as_str).unwrap_or("0"),
                store.read_version("one", thread).unwrap()
            );
        }
        assert_eq!(versions["peer"], "3");
        assert_eq!(store.read_versions("two", &threads).unwrap()["peer"], "9");
        assert!(store
            .read_versions("one", &vec!["peer".into(); 201])
            .is_err());
    }
    #[test]
    fn runtime_keys_batches_exact_account_scoped_markers() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(&temp.path().join("data")).unwrap();
        store.create_account("one").unwrap();
        store.create_account("two").unwrap();
        store.put_runtime("one", "marker:peer", b"1").unwrap();
        store.put_runtime("two", "marker:other", b"1").unwrap();
        assert_eq!(
            store
                .runtime_keys(
                    "one",
                    &[
                        "marker:peer".into(),
                        "marker:other".into(),
                        "marker:%".into()
                    ]
                )
                .unwrap(),
            ["marker:peer".to_owned()].into_iter().collect()
        );
        assert!(store.runtime_keys("one", &vec!["key".into(); 501]).is_err());
        assert!(store.runtime_keys("one", &[]).unwrap().is_empty());
    }
    #[test]
    fn runtime_prefix_is_bounded_literal_and_account_scoped() {
        let temporary = tempfile::tempdir().unwrap();
        let store = Store::open(&temporary.path().join("data")).unwrap();
        store.create_account("one").unwrap();
        store.create_account("two").unwrap();
        for key in ["queue:1", "queue:2", "other", "literal%key"] {
            store.put_runtime("one", key, key.as_bytes()).unwrap();
        }
        store
            .put_runtime("two", "queue:1", b"another-account")
            .unwrap();
        assert_eq!(
            store.runtime_prefix("one", "queue:", 1).unwrap(),
            vec![("queue:1".into(), b"queue:1".to_vec())]
        );
        assert_eq!(
            store.runtime_prefix("one", "literal%", 100).unwrap().len(),
            1
        );
        assert!(store.runtime_prefix("one", "", 1).is_err());
        assert!(store.runtime_prefix("one", "queue:", 101).is_err());
    }
    #[test]
    fn contact_stream_upgrade_keeps_old_batches_and_separates_received_cursors() {
        let temporary = tempfile::tempdir().unwrap();
        let store = Store::open(&temporary.path().join("data")).unwrap();
        store.create_account("test").unwrap();
        store
            .stage_sync("test", "old", b"old sealed commands", b"message cursor")
            .unwrap();
        store.control("test", |db| {
            db.execute_batch("ALTER TABLE media_assets DROP COLUMN payload_file;ALTER TABLE media_assets DROP COLUMN profile_key;ALTER TABLE media_sources DROP COLUMN payload_file;DROP TABLE call_actions;DROP TABLE call_sessions;DROP INDEX apply_intents_stream;ALTER TABLE apply_intents DROP COLUMN stream;DROP TABLE contact_mutations;DROP TABLE retired_keys;DROP TABLE message_forwards;PRAGMA user_version=7;")?;
            Ok(())
        }).unwrap();
        drop(store);
        let store = Store::open_existing(&temporary.path().join("data")).unwrap();
        assert_eq!(
            store.pending_sync("test").unwrap()[0].1,
            b"old sealed commands"
        );
        store
            .stage_contact_sync(
                "test",
                "contact:new",
                b"new sealed commands",
                b"contact cursor",
            )
            .unwrap();
        assert_eq!(store.pending_sync("test").unwrap().len(), 1);
        assert_eq!(
            store.pending_reliable_sync("test").unwrap()[0].1,
            "contact:new"
        );
        assert_eq!(
            store.runtime("test", "received-cursor").unwrap().unwrap(),
            b"message cursor"
        );
        assert_eq!(
            store
                .runtime("test", "contact-received-cursor")
                .unwrap()
                .unwrap(),
            b"contact cursor"
        );
        assert_eq!(store.pending_sync_count("test").unwrap(), 2);
        store.finish_sync("test", "contact:new").unwrap();
        assert_eq!(store.pending_sync_count("test").unwrap(), 1);
    }
}
