//! Changes the account made itself, stored once the server confirmed them:
//! deleted items and the tags a tag request returned. Neither moves a sync
//! cursor; the next sync brings everything else the change caused, such as
//! the items' new tag lists.
use super::{
    item_rows, open, remove_search_entries, store_tag_changes, FavoriteTagChange,
    FavoriteTagPageApplied, MAX_CHANGES,
};
use crate::{KeyFile, ProfileError, ProfileLocation, Result, WriteOptions};
use rusqlite::TransactionBehavior;

/// What [`apply_favorite_deletions`] removed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FavoriteDeletionsApplied {
    /// Items whose rows and tag links were removed.
    pub deleted: Vec<u32>,
    /// Items with no row; nothing was changed for them.
    pub missing: Vec<u32>,
}

/// Remove items the server confirmed deleted, in one transaction of
/// `favorite.db`: every `fav_db_item` row of each server ID and its
/// `fav_bind_tag_db_item` links, as the official client does when a delete
/// request succeeds. Pass only IDs the server reported deleted; items it
/// refused or did not answer for must stay. The sync cursor is not touched,
/// and the deletion that later arrives on the item stream finds nothing left
/// to remove, so replaying either is harmless. Search index rows are left to
/// the official client, as for deletions from sync.
pub fn apply_favorite_deletions(
    location: &ProfileLocation,
    keys: &KeyFile,
    ids: &[u32],
    options: &WriteOptions,
) -> Result<FavoriteDeletionsApplied> {
    if ids.len() > MAX_CHANGES {
        return Err(ProfileError::ResourceLimit);
    }
    let mut db = open(location, keys, options)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut applied = FavoriteDeletionsApplied::default();
    let mut removed = vec![];
    for id in ids {
        let rows = if *id == 0 {
            vec![]
        } else {
            item_rows(&tx, *id)?
        };
        if rows.is_empty() {
            applied.missing.push(*id);
            continue;
        }
        for (local, _) in &rows {
            tx.execute(
                "DELETE FROM fav_bind_tag_db_item WHERE fav_local_id=?1",
                [local],
            )?;
            tx.execute("DELETE FROM fav_db_item WHERE local_id=?1", [local])?;
            removed.push(*local);
        }
        applied.deleted.push(*id);
    }
    tx.commit()?;
    remove_search_entries(location, &removed)?;
    Ok(applied)
}

/// Store tags the server returned from a tag request, in one transaction of
/// `favorite.db`, the same way [`super::apply_favorite_tag_page`] stores
/// tag-stream changes but without moving the tag cursor: tags a binding
/// request created, tags a rename request changed, and tags a delete request
/// confirmed (pass those with `deleted` set; they lose their rows and item
/// links). Replaying the same changes gives the same rows.
pub fn apply_favorite_tags(
    location: &ProfileLocation,
    keys: &KeyFile,
    changes: &[FavoriteTagChange],
    options: &WriteOptions,
) -> Result<FavoriteTagPageApplied> {
    if changes.len() > MAX_CHANGES {
        return Err(ProfileError::ResourceLimit);
    }
    let mut db = open(location, keys, options)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let applied = store_tag_changes(&tx, changes)?;
    tx.commit()?;
    Ok(applied)
}
