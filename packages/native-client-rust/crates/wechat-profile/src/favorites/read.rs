//! Typed reads of `favorite.db` through a [`ProfileReader`].
use super::{
    FavoriteSyncKey, FavoriteSyncStatus, FavoriteTransferStatus, FavoriteUploadStatus,
    FAVORITE_DATABASE, TABLES,
};
use crate::{snapshot::ReadConnection, DatabaseState, ProfileError, ProfileReader, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const DEFAULT_LIMIT: usize = 50;
const MAX_LIMIT: usize = 200;
const MAX_CURSOR: usize = 1024;
const MAX_PENDING: usize = 1_000;
const MAX_TAGS: usize = 10_000;
const MAX_SOURCE_ROWS: usize = 100;

/// Maximum number of `fav_db_item` rows read in one call to
/// [`ProfileReader::favorite_items_batch`].
pub const MAX_FAVORITE_BATCH: usize = 500;

/// Sync and pending-detail status of stored Favorites in `favorite.db`,
/// from [`ProfileReader::favorite_storage_status`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct FavoriteStorageStatus {
    /// Whether `fav_sync_key` is stored in `favorite.db`'s `config` table.
    pub synced: bool,
    /// Number of `fav_db_item` rows whose details are still pending
    /// (`sync_status IN (1, 2)` and `(server_id & 0xffffffff) != 0`).
    pub pending_details_count: u64,
}

/// An item whose details need fetching, from
/// [`ProfileReader::favorite_pending_ids`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FavoritePending {
    /// Row ID in `fav_db_item`; the paging position of the next read.
    pub local_id: i64,
    /// Server ID of the item.
    pub id: u32,
}

/// One stored favorite. Its XML is returned as stored; reading fields out of
/// it is left to the caller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FavoriteItem {
    /// Row ID in `fav_db_item`.
    pub local_id: i64,
    /// Server ID of the item.
    pub id: u32,
    /// Item type (`MM_FAV_ITEM_TYPE`).
    pub item_type: i32,
    /// Item flags.
    pub flag: u32,
    /// Time the item last changed, in seconds.
    pub update_time: u32,
    /// Server sequence of the item's last change.
    pub update_seq: u32,
    /// Stored `version` column.
    pub version: i64,
    /// The `<favitem>` XML, empty until its details are fetched.
    pub content: String,
    /// Source ID of the item (`<source sourceid>`), or empty.
    pub source_id: String,
    /// Account the item was saved from, or empty.
    pub from_user: String,
    /// Group the item was saved from, or empty.
    pub real_chat_name: String,
    /// Stored sync status, or None for a value the official client does not write.
    pub sync_status: Option<FavoriteSyncStatus>,
    /// Stored upload status, or None for a value the official client does not write.
    pub upload_status: Option<FavoriteUploadStatus>,
    /// Server IDs of the item's tags, in link order.
    pub tag_ids: Vec<u32>,
}

/// One `fav_db_item` row with a given source ID, from
/// [`ProfileReader::favorite_source_rows`], including rows not on the server
/// yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FavoriteSourceRow {
    /// Row ID in `fav_db_item`.
    pub local_id: i64,
    /// Server ID of the item, 0 while it is not on the server.
    pub id: u32,
    /// Item type (`MM_FAV_ITEM_TYPE`).
    pub item_type: i32,
    /// Time the item last changed, in seconds. For a row not on the server
    /// yet, it and [`Self::local_id`] form the add request's client ID.
    pub update_time: u32,
    /// The `<favitem>` XML.
    pub content: String,
    /// Stored upload status, or None for a value the official client does not write.
    pub upload_status: Option<FavoriteUploadStatus>,
    /// Whether the official client is still copying the item's media, or
    /// failed to; None for a value it does not write.
    pub trans_res_status: Option<FavoriteTransferStatus>,
    /// The result of the last refused upload, or 0.
    pub upload_error_code: i64,
}

/// One stored tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FavoriteTag {
    /// Row ID in `fav_tag_db_item`.
    pub local_id: i64,
    /// Server ID of the tag.
    pub id: u32,
    /// Tag name.
    pub name: String,
    /// Server sequence of the tag.
    pub seq: u32,
    /// Number of items linked to the tag.
    pub item_count: u64,
}

