//! Favorites kept by the official client in `favorite/favorite.db`: one
//! `fav_db_item` row per favorite with its `<favitem>` XML, the tags in
//! `fav_tag_db_item`, item-to-tag links in `fav_bind_tag_db_item` and the two
//! server sync cursors in `config`. These functions apply the server's sync
//! pages and item details the way the official client stores them; the caller
//! talks to the server.
use crate::{
    writer::{find_database, open_write},
    DatabaseKey, KeyFile, ProfileError, ProfileLocation, Result, WriteOptions,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use std::collections::BTreeSet;

mod adds;
mod changes;
mod edits;
mod media;
mod read;
mod search;
mod xml;
pub use adds::*;
pub use changes::*;
pub use edits::*;
pub use media::*;
pub use read::*;
pub use search::*;

/// Path of the Favorites database under `db_storage`.
pub const FAVORITE_DATABASE: &str = "favorite/favorite.db";
/// Bit of an item's `flag` that marks it deleted on the server.
pub const FAVORITE_FLAG_DELETED: u32 = 1;
const TABLES: &[&str] = &[
    "fav_db_item",
    "fav_tag_db_item",
    "fav_bind_tag_db_item",
    "config",
    "buff",
    "Name2Id",
];
const MAX_SYNC_KEY: usize = 64 * 1024;
const MAX_CHANGES: usize = 10_000;
const MAX_DETAILS: usize = 1_000;
const MAX_TAG_NAME: usize = 4 * 1024;
const MAX_XML: usize = 4 * 1024 * 1024;
/// `op_code` of a link between an item and one of its tags.
const BOUND: i64 = 1;

/// One item change from a Favorites sync page (selector 1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FavoriteItemChange {
    /// Server ID of the item. The sync message carries it as a signed 32-bit
    /// value; this is its bit pattern.
    pub id: u32,
    /// Item type (`MM_FAV_ITEM_TYPE`, for example 1 text, 2 image, 5 link).
    pub item_type: i32,
    /// Item flags; [`FAVORITE_FLAG_DELETED`] marks a deleted item.
    pub flag: u32,
    /// Time the item last changed, in seconds.
    pub update_time: u32,
    /// Server sequence of the item's last change.
    pub update_seq: u32,
}

/// One tag change from a Favorites tag sync page (selector 4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FavoriteTagChange {
    /// Server ID of the tag.
    pub id: u32,
    /// Tag name.
    pub name: String,
    /// Whether the server deleted the tag.
    pub deleted: bool,
    /// Server sequence of the tag.
    pub seq: u32,
}

/// One item's details from a batch read. Pass only results the server
/// returned with status 0; any other result leaves the item pending.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FavoriteDetail {
    /// Server ID of the item.
    pub id: u32,
    /// Item flags.
    pub flag: u32,
    /// Time the item last changed, in seconds.
    pub update_time: u32,
    /// Server sequence of the item's last change.
    pub update_seq: u32,
    /// How many times the server says the item has changed: 1 when created,
    /// one more for each later change. Stored in `version`, as the official
    /// client does; the XML's own `<version>` element is not that column.
    pub edit_count: u32,
    /// The item's `<favitem>` XML.
    pub xml: String,
}

/// Which server sync cursor a `config` row holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FavoriteSyncKey {
    /// Cursor of item sync (selector 1), stored as `fav_sync_key`.
    Items,
    /// Cursor of tag sync (selector 4), stored as `fav_tag_sync_key`.
    Tags,
}
impl FavoriteSyncKey {
    fn config_key(self) -> &'static str {
        match self {
            Self::Items => "fav_sync_key",
            Self::Tags => "fav_tag_sync_key",
        }
    }
}

/// `fav_db_item.sync_status`: how much of the item the profile holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FavoriteSyncStatus {
    /// 0: not set.
    Unset,
    /// 1: known from a sync page; details not fetched yet.
    NoDetail,
    /// 2: changed on the server since its details were fetched.
    NeedsUpdate,
    /// 3: details stored.
    Complete,
}
impl FavoriteSyncStatus {
    /// The value the official client stores for this status.
    pub fn stored(self) -> i64 {
        match self {
            Self::Unset => 0,
            Self::NoDetail => 1,
            Self::NeedsUpdate => 2,
            Self::Complete => 3,
        }
    }
    /// The status a stored value means, or None for a value the official
    /// client does not write.
    pub fn from_stored(value: i64) -> Option<Self> {
        [
            Self::Unset,
            Self::NoDetail,
            Self::NeedsUpdate,
            Self::Complete,
        ]
        .into_iter()
        .find(|status| status.stored() == value)
    }
}

