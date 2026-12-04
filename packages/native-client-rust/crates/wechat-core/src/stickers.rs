//! Receive-only shared stickers. Transport descriptors stay inside the hub.
use crate::quotes::{child, leaf};
use base64::Engine;
use wechat_protocol::{media::StickerDescriptor, protobuf as pb};

pub(crate) struct SharedSticker {
    pub original: Option<StickerDescriptor>,
    pub thumbnail: Option<crate::links::LinkThumbnail>,
}

pub(crate) fn parse(app: roxmltree::Node<'_, '_>, subtype: i32) -> Option<SharedSticker> {
    if subtype != 8 {
        return None;
    }
    let thumbnail = crate::links::thumbnail(app);
    let original = (|| {
        let attach = child(app, "appattach")?;
        let value = |name| leaf(child(attach, name)?);
        let size = value("totallen")?.parse::<u64>().ok()?;
        let md5 = value("emoticonmd5")?;
        let encoded = value("emojiinfo")?;
        if encoded.len() > 32 * 1024 || !valid_identity(size, &md5) {
            return None;
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .ok()?;
        let fields = pb::decode(&bytes).ok()?;
        // The received EmojiInfo carries the original MD5 in field 1 and its
        // direct source in field 2. Alternate/encrypted representations aren't
        // interchangeable with that source. Require agreement with appattach.
        let identity = std::str::from_utf8(pb::data(&fields, 1).ok()?).ok()?;
        if !identity.eq_ignore_ascii_case(&md5) {
            return None;
        }
        let url = std::str::from_utf8(pb::data(&fields, 2).ok()?).ok()?;
        wechat_protocol::media::validate_sticker_url(url).ok()?;
        Some(StickerDescriptor {
            url: url.into(),
            expected_bytes: size,
            expected_md5: md5,
            expires_at: None,
        })
    })();
    (original.is_some() || thumbnail.is_some()).then_some(SharedSticker {
        original,
        thumbnail,
    })
}

fn valid_identity(size: u64, md5: &str) -> bool {
    size > 0
        && size <= 16 * 1024 * 1024
        && md5.len() == 32
        && md5.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(crate) fn ordinary(content: &str) -> Option<StickerDescriptor> {
    if content.len() > 128 * 1024
        || content.to_ascii_uppercase().contains("<!DOCTYPE")
        || content.to_ascii_uppercase().contains("<!ENTITY")
    {
        return None;
    }
    let doc = roxmltree::Document::parse_with_options(
        content,
        roxmltree::ParsingOptions {
            nodes_limit: 4096,
            ..Default::default()
        },
    )
    .ok()?;
    let root = doc.root_element();
    if root.tag_name().name() != "msg"
        || root.tag_name().namespace().is_some()
        || doc
            .descendants()
            .any(|n| n.ancestors().take(34).count() > 32)
    {
        return None;
    }
    let emoji = child(root, "emoji")?;
    let size = emoji.attribute("len")?.parse::<u64>().ok()?;
    let md5 = emoji.attribute("md5")?;
    if !valid_identity(size, md5) {
        return None;
    }
    let url = emoji.attribute("cdnurl")?;
    wechat_protocol::media::validate_sticker_url(url).ok()?;
    let expires_at = match emoji.attribute("expiretime") {
        None | Some("") => None,
        Some(value) => Some(value.parse().ok()?),
    };
    Some(StickerDescriptor {
        url: url.into(),
        expected_bytes: size,
        expected_md5: md5.into(),
        expires_at,
    })
}

pub(crate) fn is_ordinary_or_tp(content: &str) -> bool {
    if ordinary(content).is_some() {
        return true;
    }
    if content.len() > 128 * 1024
        || content.to_ascii_uppercase().contains("<!DOCTYPE")
        || content.to_ascii_uppercase().contains("<!ENTITY")
    {
        return false;
    }
    let Ok(doc) = roxmltree::Document::parse_with_options(
        content,
        roxmltree::ParsingOptions {
            nodes_limit: 4096,
            ..Default::default()
        },
    ) else {
        return false;
    };
    let root = doc.root_element();
    if root.tag_name().name() != "msg"
        || root.tag_name().namespace().is_some()
        || doc
            .descendants()
            .any(|n| n.ancestors().take(34).count() > 32)
    {
        return false;
    }
    let Some(emoji) = child(root, "emoji") else {
        return false;
    };
    let Some(size) = emoji.attribute("len").and_then(|v| v.parse::<u64>().ok()) else {
        return false;
    };
    let Some(md5) = emoji.attribute("md5") else {
        return false;
    };
    if !valid_identity(size, md5) {
        return false;
    }
    let Some(url) = emoji.attribute("tpurl").filter(|v| !v.is_empty()) else {
        return false;
    };
    let Some(auth_key) = emoji.attribute("tpauthkey").filter(|v| !v.is_empty()) else {
        return false;
    };
    let Some(aes_key) = emoji.attribute("aeskey").filter(|v| !v.is_empty()) else {
        return false;
    };
    if aes_key.len() != 32 || !aes_key.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    if !matches!(emoji.attribute("expiretime"), None | Some(""))
        && emoji
            .attribute("expiretime")
            .and_then(|v| v.parse::<u64>().ok())
            .is_none()
    {
        return false;
    }
    wechat_protocol::media::validate_tp_media_url(url).is_ok()
        && wechat_protocol::media::validate_tp_auth_key(auth_key).is_ok()
}

impl crate::Core {
    /// Read Saved membership from the supported official profile without a network refresh.
    pub(crate) fn saved_stickers(&self, account: &str) -> anyhow::Result<crate::CustomStickerList> {
        let saved = self.profile_reader_owned(account)?.saved_stickers()?;
        Ok(crate::CustomStickerList {
            items: saved
                .items
                .into_iter()
                .map(|item| crate::CustomSticker {
                    id: item.id,
                    caption: item.caption,
                    original: None,
                })
                .collect(),
            revision: saved.revision,
            freshness: "profile".into(),
        })
    }
}

pub(crate) fn order_revision(ids: &[String]) -> anyhow::Result<String> {
    use sha2::{Digest, Sha256};
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(ids)?)))
}

