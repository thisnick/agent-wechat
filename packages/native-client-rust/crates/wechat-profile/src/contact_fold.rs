//! Saving a chat's fold ("Minimized Groups") once WeChat accepts it, with
//! the local effects Linux 4.1.13.26's `CoModifyContactMsgBoxStatus` has:
//! the contact's flag words change, and `SessionTable.sort_timestamp` moves
//! only when the change unpins a pinned chat. A group's `chat_room` row is
//! not touched. Linux writes these before WeChat replies; callers of this
//! writer save them after.
use crate::known_tables::check_known_table;
use crate::projection::{apply_row, identity, ownership, proto_chunks, var_out, AppliedContactPin};
use crate::reader::thread_previews::{
    joined_group, ordinary_direct_chat, DIRECT_EXT_FLAG_FIELD, GROUP_FOLDED,
};
use crate::writer::{find_database, open_write};
use crate::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use rusqlite::{params, OptionalExtension};

/// Primary flag bit of a pinned chat.
const PINNED: u32 = 0x800;
/// `extra_buffer` field 37 bit of a folded chat.
const EXT_FOLDED: u32 = 0x80;

/// One accepted fold step, as it changes a chat's saved flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ContactFoldWrite {
    /// A group's fold (oplog opcode 74 with 1): sets `contact.flag` bit
    /// `0x10000000` and clears the pin bit `0x800`.
    FoldGroup,
    /// An unfold whose request carried no flag words to save: a group's
    /// opcode 74 with 0, or a direct chat's unmute. Clears `contact.flag` bit
    /// `0x10000000` and bit `0x80` of `extra_buffer` field 37.
    Unfold,
    /// A full-contact write (oplog opcode 2): the primary flags it sent and,
    /// for a direct chat, its secondary flags, saved in `extra_buffer` field
    /// 37. `None` leaves field 37 as it is.
    Contact {
        /// The `contact.flag` the write sent.
        flag: u32,
        /// The secondary flags the write sent.
        secondary: Option<u32>,
    },
}

