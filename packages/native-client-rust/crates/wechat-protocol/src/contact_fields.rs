//! Readers for individual fields of contact sync commands (ModContact,
//! command 2, and DelContact, command 4) and of their field controls
//! (ModContact field 89) on Linux 4.1.13.26.
use crate::{controlled_contact_fields, protobuf as p, ContactRecord};
use anyhow::{bail, ensure, Result};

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

/// Bound on entries per list and fields per entry.
const MAX_CONTROLS: usize = 256;

/// One entry of a ModContact's field controls (field 89, `FieldUpdateCtrlInfo`):
/// the version WeChat stamped on a group of fields.
///
/// Linux 4.1.13.26 saves the newest entry of each group in the contact's
/// `extra_buffer` (field 43). An update whose version for a saved group is not
/// newer keeps the saved values of the fields that entry lists.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ContactFieldControl {
    /// Group ID (field 1).
    pub group_id: u32,
    /// Version (field 2). 0 when absent; Linux ignores such an entry.
    pub version: u64,
    /// The ModContact field numbers the entry covers (field 4).
    pub fields: Vec<u32>,
    /// The entry's bytes as received, which the profile saves verbatim.
    pub raw: Vec<u8>,
}

/// The field controls (field 89) of a ModContact record, in order. `None` when
/// the record has no field 89, which on Linux also clears the saved controls.
///
/// Read as Linux 4.1.13.26 reads them: the counts (list field 1, entry field 3)
/// are not checked, and any field number is kept, although Linux keeps saved
/// values for 13 of them only. Fails on a malformed list.
pub fn contact_field_controls(raw: &[u8]) -> Result<Option<Vec<ContactFieldControl>>> {
    let fields = p::decode(raw)?;
    let Some(list) = p::optional_data(&fields, 89)? else {
        return Ok(None);
    };
    let list = p::decode(list)?;
    let mut controls = Vec::new();
    for entry in list.iter().filter(|field| field.number == 2) {
        ensure!(controls.len() < MAX_CONTROLS, "contact_control_limit");
        let p::Value::Bytes(entry) = &entry.value else {
            bail!("invalid_contact_control");
        };
        controls.push(field_control(entry)?);
    }
    if !matches!(p::optional(&list, 1)?, None | Some(p::Value::Varint(_))) {
        bail!("invalid_contact_control");
    }
    Ok(Some(controls))
}

fn field_control(raw: &[u8]) -> Result<ContactFieldControl> {
    let info = p::decode(raw)?;
    let small = |number| -> Result<Option<u32>> {
        match p::optional(&info, number)? {
            None => Ok(None),
            Some(p::Value::Varint(value)) => Ok(Some(u32::try_from(*value)?)),
            Some(_) => bail!("invalid_contact_control"),
        }
    };
    let group_id = small(1)?.unwrap_or_default();
    small(3)?;
    let version = match p::optional(&info, 2)? {
        None => 0,
        Some(p::Value::Varint(value)) => *value,
        Some(_) => bail!("invalid_contact_control"),
    };
    let mut fields = Vec::new();
    for field in info.iter().filter(|field| field.number == 4) {
        ensure!(fields.len() < MAX_CONTROLS, "contact_control_limit");
        let p::Value::Bytes(item) = &field.value else {
            bail!("invalid_contact_control");
        };
        let item = p::decode(item)?;
        match p::optional(&item, 1)? {
            None => {}
            Some(p::Value::Varint(number)) => fields.push(u32::try_from(*number)?),
            Some(_) => bail!("invalid_contact_control"),
        }
    }
    Ok(ContactFieldControl {
        group_id,
        version,
        fields,
        raw: raw.to_vec(),
    })
}

#[cfg(test)]
#[path = "contact_fields_tests.rs"]
mod tests;