#[cfg(test)]
mod tests {
    use super::*;
    const XML: &str = include_str!("../tests/fixtures/shared-sticker.xml");
    fn original(xml: &str) -> Option<StickerDescriptor> {
        crate::quotes::app_message(xml)?.sticker?.original
    }
    #[test]
    fn shared_original_requires_matching_identity_and_one_allowed_source() {
        let descriptor = original(XML).unwrap();
        assert_eq!(descriptor.expected_bytes, 42);
        assert_eq!(descriptor.expected_md5, "0123456789abcdef0123456789abcdef");
        assert!(descriptor.url.ends_with("/synthetic-sticker"));
        for xml in [
            XML.replace("<totallen>42", "<totallen>0"),
            XML.replace("<totallen>42", "<totallen>16777217"),
            XML.replace(
                "<emoticonmd5>0123456789abcdef0123456789abcdef",
                "<emoticonmd5>00000000000000000000000000000000",
            ),
            XML.replace("<emojiinfo>", "<emojiinfo>not-base64:"),
            XML.replace("<type>8", "<type>6"),
            XML.replace(
                "</appattach>",
                "<emojiinfo>duplicate</emojiinfo></appattach>",
            ),
        ] {
            assert!(original(&xml).is_none());
        }
        for bytes in [
            pb::message(&[
                pb::bytes(1, b"0123456789abcdef0123456789abcdef"),
                pb::bytes(2, b"https://127.0.0.1/private"),
            ])
            .unwrap(),
            pb::message(&[
                pb::bytes(1, b"0123456789abcdef0123456789abcdef"),
                pb::bytes(2, b"https://snsvideo.c2c.wechat.com/a"),
                pb::bytes(2, b"https://snsvideo.c2c.wechat.com/b"),
            ])
            .unwrap(),
            vec![10, 255],
        ] {
            let doc = roxmltree::Document::parse(XML).unwrap();
            let old = doc
                .descendants()
                .find(|n| n.has_tag_name("emojiinfo"))
                .unwrap()
                .text()
                .unwrap();
            let xml = XML.replace(
                old,
                &base64::engine::general_purpose::STANDARD.encode(bytes),
            );
            assert!(original(&xml).is_none());
        }
    }
    #[test]
    fn unsupported_original_can_keep_a_valid_thumbnail_without_exposing_transport() {
        let xml = XML.replace("<emojiinfo>", "<emojiinfo>invalid:");
        let sticker = crate::quotes::app_message(&xml).unwrap().sticker.unwrap();
        assert!(sticker.original.is_none());
        assert!(sticker.thumbnail.is_some());
        assert!(crate::quotes::app_message(
            &xml.replace("01010101010101010101010101010101", "bad-key")
        )
        .unwrap()
        .sticker
        .is_none());
    }
}
