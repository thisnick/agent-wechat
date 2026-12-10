//! Edits the account made itself to a favorite already on the server (a
//! note's text), stored once the server confirmed them. The item details that
//! follow the edit's sync then store the server's copy, edit count and tag
//! links like any other.
use super::{item_rows, open, xml::XmlVersion, FavoriteUploadStatus, MAX_XML};
use crate::{KeyFile, ProfileError, ProfileLocation, Result, WriteOptions};
use rusqlite::{params, TransactionBehavior};

/// An edit the server stored, from its reply to the edit request, for
/// [`apply_favorite_edited`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FavoriteEdited {
    /// Server ID of the item.
    pub id: u32,
    /// The item's `<favitem>` XML as the server stored it. Must carry a
    /// non-zero `<version>` element.
    pub xml: String,
    /// The server sequence of the edit, or 0 when the reply gave none.
    pub update_seq: u32,
    /// The item's time as the server stored it, or 0 when the reply gave none.
    pub update_time: u32,
}

/// The XML `<version>` of a stored `content` value: `Some(0)` when `content`
/// is empty or has no `<version>` element, `Some(v)` for a valid `<version>`,
/// and `None` when non-empty `content` cannot be parsed or carries an invalid
/// `<version>` (so the row is left alone).
fn stored_xml_version(content: Option<&str>) -> Option<u32> {
    let Some(xml) = content.filter(|xml| !xml.is_empty()) else {
        return Some(0);
    };
    if xml.len() > MAX_XML {
        return None;
    }
    match super::xml::parse(xml).ok()?.version {
        XmlVersion::Absent => Some(0),
        XmlVersion::Valid(version) => Some(version),
        XmlVersion::Invalid => None,
    }
}

/// Store an edit the server confirmed on every row of its server ID, in one
/// transaction of `favorite.db`: the XML in `content`, `update_seq` and
/// `update_time` raised when the edit's values are higher, and upload status 2
/// with no error code. The `version` column (the server's 402 edit count),
/// `sync_status`, source ID, names and tag links stay as they are, so a
/// pending detail read still runs and sets the server's edit count and tag
/// links.
///
/// The write is gated on the XML `<version>` parsed from each row's stored
/// `content`: a row is updated only when its stored XML `<version>` is lower
/// than the edit XML's `<version>`. Replaying the same edit or applying an
/// older edit changes nothing. Returns true when a row changed; refresh the
/// search index for it with [`super::apply_favorite_search_reindex`].
pub fn apply_favorite_edited(
    location: &ProfileLocation,
    keys: &KeyFile,
    edit: &FavoriteEdited,
    options: &WriteOptions,
) -> Result<bool> {
    if edit.id == 0 || edit.xml.is_empty() {
        return Err(ProfileError::InvalidMetadata);
    }
    if edit.xml.len() > MAX_XML {
        return Err(ProfileError::ResourceLimit);
    }
    let XmlVersion::Valid(new_version) = super::xml::parse(&edit.xml)?.version else {
        return Err(ProfileError::InvalidMetadata);
    };
    if new_version == 0 {
        return Err(ProfileError::InvalidMetadata);
    }
    let mut db = open(location, keys, options)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut changed = 0;
    for (local, _) in item_rows(&tx, edit.id)? {
        let earlier: Option<String> = tx.query_row(
            "SELECT content FROM fav_db_item WHERE local_id=?1",
            [local],
            |row| row.get(0),
        )?;
        let Some(stored_version) = stored_xml_version(earlier.as_deref()) else {
            continue;
        };
        if stored_version >= new_version {
            continue;
        }
        changed += tx.execute(
            "UPDATE fav_db_item SET content=?2,\
             update_seq=CASE WHEN ?3>0 AND ?3>COALESCE(update_seq,0) THEN ?3 ELSE update_seq END,\
             update_time=CASE WHEN ?4>0 AND ?4>COALESCE(update_time,0) THEN ?4 ELSE update_time END,\
             upload_status=?5,upload_error_code=0 \
             WHERE local_id=?1",
            params![
                local,
                edit.xml,
                i64::from(edit.update_seq),
                i64::from(edit.update_time),
                FavoriteUploadStatus::Uploaded.stored(),
            ],
        )?;
    }
    tx.commit()?;
    Ok(changed != 0)
}