/// `fav_db_item.upload_status`: whether a locally made item reached the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FavoriteUploadStatus {
    /// 0: not set.
    Unset,
    /// 1: uploading.
    Uploading,
    /// 2: on the server. Every item that arrives by sync has this status.
    Uploaded,
    /// 3: the upload failed.
    Failed,
    /// 5: waiting to upload.
    Pending,
}
impl FavoriteUploadStatus {
    /// The value the official client stores for this status.
    pub fn stored(self) -> i64 {
        match self {
            Self::Unset => 0,
            Self::Uploading => 1,
            Self::Uploaded => 2,
            Self::Failed => 3,
            Self::Pending => 5,
        }
    }
    /// The status a stored value means, or None for a value the official
    /// client does not write.
    pub fn from_stored(value: i64) -> Option<Self> {
        [
            Self::Unset,
            Self::Uploading,
            Self::Uploaded,
            Self::Failed,
            Self::Pending,
        ]
        .into_iter()
        .find(|status| status.stored() == value)
    }
}

/// `fav_db_item.trans_res_status`: whether the official client is copying a
/// favorite's media on the server before it adds the favorite.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FavoriteTransferStatus {
    /// 0: nothing to copy.
    None,
    /// 1: copying.
    Transferring,
    /// 2: copied.
    Succeeded,
    /// 3: the copy failed.
    Failed,
}
impl FavoriteTransferStatus {
    /// The value the official client stores for this status.
    pub fn stored(self) -> i64 {
        match self {
            Self::None => 0,
            Self::Transferring => 1,
            Self::Succeeded => 2,
            Self::Failed => 3,
        }
    }
    /// The status a stored value means, or None for a value the official
    /// client does not write.
    pub fn from_stored(value: i64) -> Option<Self> {
        [
            Self::None,
            Self::Transferring,
            Self::Succeeded,
            Self::Failed,
        ]
        .into_iter()
        .find(|status| status.stored() == value)
    }
    /// True while the official client's copy is going or after it failed;
    /// it neither adds the favorite again nor changes it then.
    pub fn blocks_add(self) -> bool {
        matches!(self, Self::Transferring | Self::Failed)
    }
}

/// What [`apply_favorite_tag_page`] changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FavoriteTagPageApplied {
    /// Tags added or updated.
    pub saved: Vec<u32>,
    /// Tags removed, with their item links.
    pub deleted: Vec<u32>,
    /// Changes left out: tag ID 0 or a name over the size bound.
    pub skipped: usize,
}

/// What [`apply_favorite_item_page`] changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FavoriteItemPageApplied {
    /// Items added as rows waiting for details.
    pub added: Vec<u32>,
    /// Existing items marked as needing their details again.
    pub updated: Vec<u32>,
    /// Items removed, with their tag links.
    pub deleted: Vec<u32>,
    /// Changes left out because their item ID is 0, as the official client does.
    pub skipped: usize,
}

/// An item tag that [`apply_favorite_details`] could not link because the tag
/// is not stored yet. The item's details are stored but it stays at sync
/// status 2, as the official client leaves it; sync tags again and read its
/// details once more to link it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FavoriteUnknownTag {
    /// Server ID of the item.
    pub item: u32,
    /// Server ID of the tag the item lists.
    pub tag: u32,
}

/// What [`apply_favorite_details`] changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FavoriteDetailsApplied {
    /// Items whose details were stored complete (sync status 3).
    pub applied: Vec<u32>,
    /// Items whose earlier stored content was replaced with different
    /// content. Search indexes built from the old content need refreshing.
    pub replaced: Vec<u32>,
    /// Items with no row, for example deleted since they were listed. Nothing
    /// is stored for them.
    pub missing: Vec<u32>,
    /// Items the server returned marked deleted. Their rows are left as they
    /// are, as the official client leaves them: the item stream deletes them.
    pub deleted: Vec<u32>,
    /// Items whose XML could not be read or names a sender this crate cannot
    /// store. They stay pending.
    pub rejected: Vec<u32>,
    /// Tags listed by items but not stored themselves. Those items' details
    /// are stored, but they stay at sync status 2 and are not listed in
    /// [`Self::applied`].
    pub unknown_tags: Vec<FavoriteUnknownTag>,
}

