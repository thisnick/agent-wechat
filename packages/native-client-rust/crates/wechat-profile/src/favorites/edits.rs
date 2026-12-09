//! Edits the account made itself to a favorite already on the server (a
//! note's text), stored once the server confirmed them. The item details that
//! follow the edit's sync then store the server's copy like any other.
use super::{item_rows, open, FavoriteSyncStatus, FavoriteUploadStatus, MAX_XML};
use crate::{KeyFile, ProfileError, ProfileLocation, Result, WriteOptions};
use rusqlite::{params, TransactionBehavior};

/// An edit the server stored, from its reply to the edit request, for
/// [`apply_favorite_edited`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FavoriteEdited {
    /// Server ID of the item.
    pub id: u32,
    /// The item's `<favitem>` XML as the server stored it.
    pub xml: String,
    /// The server sequence of the edit, or 0 when the reply gave none.
    pub update_seq: u32,
    /// The item's time as the server stored it, or 0 when the reply gave none.
    pub update_time: u32,
    /// The edit version to store in `version`, which follows `<version>` for
    /// a note. Must be non-zero.
    pub version: u32,
}

/// Store an edit the server confirmed on every row of its server ID, in one
/// transaction of `favorite.db`: the XML in `content`, the sequence and time,
/// [`FavoriteEdited::version`] in `version`, sync status 3 and upload status
/// 2 with no error code. The source ID, names and tag links stay as they are,
/// as an edit of a note's text leaves them.
///
/// A row whose stored `version` is already higher than the edit's is never
/// overwritten. When `update_seq` is 0, a row is updated only when its stored
/// `version` is lower than the edit's; otherwise it is updated when its
/// stored sequence is lower than `update_seq`, or equals `update_seq` while
/// the row is still at sync status 2 (waiting for details after an item sync
/// page). Replaying the same edit changes nothing. Returns true when a row
/// changed; refresh the search index for it with
/// [`super::apply_favorite_search_reindex`].
pub fn apply_favorite_edited(
    location: &ProfileLocation,
    keys: &KeyFile,
    edit: &FavoriteEdited,
    options: &WriteOptions,
) -> Result<bool> {
    if edit.id == 0 || edit.version == 0 || edit.xml.is_empty() {
        return Err(ProfileError::InvalidMetadata);
    }
    if edit.xml.len() > MAX_XML {
        return Err(ProfileError::ResourceLimit);
    }
    super::xml::parse(&edit.xml)?;
    let mut db = open(location, keys, options)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut changed = 0;
    for (local, _) in item_rows(&tx, edit.id)? {
        changed += tx.execute(
            "UPDATE fav_db_item SET content=?2,\
             update_seq=CASE WHEN ?3=0 THEN update_seq ELSE ?3 END,\
             update_time=CASE WHEN ?4=0 THEN update_time ELSE ?4 END,\
             version=?5,sync_status=?6,upload_status=?7,upload_error_code=0 \
             WHERE local_id=?1 AND (\
               (?3=0 AND COALESCE(version,0)<?5) OR \
               (?3>0 AND COALESCE(version,0)<=?5 AND (\
                 COALESCE(update_seq,0)<?3 OR \
                 (COALESCE(update_seq,0)=?3 AND sync_status=?8)\
               ))\
             )",
            params![
                local,
                edit.xml,
                i64::from(edit.update_seq),
                i64::from(edit.update_time),
                i64::from(edit.version),
                FavoriteSyncStatus::Complete.stored(),
                FavoriteUploadStatus::Uploaded.stored(),
                FavoriteSyncStatus::NeedsUpdate.stored(),
            ],
        )?;
    }
    tx.commit()?;
    Ok(changed != 0)
}