/// Filters and paging for [`ProfileReader::favorite_items`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FavoriteQuery {
    /// Only items of this type.
    pub item_type: Option<i32>,
    /// Only items linked to the tag with this server ID.
    pub tag: Option<u32>,
    /// Also return items whose details have not been fetched yet (empty
    /// `content`).
    pub include_without_details: bool,
    /// Page size, 1 to 200; 50 when unset.
    pub limit: Option<usize>,
    /// `next_cursor` of the previous page of the same query.
    pub cursor: Option<String>,
}

/// One page of favorites, newest change first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FavoritePage {
    /// Items on this page.
    pub items: Vec<FavoriteItem>,
    /// Cursor of the next page, or None on the last page.
    pub next_cursor: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Cursor {
    version: u8,
    query: String,
    time: i64,
    local_id: i64,
}

fn query_hash(query: &FavoriteQuery) -> String {
    let filters = format!(
        "{:?}|{:?}|{}",
        query.item_type, query.tag, query.include_without_details
    );
    hex::encode(&Sha256::digest(filters.as_bytes())[..16])
}

fn decode_cursor(cursor: &str, query: &str) -> Result<(i64, i64)> {
    if cursor.len() > MAX_CURSOR {
        return Err(ProfileError::InvalidCursor);
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(cursor)
        .map_err(|_| ProfileError::InvalidCursor)?;
    let cursor: Cursor = serde_json::from_slice(&bytes).map_err(|_| ProfileError::InvalidCursor)?;
    if cursor.version != 1 || cursor.query != query {
        return Err(ProfileError::InvalidCursor);
    }
    Ok((cursor.time, cursor.local_id))
}

fn encode_cursor(query: String, time: i64, local_id: i64) -> Result<String> {
    let cursor = Cursor {
        version: 1,
        query,
        time,
        local_id,
    };
    let bytes = serde_json::to_vec(&cursor).map_err(|_| ProfileError::InvalidCursor)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

const ITEM_COLUMNS: &str = "local_id,server_id,type,flag,update_time,update_seq,version,content,\
    source_id,fromusr,realchatname,sync_status,upload_status";

fn item_row(row: &Row<'_>) -> rusqlite::Result<FavoriteItem> {
    let number = |index| Ok::<_, rusqlite::Error>(row.get::<_, Option<i64>>(index)?.unwrap_or(0));
    let text =
        |index| Ok::<_, rusqlite::Error>(row.get::<_, Option<String>>(index)?.unwrap_or_default());
    // Server IDs and times are 32-bit values; a sign-extended ID keeps its
    // low 32 bits.
    Ok(FavoriteItem {
        local_id: row.get(0)?,
        id: number(1)? as u32,
        item_type: number(2)? as i32,
        flag: number(3)? as u32,
        update_time: number(4)? as u32,
        update_seq: number(5)? as u32,
        version: number(6)?,
        content: text(7)?,
        source_id: text(8)?,
        from_user: text(9)?,
        real_chat_name: text(10)?,
        sync_status: row
            .get::<_, Option<i64>>(11)?
            .and_then(FavoriteSyncStatus::from_stored),
        upload_status: row
            .get::<_, Option<i64>>(12)?
            .and_then(FavoriteUploadStatus::from_stored),
        tag_ids: Vec::new(),
    })
}

fn source_row(row: &Row<'_>) -> rusqlite::Result<FavoriteSourceRow> {
    let number = |index| Ok::<_, rusqlite::Error>(row.get::<_, Option<i64>>(index)?.unwrap_or(0));
    Ok(FavoriteSourceRow {
        local_id: row.get(0)?,
        id: number(1)? as u32,
        item_type: number(2)? as i32,
        update_time: number(3)? as u32,
        content: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
        upload_status: row
            .get::<_, Option<i64>>(5)?
            .and_then(FavoriteUploadStatus::from_stored),
        trans_res_status: row
            .get::<_, Option<i64>>(6)?
            .and_then(FavoriteTransferStatus::from_stored),
        upload_error_code: number(7)?,
    })
}

fn with_tags(db: &Connection, mut item: FavoriteItem) -> Result<FavoriteItem> {
    let mut query = db.prepare_cached(
        "SELECT tag_server_id FROM fav_bind_tag_db_item WHERE fav_local_id=?1 ORDER BY rowid",
    )?;
    item.tag_ids = query
        .query_map([item.local_id], |row| row.get::<_, Option<i64>>(0))?
        .map(|tag| tag.map(|tag| tag.unwrap_or(0) as u32))
        .collect::<rusqlite::Result<_>>()?;
    Ok(item)
}

fn with_tags_batch(db: &Connection, items: &mut [FavoriteItem]) -> Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    let index_by_local: std::collections::HashMap<i64, usize> = items
        .iter()
        .enumerate()
        .map(|(index, item)| (item.local_id, index))
        .collect();
    let placeholders: String = (1..=items.len())
        .map(|i| format!("?{i}"))
        .collect::<Vec<_>>()
        .join(",");
    let sql = format!(
        "SELECT fav_local_id,tag_server_id FROM fav_bind_tag_db_item \
         WHERE fav_local_id IN ({placeholders}) ORDER BY rowid"
    );
    let mut query = db.prepare(&sql)?;
    let ids: Vec<i64> = items.iter().map(|item| item.local_id).collect();
    let rows = query.query_map(rusqlite::params_from_iter(ids), |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?))
    })?;
    for row in rows {
        let (local_id, tag_id) = row?;
        if let Some(&index) = index_by_local.get(&local_id) {
            items[index].tag_ids.push(tag_id.unwrap_or(0) as u32);
        }
    }
    Ok(())
}