/// Create `favorite/favorite.db` with the official layout in an existing
/// profile that doesn't have it yet, keyed with the account database password,
/// and return its key. New profiles get it from [`initialize_profile`].
///
/// Only a profile with the official directory layout (`contact/contact.db`)
/// whose databases all open with `password` gets one, and no other
/// `favorite.db` may exist. An existing file is never replaced or migrated;
/// other files in `favorite/` (such as `favorite_fts.db`) are left alone.
/// The caller adds the returned key to its protected key manifest before using
/// the database. A crash after the file is published leaves a readable empty
/// database: admit it with a key derived from the password (for example with
/// [`keys_from_password`]) instead of calling this again.
///
/// [`initialize_profile`]: crate::initialize_profile
/// [`keys_from_password`]: crate::keys_from_password
pub fn apply_initialize_favorites(
    location: &ProfileLocation,
    keys: &KeyFile,
    password: &[u8],
    options: &WriteOptions,
) -> Result<DatabaseKey> {
    crate::projection::ownership(location, keys, options)?;
    if find_database(location, "contact.db")? != "contact/contact.db" {
        return Err(ProfileError::UnsupportedSchema("contact.db".into()));
    }
    let mut files = vec![];
    crate::snapshot::walk(&location.storage, &mut files, 0, 4096)?;
    if files
        .iter()
        .any(|path| path.file_name().is_some_and(|name| name == "favorite.db"))
    {
        return Err(ProfileError::UnsupportedFile);
    }
    crate::initialize::create_missing_database(
        location,
        keys,
        password,
        options,
        FAVORITE_DATABASE,
        include_str!("layout/favorite.db.sql"),
    )
}

fn open(location: &ProfileLocation, keys: &KeyFile, options: &WriteOptions) -> Result<Connection> {
    crate::projection::ownership(location, keys, options)?;
    let relative = find_database(location, "favorite.db")?;
    let db = open_write(location, &relative, keys, options.allow_plaintext)?;
    // Refuse anything but the official layout; never migrate an unknown one.
    crate::schema::check_layout_tables(&db, FAVORITE_DATABASE, TABLES)?;
    Ok(db)
}

/// The value the official client stores in `server_id`: the sync message's
/// signed 32-bit ID, sign-extended.
fn stored_item_id(id: u32) -> i64 {
    i64::from(id as i32)
}

fn check_sync_key(next_key: &[u8]) -> Result<()> {
    if next_key.is_empty() {
        return Err(ProfileError::InvalidMetadata);
    }
    if next_key.len() > MAX_SYNC_KEY {
        return Err(ProfileError::ResourceLimit);
    }
    Ok(())
}

fn write_sync_key(db: &Connection, key: FavoriteSyncKey, next_key: &[u8]) -> Result<()> {
    // The official client stores the raw cursor bytes in the TEXT column
    // ValueStdStr, so they keep SQLite type TEXT without being valid UTF-8.
    db.execute(
        "INSERT INTO config(Key,ValueInt64,ValueDouble,ValueStdStr,ValueBlob) \
         VALUES(?1,0,0.0,CAST(?2 AS TEXT),x'') \
         ON CONFLICT(Key) DO UPDATE SET ValueStdStr=excluded.ValueStdStr",
        params![key.config_key(), next_key],
    )?;
    Ok(())
}

