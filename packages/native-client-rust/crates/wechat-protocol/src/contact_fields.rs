//! Readers for individual fields of contact sync commands (ModContact,
//! command 2, and DelContact, command 4) on Linux 4.1.13.26.
use crate::{
    controlled_contact_fields, ordinary_identity, protobuf as p, wire, ContactPrivacySettings,
    ContactRecord,
};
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

const FRIEND_PRIVACY_MASK: u32 = 0x810100;

/// Extended profile details extracted from a `ModContact` protobuf record.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContactProfileExtras {
    /// Contact gender (`1` = male, `2` = female) from `ModContact` field `5`.
    pub sex: Option<u32>,
    /// Province label from `ModContact` field `19`.
    pub province: Option<String>,
    /// City label from `ModContact` field `20`.
    pub city: Option<String>,
    /// Country code or label from `ModContact` field `38`.
    pub country: Option<String>,
    /// Profile signature/bio from `ModContact` field `21`.
    pub signature: Option<String>,
    /// Add-friend source code from `ModContact` field `27` (`Source`), falling back to field `18` (`AddContactScene`).
    pub source: Option<i32>,
    /// Friend creation timestamp (Unix seconds) from `ModContact` field `87` (`ContactCreateTime`).
    pub contact_create_time: Option<u32>,
    /// Friend privacy settings decoded from field `8` when field `7` covers `0x810100` and field `8` is not version-controlled.
    pub friend_privacy: Option<ContactPrivacySettings>,
}

fn clean_contact_text(bytes: &[u8], max_bytes: usize) -> Option<String> {
    let raw = std::str::from_utf8(bytes).ok()?.trim();
    if raw.is_empty() || raw.len() > max_bytes {
        return None;
    }
    if raw
        .chars()
        .any(|c| c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
    {
        return None;
    }
    Some(raw.to_owned())
}

/// Extract optional gender, region, signature, add-source (`ModContact` field `27` with field `18`
/// fallback), contact creation time (field `87`), and friend privacy settings from an authenticated
/// `ModContact` record.
pub fn contact_profile_extras(record: &ContactRecord) -> Result<ContactProfileExtras> {
    ordinary_identity(&record.username)?;
    ensure!(
        !record.username.ends_with("@chatroom"),
        "non_group_contact_required"
    );
    ensure!(
        wire::decode_contact_record(&record.raw)?.username == record.username,
        "contact_identity_mismatch"
    );
    let fields = p::decode(&record.raw)?;
    let controlled = controlled_contact_fields(&record.raw)?;

    let varint = |number| match p::optional(&fields, number)? {
        Some(p::Value::Varint(v)) => Ok(Some(*v)),
        Some(_) => bail!("invalid_contact_field_wire_type"),
        None => Ok(None),
    };
    let text = |number, max_bytes| -> Result<Option<String>> {
        Ok(p::optional_data(&fields, number)?.and_then(|b| clean_contact_text(b, max_bytes)))
    };
    let signed_varint = |number| -> Result<Option<i32>> {
        Ok(varint(number)?.and_then(|v| {
            let signed = v as u32 as i32;
            if v <= u32::MAX as u64 || (signed < 0 && v == signed as i64 as u64) {
                Some(signed).filter(|&s| s != 0)
            } else {
                None
            }
        }))
    };

    let sex = varint(5)?
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| matches!(v, 1 | 2));
    let province = text(19, 128)?;
    let city = text(20, 128)?;
    let signature = text(21, 512)?;
    let country = text(38, 128)?;
    let source = match (!controlled.contains(&27))
        .then(|| signed_varint(27))
        .transpose()?
        .flatten()
    {
        Some(v) => Some(v),
        None => signed_varint(18)?,
    };
    let contact_create_time = if controlled.contains(&87) {
        None
    } else {
        varint(87)?
            .and_then(|v| u32::try_from(v).ok())
            .filter(|&t| t > 0)
    };

    let mask = varint(7)?.and_then(|v| u32::try_from(v).ok());
    let primary = if controlled.contains(&8) {
        None
    } else {
        varint(8)?.and_then(|v| u32::try_from(v).ok())
    };
    let friend_privacy = match (mask, primary) {
        (Some(m), Some(flags)) if (m & FRIEND_PRIVACY_MASK) == FRIEND_PRIVACY_MASK => {
            Some(ContactPrivacySettings::from_contact_flags(flags))
        }
        _ => None,
    };

    Ok(ContactProfileExtras {
        sex,
        province,
        city,
        country,
        signature,
        source,
        contact_create_time,
        friend_privacy,
    })
}

#[cfg(test)]
#[path = "contact_fields_tests.rs"]
mod tests;
