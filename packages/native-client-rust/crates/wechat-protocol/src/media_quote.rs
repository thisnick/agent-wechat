//! Compact reply references (`<extcommoninfo><refermsg>`) carried by photo, video, voice and
//! sticker replies.
//!
//! Official WeChat Linux 4.1.13.26 and Android 8.0.80 carry `<extcommoninfo>` as a string field on
//! `uploadmsgimg` (CGI 110 field 56), `uploadvideo` (CGI 149 field 58), `sendemoji`
//! (`EmojiUploadInfoReq` field 16 inside CGI 175) and `uploadvoice` (CGI 127 field 24 on Android
//! 8.0.80). When a photo or video reply is also the first item of a media set, `<refermsg>`
//! precedes `<groupinfo>` and `<media_expire_at>` inside the same `<extcommoninfo>` element.
use super::MediaGroup;
use crate::partial_quote::PartialQuoteText;
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::fmt;

/// Compact reply reference to an earlier saved message, carried in `<extcommoninfo><refermsg>` by
/// a photo, video, voice or sticker reply.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "MediaQuoteFields", into = "MediaQuoteFields")]
pub struct MediaQuote {
    server_id: u64,
    created_at: u32,
    partial_text: Option<PartialQuoteText>,
}

impl MediaQuote {
    /// Reference the saved message with `server_id` and creation time `created_at` in Unix
    /// seconds. Both values must be nonzero, and `created_at` must fit in a positive 32-bit
    /// signed timestamp.
    pub fn new(server_id: u64, created_at: u32) -> Result<Self> {
        ensure!(
            server_id > 0,
            "A media reply reference needs a nonzero server message ID"
        );
        ensure!(
            (1..=i32::MAX as u32).contains(&created_at),
            "A media reply reference needs a valid creation timestamp"
        );
        Ok(Self {
            server_id,
            created_at,
            partial_text: None,
        })
    }

    /// Attach a verified partial-text selection for photo, video, or sticker replies.
    pub fn with_partial_text(mut self, partial: PartialQuoteText) -> Result<Self> {
        partial.validate()?;
        self.partial_text = Some(partial);
        Ok(self)
    }

    /// The quoted message's server message ID.
    pub fn server_id(&self) -> u64 {
        self.server_id
    }

    /// The quoted message's creation time, in Unix seconds.
    pub fn created_at(&self) -> u32 {
        self.created_at
    }

    /// Optional verified partial-text selection carried by a photo, video, or sticker reply.
    pub fn partial_text(&self) -> Option<&PartialQuoteText> {
        self.partial_text.as_ref()
    }

    pub(crate) fn write_refermsg(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "<refermsg><svrid>{}</svrid><createtime>{}</createtime>",
            self.server_id, self.created_at
        )?;
        if let Some(partial) = &self.partial_text {
            f.write_str(&partial.to_xml_string())?;
        }
        f.write_str("</refermsg>")
    }

    /// The request field carrying the reply reference (`field` 16 on `EmojiUploadInfoReq`,
    /// `field` 24 on `UploadVoiceRequest`).
    pub(crate) fn request_field(&self, field: u32) -> Vec<u8> {
        crate::protobuf::bytes(field, self.to_string().as_bytes())
    }
}

/// Writes the `<extcommoninfo><refermsg>` element sent with a media reply.
impl fmt::Display for MediaQuote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<extcommoninfo>")?;
        self.write_refermsg(f)?;
        f.write_str("</extcommoninfo>")
    }
}

/// The stored form of a [`MediaQuote`], checked again when read.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MediaQuoteFields {
    server_id: String,
    created_at: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    partial_text: Option<PartialQuoteText>,
}

impl TryFrom<MediaQuoteFields> for MediaQuote {
    type Error = anyhow::Error;

    fn try_from(value: MediaQuoteFields) -> Result<Self> {
        let server_id = value.server_id.parse::<u64>()?;
        ensure!(
            server_id.to_string() == value.server_id,
            "A media reply server ID must be a canonical unsigned decimal integer"
        );
        let quote = Self::new(server_id, value.created_at)?;
        match value.partial_text {
            Some(partial) => quote.with_partial_text(partial),
            None => Ok(quote),
        }
    }
}