/// Store one tag sync page (selector 4) and its next cursor in one
/// transaction of `favorite.db`: a tag is added or updated by server ID, and a
/// deleted tag loses its row and its item links. Call it only for a page whose
/// command list was not empty (an empty list ends sync and its cursor is not
/// stored); a page whose commands were all skipped still stores its cursor.
/// Replaying the same page gives the same rows.
pub fn apply_favorite_tag_page(
    location: &ProfileLocation,
    keys: &KeyFile,
    changes: &[FavoriteTagChange],
    next_key: &[u8],
    options: &WriteOptions,
) -> Result<FavoriteTagPageApplied> {
    check_sync_key(next_key)?;
    if changes.len() > MAX_CHANGES {
        return Err(ProfileError::ResourceLimit);
    }
    let mut db = open(location, keys, options)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let applied = store_tag_changes(&tx, changes)?;
    write_sync_key(&tx, FavoriteSyncKey::Tags, next_key)?;
    tx.commit()?;
    Ok(applied)
}

/// Add, update or delete tags by server ID in an open transaction: a deleted
/// tag loses its row and its item links.
fn store_tag_changes(
    tx: &Connection,
    changes: &[FavoriteTagChange],
) -> Result<FavoriteTagPageApplied> {
    let mut applied = FavoriteTagPageApplied::default();
    for change in changes {
        if change.id == 0 || change.name.len() > MAX_TAG_NAME {
            applied.skipped += 1;
            continue;
        }
        let id = i64::from(change.id);
        if change.deleted {
            tx.execute(
                "DELETE FROM fav_bind_tag_db_item WHERE tag_server_id=?1 OR tag_local_id IN \
                 (SELECT local_id FROM fav_tag_db_item WHERE server_id=?1)",
                [id],
            )?;
            tx.execute("DELETE FROM fav_tag_db_item WHERE server_id=?1", [id])?;
            applied.deleted.push(change.id);
            continue;
        }
        let updated = tx.execute(
            "UPDATE fav_tag_db_item SET name=?2,seq=?3 WHERE server_id=?1",
            params![id, change.name, i64::from(change.seq)],
        )?;
        if updated == 0 {
            tx.execute(
                "INSERT INTO fav_tag_db_item(server_id,name,seq) VALUES(?1,?2,?3)",
                params![id, change.name, i64::from(change.seq)],
            )?;
        }
        applied.saved.push(change.id);
    }
    Ok(applied)
}