/// Save one accepted fold step for an ordinary direct chat or a joined
/// group. When the step clears the pin bit of a pinned chat, its session's
/// `sort_timestamp` moves up to `sort_timestamp` (never back). A missing,
/// removed or incomplete contact is left untouched (`None`). The session and
/// contact commits are separate, session first, so a retry of the same step
/// still sees the unpinning.
pub fn apply_contact_fold_patch(
    location: &ProfileLocation,
    keys: &KeyFile,
    username: &str,
    write: ContactFoldWrite,
    sort_timestamp: u32,
    options: &WriteOptions,
) -> Result<Option<AppliedContactPin>> {
    ownership(location, keys, options)?;
    identity(username)?;
    let group = username.ends_with("@chatroom");
    if sort_timestamp == 0 || write == ContactFoldWrite::FoldGroup && !group {
        return Err(ProfileError::InvalidQuery);
    }
    let contact_db = find_database(location, "contact.db")?;
    let session_db = find_database(location, "session.db")?;
    let mut contact = open_write(location, &contact_db, keys, options.allow_plaintext)?;
    let mut session = open_write(location, &session_db, keys, options.allow_plaintext)?;
    check_known_table(&contact, "contact")?;
    check_known_table(&session, "SessionTable")?;
    let contact_tx = contact.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let session_tx = session.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let Some(fields) = contact_tx
        .query_row(
            "SELECT id,flag,local_type,delete_flag,is_in_chat_room,extra_buffer FROM contact WHERE username=?1",
            [username],
            crate::reader::raw,
        )
        .optional()?
    else {
        return Ok(None);
    };
    let Some(old) = crate::reader::num(&fields, "flag").and_then(|flag| u32::try_from(flag).ok())
    else {
        return Ok(None);
    };
    let ordinary = if group {
        joined_group(&fields, Some(old))
    } else {
        ordinary_direct_chat(username, &fields, Some(old))
    };
    if !ordinary || !crate::reader::contact_not_deleted(&fields) {
        return Ok(None);
    }
    let id = crate::reader::num(&fields, "id").ok_or(ProfileError::InvalidMetadata)?;
    let (flag, ext) = match write {
        ContactFoldWrite::FoldGroup => ((old | GROUP_FOLDED) & !PINNED, None),
        ContactFoldWrite::Unfold => (old & !GROUP_FOLDED, Some(ExtChange::Clear)),
        ContactFoldWrite::Contact { flag, secondary } => (flag, secondary.map(ExtChange::Set)),
    };
    let mut row = RawFields::new();
    row.insert("flag".into(), SqlValue::Integer(flag.to_string()));
    if let Some(change) = ext {
        let extra = crate::contact_record::raw_extra(&fields)?.unwrap_or_default();
        let extra = set_ext_flag(&extra, change)?;
        row.insert(
            "extra_buffer".into(),
            SqlValue::Blob(STANDARD.encode(extra)),
        );
    }
    let unpinned = old & PINNED != 0 && flag & PINNED == 0;
    let mut session_projected = false;
    if unpinned {
        let existing: Option<Option<i64>> = session_tx
            .query_row(
                "SELECT sort_timestamp FROM SessionTable WHERE username=?1",
                [username],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(existing) = existing {
            session_projected = true;
            if existing.unwrap_or(0) < i64::from(sort_timestamp) {
                session_tx.execute(
                    "UPDATE SessionTable SET sort_timestamp=?2 WHERE username=?1",
                    params![username, sort_timestamp],
                )?;
            }
        }
    }
    let changed = apply_row(
        &contact_tx,
        "contact",
        "id",
        SqlValue::Integer(id.to_string()),
        &row,
        true,
    )?;
    session_tx.commit()?;
    contact_tx.commit()?;
    Ok(Some(AppliedContactPin {
        local_id: id,
        changed,
        session_projected,
        cross_database_atomic: false,
    }))
}

/// How a step changes `extra_buffer` field 37.
#[derive(Clone, Copy)]
enum ExtChange {
    /// Replace it with the secondary flags WeChat accepted.
    Set(u32),
    /// Clear its fold bit `0x80`.
    Clear,
}

/// `extra` with field 37 changed: the last value read, then replaced by one
/// varint where the first one stood, or appended when there was none. Every
/// other field is kept byte for byte.
fn set_ext_flag(extra: &[u8], change: ExtChange) -> Result<Vec<u8>> {
    let chunks = proto_chunks(extra)?;
    let mut current = 0u32;
    for chunk in chunks.iter().filter(|c| c.field == DIRECT_EXT_FLAG_FIELD) {
        if chunk.wire != 0 {
            return Err(ProfileError::InvalidMetadata);
        }
        current = crate::projection::proto_var(chunk.value, &mut 0)? as u32;
    }
    let value = match change {
        ExtChange::Set(value) => value,
        ExtChange::Clear => current & !EXT_FOLDED,
    };
    let mut field = Vec::new();
    var_out(DIRECT_EXT_FLAG_FIELD << 3, &mut field);
    var_out(value.into(), &mut field);
    let mut out = Vec::with_capacity(extra.len() + field.len());
    let mut placed = false;
    for chunk in &chunks {
        if chunk.field != DIRECT_EXT_FLAG_FIELD {
            out.extend_from_slice(chunk.raw);
        } else if !placed {
            out.extend_from_slice(&field);
            placed = true;
        }
    }
    if !placed {
        out.extend_from_slice(&field);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_37_is_replaced_in_place_and_other_fields_are_kept() {
        // Hand-written: field 10 = 0xffffffff, field 37 = 0x400, field 41 = 5.
        let extra = hex::decode("50ffffffff0fa8028008c80205").unwrap();
        let set = set_ext_flag(&extra, ExtChange::Set(0x480)).unwrap();
        assert_eq!(hex::encode(set), "50ffffffff0fa8028009c80205");
        let folded = hex::decode("50ffffffff0fa8028009c80205").unwrap();
        let cleared = set_ext_flag(&folded, ExtChange::Clear).unwrap();
        assert_eq!(hex::encode(cleared), "50ffffffff0fa8028008c80205");
        // Absent field 37 is appended; a repeated one collapses to one.
        assert_eq!(
            hex::encode(
                set_ext_flag(&hex::decode("c80205").unwrap(), ExtChange::Set(0x80)).unwrap()
            ),
            "c80205a8028001"
        );
        let twice = hex::decode("a80201a80280015001").unwrap();
        assert_eq!(
            hex::encode(set_ext_flag(&twice, ExtChange::Clear).unwrap()),
            "a802005001"
        );
        assert!(set_ext_flag(&hex::decode("aa0200").unwrap(), ExtChange::Clear).is_err());
    }
}
