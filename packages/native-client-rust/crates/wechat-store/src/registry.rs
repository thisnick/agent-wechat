//! The registry connection, and a copy of its active accounts kept beside it
//! (#979).
//!
//! Every sidecar call checks under the registry lock that its account is
//! still registered, and an account's worker looks its account up several
//! times in each pass. Those checks and lookups read the copy instead of
//! running a query on `registry.sqlite`.
//!
//! The copy always equals the active rows of `accounts`, because:
//!
//! - One process writes a data directory's registry. [`Store::open`] takes
//!   `owner.lock` exclusively and holds it while the store is open, and read
//!   snapshots open the registry read-only.
//! - In that process, every registry write runs on the one connection that
//!   [`Store::registry`] hands out, under the mutex that also holds the copy.
//!   Read snapshots open their own read-only connections and keep no copy.
//! - Only `Store::register` adds a row to `accounts`, and only
//!   `Store::unregister` changes one, by setting `removed_at`. Nothing
//!   deletes a row, or changes its storage mode, profile path or schema
//!   compatibility after it is added.
//! - Both change the copy after their commit succeeds and before they
//!   release the mutex, so no call sees the database and the copy disagree.
//!   A commit that fails may or may not have applied, so the copy is set
//!   aside and read again from the database on its next use.
//!
//! Aliases, key files and media settings live in `account_settings`. They
//! are not copied, and are read with SQL as before. Read snapshots keep no
//! copy: they read their pinned registry with SQL.
//!
//! Editing `registry.sqlite` by hand while the daemon runs is unsupported.
//! The daemon would not see an account added or removed that way until it
//! restarts.
use crate::{store_counts, Account, Store};
use anyhow::{bail, Context, Result};
use rusqlite::{Connection, OptionalExtension};
use std::{
    collections::BTreeMap,
    ops::{Deref, DerefMut},
    panic::Location,
    path::PathBuf,
    sync::MutexGuard,
};

/// The registry connection and its active accounts.
pub(crate) struct Registry {
    connection: Connection,
    active: Active,
}

/// The active rows of `accounts`, by ID.
enum Active {
    /// Not kept: a read snapshot reads its pinned registry with SQL.
    Unkept,
    /// Read again from the database on next use, after a failed commit.
    Unknown,
    Known(BTreeMap<String, Account>),
}

impl Registry {
    /// The store's own registry, with a copy of its active accounts.
    pub(crate) fn mirrored(connection: Connection) -> Result<Self> {
        let active = Active::Known(by_id(select_active(&connection)?));
        Ok(Self { connection, active })
    }

    /// A read snapshot's pinned registry, which keeps no copy.
    pub(crate) fn pinned(connection: Connection) -> Self {
        let active = Active::Unkept;
        Self { connection, active }
    }

    pub(crate) fn into_connection(self) -> Connection {
        self.connection
    }
}

pub(crate) struct RegistryGuard<'a> {
    registry: MutexGuard<'a, Option<Registry>>,
    _scope: store_counts::Scope,
}

impl Deref for RegistryGuard<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        let registry = self.registry.as_ref();
        &registry
            .expect("registry connection checked open")
            .connection
    }
}

impl DerefMut for RegistryGuard<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        &mut self.open().connection
    }
}

impl Store {
    #[track_caller]
    pub(crate) fn registry(&self) -> Result<RegistryGuard<'_>> {
        let scope = store_counts::scope(Location::caller());
        let guard = self
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("registry lock poisoned"))?;
        if guard.is_none() {
            bail!("store is closed");
        }
        Ok(RegistryGuard {
            registry: guard,
            _scope: scope,
        })
    }
}

impl RegistryGuard<'_> {
    fn open(&mut self) -> &mut Registry {
        let registry = self.registry.as_mut();
        registry.expect("registry connection checked open")
    }

    /// The copy of the active accounts, read again first after a failed
    /// commit; `None` for a read snapshot.
    fn active(&mut self) -> Result<Option<&mut BTreeMap<String, Account>>> {
        let registry = self.open();
        if let Active::Unknown = registry.active {
            let active = by_id(select_active(&registry.connection)?);
            registry.active = Active::Known(active);
        }
        Ok(match &mut registry.active {
            Active::Known(active) => Some(active),
            Active::Unkept | Active::Unknown => None,
        })
    }

    /// Fails with "account not found" unless `id` is an active account.
    pub(crate) fn require_registered(&mut self, id: &str) -> Result<()> {
        match self.active()? {
            Some(active) if active.contains_key(id) => Ok(()),
            Some(_) => bail!("account not found"),
            None => require_registered_in(self, id),
        }
    }

    /// One active account, by its ID.
    pub(crate) fn account(&mut self, id: &str) -> Result<Account> {
        let account = match self.active()? {
            Some(active) => active.get(id).cloned(),
            None => {
                let sql = "SELECT id,storage_mode,profile_path,schema_compatibility \
                     FROM accounts WHERE id=?1 AND removed_at IS NULL";
                self.query_row(sql, [id], account_row).optional()?
            }
        };
        account.context("account not found")
    }

    /// The active accounts, ordered by ID.
    pub(crate) fn accounts(&mut self) -> Result<Vec<Account>> {
        match self.active()? {
            Some(active) => Ok(active.values().cloned().collect()),
            None => select_active(self),
        }
    }

    /// Takes the outcome of a commit that changed the active accounts, and
    /// applies `change` to the copy if it succeeded. A failed commit may or
    /// may not have applied, so the copy is read again on its next use.
    pub(crate) fn after_commit(
        &mut self,
        committed: rusqlite::Result<()>,
        change: impl FnOnce(&mut BTreeMap<String, Account>),
    ) -> rusqlite::Result<()> {
        let registry = self.open();
        if committed.is_err() {
            // A read snapshot keeps no copy to set aside; it can't write.
            if !matches!(registry.active, Active::Unkept) {
                registry.active = Active::Unknown;
            }
        } else if let Active::Known(active) = &mut registry.active {
            change(active);
        }
        committed
    }
}

/// Fails with "account not found" unless `id` is an active account in `db`.
pub(crate) fn require_registered_in(db: &Connection, id: &str) -> Result<()> {
    let active: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM accounts WHERE id=?1 AND removed_at IS NULL)",
        [id],
        |r| r.get(0),
    )?;
    if !active {
        bail!("account not found");
    }
    Ok(())
}

/// The active accounts in `db`, ordered by ID.
fn select_active(db: &Connection) -> Result<Vec<Account>> {
    let mut q = db.prepare(
        "SELECT id,storage_mode,profile_path,schema_compatibility FROM accounts \
         WHERE removed_at IS NULL ORDER BY id",
    )?;
    let rows = q.query_map([], account_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn by_id(accounts: Vec<Account>) -> BTreeMap<String, Account> {
    let entries = accounts.into_iter().map(|a| (a.id.clone(), a));
    entries.collect()
}

fn account_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Account> {
    Ok(Account {
        id: r.get(0)?,
        storage_mode: r.get(1)?,
        profile_path: PathBuf::from(r.get::<_, String>(2)?),
        schema_compatibility: r.get(3)?,
    })
}

#[cfg(test)]
#[path = "registry_tests.rs"]
mod tests;
