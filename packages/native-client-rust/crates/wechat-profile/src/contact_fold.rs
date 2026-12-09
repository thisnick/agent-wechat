//! Saving a chat's fold ("Minimized Groups") once WeChat accepts it, with
//! the local effects Linux 4.1.13.26's `CoModifyContactMsgBoxStatus` has:
//! the contact's flag words change, and `SessionTable.sort_timestamp` moves
//! only when the change unpins a pinned chat. A group's `chat_room` row and
//! `extra_buffer` are not touched; a group's unfold is
//! [`crate::NativeGroupEdit::Unfold`], the writer pinning a folded group
//! uses. Linux writes these before WeChat replies; callers of this writer
//! save them after.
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
    /// `0x10000000`. A pinned group's pin bit is cleared only by the
    /// full-contact write that follows it ([`Self::Contact`]).
    FoldGroup,
    /// A direct chat's unfold whose request carried no secondary flags to
    /// save, such as an unmute that unfolded it: clears `contact.flag` bit
    /// `0x10000000` and, when `extra_buffer` has field 37, its bit `0x80`.
    UnfoldDirect,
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
    let wrong_kind = match write {
        ContactFoldWrite::FoldGroup => !group,
        ContactFoldWrite::UnfoldDirect => group,
        ContactFoldWrite::Contact { secondary, .. } => group && secondary.is_some(),
    };
    if sort_timestamp == 0 || wrong_kind {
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
        ContactFoldWrite::FoldGroup => (old | GROUP_FOLDED, None),
        ContactFoldWrite::UnfoldDirect => (old & !GROUP_FOLDED, Some(ExtChange::Clear)),
        ContactFoldWrite::Contact { flag, secondary } => (flag, secondary.map(ExtChange::Set)),
    };
    let mut row = RawFields::new();
    row.insert("flag".into(), SqlValue::Integer(flag.to_string()));
    if let Some(change) = ext {
        let extra = crate::contact_record::raw_extra(&fields)?.unwrap_or_default();
        if let Some(extra) = set_ext_flag(&extra, change)? {
            row.insert(
                "extra_buffer".into(),
                SqlValue::Blob(STANDARD.encode(extra)),
            );
        }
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
    /// Clear its fold bit `0x80`, when the field is there.
    Clear,
}

/// `extra` with field 37 changed: the last value read, then replaced by one
/// varint where the first one stood, or for [`ExtChange::Set`] appended when
/// there was none. Every other field is kept byte for byte. `None` when
/// clearing a field that isn't there. A field 37 that isn't a 32-bit varint
/// is [`ProfileError::InvalidMetadata`].
fn set_ext_flag(extra: &[u8], change: ExtChange) -> Result<Option<Vec<u8>>> {
    let chunks = proto_chunks(extra)?;
    let mut current = None;
    for chunk in chunks.iter().filter(|c| c.field == DIRECT_EXT_FLAG_FIELD) {
        if chunk.wire != 0 {
            return Err(ProfileError::InvalidMetadata);
        }
        let value = crate::projection::proto_var(chunk.value, &mut 0)?;
        current = Some(u32::try_from(value).map_err(|_| ProfileError::InvalidMetadata)?);
    }
    let value = match (change, current) {
        (ExtChange::Set(value), _) => value,
        (ExtChange::Clear, Some(current)) => current & !EXT_FOLDED,
        (ExtChange::Clear, None) => return Ok(None),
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
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_37_is_replaced_in_place_and_other_fields_are_kept() {
        // Hand-written: field 10 = 0xffffffff, field 37 = 0x400, field 41 = 5.
        let change = |hex_in: &str, change| {
            set_ext_flag(&hex::decode(hex_in).unwrap(), change).map(|out| out.map(hex::encode))
        };
        let set = change("50ffffffff0fa8028008c80205", ExtChange::Set(0x480)).unwrap();
        assert_eq!(set.as_deref(), Some("50ffffffff0fa8028009c80205"));
        let cleared = change("50ffffffff0fa8028009c80205", ExtChange::Clear).unwrap();
        assert_eq!(cleared.as_deref(), Some("50ffffffff0fa8028008c80205"));
        // An absent field 37 is appended when set and left absent when
        // cleared; a repeated one collapses to one.
        let appended = change("c80205", ExtChange::Set(0x80)).unwrap();
        assert_eq!(appended.as_deref(), Some("c80205a8028001"));
        assert_eq!(change("c80205", ExtChange::Clear).unwrap(), None);
        assert_eq!(change("", ExtChange::Clear).unwrap(), None);
        let twice = change("a80201a80280015001", ExtChange::Clear).unwrap();
        assert_eq!(twice.as_deref(), Some("a802005001"));
        // A length-delimited field 37, or one wider than 32 bits, is refused.
        assert!(change("aa0200", ExtChange::Clear).is_err());
        assert!(change("a8028080808010", ExtChange::Clear).is_err());
    }
}
