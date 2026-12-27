//! Official-format profiles remain opaque here; only our sidecar schema is migrated.
mod account_removal;
mod admission;
pub use admission::{
    inspect_readonly as inspect_database_readonly, probe_wal_locks, read_accounts_immutable,
    DatabaseInspection, DatabaseMemberInspection, WalInspection, WalLockProbeReport,
};
mod authorization;
mod call_actions;
pub use call_actions::{CallActionRecord, CallLocalEndReason, CallSessionStatus};
mod checkpoint;
mod contact_mutations;
pub mod copy;
mod event_catalogue;
mod event_counts;
mod event_payloads;
mod event_receipts;
pub(crate) use event_catalogue::{insert_event, insert_event_now};
pub use event_catalogue::{Diagnostic, EventAudience, EventData, EventKind, EventPayload};
pub use event_counts::{counts_since, describe_counts, EventCounts};
pub use event_payloads::*;
mod group_mutations;
pub use contact_mutations::*;
mod media;
mod media_files;
mod message_forwards;
mod metadata;
mod moment_comments;
mod moment_posts;
mod moment_sync;
mod operation_kind;
mod operations;
pub use operation_kind::OperationKind;
mod outbox;
mod outgoing_recall;
mod pagination;
mod read_snapshot;
mod recalls;
mod registry;
mod reliable_sync;
pub use reliable_sync::ReliableStream;
mod retention;
pub mod runtime_keys;
mod storage_usage;
mod tokens;
mod unsafe_pushes;
pub use runtime_keys::{audit_runtime, RuntimeAudit, MAX_RUNTIME_KEY};
pub use tokens::*;
pub use unsafe_pushes::*;
mod queries;
pub mod query_plan_guard;
pub(crate) use queries as prefix_sql;
pub(crate) use queries::APPLY_INTENT_STREAMS_SQL;
#[cfg(test)]
mod schema_interface_tests;
mod settings;
mod storage_failure;
pub use storage_failure::is_sqlite_storage_failure;
mod store_counts;
pub use store_counts::{
    AdmissionCounts, Database, ExecutedSql, Label, StoreCounts, TransactionKind, TransactionLabel,
};
pub mod vault;
use anyhow::{bail, Context, Result};
use fs2::FileExt;
pub use group_mutations::*;
pub use media::*;
pub use message_forwards::*;
pub use moment_comments::*;
pub use moment_posts::*;
pub use operations::*;
pub use outgoing_recall::*;
pub use pagination::*;
pub use recalls::*;
pub use retention::{
    aged_runtime, key_digest, AccountTrimReport, PreviewAccountStore, RecreatableAssetCandidate,
    RetentionStep, RuntimeRetention, TrimCount, TrimOutcome, IDLE_ASSET_DAYS, PHASE_MARKER_DAYS,
    READ_NOTIFICATION, RECENT_MESSAGE_BATCHES, REVIEW_DAYS, REVIEW_LIMIT, SIDECAR_MEDIA_DAYS,
    SIDECAR_MEDIA_MAX_BYTES, SIDECAR_MEDIA_MAX_COUNT, SKIPPED_CONTROL_PER_FORM,
    SKIPPED_CONTROL_TOTAL,
};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
pub use settings::AccountSettings;
pub use storage_usage::{
    read_storage_usage, runtime_family_name, BlockedControlCount, SkippedControlCount,
    StorageCount, StorageUsage,
};
use wechat_error::codes;
/// Events the log keeps, newest first.
pub const EVENT_LIMIT: i64 = 10_000;
/// Keep the newest [`EVENT_LIMIT`] events by row count. Merged progress events
/// leave gaps in sequence numbers, so trimming by sequence distance would
/// keep fewer rows than the limit. A reader whose cursor is older than the
/// oldest kept event gets `event_cursor_expired`.
pub(crate) fn trim_events(db: &Connection) -> rusqlite::Result<usize> {
    // Fast path: `sequence` is an INTEGER PRIMARY KEY, so when
    // `MAX(sequence) - MIN(sequence) < EVENT_LIMIT` the table cannot hold more
    // than `EVENT_LIMIT` rows. Each scalar subquery is an O(log N) B-Tree seek
    // with zero full-table scan steps.
    let span: Option<i64> = db.query_row(
        "SELECT (SELECT MAX(sequence) FROM events) - (SELECT MIN(sequence) FROM events)",
        [],
        |r| r.get(0),
    )?;
    if span.is_none_or(|s| s < EVENT_LIMIT) {
        return Ok(0);
    }
    db.execute(
        "DELETE FROM events WHERE sequence<(SELECT sequence FROM events ORDER BY sequence DESC LIMIT 1 OFFSET ?1)",
        [EVENT_LIMIT - 1],
    )
}
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    panic::Location,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};

