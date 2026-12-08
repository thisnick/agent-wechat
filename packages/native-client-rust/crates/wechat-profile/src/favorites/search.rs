//! The Favorites search index, `favorite/favorite_fts.db`. The official client
//! builds it from `fav_db_item` and remembers which `local_id` range it has
//! indexed in `table_info`. Rows added after that range are indexed when it
//! next starts; content changed in place inside the range is not, unless the
//! range is reset, which makes it index every row again.
use crate::{
    writer::{find_database, open_write},
    KeyFile, ProfileError, ProfileLocation, Result, WriteOptions,
};
use rusqlite::{Connection, TransactionBehavior};

/// Path of the Favorites search index under `db_storage`.
pub const FAVORITE_SEARCH_DATABASE: &str = "favorite/favorite_fts.db";
/// The official key-value layout of the index's `table_info`.
const TABLE_INFO: &str = "CREATE TABLE table_info(Key TEXT PRIMARY KEY, ValueInt64 INTEGER, \
    ValueDouble REAL, ValueStdStr TEXT, ValueBlob BLOB)";

/// What [`apply_favorite_search_reindex`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FavoriteSearchReindex {
    /// The indexed range was reset; the official client indexes every item
    /// again when it next starts.
    Reset,
    /// The profile has no search index, or no key for it. The official client
    /// creates and fills one at login, so nothing needs doing.
    NoIndex,
    /// The index has not recorded a range yet, so nothing is marked indexed.
    NoRange,
}

/// Make the official client index every favorite again, after item content
/// already in its search index was replaced in `favorite.db`.
///
/// Sets `fav_fts_start_id` and `fav_fts_end_id` in the index's `table_info` to
/// 0, in one transaction, and changes nothing else: the index tables and the
/// `fav_fts_is_ready` and `fav_fts_table_version` rows are left alone (the
/// official client drops its index without recreating it when
/// `fav_fts_is_ready` is 0, so it is never written). Only rows that already
/// exist are changed. A missing index file, a missing key or a missing range
/// is not an error: see [`FavoriteSearchReindex`]. An index whose
/// `table_info` has another layout is refused with
/// [`ProfileError::UnsupportedSchema`]. Running it again has the same result.
pub fn apply_favorite_search_reindex(
    location: &ProfileLocation,
    keys: &KeyFile,
    options: &WriteOptions,
) -> Result<FavoriteSearchReindex> {
    crate::projection::ownership(location, keys, options)?;
    if !location
        .storage
        .join(FAVORITE_SEARCH_DATABASE)
        .try_exists()?
    {
        return Ok(FavoriteSearchReindex::NoIndex);
    }
    let relative = find_database(location, "favorite_fts.db")?;
    if !keys.databases.contains_key(&relative) && !options.allow_plaintext {
        return Ok(FavoriteSearchReindex::NoIndex);
    }
    let mut db = open_write(location, &relative, keys, options.allow_plaintext)?;
    match table_info_matches(&db)? {
        None => return Ok(FavoriteSearchReindex::NoRange),
        Some(false) => return Err(ProfileError::UnsupportedSchema("favorite_fts.db".into())),
        Some(true) => {}
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let changed = tx.execute(
        "UPDATE table_info SET ValueInt64=0 \
         WHERE Key IN ('fav_fts_start_id','fav_fts_end_id')",
        [],
    )?;
    tx.commit()?;
    Ok(if changed == 0 {
        FavoriteSearchReindex::NoRange
    } else {
        FavoriteSearchReindex::Reset
    })
}

/// Whether `table_info` has the official columns, or None when the index has
/// no `table_info` yet (it has recorded nothing).
fn table_info_matches(db: &Connection) -> Result<Option<bool>> {
    let Some(actual) = crate::schema::inspect_named_table(db, "table_info")? else {
        return Ok(None);
    };
    let expected = Connection::open_in_memory()?;
    expected.execute_batch(TABLE_INFO)?;
    let expected = crate::schema::inspect_named_table(&expected, "table_info")?
        .ok_or(ProfileError::InvalidMetadata)?;
    Ok(Some(
        actual.columns.len() == expected.columns.len()
            && actual
                .columns
                .iter()
                .all(|column| expected.columns.contains(column))
            && actual.triggers.is_empty(),
    ))
}
