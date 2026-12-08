//! Readers for individual fields of contact sync commands (ModContact,
//! command 2, and DelContact, command 4) on Linux 4.1.13.26.
use crate::{controlled_contact_fields, protobuf as p, ContactRecord};
use anyhow::{bail, Result};

/// Error text for a DelContact whose optional fields 2/3 are not varints.
const INVALID_DELETE_CONTACT_METADATA: &str = "invalid_delete_contact_metadata";
/// Error text for an empty, overlong or control-character identity.
const INVALID_MESSAGE_IDENTITY: &str = "invalid_message_identity";

/// The username a DelContact (sync command 4) removes: field 1 is a nested
/// SKBuiltinString whose field 1 is the username; optional fields 2 and 3
/// must be 32-bit varints.
pub fn decode_deleted_contact(payload: &[u8]) -> Result<String> {
    let fields = p::decode(payload)?;
    let nested = p::decode(p::data(&fields, 1)?)?;
    let username = std::str::from_utf8(p::data(&nested, 1)?)?.to_string();
    if username.is_empty() || username.len() > 512 || username.chars().any(char::is_control) {
        bail!(INVALID_MESSAGE_IDENTITY)
    }
    for number in [2, 3] {
        if let Some(value) = p::optional(&fields, number)? {
            let p::Value::Varint(value) = value else {
                bail!(INVALID_DELETE_CONTACT_METADATA)
            };
            u32::try_from(*value)?;
        }
    }
    Ok(username)
}

/// Whether a ModContact mutes a direct chat, when it says so. Only the
/// understood masks (field 7 `0x200` or `0xa00`) are read from flag field 8;
/// groups, other partial masks and version-controlled flag updates return
/// `None` so the caller keeps their sync receipt.
pub fn contact_mute_patch(record: &ContactRecord) -> Result<Option<bool>> {
    if record.username.ends_with("@chatroom")
        || controlled_contact_fields(&record.raw)?.contains(&8)
    {
        return Ok(None);
    }
    let fields = p::decode(&record.raw)?;
    if !matches!(
        p::optional(&fields, 7)?,
        Some(p::Value::Varint(0x200 | 0xa00))
    ) {
        return Ok(None);
    }
    Ok(match p::optional(&fields, 8)? {
        Some(p::Value::Varint(value)) => u32::try_from(*value).ok().map(|value| value & 0x200 != 0),
        _ => None,
    })
}

/// Whether a ModContact pins the chat, when it says so: mask `u32::MAX` or
/// `0x800`, or `0xa00` for a direct chat, then bit `0x800` of flag field 8.
/// Version-controlled flag updates return `None`.
pub fn contact_pin_patch(record: &ContactRecord) -> Result<Option<bool>> {
    if controlled_contact_fields(&record.raw)?.contains(&8) {
        return Ok(None);
    }
    let fields = p::decode(&record.raw)?;
    let mask = match p::optional(&fields, 7)? {
        Some(p::Value::Varint(mask)) => u32::try_from(*mask)?,
        _ => return Ok(None),
    };
    match mask {
        u32::MAX | 0x800 => {}
        0xa00 if !record.username.ends_with("@chatroom") => {}
        _ => return Ok(None),
    }
    Ok(match p::optional(&fields, 8)? {
        Some(p::Value::Varint(value)) => Some(u32::try_from(*value)? & 0x800 != 0),
        _ => None,
    })
}

#[cfg(test)]
#[path = "contact_fields_tests.rs"]
mod tests;
