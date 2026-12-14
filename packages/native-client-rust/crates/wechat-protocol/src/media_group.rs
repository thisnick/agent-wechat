//! Photos and videos that WeChat shows together as one set.
//!
//! Each item of a set is still its own message. The official Linux client
//! (4.1.13.26) tags every photo and video sent as a set with the same
//! `<extcommoninfo>` element: `uploadmsgimg` (CGI 110) carries it in field 56
//! and `uploadvideo` (CGI 149) in field 58, both as a string.
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::fmt;

/// One set of photos and videos that WeChat shows together. Every item of the set is sent with the
/// same value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "MediaGroupFields", into = "MediaGroupFields")]
pub struct MediaGroup {
    id: uuid::Uuid,
    count: u32,
    media_expire_at: Option<u32>,
}

impl MediaGroup {
    /// The fewest items the official client sends as a set.
    pub const MIN_COUNT: u32 = 3;

    /// A set of `count` items sharing `id`, a version 4 UUID. Use a new ID for every set: the
    /// official client places an item that reuses an ID within 30 days with the earlier set, at
    /// that set's time. There is no upper limit on `count`.
    pub fn new(id: uuid::Uuid, count: u32) -> Result<Self> {
        ensure!(
            id.get_version_num() == 4 && id.get_variant() == uuid::Variant::RFC4122,
            "A media group ID must be a version 4 UUID"
        );
        ensure!(
            count >= Self::MIN_COUNT,
            "A media group needs at least three items"
        );
        Ok(Self {
            id,
            count,
            media_expire_at: None,
        })
    }

    /// The same set with `<media_expire_at>`, a Unix time in seconds. The official client sets it
    /// on every item of a set to 14 days after sending. Zero leaves it out, as the official
    /// client does.
    pub fn with_media_expire_at(self, unix_seconds: u32) -> Self {
        Self {
            media_expire_at: (unix_seconds > 0).then_some(unix_seconds),
            ..self
        }
    }

    /// The set's ID.
    pub fn id(&self) -> uuid::Uuid {
        self.id
    }

    /// The number of items in the set.
    pub fn count(&self) -> u32 {
        self.count
    }

    /// The `<media_expire_at>` Unix time in seconds, when set.
    pub fn media_expire_at(&self) -> Option<u32> {
        self.media_expire_at
    }

    /// The request field carrying the set: `field` is 56 for an image and 58 for a video.
    pub(crate) fn request_field(&self, field: u32) -> Vec<u8> {
        crate::protobuf::bytes(field, self.to_string().as_bytes())
    }
}

/// Writes the `<extcommoninfo>` element sent with each item, including `<media_expire_at>` when
/// set.
impl fmt::Display for MediaGroup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "<extcommoninfo><groupinfo><type>1</type><id>{}</id><count>{}</count></groupinfo>",
            self.id.hyphenated(),
            self.count
        )?;
        if let Some(at) = self.media_expire_at {
            write!(f, "<media_expire_at>{at}</media_expire_at>")?;
        }
        f.write_str("</extcommoninfo>")
    }
}

/// The stored form of a [`MediaGroup`], checked again when read.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MediaGroupFields {
    id: String,
    count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    media_expire_at: Option<u32>,
}

impl TryFrom<MediaGroupFields> for MediaGroup {
    type Error = anyhow::Error;

    fn try_from(value: MediaGroupFields) -> Result<Self> {
        let id = uuid::Uuid::parse_str(&value.id)?;
        ensure!(
            id.hyphenated().to_string() == value.id,
            "A media group ID must be a lowercase hyphenated UUID"
        );
        Ok(Self::new(id, value.count)?.with_media_expire_at(value.media_expire_at.unwrap_or(0)))
    }
}

impl From<MediaGroup> for MediaGroupFields {
    fn from(value: MediaGroup) -> Self {
        Self {
            id: value.id.hyphenated().to_string(),
            count: value.count,
            media_expire_at: value.media_expire_at,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0f8e5d2a-6b1c-4d3e-9f40-1a2b3c4d5e6f";

    fn group(count: u32) -> MediaGroup {
        MediaGroup::new(uuid::Uuid::parse_str(ID).unwrap(), count).unwrap()
    }

    #[test]
    fn accepts_only_version_4_ids_and_sets_of_three_or_more() {
        assert!(MediaGroup::new(uuid::Uuid::nil(), 3).is_err());
        // Version 1 (time-based) UUID.
        let v1 = uuid::Uuid::parse_str("6ba7b810-9dad-11d1-80b4-00c04fd430c8").unwrap();
        assert!(MediaGroup::new(v1, 3).is_err());
        assert!(MediaGroup::new(uuid::Uuid::parse_str(ID).unwrap(), 2).is_err());
        assert_eq!(group(3).count(), 3);
        // The official tagger has no upper limit; mobile pickers allow 99.
        assert_eq!(group(99).count(), 99);
        assert_eq!(group(1000).count(), 1000);
        assert_eq!(group(3).id().hyphenated().to_string(), ID);
        assert_eq!(group(3).media_expire_at(), None);
        assert_eq!(group(3).with_media_expire_at(0).media_expire_at(), None);
    }

    #[test]
    fn writes_the_official_extcommoninfo_element() {
        // Element order and names from `ExtCommonInfo::ToXml` (0x610f060) and
        // `GroupInfo::ToXml` (0x610f7c0) in the official Linux 4.1.13.26 client.
        assert_eq!(
            group(3).to_string(),
            "<extcommoninfo><groupinfo><type>1</type><id>0f8e5d2a-6b1c-4d3e-9f40-1a2b3c4d5e6f</id>\
             <count>3</count></groupinfo></extcommoninfo>"
        );
        assert_eq!(
            group(12).with_media_expire_at(1_797_292_800).to_string(),
            "<extcommoninfo><groupinfo><type>1</type><id>0f8e5d2a-6b1c-4d3e-9f40-1a2b3c4d5e6f</id>\
             <count>12</count></groupinfo><media_expire_at>1797292800</media_expire_at>\
             </extcommoninfo>"
        );
    }

    #[test]
    fn stored_form_is_checked_when_read() {
        let saved = group(4).with_media_expire_at(1_797_292_800);
        let json = serde_json::to_value(saved).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"id": ID, "count": 4, "mediaExpireAt": 1_797_292_800u32})
        );
        assert_eq!(serde_json::from_value::<MediaGroup>(json).unwrap(), saved);
        for bad in [
            serde_json::json!({"id": ID, "count": 2}),
            serde_json::json!({"id": ID.to_uppercase(), "count": 3}),
            serde_json::json!({"id": ID.replace('-', ""), "count": 3}),
            serde_json::json!({"id": "6ba7b810-9dad-11d1-80b4-00c04fd430c8", "count": 3}),
            serde_json::json!({"id": ID, "count": 3, "type": 1}),
        ] {
            assert!(serde_json::from_value::<MediaGroup>(bad).is_err());
        }
    }
}