pub struct Lease(Vec<File>);

/// Returned when an account already has 100 queued or running media jobs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaQueueFullError;

impl std::fmt::Display for MediaQueueFullError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("media_queue_full")
    }
}

impl std::error::Error for MediaQueueFullError {}

/// Smallest UTF-8 string strictly greater than every string starting with
/// `prefix` under SQLite's `BINARY` collation, so `col >= prefix AND col < end`
/// uses the primary-key index instead of a full-table `substr()` or `LIKE` scan.
pub(crate) fn prefix_upper_bound(prefix: &str) -> Option<String> {
    let mut chars: Vec<char> = prefix.chars().collect();
    while let Some(ch) = chars.pop() {
        let mut next = u32::from(ch) + 1;
        if (0xD800..=0xDFFF).contains(&next) {
            next = 0xE000;
        }
        if let Some(upper) = char::from_u32(next) {
            chars.push(upper);
            return Some(chars.into_iter().collect());
        }
    }
    None
}

/// Reject overlapping source/control roots before a caller initializes the store.
pub fn validate_source_placement(data_dir: &Path, source: &Path) -> Result<()> {
    let source = fs::canonicalize(source)?;
    let mut ancestor = data_dir.to_owned();
    let mut suffix = Vec::new();
    while !ancestor.exists() {
        suffix.push(
            ancestor
                .file_name()
                .context("data directory needs an existing ancestor")?
                .to_owned(),
        );
        ancestor = ancestor
            .parent()
            .context("data directory needs a parent")?
            .to_owned();
    }
    let mut resolved = fs::canonicalize(ancestor)?;
    for component in suffix.into_iter().rev() {
        resolved.push(component);
    }
    if resolved
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        bail!("use a data directory path without unresolved parent components");
    }
    if resolved.starts_with(&source) || source.starts_with(&resolved) {
        bail!("profile source and daemon data directory must be separate");
    }
    Ok(())
}
impl Drop for Lease {
    fn drop(&mut self) {
        for file in &self.0 {
            let _ = FileExt::unlock(file);
        }
    }
}

pub fn private_dir(path: &Path) -> Result<()> {
    Ok(wechat_platform::private_dir(path)?)
}

fn lock(path: &Path) -> Result<Lease> {
    let f = wechat_platform::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(wechat_platform::NOFOLLOW)
        .open(path)?;
    f.try_lock_exclusive()
        .context("storage is already owned by another operation")?;
    Ok(Lease(vec![f]))
}

/// Our process lock does not exclude an unmanaged official application.
pub fn profile_lease(profile: &Path) -> Result<Lease> {
    let profile = fs::canonicalize(profile)?;
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| {
            std::env::temp_dir().join(format!("agent-wechat-{}", wechat_platform::user_key()))
        });
    let locks = runtime.join("agent-wechat-profile-locks");
    private_dir(&locks)?;
    // A full home and its account subtree are two spellings of the same
    // operating databases. Lock those canonical roots as well as the binding.
    let mut roots = std::collections::BTreeSet::from([profile.clone()]);
    if profile.join("db_storage").is_dir() {
        roots.insert(fs::canonicalize(profile.join("db_storage"))?);
    }
    let accounts = profile.join("xwechat_files");
    if accounts.is_dir() {
        for (index, entry) in fs::read_dir(accounts)?.enumerate() {
            if index >= 4096 {
                bail!("profile account inventory exceeds limit");
            }
            let path = entry?.path().join("db_storage");
            if path.is_dir() {
                roots.insert(fs::canonicalize(path)?);
            }
        }
    }
    let mut held = Lease(vec![]);
    for root in roots {
        let hash = format!("{:x}", Sha256::digest(wechat_platform::path_bytes(&root)));
        let mut lease = lock(&locks.join(hash))?;
        held.0.append(&mut lease.0);
    }
    Ok(held)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    pub storage_mode: String,
    pub profile_path: PathBuf,
    pub schema_compatibility: String,
}

