//! Favorites the account adds itself, stored in the stages the official
//! client stores them: a row before the add request is sent, then the
//! server's answer on that row. The item stream and item details that follow
//! a successful add then update the row like any other.
use super::{
    item_rows, open, remove_rows, stored_item_id, FavoriteSyncStatus, FavoriteUploadStatus, MAX_XML,
};
use crate::{KeyFile, ProfileError, ProfileLocation, Result, WriteOptions};
use rusqlite::{params, OptionalExtension, TransactionBehavior};

/// Rows one page of a source ID repair reads, in one transaction.
const REPAIR_PAGE: usize = 200;

/// A favorite about to be sent to the server, from
/// [`apply_favorite_new_item`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FavoriteNewItem {
    /// Item type (`MM_FAV_ITEM_TYPE`).
    pub item_type: i32,
    /// Source ID, by which the official client finds a message already in
    /// Favorites.
    pub source_id: String,
    /// `<source><fromusr>` of the item, or empty.
    pub from_user: String,
    /// `<source><realchatname>` of the item, or empty.
    pub real_chat_name: String,
    /// The `<favitem>` XML that will be sent.
    pub xml: String,
    /// The time the favorite is made, in Unix seconds. With the row ID it
    /// forms the add request's client ID.
    pub update_time: u32,
}

/// The server's answer to sending a favorite, from
/// [`apply_favorite_upload_result`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FavoriteUploadResult {
    /// The server added the favorite.
    Added {
        /// Server ID of the item.
        id: u32,
        /// Server sequence of the change.
        update_seq: u32,
        /// The server's edit count, stored in `version`.
        version: u32,
        /// The time to store, in Unix seconds: the official client stores the
        /// time it received the answer.
        update_time: u32,
    },
    /// The server moved an existing favorite's time.
    Touched {
        /// The new time, in Unix seconds.
        update_time: u32,
    },
    /// The server refused the request.
    Refused {
        /// The server's result.
        code: i32,
        /// The item ID the server returned anyway, if any. The official client
        /// keeps it, so the favorite is changed rather than added next time.
        id: Option<u32>,
    },
}

/// Insert the row of a favorite before it is sent, as the official client
/// does, in one transaction of `favorite.db`: no server ID yet, sync status 3,
/// upload status 1 (uploading), the XML in `content`, the source ID, sender
/// and chat and `update_time`. Like the official client, it leaves the name
/// ID columns 0: the row the item stream brings after the add fills them. Returns the
/// row ID, which with `update_time` forms the add request's client ID; keep
/// both to send the add again. The row is not listed by
/// [`crate::ProfileReader::favorite_items`] until it has a server ID. The
/// official client's search index picks the new row up at its next start, as
/// it does every row added after its indexed range.
pub fn apply_favorite_new_item(
    location: &ProfileLocation,
    keys: &KeyFile,
    item: &FavoriteNewItem,
    options: &WriteOptions,
) -> Result<i64> {
    if item.xml.is_empty() || item.source_id.is_empty() {
        return Err(ProfileError::InvalidMetadata);
    }
    if item.xml.len() > MAX_XML || item.source_id.len() > MAX_XML {
        return Err(ProfileError::ResourceLimit);
    }
    for name in [&item.from_user, &item.real_chat_name] {
        if !name.is_empty() {
            crate::projection::identity(name)?;
        }
    }
    let mut db = open(location, keys, options)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "INSERT INTO fav_db_item(server_id,type,update_seq,flag,update_time,version,content,\
         source_id,sync_status,upload_status,upload_error_code,trans_res_status,\
         trans_res_error_code,fromusr,fromusr_id,realchatname,realchatname_id,ext_buf) \
         VALUES(0,?1,0,0,?2,0,?3,?4,?5,?6,0,0,0,?7,0,?8,0,'')",
        params![
            item.item_type,
            i64::from(item.update_time),
            item.xml,
            item.source_id,
            FavoriteSyncStatus::Complete.stored(),
            FavoriteUploadStatus::Uploading.stored(),
            item.from_user,
            item.real_chat_name,
        ],
    )?;
    let local_id = tx.last_insert_rowid();
    tx.commit()?;
    Ok(local_id)
}

/// Mark a stored favorite as being sent again: upload status 1 and no error
/// code, as the official client marks it before it repeats an add or moves
/// a favorite's time. Returns false when the row no longer exists.
pub fn apply_favorite_upload_started(
    location: &ProfileLocation,
    keys: &KeyFile,
    local_id: i64,
    options: &WriteOptions,
) -> Result<bool> {
    let db = open(location, keys, options)?;
    let changed = db.execute(
        "UPDATE fav_db_item SET upload_status=?2,upload_error_code=0 WHERE local_id=?1",
        params![local_id, FavoriteUploadStatus::Uploading.stored()],
    )?;
    Ok(changed != 0)
}