impl ProfileReader {
    /// The Favorites database, None when the profile has none yet.
    fn favorite_database(&self) -> Result<Option<ReadConnection<'_>>> {
        let mut found = self
            .inventory()
            .iter()
            .filter(|db| db.relative_path.rsplit('/').next() == Some("favorite.db"));
        let Some(database) = found.next() else {
            return Ok(None);
        };
        if found.next().is_some() {
            return Err(ProfileError::UnsupportedSchema("favorite.db".into()));
        }
        match database.state {
            DatabaseState::KeyUnavailable => {
                return Err(ProfileError::KeyUnavailable(database.relative_path.clone()))
            }
            DatabaseState::KeyMismatch => {
                return Err(ProfileError::KeyMismatch(database.relative_path.clone()))
            }
            DatabaseState::Readable | DatabaseState::UnsupportedSchema => {}
        }
        let db = self.snapshot.open(&database.relative_path)?;
        crate::schema::check_layout_tables(&db, FAVORITE_DATABASE, TABLES)?;
        Ok(Some(db))
    }

    /// The stored server sync cursor, None before the first stored page or
    /// when the profile has no Favorites database.
    pub fn favorite_sync_key(&self, key: FavoriteSyncKey) -> Result<Option<Vec<u8>>> {
        let Some(db) = self.favorite_database()? else {
            return Ok(None);
        };
        let value = db
            .query_row(
                "SELECT CAST(ValueStdStr AS BLOB) FROM config WHERE Key=?1",
                [key.config_key()],
                |row| row.get::<_, Option<Vec<u8>>>(0),
            )
            .optional()?;
        Ok(value.flatten().filter(|value| !value.is_empty()))
    }

    /// Stored favorites, newest `update_time` first and then by row, with
    /// optional type and tag filters. Rows not on the server yet (server ID 0)
    /// are left out. A cursor continues after the last item it returned, so it
    /// stays valid while sync writes; an item changed meanwhile can move to a
    /// page already read.
    pub fn favorite_items(&self, query: &FavoriteQuery) -> Result<FavoritePage> {
        let limit = query.limit.unwrap_or(DEFAULT_LIMIT);
        if !(1..=MAX_LIMIT).contains(&limit) {
            return Err(ProfileError::InvalidQuery);
        }
        let hash = query_hash(query);
        let after = query
            .cursor
            .as_deref()
            .map(|cursor| decode_cursor(cursor, &hash))
            .transpose()?;
        let Some(db) = self.favorite_database()? else {
            return Ok(FavoritePage {
                items: Vec::new(),
                next_cursor: None,
            });
        };
        let (time, local) = after.unwrap_or((i64::MAX, i64::MAX));
        let sql = format!(
            "SELECT {ITEM_COLUMNS} FROM fav_db_item i WHERE COALESCE(server_id,0)!=0 \
             AND (?1 OR COALESCE(sync_status,0)!=1) AND (?2 IS NULL OR type=?2) \
             AND (?3 IS NULL OR EXISTS(SELECT 1 FROM fav_bind_tag_db_item b \
             WHERE b.fav_local_id=i.local_id AND b.tag_server_id=?3)) \
             AND (COALESCE(update_time,0)<?4 OR (COALESCE(update_time,0)=?4 AND local_id<?5)) \
             ORDER BY COALESCE(update_time,0) DESC, local_id DESC LIMIT ?6"
        );
        let mut statement = db.prepare(&sql)?;
        let mut items = statement
            .query_map(
                params![
                    query.include_without_details,
                    query.item_type,
                    query.tag.map(i64::from),
                    time,
                    local,
                    (limit + 1) as i64
                ],
                item_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let more = items.len() > limit;
        items.truncate(limit);
        let next_cursor = match items.last() {
            Some(last) if more => Some(encode_cursor(
                hash,
                i64::from(last.update_time),
                last.local_id,
            )?),
            _ => None,
        };
        let items = items
            .into_iter()
            .map(|item| with_tags(&db, item))
            .collect::<Result<Vec<_>>>()?;
        Ok(FavoritePage { items, next_cursor })
    }

    /// Read up to `limit` (1 to [`MAX_FAVORITE_BATCH`]) stored favorites
    /// newest-first (`COALESCE(update_time, 0) DESC, local_id DESC`), skipping
    /// rows not on the server (`COALESCE(server_id, 0) != 0`), with optional
    /// type and tag filters and continuing strictly after `after`
    /// (`(update_time, local_id)`). Each returned item includes its linked tag
    /// IDs. Returns an empty list when `favorite.db` is absent.
    pub fn favorite_items_batch(
        &self,
        item_type: Option<i32>,
        tag: Option<u32>,
        after: Option<(u32, i64)>,
        limit: usize,
    ) -> Result<Vec<FavoriteItem>> {
        if !(1..=MAX_FAVORITE_BATCH).contains(&limit) {
            return Err(ProfileError::InvalidQuery);
        }
        let Some(db) = self.favorite_database()? else {
            return Ok(Vec::new());
        };
        let (time, local) = match after {
            Some((update_time, local_id)) => (i64::from(update_time), local_id),
            None => (i64::MAX, i64::MAX),
        };
        let sql = format!(
            "SELECT {ITEM_COLUMNS} FROM fav_db_item i \
             WHERE COALESCE(server_id,0)!=0 \
               AND (?1 IS NULL OR type=?1) \
               AND (?2 IS NULL OR EXISTS(SELECT 1 FROM fav_bind_tag_db_item b \
                   WHERE b.fav_local_id=i.local_id AND b.tag_server_id=?2)) \
               AND (COALESCE(update_time,0)<?3 \
                   OR (COALESCE(update_time,0)=?3 AND local_id<?4)) \
             ORDER BY COALESCE(update_time,0) DESC, local_id DESC \
             LIMIT ?5"
        );
        let mut statement = db.prepare(&sql)?;
        let mut items = statement
            .query_map(
                params![item_type, tag.map(i64::from), time, local, limit as i64],
                item_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        with_tags_batch(&db, &mut items)?;
        Ok(items)
    }

    /// Sync and pending-detail status of stored Favorites in `favorite.db`.
    /// Returns `synced: false` and `pending_details_count: 0` when
    /// `favorite.db` is absent.
    pub fn favorite_storage_status(&self) -> Result<FavoriteStorageStatus> {
        let Some(db) = self.favorite_database()? else {
            return Ok(FavoriteStorageStatus::default());
        };
        let synced = db
            .query_row(
                "SELECT CAST(ValueStdStr AS BLOB) FROM config WHERE Key=?1",
                [FavoriteSyncKey::Items.config_key()],
                |row| row.get::<_, Option<Vec<u8>>>(0),
            )
            .optional()?
            .flatten()
            .is_some_and(|value| !value.is_empty());
        let pending_details_count: i64 = db.query_row(
            "SELECT COUNT(*) FROM fav_db_item \
             WHERE sync_status IN (1,2) AND (server_id & 4294967295)!=0",
            [],
            |row| row.get(0),
        )?;
        Ok(FavoriteStorageStatus {
            synced,
            pending_details_count: pending_details_count.max(0) as u64,
        })
    }

    /// One stored favorite by server ID, including one whose details have not
    /// been fetched yet.
    pub fn favorite_item(&self, id: u32) -> Result<Option<FavoriteItem>> {
        if id == 0 {
            return Err(ProfileError::InvalidQuery);
        }
        let Some(db) = self.favorite_database()? else {
            return Ok(None);
        };
        let item = db
            .query_row(
                &format!(
                    "SELECT {ITEM_COLUMNS} FROM fav_db_item WHERE server_id=?1 OR server_id=?2 \
                     ORDER BY local_id LIMIT 1"
                ),
                params![super::stored_item_id(id), i64::from(id)],
                item_row,
            )
            .optional()?;
        item.map(|item| with_tags(&db, item)).transpose()
    }

    /// Every row whose source ID is `source_id`, rows on the server first and
    /// then by row ID. The official client looks a message up this way before
    /// it adds it, to change the favorite it already has instead.
    pub fn favorite_source_rows(&self, source_id: &str) -> Result<Vec<FavoriteSourceRow>> {
        if source_id.is_empty() {
            return Err(ProfileError::InvalidQuery);
        }
        let Some(db) = self.favorite_database()? else {
            return Ok(Vec::new());
        };
        let mut statement = db.prepare(
            "SELECT local_id,server_id,type,update_time,content,upload_status,trans_res_status,\
             upload_error_code \
             FROM fav_db_item WHERE source_id=?1 \
             ORDER BY COALESCE(server_id,0)=0, local_id LIMIT ?2",
        )?;
        let rows = statement
            .query_map(params![source_id, MAX_SOURCE_ROWS as i64], source_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Stored tags in server sequence order, each with its number of items.
    pub fn favorite_tags(&self) -> Result<Vec<FavoriteTag>> {
        let Some(db) = self.favorite_database()? else {
            return Ok(Vec::new());
        };
        let mut statement = db.prepare(
            "SELECT t.local_id,t.server_id,t.name,t.seq,(SELECT count(*) FROM fav_bind_tag_db_item b \
             WHERE b.tag_local_id=t.local_id) FROM fav_tag_db_item t \
             ORDER BY COALESCE(t.seq,0), t.local_id LIMIT ?1",
        )?;
        let tags = statement
            .query_map([(MAX_TAGS + 1) as i64], |row| {
                Ok(FavoriteTag {
                    local_id: row.get(0)?,
                    id: row.get::<_, Option<i64>>(1)?.unwrap_or(0) as u32,
                    name: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    seq: row.get::<_, Option<i64>>(3)?.unwrap_or(0) as u32,
                    item_count: row.get::<_, i64>(4)? as u64,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if tags.len() > MAX_TAGS {
            return Err(ProfileError::ResourceLimit);
        }
        Ok(tags)
    }

    /// Up to `limit` items whose details need fetching (sync status 1 or 2)
    /// with a row ID above `after_local_id`, oldest row first, one entry per
    /// server ID. Page through them by passing the last returned
    /// [`FavoritePending::local_id`] back as `after_local_id` (0 to start).
    /// An item with two rows on either side of `after_local_id` appears on
    /// both pages, so skip IDs already handled while paging.
    /// Fetch them in batches of the size the server accepts and store the
    /// results with [`apply_favorite_details`].
    ///
    /// [`apply_favorite_details`]: crate::apply_favorite_details
    pub fn favorite_pending_ids(
        &self,
        after_local_id: i64,
        limit: usize,
    ) -> Result<Vec<FavoritePending>> {
        if !(1..=MAX_PENDING).contains(&limit) {
            return Err(ProfileError::InvalidQuery);
        }
        let Some(db) = self.favorite_database()? else {
            return Ok(Vec::new());
        };
        // One item can have a sign-extended row and an unsigned row (see
        // `item_rows`); both name the same low 32 bits.
        let mut statement = db.prepare(
            "SELECT MIN(local_id),server_id & 4294967295 FROM fav_db_item \
             WHERE sync_status IN (1,2) AND (server_id & 4294967295)!=0 AND local_id>?1 \
             GROUP BY server_id & 4294967295 ORDER BY 1 LIMIT ?2",
        )?;
        let ids = statement
            .query_map(params![after_local_id, limit as i64], |row| {
                Ok(FavoritePending {
                    local_id: row.get(0)?,
                    id: row.get::<_, i64>(1)? as u32,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(ids)
    }
}

#[cfg(test)]
#[path = "read_tests.rs"]
mod tests;