/// The `registry.sqlite` schema version after every migration.
pub const REGISTRY_SCHEMA_VERSION: i64 = 5;

/// An open `control.sqlite` SQLite connection paired with the pinned admission
/// descriptors that must outlive it on Unix (field order closes `db` first).
pub(crate) struct HeldControl {
    pub(crate) db: Connection,
    pub(crate) handles: Arc<admission::PinnedHandles>,
}

impl HeldControl {
    pub(crate) fn close_without_checkpoint(self) {
        let Self { db, handles } = self;
        Store::close_without_checkpoint(db);
        drop(handles);
    }

    pub(crate) fn close(self) -> rusqlite::Result<()> {
        let Self { db, handles } = self;
        let result = db.close().map_err(|(_, error)| error);
        drop(handles);
        result
    }
}

type ActiveHandles =
    Mutex<std::collections::BTreeMap<PathBuf, std::sync::Weak<admission::PinnedHandles>>>;

pub struct Store {
    pub root: PathBuf,
    pub server_id: String,
    /// The registry connection, with a copy of its active accounts (see
    /// [`registry`]).
    db: Mutex<Option<registry::Registry>>,
    admitted: Mutex<admission::AdmissionCache>,
    controls: Mutex<std::collections::BTreeMap<PathBuf, HeldControl>>,
    active_handles: Arc<ActiveHandles>,
    _lease: Arc<Lease>,
    snapshot: Option<(String, Mutex<Option<HeldControl>>)>,
    counters: Arc<store_counts::Counters>,
    allow_unsafe_protocol: Arc<AtomicBool>,
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

impl Store {
    pub(crate) fn pinned_handles(&self, path: &Path) -> (Arc<admission::PinnedHandles>, bool) {
        let mut active = self
            .active_handles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        active.retain(|_, weak| weak.strong_count() > 0);
        if let Some(existing) = active.get(path).and_then(std::sync::Weak::upgrade) {
            return (existing, true);
        }
        let handles = Arc::new(admission::PinnedHandles::default());
        active.insert(path.to_owned(), Arc::downgrade(&handles));
        (handles, false)
    }

    pub(crate) fn close_without_checkpoint(db: Connection) {
        let _ = db.set_db_config(
            rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
            true,
        );
        let _ = db.close();
    }

    pub(crate) fn close_cached_control(
        path: &Path,
        held: HeldControl,
        admitted: &mut admission::AdmissionCache,
    ) -> rusqlite::Result<()> {
        let unchanged = admitted
            .get(path)
            .and_then(|known| known.unchanged(path).ok())
            .unwrap_or(false);
        // On Windows, `PinnedHandles` holds nothing so removing from `admitted`
        // releases all read handles before SQLite unlinks `-wal`/`-shm` (no
        // DELETE_PENDING). On Unix, `held.handles` keeps `""`/`"-shm"` pinned
        // until after `db.close()` (and until any active `read_snapshot` drops)
        // so closing descriptors never strips POSIX WAL locks (#1209).
        admitted.remove(path);
        if !unchanged {
            // The on-disk family changed or failed validation externally; close
            // without checkpointing or unlinking `-wal`/`-shm` so admission can
            // inspect the untouched files.
            held.close_without_checkpoint();
            return Ok(());
        }
        let result = held.close();
        if wechat_platform::use_current_user_default_owner().is_err() {
            let _ = admission::reclaim_companions(path);
        }
        result
    }