/// Store the server's answer on the row `local_id`, as the official client
/// does: an added favorite gets its server ID, sequence, edit count (as
/// `version`), the given time and upload status 2; a moved favorite gets the
/// new time and upload status 2; a refused one gets upload status 3 and the
/// result as `upload_error_code`, and the server ID when the server returned
/// one. The XML is left as it is: the item details that follow replace it
/// with the server's copy.
///
/// When the server ID is already on another row, because the item arrived by
/// sync while the request was in flight, that row is the favorite: the row
/// `local_id` is removed instead, so one favorite keeps one row. Returns the
/// row that now holds the favorite, or None when `local_id` no longer exists.
pub fn apply_favorite_upload_result(
    location: &ProfileLocation,
    keys: &KeyFile,
    local_id: i64,
    result: &FavoriteUploadResult,
    options: &WriteOptions,
) -> Result<Option<i64>> {
    if matches!(result, FavoriteUploadResult::Added { id: 0, .. }) {
        return Err(ProfileError::InvalidMetadata);
    }
    let mut db = open(location, keys, options)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let exists = tx
        .query_row(
            "SELECT 1 FROM fav_db_item WHERE local_id=?1",
            [local_id],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if !exists {
        return Ok(None);
    }
    let server_id = match *result {
        FavoriteUploadResult::Added { id, .. } => Some(id),
        FavoriteUploadResult::Refused { id, .. } => id.filter(|id| *id != 0),
        FavoriteUploadResult::Touched { .. } => None,
    };
    if let Some(id) = server_id {
        let synced = item_rows(&tx, id)?
            .into_iter()
            .map(|(local, _)| local)
            .find(|local| *local != local_id);
        if let Some(synced) = synced {
            remove_rows(&tx, &[local_id])?;
            tx.commit()?;
            return Ok(Some(synced));
        }
    }
    match *result {
        FavoriteUploadResult::Added {
            id,
            update_seq,
            version,
            update_time,
        } => tx.execute(
            "UPDATE fav_db_item SET server_id=?2,update_seq=?3,version=?4,update_time=?5,\
             sync_status=?6,upload_status=?7,upload_error_code=0 WHERE local_id=?1",
            params![
                local_id,
                stored_item_id(id),
                i64::from(update_seq),
                i64::from(version),
                i64::from(update_time),
                FavoriteSyncStatus::Complete.stored(),
                FavoriteUploadStatus::Uploaded.stored(),
            ],
        )?,
        FavoriteUploadResult::Touched { update_time } => tx.execute(
            "UPDATE fav_db_item SET update_time=?2,sync_status=?3,upload_status=?4,\
             upload_error_code=0 WHERE local_id=?1",
            params![
                local_id,
                i64::from(update_time),
                FavoriteSyncStatus::Complete.stored(),
                FavoriteUploadStatus::Uploaded.stored(),
            ],
        )?,
        FavoriteUploadResult::Refused { code, .. } => tx.execute(
            "UPDATE fav_db_item SET upload_status=?2,upload_error_code=?3,\
             server_id=COALESCE(?4,server_id) WHERE local_id=?1",
            params![
                local_id,
                FavoriteUploadStatus::Failed.stored(),
                i64::from(code),
                server_id.map(stored_item_id),
            ],
        )?,
    };
    tx.commit()?;
    Ok(Some(local_id))
}

/// Remove the row of a favorite not on the server yet, after its add surely
/// did not reach the server and no later add would find the row again (a
/// note, whose source ID is random). Returns false when no such row exists.
pub fn apply_favorite_unsent_removed(
    location: &ProfileLocation,
    keys: &KeyFile,
    local_id: i64,
    options: &WriteOptions,
) -> Result<bool> {
    let mut db = open(location, keys, options)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let pending = tx
        .query_row(
            "SELECT 1 FROM fav_db_item WHERE local_id=?1 AND COALESCE(server_id,0)=0",
            [local_id],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if pending {
        remove_rows(&tx, &[local_id])?;
    }
    tx.commit()?;
    Ok(pending)
}

/// Replace the XML of a row not on the server yet, before it is sent again:
/// after a refusal named files the server did not find, and once they are
/// uploaded again. Returns false when no such row exists.
pub fn apply_favorite_pending_content(
    location: &ProfileLocation,
    keys: &KeyFile,
    local_id: i64,
    xml: &str,
    options: &WriteOptions,
) -> Result<bool> {
    if xml.is_empty() {
        return Err(ProfileError::InvalidMetadata);
    }
    if xml.len() > MAX_XML {
        return Err(ProfileError::ResourceLimit);
    }
    let db = open(location, keys, options)?;
    let changed = db.execute(
        "UPDATE fav_db_item SET content=?2 WHERE local_id=?1 AND COALESCE(server_id,0)=0",
        params![local_id, xml],
    )?;
    Ok(changed != 0)
}

/// Fill in the source ID of favorites stored without one, from their own
/// XML. Earlier builds of this crate read the source ID from a
/// `<source><sourceid>` element, while the official client writes it as an
/// attribute of `<source>`, so items they synced have an empty source ID and
/// a message already in Favorites was not found by it. Only rows with a
/// server ID, no source ID and XML that names one are read, in row order and
/// a page per transaction, so every such row is reached; rows whose XML has
/// no source ID stay as they are. Returns how many rows were repaired.
pub fn apply_favorite_source_repair(
    location: &ProfileLocation,
    keys: &KeyFile,
    options: &WriteOptions,
) -> Result<usize> {
    let mut db = open(location, keys, options)?;
    let (mut after, mut repaired) = (0_i64, 0);
    loop {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let rows: Vec<(i64, String)> = tx
            .prepare(
                "SELECT local_id,content FROM fav_db_item WHERE local_id>?1 \
                 AND COALESCE(source_id,'')='' AND COALESCE(server_id,0)!=0 \
                 AND instr(content,'sourceid')>0 ORDER BY local_id LIMIT ?2",
            )?
            .query_map(params![after, REPAIR_PAGE as i64], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        for (local, content) in &rows {
            after = *local;
            let Some(source_id) = (content.len() <= MAX_XML)
                .then(|| super::xml::parse(content).ok())
                .flatten()
                .map(|fields| fields.source_id)
                .filter(|id| !id.is_empty())
            else {
                continue;
            };
            tx.execute(
                "UPDATE fav_db_item SET source_id=?2 WHERE local_id=?1",
                params![local, source_id],
            )?;
            repaired += 1;
        }
        tx.commit()?;
        if rows.len() < REPAIR_PAGE {
            return Ok(repaired);
        }
    }
}
