//! Favorites the account adds itself, stored in the stages the official
//! client stores them: a row before the add request is sent, then the
//! server's answer on that row. The item stream and item details that follow
//! a successful add then update the row like any other.
use super::{name_id, open, stored_item_id, FavoriteSyncStatus, FavoriteUploadStatus, MAX_XML};
use crate::{KeyFile, ProfileError, ProfileLocation, Result, WriteOptions};
use rusqlite::{params, TransactionBehavior};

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
/// and chat (each name also added to `Name2Id`) and `update_time`. Returns the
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
    let from_id = name_id(&tx, &item.from_user)?;
    let chat_id = name_id(&tx, &item.real_chat_name)?;
    tx.execute(
        "INSERT INTO fav_db_item(server_id,type,update_seq,flag,update_time,version,content,\
         source_id,sync_status,upload_status,upload_error_code,trans_res_status,\
         trans_res_error_code,fromusr,fromusr_id,realchatname,realchatname_id,ext_buf) \
         VALUES(0,?1,0,0,?2,0,?3,?4,?5,?6,0,0,0,?7,?8,?9,?10,'')",
        params![
            item.item_type,
            i64::from(item.update_time),
            item.xml,
            item.source_id,
            FavoriteSyncStatus::Complete.stored(),
            FavoriteUploadStatus::Uploading.stored(),
            item.from_user,
            from_id,
            item.real_chat_name,
            chat_id,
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
/// with the server's copy. Returns false when the row no longer exists.
pub fn apply_favorite_upload_result(
    location: &ProfileLocation,
    keys: &KeyFile,
    local_id: i64,
    result: &FavoriteUploadResult,
    options: &WriteOptions,
) -> Result<bool> {
    let db = open(location, keys, options)?;
    let changed = match *result {
        FavoriteUploadResult::Added {
            id,
            update_seq,
            version,
            update_time,
        } => {
            if id == 0 {
                return Err(ProfileError::InvalidMetadata);
            }
            db.execute(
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
            )?
        }
        FavoriteUploadResult::Touched { update_time } => db.execute(
            "UPDATE fav_db_item SET update_time=?2,sync_status=?3,upload_status=?4,\
             upload_error_code=0 WHERE local_id=?1",
            params![
                local_id,
                i64::from(update_time),
                FavoriteSyncStatus::Complete.stored(),
                FavoriteUploadStatus::Uploaded.stored(),
            ],
        )?,
        FavoriteUploadResult::Refused { code, id } => db.execute(
            "UPDATE fav_db_item SET upload_status=?2,upload_error_code=?3,\
             server_id=COALESCE(?4,server_id) WHERE local_id=?1",
            params![
                local_id,
                FavoriteUploadStatus::Failed.stored(),
                i64::from(code),
                id.filter(|id| *id != 0).map(stored_item_id),
            ],
        )?,
    };
    Ok(changed != 0)
}
