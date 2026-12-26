//! Writing single `contact.flag` bits of a saved direct contact: mute
//! `0x200`, star `0x40` and block `0x08`.
use crate::known_tables::check_known_table;
use crate::projection::{apply_row, identity, ownership, AppliedContact};
use crate::writer::{find_database, open_write};
use crate::*;
use rusqlite::OptionalExtension;

/// Apply only a received direct-contact mute bit. Missing or incomplete contact
/// identities cannot establish the other flag bits and are left untouched.
pub fn apply_contact_mute_patch(
    location: &ProfileLocation,
    keys: &KeyFile,
    username: &str,
    muted: bool,
    options: &WriteOptions,
) -> Result<Option<AppliedContact>> {
    apply_contact_flag_patch(location, keys, username, 0x200, muted, options)
}
/// Set or clear one `contact.flag` bit of a saved direct contact, such as
/// mute `0x200`, star `0x40` or block `0x08`, leaving the other bits as they
/// are. A missing, removed or incomplete contact is left untouched (`None`). A
/// ClawBot chat need not be a friend.
pub fn apply_contact_flag_patch(
    location: &ProfileLocation,
    keys: &KeyFile,
    username: &str,
    bit: u32,
    on: bool,
    options: &WriteOptions,
) -> Result<Option<AppliedContact>> {
    ownership(location, keys, options)?;
    identity(username)?;
    if username.ends_with("@chatroom") {
        return Err(ProfileError::InvalidMetadata);
    }
    let clawbot = crate::reader::thread_previews::clawbot_chat(username);
    let db = find_database(location, "contact.db")?;
    let mut c = open_write(location, &db, keys, options.allow_plaintext)?;
    let tx = c.transaction()?;
    check_known_table(&tx, "contact")?;
    let existing = tx
        .query_row(
            "SELECT id,flag FROM contact WHERE username=?1 \
             AND (local_type=1 OR ?2 OR (username NOT LIKE '%@%' AND coalesce(local_type,0) BETWEEN 0 AND 4 \
                  AND (coalesce(verify_flag,0) & 8) != 0)) \
             AND (delete_flag IS NULL OR delete_flag=0)",
            rusqlite::params![username, clawbot],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?)),
        )
        .optional()?;
    let Some((id, Some(flag))) = existing else {
        return Ok(None);
    };
    let Some(flag) = u32::try_from(flag)
        .ok()
        .filter(|flag| clawbot || flag & 1 != 0)
    else {
        return Ok(None);
    };
    let flag = (flag & !bit) | if on { bit } else { 0 };
    let changed = apply_row(
        &tx,
        "contact",
        "id",
        SqlValue::Integer(id.to_string()),
        &[("flag".into(), SqlValue::Integer(flag.to_string()))]
            .into_iter()
            .collect(),
        true,
    )?;
    tx.commit()?;
    Ok(Some(AppliedContact {
        local_id: id,
        changed,
    }))
}
