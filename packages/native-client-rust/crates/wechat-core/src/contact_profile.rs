//! A contact's profile details (gender, region, "What's Up", how and when
//! they were added), read from the contact's saved `extra_buffer`, where the
//! official Linux 4.1.13.26 client keeps them. Values are returned as WeChat
//! sent them; the official client's names for region codes are not shipped.
use crate::own_profile_types::short_bytes_hash;
use crate::ContactGender;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

/// Where a contact says they are, as WeChat sent it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ContactRegion {
    /// Country or region code, such as `US` or `CN`. Null when not set.
    pub country: Option<String>,
    /// Province or state, usually its English name, such as `California`. Null when not set.
    pub province: Option<String>,
    /// City, usually its English name. Null when not set.
    pub city: Option<String>,
}

/// How a contact was added, as the official client names the source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ContactSourceKind {
    /// "QQ ID" (code 1).
    QqId,
    /// "Search Weixin ID" (code 3).
    WechatIdSearch,
    /// "Friend Verification" (code 6).
    FriendVerification,
    /// "Mobile contacts" (code 10).
    PhoneContacts,
    /// "Group chat" (code 14).
    GroupChat,
    /// "Search mobile number" (code 15).
    PhoneNumberSearch,
    /// "Contact card" (code 17).
    ContactCard,
    /// "People Nearby" (code 18).
    PeopleNearby,
    /// "Scan QR Code" (code 30).
    QrCode,
    /// "Facebook contacts" (code 31).
    Facebook,
}

impl ContactSourceKind {
    fn from_code(code: u32) -> Option<Self> {
        Some(match code {
            1 => Self::QqId,
            3 => Self::WechatIdSearch,
            6 => Self::FriendVerification,
            10 => Self::PhoneContacts,
            14 => Self::GroupChat,
            15 => Self::PhoneNumberSearch,
            17 => Self::ContactCard,
            18 => Self::PeopleNearby,
            30 => Self::QrCode,
            31 => Self::Facebook,
            _ => return None,
        })
    }
}

/// How a contact was added.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ContactSource {
    /// The source code WeChat sent.
    pub code: u32,
    /// What the code means. Null for a code the official client shows no name for.
    pub kind: Option<ContactSourceKind>,
}

/// The profile fields a contact read carries, from the saved row. A row this
/// daemon saved before it kept these details, a missing row and an
/// `extra_buffer` this build can't read all give nulls: like labels, these
/// details never fail the read that wants them. A WeCom row keeps another
/// format in `extra_buffer`, so it gives nulls here too. The remark image's
/// address stays out of the contact: whoever has it can fetch the image.
pub(crate) fn add_profile_fields(item: &mut Value, contact: Option<&wechat_profile::Contact>) {
    let description = contact.and_then(saved_description);
    let profile = contact
        .filter(|contact| !crate::peer_classification::openim_peer(&contact.username))
        .and_then(|contact| wechat_profile::contact_profile(contact).ok())
        .unwrap_or_default();
    let gender = u32::try_from(profile.sex)
        .ok()
        .and_then(ContactGender::from_code);
    let region =
        (profile.country.is_some() || profile.province.is_some() || profile.city.is_some())
            .then_some(ContactRegion {
                country: profile.country,
                province: profile.province,
                city: profile.city,
            });
    let source = (profile.source != 0).then(|| ContactSource {
        code: profile.source,
        kind: ContactSourceKind::from_code(profile.source),
    });
    let added_at = (profile.added_at != 0)
        .then(|| chrono::DateTime::from_timestamp(i64::from(profile.added_at), 0))
        .flatten()
        .map(|time| time.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
    item["gender"] = serde_json::to_value(gender).unwrap_or(Value::Null);
    item["region"] = serde_json::to_value(region).unwrap_or(Value::Null);
    item["signature"] = serde_json::to_value(profile.signature).unwrap_or(Value::Null);
    item["source"] = serde_json::to_value(source).unwrap_or(Value::Null);
    let image = profile
        .remark_image_url
        .map(|url| short_bytes_hash(url.as_bytes()));
    item["description"] = serde_json::to_value(description).unwrap_or(Value::Null);
    item["remarkImageRevision"] = serde_json::to_value(image).unwrap_or(Value::Null);
    item["addedAt"] = serde_json::to_value(added_at).unwrap_or(Value::Null);
}

/// The private description saved in the row's `description` column.
pub(crate) fn saved_description(contact: &wechat_profile::Contact) -> Option<String> {
    match contact.raw_fields.get("description") {
        Some(wechat_profile::SqlValue::Text(text)) if !text.is_empty() => Some(text.clone()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_codes_follow_the_official_names_and_others_have_none() {
        assert_eq!(
            ContactSourceKind::from_code(3),
            Some(ContactSourceKind::WechatIdSearch)
        );
        assert_eq!(
            ContactSourceKind::from_code(31),
            Some(ContactSourceKind::Facebook)
        );
        assert_eq!(ContactSourceKind::from_code(2), None);
        assert_eq!(
            serde_json::to_value(ContactSourceKind::QrCode).unwrap(),
            "qr_code"
        );
    }
}