    /// Close all cached account `control.sqlite` connections and `registry.sqlite`,
    /// latching the store closed so subsequent calls fail instead of reopening handles.
    ///
    /// Clean WAL-mode databases are checkpointed and their `-wal`/`-shm` companions
    /// removed so the next startup opens in place without copy-validation. Any cached
    /// control database whose on-disk family changed externally is closed with
    /// `SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE` so its files stay untouched for admission.
    /// Safe to call more than once.
    #[track_caller]
    pub fn close(&self) -> Result<()> {
        let _scope = store_counts::scope(Location::caller());
        let mut first_error: Option<anyhow::Error> = None;
        let mut record = |error: anyhow::Error| {
            if first_error.is_none() {
                first_error = Some(error);
            }
        };
        if let Some((_, snapshot)) = &self.snapshot {
            let mut guard = snapshot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(held) = guard.take() {
                if let Err(error) = held.close() {
                    record(error.into());
                }
            }
        }
        let mut registry = self
            .db
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut admitted = self
            .admitted
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut controls = self
            .controls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let cached = std::mem::take(&mut *controls);
        for (path, conn) in cached {
            if let Err(error) = Self::close_cached_control(&path, conn, &mut admitted) {
                record(error.into());
            }
        }
        admitted.clear();
        if let Some(conn) = registry.take().map(registry::Registry::into_connection) {
            if let Err((_, error)) = conn.close() {
                record(error.into());
            } else if wechat_platform::use_current_user_default_owner().is_err() {
                let _ = admission::reclaim_companions(&self.root.join("registry.sqlite"));
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    #[track_caller]
    pub fn open(root: &Path) -> Result<Self> {
        let _scope = store_counts::scope(Location::caller());
        Self::open_inner(root, true)
    }
    #[track_caller]
    pub fn open_existing(root: &Path) -> Result<Self> {
        let _scope = store_counts::scope(Location::caller());
        if !root.is_dir() || !root.join("registry.sqlite").is_file() {
            bail!("store is not initialized");
        }
        Self::open_inner(root, false)
    }
    fn open_inner(root: &Path, initialize: bool) -> Result<Self> {
        let _ = wechat_platform::use_current_user_default_owner();
        private_dir(root)?;
        let root = fs::canonicalize(root)?;
        let lease = lock(&root.join("owner.lock"))?;
        let db_path = root.join("registry.sqlite");
        if !db_path.exists() {
            wechat_platform::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&db_path)?
                .sync_all()?;
        }
        let m = fs::symlink_metadata(&db_path)?;
        if !m.is_file() || !wechat_platform::private_path(&db_path)? {
            bail!("registry must be an owner-only regular file");
        }
        let counters = Arc::<store_counts::Counters>::default();
        let counted =
            store_counts::Counted::new(counters.clone(), Database::Registry).for_path(&db_path);
        let (db, server_id) = admission::open_prepared(
            &db_path,
            &counted,
            None,
            None,
            REGISTRY_SCHEMA_VERSION,
            |db| Self::prepare_registry(db, initialize),
        )?;
        Ok(Self {
            root,
            server_id,
            db: Mutex::new(Some(registry::Registry::mirrored(db)?)),
            admitted: Mutex::new(Default::default()),
            controls: Mutex::new(Default::default()),
            active_handles: Arc::default(),
            _lease: Arc::new(lease),
            snapshot: None,
            counters,
            allow_unsafe_protocol: Arc::new(AtomicBool::new(false)),
        })
    }

    /// Record whether `allowUnsafeProtocol` is enabled on this daemon so
    /// retention applies the owner-decided unsafe-push bounds (2026-12-25).
    pub fn set_allow_unsafe_protocol(&self, allow: bool) {
        self.allow_unsafe_protocol.store(allow, Ordering::Release);
    }

    /// Whether `allowUnsafeProtocol` is currently enabled on this store.
    pub fn allows_unsafe_protocol(&self) -> bool {
        self.allow_unsafe_protocol.load(Ordering::Acquire)
    }
    fn prepare_registry(db: &mut Connection, initialize: bool) -> Result<String> {
        db.pragma_update(None, "foreign_keys", true)?;
        let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if !(0..=REGISTRY_SCHEMA_VERSION).contains(&version) {
            bail!("unsupported registry schema version");
        }
        if version == 0 {
            if !initialize {
                bail!("registry is not initialized; existing data preserved");
            }
            let count: i64 = db.query_row(
                "SELECT count(*) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'",
                [],
                |r| r.get(0),
            )?;
            if count != 0 {
                bail!("unrecognized registry schema; existing data preserved");
            }
            let tx = db.transaction()?;
            tx.execute_batch(include_str!("../migrations/registry/V001__registry.sql"))?;
            tx.execute(
                "INSERT INTO metadata VALUES('server_id',?1)",
                [uuid::Uuid::new_v4().to_string()],
            )?;
            tx.commit()?;
        }
        if version < 2 {
            operations::migrate(db)?;
        }
        if version < 3 {
            db.execute_batch(include_str!(
                "../migrations/registry/V003__removed_accounts.sql"
            ))?;
        }
        if version < 4 {
            db.execute_batch(include_str!(
                "../migrations/registry/V004__media_download_settings.sql"
            ))?;
        }
        if version < 5 {
            db.execute_batch(include_str!(
                "../migrations/registry/V005__access_token_metadata.sql"
            ))?;
        }
        let server_id = db.query_row(
            "SELECT value FROM metadata WHERE key='server_id'",
            [],
            |r| r.get(0),
        )?;
        Ok(server_id)
    }
    /// The active accounts, ordered by ID.
    pub fn accounts(&self) -> Result<Vec<Account>> {
        self.registry()?.accounts()
    }
    /// One active account, looked up by its ID.
    pub fn account(&self, id: &str) -> Result<Account> {
        self.registry()?.account(id)
    }
    fn account_dir(&self, id: &str) -> Result<PathBuf> {
        if id.is_empty()
            || id.len() > 64
            || !id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        {
            bail!("invalid local account ID");
        }
        Ok(self.root.join("accounts").join(id))
    }
    pub fn attach(&self, id: &str, profile: &Path, source_stopped: bool) -> Result<Account> {
        self.attach_with_lease(id, profile, source_stopped)
            .map(|(account, _)| account)
    }
    /// Retain ownership continuously when attaching to a running daemon.
    pub fn attach_with_lease(
        &self,
        id: &str,
        profile: &Path,
        source_stopped: bool,
    ) -> Result<(Account, Lease)> {
        if !source_stopped {
            bail!("confirm that the source is stopped or a consistent snapshot");
        }
        let profile = fs::canonicalize(profile)?;
        if !profile.is_dir() || profile.starts_with(&self.root) || self.root.starts_with(&profile) {
            bail!("direct profile must be a separate directory");
        }
        let lease = profile_lease(&profile)?;
        // Registration never opens SQLCipher, changes a source, or asserts write compatibility.
        Ok((self.register(id, "direct", &profile, None, None)?, lease))
    }
    /// Bound operating files under a normal user HOME. Sidecars may be elsewhere
    /// in HOME, but must never overlap either official data subtree. The mode is
    /// committed with registration so even interrupted setup exports only WeChat.
    pub fn attach_official_home(&self, id: &str, home: &Path) -> Result<(Account, Lease)> {
        let home = fs::canonicalize(home)?;
        if !home.join("xwechat_files").is_dir() || home.starts_with(&self.root) {
            bail!(codes::OFFICIAL_PROFILE_OVERLAPS_STORE);
        }
        for name in ["xwechat_files", ".xwechat"] {
            let path = home.join(name);
            if self.root.starts_with(&path) || path.starts_with(&self.root) {
                bail!(codes::OFFICIAL_PROFILE_OVERLAPS_STORE);
            }
        }
        let lease = profile_lease(&home)?;
        Ok((self.register(id, "official", &home, None, None)?, lease))
    }
    pub fn import(&self, id: &str, source: &Path, source_stopped: bool) -> Result<Account> {
        validate_source_placement(&self.root, source)?;
        let target = self.account_dir(id)?;
        if fs::symlink_metadata(&target).is_ok() {
            bail!("account directory already exists; refusing overwrite");
        }
        let parent = target.parent().unwrap();
        private_dir(parent)?;
        let stage = wechat_platform::private_tempdir_in(parent, ".account-")?;
        let manifest = copy::copy_profile(source, &stage.path().join("profile"), source_stopped)?;
        self.register(
            id,
            "managed",
            &target.join("profile"),
            Some((stage, manifest)),
            None,
        )
    }
    fn register(
        &self,
        id: &str,
        mode: &str,
        profile: &Path,
        staged: Option<(wechat_platform::PrivateTempDir, copy::Manifest)>,
        alias: Option<&str>,
    ) -> Result<Account> {
        let target = self.account_dir(id)?;
        let parent = target.parent().unwrap();
        private_dir(parent)?;
        if fs::symlink_metadata(&target).is_ok() {
            bail!("account directory already exists; refusing overwrite");
        }
        let mut db = self.registry()?;
        let tx = db.transaction()?;
        let alias_collision: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM account_settings WHERE alias=?1)",
            [id],
            |r| r.get(0),
        )?;
        if alias_collision {
            bail!(codes::ACCOUNT_ALIAS_CONFLICT);
        }
        if let Some(alias) = alias {
            if alias.is_empty()
                || alias.len() > 64
                || !alias
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            {
                bail!("invalid account alias");
            }
            let conflict:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM accounts WHERE id=?1 UNION ALL SELECT 1 FROM account_settings WHERE alias=?1)",[alias],|r|r.get(0))?;
            if conflict {
                bail!(codes::ACCOUNT_ALIAS_CONFLICT);
            }
        }
        let path = profile.to_str().context("profile path is not UTF-8")?;
        tx.execute(
            "INSERT INTO accounts(id,storage_mode,profile_path,schema_compatibility) VALUES(?1,?2,?3,'unverified')",
            params![id, mode, path],
        )?;
        if let Some(alias) = alias {
            tx.execute(
                "INSERT INTO account_settings(account_id,alias)VALUES(?1,?2)",
                params![id, alias],
            )?;
        }
        let (stage, manifest) = match staged {
            Some((s, m)) => (s, Some(m)),
            None => (
                wechat_platform::private_tempdir_in(parent, ".account-")?,
                None,
            ),
        };
        let agent = stage.path().join("agent");
        private_dir(&agent)?;
        let control_path = agent.join("control.sqlite");
        wechat_platform::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&control_path)?;
        let control = Connection::open(&control_path)?;
        self.counted(Database::Control).attach(&control);
        control.execute_batch(
            "PRAGMA auto_vacuum=INCREMENTAL; \
             CREATE TABLE copy_receipts(id INTEGER PRIMARY KEY,manifest_json TEXT NOT NULL); \
             PRAGMA user_version=1;",
        )?;
        if let Some(m) = manifest {
            control.execute(
                "INSERT INTO copy_receipts(manifest_json) VALUES(?1)",
                [serde_json::to_string(&m)?],
            )?;
        }
        drop(control);
        wechat_platform::sync_file(&control_path)?;
        wechat_platform::sync_dir(&agent)?;
        copy::publish(stage.path(), &target)?;
        // A crash before this commit leaves an unregistered directory. Refuse reuse;
        // do not erase it or infer authenticated account state during recovery.
        let committed = tx.commit();
        let account = Account {
            id: id.into(),
            storage_mode: mode.into(),
            profile_path: profile.into(),
            schema_compatibility: "unverified".into(),
        };
        let failed = "profile published but registry commit failed; preserve the account directory for recovery";
        db.after_commit(committed, |active| {
            active.insert(account.id.clone(), account.clone());
        })
        .context(failed)?;
        Ok(account)
    }
    pub fn export(
        &self,
        id: &str,
        destination: &Path,
        source_stopped: bool,
        check: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<copy::Manifest> {
        let account = self
            .accounts()?
            .into_iter()
            .find(|a| a.id == id)
            .context("account is not registered")?;
        if account.storage_mode == "official" {
            copy::copy_official_home(&account.profile_path, destination, source_stopped, check)
        } else {
            copy::copy_checked(&account.profile_path, destination, source_stopped, check)
        }
    }
    pub fn profile_leases(&self) -> Result<std::collections::BTreeMap<String, Vec<Lease>>> {
        self.accounts()?
            .into_iter()
            .map(|a| Ok((a.id, vec![profile_lease(&a.profile_path)?])))
            .collect()
    }
}
