//! Extended profile fields extracted from `ModContact` records.

use crate::{controlled_contact_fields, protobuf as p, ContactPrivacySettings, ContactRecord};
use anyhow::Result;
use serde::{Deserialize, Serialize};

const FRIEND_PRIVACY_MASK: u32 = 0x810100;

/// Extended profile fields decoded from a `ModContact` record.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactProfileDetails {
    /// Gender (`1` male, `2` female), when supplied.
    pub sex: Option<u32>,
    /// Province string (`ModContact` field 19), when supplied.
    pub province: Option<String>,
    /// City string (`ModContact` field 20), when supplied.
    pub city: Option<String>,
    /// Country code or name (`ModContact` field 38), when supplied.
    pub country: Option<String>,
    /// Personal signature (`ModContact` field 21), when supplied.
    pub signature: Option<String>,
    /// Add-friend scene code (`ModContact` field 26), when non-zero.
    pub source: Option<i32>,
    /// Friend privacy settings decoded from `BitVal` when covered by `BitMask`.
    pub friend_privacy: Option<ContactPrivacySettings>,
}

fn clean_contact_detail_text(bytes: &[u8], max_bytes: usize) -> Option<String> {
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

impl ContactRecord {
    /// Extract optional gender, region, signature, add-source, and friend privacy
    /// settings from this contact's raw `ModContact` bytes.
    pub fn profile_details(&self) -> Result<ContactProfileDetails> {
        let fields = p::decode(&self.raw)?;
        let controlled = controlled_contact_fields(&self.raw)?;
        let varint = |number| match p::optional(&fields, number)? {
            Some(p::Value::Varint(v)) => Ok::<Option<u64>, anyhow::Error>(Some(*v)),
            _ => Ok(None),
        };
        let text_field = |number, max_bytes| -> Result<Option<String>> {
            Ok(p::optional_data(&fields, number)?
                .and_then(|b| clean_contact_detail_text(b, max_bytes)))
        };

        let sex = varint(5)?
            .and_then(|v| u32::try_from(v).ok())
            .filter(|v| matches!(v, 1 | 2));
        let province = text_field(19, 128)?;
        let city = text_field(20, 128)?;
        let signature = text_field(21, 512)?;
        let country = text_field(38, 128)?;
        let source = varint(26)?.and_then(|v| {
            let signed = v as u32 as i32;
            if v <= u32::MAX as u64 || (signed < 0 && v == signed as i64 as u64) {
                Some(signed).filter(|&s| s != 0)
            } else {
                None
            }
        });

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

        Ok(ContactProfileDetails {
            sex,
            province,
            city,
            country,
            signature,
            source,
            friend_privacy,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_profile_details_and_respects_controlled_flags() {
        let raw = p::message(&[
            p::bytes(1, &p::message(&[p::bytes(1, b"wxid_friend")]).unwrap()),
            p::uint(5, 2),
            p::uint(7, u64::from(u32::MAX)),
            p::uint(8, 0x800000),
            p::bytes(19, b"Province"),
            p::bytes(20, b"City"),
            p::bytes(21, b"Signature"),
            p::uint(26, 8),
            p::bytes(38, b"CN"),
        ])
        .unwrap();
        let record = ContactRecord {
            username: "wxid_friend".into(),
            nickname: None,
            remark: None,
            alias: None,
            large_avatar_url: None,
            small_avatar_url: None,
            raw,
        };
        let details = record.profile_details().unwrap();
        assert_eq!(details.sex, Some(2));
        assert_eq!(details.province.as_deref(), Some("Province"));
        assert_eq!(details.city.as_deref(), Some("City"));
        assert_eq!(details.country.as_deref(), Some("CN"));
        assert_eq!(details.signature.as_deref(), Some("Signature"));
        assert_eq!(details.source, Some(8));
        assert!(details.friend_privacy.unwrap().chats_only);
    }
}