/// `(local_id, server_id)` of the `fav_db_item` rows for one server ID. Items
/// saved from this device may hold the unsigned value instead of the
/// sign-extended one, so match both.
fn item_rows(db: &Connection, id: u32) -> Result<Vec<(i64, i64)>> {
    let mut query = db.prepare_cached(
        "SELECT local_id,server_id FROM fav_db_item WHERE server_id=?1 OR server_id=?2 \
         ORDER BY local_id",
    )?;
    let rows = query
        .query_map(params![stored_item_id(id), i64::from(id)], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// Remove rows and their tag links in an open transaction.
fn remove_rows(db: &Connection, local_ids: &[i64]) -> Result<()> {
    for local in local_ids {
        db.execute(
            "DELETE FROM fav_bind_tag_db_item WHERE fav_local_id=?1",
            [local],
        )?;
        db.execute("DELETE FROM fav_db_item WHERE local_id=?1", [local])?;
    }
    Ok(())
}

/// Rows with `source_id` that are not on the server: earlier adds of the
/// same message whose answer was lost or refused.
fn pending_rows(db: &Connection, source_id: &str) -> Result<Vec<i64>> {
    if source_id.is_empty() {
        return Ok(Vec::new());
    }
    let mut query = db.prepare_cached(
        "SELECT local_id FROM fav_db_item WHERE source_id=?1 AND COALESCE(server_id,0)=0",
    )?;
    let rows = query
        .query_map([source_id], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    Ok(rows)
}

/// Store one item sync page (selector 1) and its next cursor in one
/// transaction of `favorite.db`, as the official client does: a new item gets
/// a row waiting for its details (sync status 1), an existing item gets the new
/// type, flag, time and sequence and needs its details again (sync status 2,
/// or still 1), and a deleted item ([`FAVORITE_FLAG_DELETED`]) loses its row
/// and its tag links. Call it only for a page whose command list was not empty;
/// a page whose commands were all skipped still stores its cursor.
pub fn apply_favorite_item_page(
    location: &ProfileLocation,
    keys: &KeyFile,
    changes: &[FavoriteItemChange],
    next_key: &[u8],
    options: &WriteOptions,
) -> Result<FavoriteItemPageApplied> {
    check_sync_key(next_key)?;
    if changes.len() > MAX_CHANGES {
        return Err(ProfileError::ResourceLimit);
    }
    let mut db = open(location, keys, options)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut applied = FavoriteItemPageApplied::default();
    let mut removed = vec![];
    for change in changes {
        if change.id == 0 {
            applied.skipped += 1;
            continue;
        }
        let rows = item_rows(&tx, change.id)?;
        if change.flag & FAVORITE_FLAG_DELETED != 0 {
            for (local, _) in &rows {
                tx.execute(
                    "DELETE FROM fav_bind_tag_db_item WHERE fav_local_id=?1",
                    [local],
                )?;
                tx.execute("DELETE FROM fav_db_item WHERE local_id=?1", [local])?;
            }
            if !rows.is_empty() {
                removed.extend(rows.iter().map(|(local, _)| *local));
                applied.deleted.push(change.id);
            }
            continue;
        }
        let stored = (
            stored_item_id(change.id),
            change.item_type,
            i64::from(change.flag),
            i64::from(change.update_time),
            i64::from(change.update_seq),
        );
        if rows.is_empty() {
            tx.execute(
                "INSERT INTO fav_db_item(server_id,type,flag,update_time,update_seq,version,content,\
                 source_id,sync_status,upload_status,upload_error_code,trans_res_status,\
                 trans_res_error_code,fromusr,fromusr_id,realchatname,realchatname_id,ext_buf) \
                 VALUES(?1,?2,?3,?4,?5,0,'','',1,2,0,0,0,'',0,'',0,'')",
                params![stored.0, stored.1, stored.2, stored.3, stored.4],
            )?;
            applied.added.push(change.id);
        } else {
            tx.execute(
                "UPDATE fav_db_item SET type=?2,flag=?3,update_time=?4,update_seq=?5,upload_status=2,\
                 sync_status=CASE WHEN sync_status=1 THEN 1 ELSE 2 END \
                 WHERE server_id=?1 OR server_id=?6",
                params![
                    stored.0,
                    stored.1,
                    stored.2,
                    stored.3,
                    stored.4,
                    i64::from(change.id)
                ],
            )?;
            applied.updated.push(change.id);
        }
    }
    write_sync_key(&tx, FavoriteSyncKey::Items, next_key)?;
    tx.commit()?;
    remove_search_entries(location, &removed)?;
    Ok(applied)
}

/// Where a deleted item's `favorite_fts.db` row will be removed.
fn remove_search_entries(_location: &ProfileLocation, _local_ids: &[i64]) -> Result<()> {
    // favorite_fts.db is not written yet: the official indexing rule is still being mapped.
    Ok(())
}

fn name_id(db: &Connection, name: &str) -> Result<i64> {
    if name.is_empty() {
        return Ok(0);
    }
    crate::projection::map_id(db, "Name2Id", "user_name", name)
}

/// Store item details from a batch read in one transaction of `favorite.db`,
/// as the official client does: the XML in `content`, the source ID, sender
/// and chat from its `<source>` (each name also added to `Name2Id`), the flag,
/// time and sequence, the edit count as `version`, sync status 3, and the
/// item's tag links rebuilt from its `<tagidlist>`. A listed tag that isn't
/// stored is reported in [`FavoriteDetailsApplied::unknown_tags`] and not
/// linked, and its item stays at sync status 2 so its details are read again;
/// sync tags and then read those details again when that happens. Items
/// without a row are not added, and items marked deleted are skipped. Items
/// whose earlier content was replaced are listed in
/// [`FavoriteDetailsApplied::replaced`]: refresh the search index for them
/// with [`apply_favorite_search_reindex`]. Rows of the same source ID that
/// are not on the server (an add of the same message whose answer was lost)
/// are removed, so the favorite keeps one row.
pub fn apply_favorite_details(
    location: &ProfileLocation,
    keys: &KeyFile,
    details: &[FavoriteDetail],
    options: &WriteOptions,
) -> Result<FavoriteDetailsApplied> {
    if details.len() > MAX_DETAILS {
        return Err(ProfileError::ResourceLimit);
    }
    let mut db = open(location, keys, options)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut applied = FavoriteDetailsApplied::default();
    for detail in details {
        if detail.flag & FAVORITE_FLAG_DELETED != 0 {
            // The deletion arrives on the item stream, which removes the row.
            applied.deleted.push(detail.id);
            continue;
        }
        let rows = item_rows(&tx, detail.id)?;
        if rows.is_empty() {
            applied.missing.push(detail.id);
            continue;
        }
        let Some(parsed) = (detail.xml.len() <= MAX_XML)
            .then(|| xml::parse(&detail.xml).ok())
            .flatten()
        else {
            applied.rejected.push(detail.id);
            continue;
        };
        let names = [&parsed.from_user, &parsed.real_chat_name];
        if names
            .iter()
            .any(|name| !name.is_empty() && crate::projection::identity(name).is_err())
        {
            applied.rejected.push(detail.id);
            continue;
        }
        let from_id = name_id(&tx, &parsed.from_user)?;
        let chat_id = name_id(&tx, &parsed.real_chat_name)?;
        let mut replaced = false;
        let mut unknown_tags = vec![];
        for (local, server_id) in rows {
            let earlier: Option<String> = tx.query_row(
                "SELECT content FROM fav_db_item WHERE local_id=?1",
                [local],
                |row| row.get(0),
            )?;
            replaced |= earlier.is_some_and(|earlier| !earlier.is_empty() && earlier != detail.xml);
            let unknown = bind_tags(&tx, local, server_id, &parsed.tag_ids)?;
            let status = if unknown.is_empty() {
                FavoriteSyncStatus::Complete
            } else {
                FavoriteSyncStatus::NeedsUpdate
            };
            unknown_tags.extend(unknown);
            tx.execute(
                "UPDATE fav_db_item SET content=?2,source_id=?3,fromusr=?4,fromusr_id=?5,\
                 realchatname=?6,realchatname_id=?7,flag=?8,update_time=?9,update_seq=?10,\
                 version=?11,sync_status=?12,upload_status=2 WHERE local_id=?1",
                params![
                    local,
                    detail.xml,
                    parsed.source_id,
                    parsed.from_user,
                    from_id,
                    parsed.real_chat_name,
                    chat_id,
                    i64::from(detail.flag),
                    i64::from(detail.update_time),
                    i64::from(detail.update_seq),
                    i64::from(detail.edit_count),
                    status.stored(),
                ],
            )?;
        }
        // An add of the same message still waiting for its answer is this
        // item: the official client drops such an add once the item has
        // synced, so the favorite keeps one row.
        remove_rows(&tx, &pending_rows(&tx, &parsed.source_id)?)?;
        if unknown_tags.is_empty() {
            applied.applied.push(detail.id);
        }
        let unknown: BTreeSet<u32> = unknown_tags.into_iter().collect();
        applied
            .unknown_tags
            .extend(unknown.into_iter().map(|tag| FavoriteUnknownTag {
                item: detail.id,
                tag,
            }));
        if replaced {
            applied.replaced.push(detail.id);
        }
    }
    tx.commit()?;
    Ok(applied)
}

/// Replace one item's tag links with `tags`. Returns the tags not stored.
fn bind_tags(db: &Connection, local: i64, server_id: i64, tags: &[u32]) -> Result<Vec<u32>> {
    db.execute(
        "DELETE FROM fav_bind_tag_db_item WHERE fav_local_id=?1",
        [local],
    )?;
    let mut unknown = vec![];
    let mut seen = BTreeSet::new();
    for tag in tags {
        if !seen.insert(*tag) {
            continue;
        }
        let tag_local: Option<i64> = db
            .query_row(
                "SELECT local_id FROM fav_tag_db_item WHERE server_id=?1 ORDER BY local_id LIMIT 1",
                [i64::from(*tag)],
                |row| row.get(0),
            )
            .optional()?;
        let Some(tag_local) = tag_local else {
            unknown.push(*tag);
            continue;
        };
        db.execute(
            "INSERT INTO fav_bind_tag_db_item(tag_local_id,tag_server_id,fav_local_id,fav_server_id,op_code) \
             VALUES(?1,?2,?3,?4,?5)",
            params![tag_local, i64::from(*tag), local, server_id, BOUND],
        )?;
    }
    Ok(unknown)
}