impl From<MediaQuote> for MediaQuoteFields {
    fn from(value: MediaQuote) -> Self {
        Self {
            server_id: value.server_id.to_string(),
            created_at: value.created_at,
            partial_text: value.partial_text,
        }
    }
}

/// Optional `<extcommoninfo>` metadata attached to an outgoing photo or video: a media set, a
/// compact reply reference, or both on the first item of a replying set.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct MediaSendOptions {
    group: Option<MediaGroup>,
    quote: Option<MediaQuote>,
}

impl MediaSendOptions {
    /// Empty options for an ordinary photo or video without a set or reply reference.
    pub fn new() -> Self {
        Self::default()
    }

    /// Attach the photo or video to a set of photos and videos.
    pub fn with_group(mut self, group: MediaGroup) -> Self {
        self.group = Some(group);
        self
    }

    /// Mark the photo or video as a reply to an earlier message.
    pub fn with_quote(mut self, quote: MediaQuote) -> Self {
        self.quote = Some(quote);
        self
    }

    /// The set metadata, when attached.
    pub fn group(&self) -> Option<MediaGroup> {
        self.group
    }

    /// The reply reference, when attached.
    pub fn quote(&self) -> Option<&MediaQuote> {
        self.quote.as_ref()
    }

    /// Combined `<extcommoninfo>` XML element for the attached metadata, or `None` when empty.
    pub fn ext_common_info_xml(&self) -> Option<String> {
        if self.quote.is_none() && self.group.is_none() {
            return None;
        }
        struct Combined<'a>(&'a MediaSendOptions);
        impl fmt::Display for Combined<'_> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("<extcommoninfo>")?;
                if let Some(quote) = &self.0.quote {
                    quote.write_refermsg(f)?;
                }
                if let Some(group) = self.0.group {
                    group.write_children(f)?;
                }
                f.write_str("</extcommoninfo>")
            }
        }
        Some(Combined(self).to_string())
    }

    /// The request field carrying `<extcommoninfo>`: `field` is 56 for an image and 58 for a
    /// video.
    pub(crate) fn request_field(&self, field: u32) -> Option<Vec<u8>> {
        self.ext_common_info_xml()
            .map(|xml| crate::protobuf::bytes(field, xml.as_bytes()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        media::{MediaDescriptor, MediaQuality, UploadedImage, UploadedMedia, UploadedVideo},
        media_send::{
            image_request, image_send_request, video_request, video_send_request, VoiceUpload,
            VOICE_UPLOAD_CHUNK_BYTES,
        },
        protobuf as p, AccountState, DeviceProfile,
    };

    const GROUP_ID: &str = "0f8e5d2a-6b1c-4d3e-9f40-1a2b3c4d5e6f";
    const QUOTED_SVR_ID: u64 = 1_234_567_890_123_456_789;
    const QUOTED_TIME: u32 = 1_765_785_600;

    fn sample_quote() -> MediaQuote {
        MediaQuote::new(QUOTED_SVR_ID, QUOTED_TIME).unwrap()
    }

    fn sample_group() -> MediaGroup {
        MediaGroup::new(uuid::Uuid::parse_str(GROUP_ID).unwrap(), 3)
            .unwrap()
            .with_media_expire_at(1_797_292_800)
    }

    fn synthetic_state() -> AccountState {
        AccountState {
            schema: 1,
            device: DeviceProfile {
                device_id: vec![1; 16],
                device_type: "UnifiedPCLinux synthetic x86_64".into(),
                client_version: -227271398,
            },
            uin: 123,
            own_username: "synthetic-user".into(),
            cookie: vec![],
            session_key: vec![1; 16],
            request_key: vec![],
            response_key: vec![],
            auto_auth_key: vec![],
            key_info: vec![],
            database_password: vec![],
            auth_snapshot: Default::default(),
            long_host: "long.weixin.qq.com".into(),
            short_host: "short.weixin.qq.com".into(),
        }
    }

    fn uploaded(quality: MediaQuality, id: &str, size: u32, md5: &str) -> UploadedMedia {
        UploadedMedia {
            descriptor: MediaDescriptor {
                file_id: id.into(),
                aes_key: vec![1; 16],
                quality,
                expected_bytes: Some(u64::from(size)),
                expected_md5: Some(md5.into()),
                strict_size: true,
                expires_at: None,
            },
            plaintext_bytes: size,
            md5: md5.into(),
            sha256: "0".repeat(64),
            file_name: "synthetic.bin".into(),
            width: Some(16),
            height: Some(12),
        }
    }

    #[test]
    fn validates_and_round_trips_media_quote() {
        assert!(MediaQuote::new(0, QUOTED_TIME).is_err());
        assert!(MediaQuote::new(QUOTED_SVR_ID, 0).is_err());
        assert!(MediaQuote::new(QUOTED_SVR_ID, i32::MAX as u32 + 1).is_err());
        let max_valid = MediaQuote::new(u64::MAX, i32::MAX as u32).unwrap();
        assert_eq!(max_valid.server_id(), u64::MAX);
        assert_eq!(max_valid.created_at(), i32::MAX as u32);

        let saved = sample_quote();
        let json = serde_json::to_value(&saved).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "serverId": "1234567890123456789",
                "createdAt": QUOTED_TIME,
            })
        );
        assert_eq!(serde_json::from_value::<MediaQuote>(json).unwrap(), saved);

        let partial = PartialQuoteText::from_byte_range("hello world", 0, 5).unwrap();
        let with_partial = sample_quote().with_partial_text(partial.clone()).unwrap();
        assert_eq!(with_partial.partial_text(), Some(&partial));
        let partial_json = serde_json::to_value(&with_partial).unwrap();
        assert_eq!(
            serde_json::from_value::<MediaQuote>(partial_json).unwrap(),
            with_partial
        );
        assert!(with_partial
            .to_string()
            .contains("<partialtext><start><![CDATA[h]]></start><end><![CDATA[o]]></end>"));
        for bad in [
            serde_json::json!({"serverId": "0", "createdAt": QUOTED_TIME}),
            serde_json::json!({"serverId": "0123", "createdAt": QUOTED_TIME}),
            serde_json::json!({"serverId": "+123", "createdAt": QUOTED_TIME}),
            serde_json::json!({"serverId": "123", "createdAt": 0}),
            serde_json::json!({"serverId": "123", "createdAt": i32::MAX as u32 + 1}),
            serde_json::json!({"serverId": "123", "createdAt": 1, "extra": true}),
        ] {
            assert!(serde_json::from_value::<MediaQuote>(bad).is_err());
        }
    }

    #[test]
    fn writes_official_extcommoninfo_for_quote_and_combined_group() {
        // Child order (<refermsg> before <groupinfo> and <media_expire_at>) matches
        // the official Linux 4.1.13.26 ExtCommonInfo XML serializer.
        assert_eq!(MediaSendOptions::new().ext_common_info_xml(), None);
        assert_eq!(
            sample_quote().to_string(),
            "<extcommoninfo><refermsg><svrid>1234567890123456789</svrid>\
             <createtime>1765785600</createtime></refermsg></extcommoninfo>"
        );
        assert_eq!(
            MediaSendOptions::new()
                .with_quote(sample_quote())
                .ext_common_info_xml()
                .as_deref(),
            Some(
                "<extcommoninfo><refermsg><svrid>1234567890123456789</svrid>\
                 <createtime>1765785600</createtime></refermsg></extcommoninfo>"
            )
        );
        let combined = MediaSendOptions::new()
            .with_group(sample_group())
            .with_quote(sample_quote());
        assert_eq!(combined.group(), Some(sample_group()));
        assert_eq!(combined.quote(), Some(&sample_quote()));
        assert_eq!(
            combined.ext_common_info_xml().as_deref(),
            Some(
                "<extcommoninfo><refermsg><svrid>1234567890123456789</svrid>\
                 <createtime>1765785600</createtime></refermsg>\
                 <groupinfo><type>1</type><id>0f8e5d2a-6b1c-4d3e-9f40-1a2b3c4d5e6f</id>\
                 <count>3</count></groupinfo><media_expire_at>1797292800</media_expire_at>\
                 </extcommoninfo>"
            )
        );
    }

    #[test]
    fn image_and_video_requests_append_independently_derived_extcommoninfo_fields() {
        // Expected protobuf field tags and varint lengths are derived by hand from the
        // official Linux 4.1.13.26 and Android 8.0.80 wire layouts:
        // - uploadmsgimg (CGI 110) field 56, wire type 2: (56 << 3) | 2 = 450 = C2 03
        // - uploadvideo  (CGI 149) field 58, wire type 2: (58 << 3) | 2 = 466 = D2 03
        // - Quote-only <extcommoninfo> is 121 bytes (varint 79).
        // - Combined quote + group + media_expire_at <extcommoninfo> is 264 bytes (varint 88 02).
        let state = synthetic_state();
        let quote_xml = b"<extcommoninfo><refermsg><svrid>1234567890123456789</svrid>\
            <createtime>1765785600</createtime></refermsg></extcommoninfo>";
        assert_eq!(quote_xml.len(), 121);
        let combined_xml = b"<extcommoninfo><refermsg><svrid>1234567890123456789</svrid>\
            <createtime>1765785600</createtime></refermsg>\
            <groupinfo><type>1</type><id>0f8e5d2a-6b1c-4d3e-9f40-1a2b3c4d5e6f</id>\
            <count>3</count></groupinfo><media_expire_at>1797292800</media_expire_at>\
            </extcommoninfo>";
        assert_eq!(combined_xml.len(), 264);

        let image = UploadedImage {
            original: None,
            standard: uploaded(MediaQuality::Standard, "standard-copy", 60, &"1".repeat(32)),
            thumbnail: uploaded(
                MediaQuality::Thumbnail,
                "thumbnail-copy",
                30,
                &"2".repeat(32),
            ),
        };
        let plain_image = image_send_request(&state, "filehelper", "client", &image).unwrap();
        let quoted_image = image_request(
            &state,
            "filehelper",
            "client",
            &image,
            &MediaSendOptions::new().with_quote(sample_quote()),
        )
        .unwrap();
        assert_eq!(
            quoted_image,
            [&plain_image[..], &[0xc2, 0x03, 0x79], quote_xml].concat()
        );
        let grouped_quoted_image = image_request(
            &state,
            "filehelper",
            "client",
            &image,
            &MediaSendOptions::new()
                .with_group(sample_group())
                .with_quote(sample_quote()),
        )
        .unwrap();
        assert_eq!(
            grouped_quoted_image,
            [&plain_image[..], &[0xc2, 0x03, 0x88, 0x02], combined_xml].concat()
        );

        let video = UploadedVideo {
            video: uploaded(MediaQuality::Video, "video-copy", 60, &"1".repeat(32)),
            thumbnail: uploaded(
                MediaQuality::Thumbnail,
                "thumbnail-copy",
                30,
                &"2".repeat(32),
            ),
            original: None,
        };
        let plain_video = video_send_request(&state, "filehelper", "client", &video, 4).unwrap();
        let quoted_video = video_request(
            &state,
            "filehelper",
            "client",
            &video,
            4,
            &MediaSendOptions::new().with_quote(sample_quote()),
        )
        .unwrap();
        assert_eq!(
            quoted_video,
            [&plain_video[..], &[0xd2, 0x03, 0x79], quote_xml].concat()
        );
        let grouped_quoted_video = video_request(
            &state,
            "filehelper",
            "client",
            &video,
            4,
            &MediaSendOptions::new()
                .with_group(sample_group())
                .with_quote(sample_quote()),
        )
        .unwrap();
        assert_eq!(
            grouped_quoted_video,
            [&plain_video[..], &[0xd2, 0x03, 0x88, 0x02], combined_xml].concat()
        );
    }

    #[test]
    fn voice_upload_appends_independently_derived_extcommoninfo_on_every_piece() {
        // Expected protobuf field tag and varint length are derived by hand from the
        // official Android 8.0.80 UploadVoiceRequest wire layout (CGI 127):
        // - field 24 (0x18), wire type 2 (string): (24 << 3) | 2 = 194 = C2 01
        // - Quote-only <extcommoninfo> is 121 bytes (varint 79).
        // - Android 8.0.80 attaches field 24 on every upload piece (first, continuation, final).
        let state = synthetic_state();
        let quote_xml = b"<extcommoninfo><refermsg><svrid>1234567890123456789</svrid>\
            <createtime>1765785600</createtime></refermsg></extcommoninfo>";
        assert_eq!(quote_xml.len(), 121);
        let expected_field_24 = [&[0xc2, 0x01, 0x79][..], quote_xml].concat();

        let make_silk = |len: usize| {
            let mut bytes = vec![0x55; len];
            bytes[0] = 2;
            bytes[1..10].copy_from_slice(b"#!SILK_V3");
            bytes
        };

        // Single-piece voice note (offset = 0, end_flag = 1).
        let short_note = make_silk(64);
        let plain_short = VoiceUpload::new(
            "filehelper",
            "synthetic_voice_short_1",
            1_765_785_601,
            2_000,
            &short_note,
        )
        .unwrap();
        let quoted_short = VoiceUpload::new(
            "filehelper",
            "synthetic_voice_short_1",
            1_765_785_601,
            2_000,
            &short_note,
        )
        .unwrap()
        .with_quote(sample_quote());
        assert_eq!(quoted_short.request_count(), 1);
        let plain_req = plain_short.request(&state).unwrap();
        let quoted_req = quoted_short.request(&state).unwrap();
        assert_eq!(
            quoted_req,
            [&plain_req[..], &expected_field_24[..]].concat()
        );

        // Three-piece voice note (first, continuation, final): field 24 on all three pieces.
        let long_note = make_silk(2 * VOICE_UPLOAD_CHUNK_BYTES + 100);
        let mut plain = VoiceUpload::new(
            "synthetic-room@chatroom",
            "synthetic_voice_long_1",
            1_765_785_602,
            45_000,
            &long_note,
        )
        .unwrap();
        let mut quoted = VoiceUpload::new(
            "synthetic-room@chatroom",
            "synthetic_voice_long_1",
            1_765_785_602,
            45_000,
            &long_note,
        )
        .unwrap()
        .with_quote(sample_quote());
        assert_eq!(quoted.request_count(), 3);

        let intermediate_reply = p::message(&[
            p::bytes(10, &p::uint(1, 0)),
            p::uint(7, 77),
            p::uint(9, 0),
            p::uint(12, 888),
        ])
        .unwrap();

        for (piece, (expected_offset, expected_end_flag, expect_msg_id, expect_field_18)) in [
            (0u64, 0u64, false, true),
            (VOICE_UPLOAD_CHUNK_BYTES as u64, 0u64, true, false),
            ((2 * VOICE_UPLOAD_CHUNK_BYTES) as u64, 1u64, true, false),
        ]
        .into_iter()
        .enumerate()
        {
            let p_req = plain.request(&state).unwrap();
            let q_req = quoted.request(&state).unwrap();
            assert_eq!(
                q_req,
                [&p_req[..], &expected_field_24[..]].concat(),
                "piece {piece}"
            );
            let fields = p::decode(&q_req).unwrap();
            assert_eq!(p::scalar(&fields, 3).unwrap(), expected_offset);
            assert_eq!(p::scalar(&fields, 9).unwrap(), expected_end_flag);
            assert_eq!(p::optional(&fields, 6).unwrap().is_some(), expect_msg_id);
            assert_eq!(p::optional(&fields, 18).unwrap().is_some(), expect_field_18);
            assert_eq!(p::data(&fields, 24).unwrap(), quote_xml);
            if piece < 2 {
                assert!(plain.accept_reply(&intermediate_reply).unwrap().is_none());
                assert!(quoted.accept_reply(&intermediate_reply).unwrap().is_none());
            }
        }
    }
}
