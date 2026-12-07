use crate::crypto::sha256_array;
use serde::{Deserialize, Serialize};

/// Non-secret display metadata. Source addresses are deliberately not serialized.
#[derive(Clone, Serialize, Deserialize)]
pub struct MomentMedia {
    /// Position within this exact authenticated object's media list.
    pub index: u32,
    /// Stable media-only fingerprint, unaffected by likes or comments.
    pub cache_key: String,
    /// Native media type value; not a guarantee of the downloaded file format.
    pub media_type: Option<u32>,
    /// Advertised display width, when finite and bounded; not a decode allocation.
    pub width: Option<u32>,
    /// Advertised display height, when finite and bounded.
    pub height: Option<u32>,
    /// Whether a supported preview source was supplied.
    pub preview_available: bool,
    /// Whether a supported original source was supplied.
    pub original_available: bool,
    /// Domain names only, for local failure diagnosis; never paths or queries.
    pub source_hosts: Vec<String>,
    /// Fixed reason when neither source can be admitted.
    pub unavailable_reason: Option<String>,
    #[serde(skip)]
    thumbnail: Option<MomentMediaSource>,
    #[serde(skip)]
    original: Option<MomentMediaSource>,
    #[serde(skip)]
    channels: Option<crate::ChannelsPost>,
}

/// Source material retained only in the authenticated object's native memory.
/// It is deliberately not serializable or printable with Debug.
#[derive(Clone)]
pub struct MomentMediaSource {
    url: zeroize::Zeroizing<String>,
    key: Option<zeroize::Zeroizing<u64>>,
    aes: bool,
}
impl MomentMediaSource {
    /// The admitted HTTPS locator, including conditionally bound SNS query fields.
    /// Never publish this value to UI, diagnostics or persistent logs.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Decode precisely the response-advertised encrypted range. Missing keys,
    /// conflicting modes and out-of-body lengths fail closed. No format guessing.
    pub fn decode(
        &self,
        bytes: &mut [u8],
        full: bool,
        prefix: Option<usize>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            bytes.len() <= 32 * 1024 * 1024 && !self.aes,
            "Unsupported Moments encryption"
        );
        anyhow::ensure!(
            !(full && prefix.is_some()),
            "Conflicting Moments encryption"
        );
        let count = if full {
            bytes.len()
        } else {
            prefix.unwrap_or(0)
        };
        anyhow::ensure!(
            count <= bytes.len() && prefix != Some(0),
            "Invalid Moments encrypted length"
        );
        if count > 0 {
            let key = self
                .key
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("Missing Moments key"))?;
            super::moments_crypto::sns_xor(&mut bytes[..count], **key);
        }
        Ok(())
    }
}
impl MomentMedia {
    /// Resolve only a source retained from this object's XML, not a UI URL.
    pub fn source(&self, preview: bool) -> Option<&str> {
        self.material(preview).map(MomentMediaSource::url)
    }
    /// A shared Channels post must be freshly resolved, never opened from card URLs.
    pub fn channels_post(&self) -> Option<&crate::ChannelsPost> {
        self.channels.as_ref()
    }
    /// Borrow account-bound native transport/decode material; never serialize it.
    pub fn material(&self, preview: bool) -> Option<&MomentMediaSource> {
        if preview && !self.preview_available {
            return None;
        }
        if preview {
            self.thumbnail.as_ref().or(self.original.as_ref())
        } else {
            self.original.as_ref().or(self.thumbnail.as_ref())
        }
    }
}

fn source_material_from_parts(
    raw: &str,
    token: &str,
    key_str: Option<&str>,
    enc_idx_str: Option<&str>,
    media_key: Option<u64>,
    aes: bool,
) -> anyhow::Result<MomentMediaSource> {
    let number = |s: Option<&str>| -> anyhow::Result<Option<u64>> {
        s.filter(|v| !v.is_empty())
            .map(|s| {
                anyhow::ensure!(
                    s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit()),
                    "Invalid Moments source parameter"
                );
                s.parse()
                    .map_err(|_| anyhow::anyhow!("Invalid Moments source parameter"))
            })
            .transpose()
    };
    let key = number(key_str)?.unwrap_or(0);
    let index = enc_idx_str
        .filter(|v| !v.is_empty())
        .map(|s| {
            let digits = s.strip_prefix('-').unwrap_or(s);
            anyhow::ensure!(
                !digits.is_empty() && s.len() <= 11 && digits.bytes().all(|b| b.is_ascii_digit()),
                "Invalid Moments source index"
            );
            s.parse::<i32>()
                .map_err(|_| anyhow::anyhow!("Invalid Moments source index"))
        })
        .transpose()?
        .unwrap_or(0);
    anyhow::ensure!(
        token.len() <= 8192 && !token.chars().any(char::is_control),
        "Invalid Moments source token"
    );
    let mut url = media_url(raw)?;
    let mut url_key = 0;
    // The source builder adds idx only for nonzero key/index, and token only
    // when present. It returns key zero unless both additions can be made.
    if key != 0 && index != 0 {
        let index = index.to_string();
        for (name, value) in [("idx", index.as_str()), ("token", token)] {
            if value.is_empty() {
                continue;
            }
            let existing: Vec<_> = url.query_pairs().filter(|(n, _)| n == name).collect();
            anyhow::ensure!(
                existing.len() <= 1 && existing.iter().all(|(_, v)| v == value),
                "Conflicting Moments source query"
            );
            if existing.is_empty() {
                url.query_pairs_mut().append_pair(name, value);
            }
        }
        if !token.is_empty() {
            url_key = key;
        }
    }
    anyhow::ensure!(url.as_str().len() <= 16384, "Moments source too large");
    let key = media_key.or_else(|| (key != 0 && index >= 0).then_some(url_key));
    Ok(MomentMediaSource {
        url: zeroize::Zeroizing::new(url.into()),
        key: key.map(zeroize::Zeroizing::new),
        aes,
    })
}

fn source_material(
    node: roxmltree::Node<'_, '_>,
    raw: &str,
    media_key: Option<u64>,
) -> anyhow::Result<MomentMediaSource> {
    source_material_from_parts(
        raw,
        node.attribute("token").unwrap_or(""),
        node.attribute("key"),
        node.attribute("enc_idx"),
        media_key,
        node.attribute("aeskey").is_some_and(|key| !key.is_empty()),
    )
}

/// Non-secret display metadata for an image attached to a Moments comment.
#[derive(Clone, Serialize, Deserialize)]
pub struct MomentCommentImage {
    /// Zero-based attachment index within the comment.
    pub index: u32,
    /// Stable local cache key for this image.
    pub cache_key: String,
    /// Image width in pixels, when reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    /// Image height in pixels, when reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// True when a preview image source is available.
    pub preview_available: bool,
    /// True when an original image source is available.
    pub original_available: bool,
    /// Validated source hostnames associated with this image.
    #[serde(default)]
    pub source_hosts: Vec<String>,
    /// Reason string when the image could not be admitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_reason: Option<String>,
    #[serde(skip)]
    thumbnail: Option<MomentMediaSource>,
    #[serde(skip)]
    original: Option<MomentMediaSource>,
}

impl MomentCommentImage {
    /// Borrow account-bound native transport/decode material; never serialize it.
    pub fn material(&self, preview: bool) -> Option<&MomentMediaSource> {
        if preview && !self.preview_available {
            return None;
        }
        if preview {
            self.thumbnail.as_ref().or(self.original.as_ref())
        } else {
            self.original.as_ref().or(self.thumbnail.as_ref())
        }
    }
}

/// Non-secret display metadata for a sticker/emoji attached to a Moments comment.
#[derive(Clone, Serialize, Deserialize)]
pub struct MomentCommentEmoji {
    /// Zero-based attachment index within the comment.
    pub index: u32,
    /// Sticker MD5 identifier.
    pub md5: String,
    /// Sticker width in pixels, when reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    /// Sticker height in pixels, when reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// Sticker byte size, when reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u32>,
    /// Sticker accessibility description.
    #[serde(default)]
    pub desc: String,
    /// True when at least one validated sticker URL is available.
    pub available: bool,
    #[serde(skip)]
    url: Option<zeroize::Zeroizing<String>>,
    #[serde(skip)]
    thumb_url: Option<zeroize::Zeroizing<String>>,
    #[serde(skip)]
    encrypt_url: Option<zeroize::Zeroizing<String>>,
    #[serde(skip)]
    aes_key: Option<zeroize::Zeroizing<String>>,
    #[serde(skip)]
    extern_url: Option<zeroize::Zeroizing<String>>,
}

impl MomentCommentEmoji {
    /// Primary sticker download URL, when admitted.
    pub fn url(&self) -> Option<&str> {
        self.url.as_deref().map(String::as_str)
    }
    /// Thumbnail sticker URL, when admitted.
    pub fn thumb_url(&self) -> Option<&str> {
        self.thumb_url.as_deref().map(String::as_str)
    }
    /// Encrypted sticker URL, when admitted.
    pub fn encrypt_url(&self) -> Option<&str> {
        self.encrypt_url.as_deref().map(String::as_str)
    }
    /// Hex AES key for decrypting `encrypt_url`, when supplied.
    pub fn aes_key(&self) -> Option<&str> {
        self.aes_key.as_deref().map(String::as_str)
    }
    /// External sticker fallback URL, when admitted.
    pub fn extern_url(&self) -> Option<&str> {
        self.extern_url.as_deref().map(String::as_str)
    }
}

fn pb_opt_str(fields: &[crate::protobuf::Field], number: u32, limit: usize) -> Option<String> {
    crate::protobuf::optional_data(fields, number)
        .ok()
        .flatten()
        .filter(|bytes| !bytes.is_empty() && bytes.len() <= limit)
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn pb_opt_u32(fields: &[crate::protobuf::Field], number: u32) -> Option<u32> {
    match crate::protobuf::optional(fields, number).ok().flatten() {
        Some(crate::protobuf::Value::Varint(v)) => u32::try_from(*v).ok(),
        _ => None,
    }
}

fn validate_ios_sticker_url(value: &str) -> anyhow::Result<url::Url> {
    if crate::media::validate_sticker_url(value).is_ok() {
        return url::Url::parse(value).map_err(|_| anyhow::anyhow!("sticker_source_not_allowed"));
    }
    anyhow::ensure!(
        value.len() <= 8192 && !value.chars().any(char::is_control),
        "sticker_source_not_allowed"
    );
    let url = url::Url::parse(value).map_err(|_| anyhow::anyhow!("sticker_source_not_allowed"))?;
    let host = url
        .host_str()
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| anyhow::anyhow!("sticker_source_not_allowed"))?;
    let allowed = ["http", "https"].contains(&url.scheme())
        && [".weixin.qq.com", ".qlogo.cn"]
            .iter()
            .any(|suffix| host.ends_with(suffix) && host.len() > suffix.len());
    anyhow::ensure!(allowed, "sticker_source_not_allowed");
    Ok(url)
}

fn from_video_feed(finder: roxmltree::Node<'_, '_>) -> Option<crate::ChannelsPost> {
    fn leaf_field(node: roxmltree::Node<'_, '_>, name: &str, max: usize) -> Option<String> {
        let leaf = child(node, name)?;
        if leaf.children().any(|n| n.is_element()) {
            return None;
        }
        let contents: String = leaf
            .children()
            .filter(|n| n.is_text())
            .filter_map(|n| n.text())
            .collect();
        let value = contents.trim();
        (!value.is_empty() && value.len() <= max && !value.chars().any(char::is_control))
            .then(|| value.to_owned())
    }
    if !finder.is_element()
        || finder.tag_name().namespace().is_some()
        || finder.tag_name().name() != "finderFeed"
    {
        return None;
    }
    let media = child(child(finder, "mediaList")?, "media")?;
    if leaf_field(finder, "feedType", 20)?.parse::<u64>().ok()? != 4
        || leaf_field(finder, "mediaCount", 20)?.parse::<u64>().ok()? != 1
        || leaf_field(media, "mediaType", 20)?.parse::<u64>().ok()? != 4
    {
        return None;
    }
    let id = leaf_field(finder, "objectId", 20)?;
    let object_id = id.parse::<u64>().ok()?;
    if object_id == 0 || object_id.to_string() != id {
        return None;
    }
    let post = crate::ChannelsPost {
        object_id,
        nonce: leaf_field(finder, "objectNonceId", 256)?,
    };
    post.nonce_number().ok()?;
    Some(post)
}

fn admitted_emoji_url(raw: Option<String>) -> Option<zeroize::Zeroizing<String>> {
    let raw = raw?;
    if validate_ios_sticker_url(&raw).is_ok() || media_url(&raw).is_ok() {
        Some(zeroize::Zeroizing::new(raw))
    } else {
        None
    }
}

pub(super) fn parse_comment_image(
    index: u32,
    raw_bytes: &[u8],
) -> anyhow::Result<MomentCommentImage> {
    anyhow::ensure!(
        raw_bytes.len() <= 64 * 1024,
        "Moments comment image too large"
    );
    let fields = crate::protobuf::decode(raw_bytes)?;
    let url = pb_opt_str(&fields, 1, 16384);
    let token = pb_opt_str(&fields, 2, 8192).unwrap_or_default();
    let width = pb_opt_u32(&fields, 3).filter(|v| (1..=32768).contains(v));
    let height = pb_opt_u32(&fields, 4).filter(|v| (1..=32768).contains(v));
    let thumb_url = pb_opt_str(&fields, 8, 16384);
    let thumb_token = pb_opt_str(&fields, 9, 8192).unwrap_or_default();
    let key = pb_opt_str(&fields, 10, 64);
    let enc_idx = pb_opt_str(&fields, 11, 32);
    let thumb_key = pb_opt_str(&fields, 12, 64);
    let thumb_enc_idx = pb_opt_str(&fields, 13, 32);

    let admit = |raw: Option<&str>, tok: &str, k: Option<&str>, idx: Option<&str>| {
        let host = raw
            .and_then(|v| url::Url::parse(v).ok())
            .and_then(|u| u.domain().filter(|h| h.len() <= 253).map(str::to_owned));
        let source = raw.and_then(|v| source_material_from_parts(v, tok, k, idx, None, false).ok());
        (source, host)
    };

    let (original, orig_host) = admit(url.as_deref(), &token, key.as_deref(), enc_idx.as_deref());
    let (thumbnail, thumb_host) = admit(
        thumb_url.as_deref(),
        &thumb_token,
        thumb_key.as_deref(),
        thumb_enc_idx.as_deref(),
    );
    let mut source_hosts = Vec::new();
    for host in [thumb_host, orig_host].into_iter().flatten() {
        if !source_hosts.contains(&host) {
            source_hosts.push(host);
        }
    }
    let unavailable_reason = if original.is_none() && thumbnail.is_none() {
        Some(if source_hosts.is_empty() {
            "missing_source".to_owned()
        } else {
            "host_or_address_rejected".to_owned()
        })
    } else {
        None
    };

    Ok(MomentCommentImage {
        index,
        cache_key: hex::encode(sha256_array(raw_bytes)),
        width,
        height,
        preview_available: thumbnail.is_some() || original.is_some(),
        original_available: original.is_some() || thumbnail.is_some(),
        source_hosts,
        unavailable_reason,
        thumbnail,
        original,
    })
}

pub(super) fn parse_comment_emoji(
    index: u32,
    raw_bytes: &[u8],
) -> anyhow::Result<MomentCommentEmoji> {
    anyhow::ensure!(
        raw_bytes.len() <= 64 * 1024,
        "Moments comment emoji too large"
    );
    let fields = crate::protobuf::decode(raw_bytes)?;
    let mut md5 = pb_opt_str(&fields, 1, 128)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let width = pb_opt_u32(&fields, 3).filter(|v| (1..=32768).contains(v));
    let height = pb_opt_u32(&fields, 4).filter(|v| (1..=32768).contains(v));
    let size = pb_opt_u32(&fields, 5).filter(|v| *v <= 16 * 1024 * 1024);
    let desc = pb_opt_str(&fields, 6, 512).unwrap_or_default();

    let mut url = None;
    let mut thumb_url = None;
    let mut encrypt_url = None;
    let mut aes_key = None;
    let mut extern_url = None;

    if let Ok(Some(buf_bytes)) = crate::protobuf::optional_data(&fields, 2) {
        if !buf_bytes.is_empty() && buf_bytes.len() <= 64 * 1024 {
            let emoji_bytes = crate::protobuf::unbuffer(buf_bytes)
                .ok()
                .unwrap_or_else(|| buf_bytes.to_vec());
            if let Ok(inner) = crate::protobuf::decode(&emoji_bytes) {
                if md5.is_empty() {
                    if let Some(inner_md5) = pb_opt_str(&inner, 1, 128) {
                        md5 = inner_md5.to_ascii_lowercase();
                    }
                }
                url = admitted_emoji_url(pb_opt_str(&inner, 2, 16384));
                thumb_url = admitted_emoji_url(pb_opt_str(&inner, 3, 16384));
                encrypt_url = admitted_emoji_url(pb_opt_str(&inner, 5, 16384));
                aes_key = pb_opt_str(&inner, 6, 128).map(zeroize::Zeroizing::new);
                extern_url = admitted_emoji_url(pb_opt_str(&inner, 8, 16384));
            }
        }
    }

    let available = url.is_some()
        || thumb_url.is_some()
        || extern_url.is_some()
        || (encrypt_url.is_some() && aes_key.is_some());

    Ok(MomentCommentEmoji {
        index,
        md5,
        width,
        height,
        size,
        desc,
        available,
        url,
        thumb_url,
        encrypt_url,
        aes_key,
        extern_url,
    })
}

/// Admit known Moments CDN names and standard ports only. An HTTP source can
/// be upgraded on the same host/path to HTTPS, never downgraded on failure.
pub fn media_url(value: &str) -> anyhow::Result<url::Url> {
    anyhow::ensure!(
        !value.is_empty() && value.len() <= 16384 && !value.bytes().any(|b| b.is_ascii_control()),
        "Invalid Moments media address"
    );
    let mut url = url::Url::parse(value)?;
    anyhow::ensure!(
        url.username().is_empty() && url.password().is_none() && url.fragment().is_none(),
        "Invalid Moments media authority"
    );
    anyhow::ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.port_or_known_default() == Some(if url.scheme() == "http" { 80 } else { 443 }),
        "Invalid Moments media transport"
    );
    anyhow::ensure!(
        matches!(
            url.host_str(),
            Some(
                "mmsns.qpic.cn"
                    | "shmmsns.qpic.cn"
                    | "szmmsns.qpic.cn"
                    | "wxsnsdy.wxs.qq.com"
                    | "wxsnsdythumb.wxs.qq.com"
                    | "wxsnsdy.video.qq.com"
                    | "shzjwxsns.video.qq.com"
                    | "szzjwxsns.video.qq.com"
                    | "mmsns.c2c.wechat.com"
                    | "snsvideo.c2c.wechat.com"
                    | "wxapp.tc.qq.com"
            )
        ),
        "Unsupported Moments media host"
    );
    url.set_scheme("https")
        .map_err(|_| anyhow::anyhow!("Invalid Moments media scheme"))?;
    Ok(url)
}

fn child<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
    name: &str,
) -> Option<roxmltree::Node<'a, 'input>> {
    node.children().find(|v| v.has_tag_name(name))
}

pub(super) fn parse(doc: &roxmltree::Document<'_>) -> Vec<MomentMedia> {
    let root = container(doc);
    let Some(content) = child(root, "ContentObject") else {
        return vec![];
    };
    let Some(list) = media_list(content) else {
        return vec![];
    };
    list.children()
        .filter(|v| v.has_tag_name("media"))
        .take(128)
        .enumerate()
        .map(|(index, node)| {
            let finder = list.parent().filter(|n| n.has_tag_name("finderFeed"));
            let channels = finder.and_then(from_video_feed);
            let enc = child(node, "enc").filter(|n| n.text().is_some_and(|s| s.trim() == "1"));
            let media_key = enc
                .map(|n| n.attribute("key").unwrap_or("314159265").parse::<u64>())
                .transpose();
            let source = |name| {
                let source_node = child(node, name);
                let raw = source_node
                    .and_then(|v| v.text())
                    .map(str::trim)
                    .filter(|v| !v.is_empty());
                let host = raw
                    .filter(|v| v.len() <= 16384)
                    .and_then(|v| url::Url::parse(v).ok())
                    .and_then(|v| v.domain().filter(|h| h.len() <= 253).map(str::to_owned));
                let admitted = raw.and_then(|v| {
                    source_node.and_then(|n| {
                        media_key
                            .as_ref()
                            .ok()
                            .and_then(|key| source_material(n, v, *key).ok())
                    })
                });
                let reason = if admitted.is_some() {
                    None
                } else if host.is_some() {
                    Some("host_or_address_rejected")
                } else if raw.is_some() {
                    Some("invalid_address")
                } else {
                    Some("missing_source")
                };
                (admitted, host, reason)
            };
            let (original, original_host, original_issue) = if finder.is_some() {
                // A card locator is not a playback credential.
                (None, None, Some("missing_source"))
            } else {
                source("url")
            };
            let (thumbnail, thumbnail_host, thumbnail_issue) = if finder.is_some() {
                let cover = source("coverUrl");
                if cover.0.is_some() {
                    cover
                } else {
                    source("thumbUrl")
                }
            } else {
                source("thumb")
            };
            let mut source_hosts = Vec::new();
            for host in [thumbnail_host, original_host].into_iter().flatten() {
                if !source_hosts.contains(&host) {
                    source_hosts.push(host);
                }
            }
            let unavailable_reason =
                if original.is_none() && thumbnail.is_none() && channels.is_none() {
                    Some(
                        if source_hosts.is_empty() {
                            if [original_issue, thumbnail_issue].contains(&Some("invalid_address"))
                            {
                                "invalid_address"
                            } else {
                                "missing_source"
                            }
                        } else {
                            "host_or_address_rejected"
                        }
                        .to_owned(),
                    )
                } else {
                    None
                };
            let media_type = if channels.is_some() {
                Some(6)
            } else {
                child(node, "type")
                    .and_then(|v| v.text())
                    .and_then(|v| v.parse().ok())
            };
            MomentMedia {
                index: index as u32,
                cache_key: hex::encode(sha256_array(
                    doc.input_text()[finder.unwrap_or(node).range()].as_bytes(),
                )),
                media_type,
                width: dimension(node, "width"),
                height: dimension(node, "height"),
                // A video without a poster is opened explicitly; never download
                // its movie just to discover it cannot be an image preview.
                preview_available: thumbnail.is_some()
                    || (original.is_some() && media_type != Some(6)),
                original_available: channels.is_some() || original.is_some() || thumbnail.is_some(),
                source_hosts,
                unavailable_reason,
                thumbnail,
                original,
                channels,
            }
        })
        .collect()
}

fn dimension(node: roxmltree::Node<'_, '_>, name: &str) -> Option<u32> {
    let text = child(node, "size")
        .and_then(|size| size.attribute(name))
        .or_else(|| child(node, name).and_then(|value| value.text()))?;
    if text.len() > 32 {
        return None;
    }
    let value = text.parse::<f64>().ok()?;
    (value.is_finite() && (1.0..=32768.0).contains(&value)).then(|| value.round() as u32)
}

/// A display card, separate from playable media and its private source material.
#[derive(Clone, Serialize, Deserialize)]
pub struct MomentShare {
    /// Fixed display kind: article, link, or channels.
    pub kind: String,
    /// Received title or Channels description, never the post author's text.
    pub title: String,
    /// Received source nickname; empty when not advertised.
    pub source: String,
    /// A bounded public article address, never a signed media locator.
    pub public_url: Option<String>,
}

fn leaf(node: roxmltree::Node<'_, '_>, name: &str, maximum: usize) -> Option<String> {
    let mut children = node
        .children()
        .filter(|n| n.is_element() && n.tag_name().namespace().is_none() && n.has_tag_name(name));
    let value = children.next()?;
    if children.next().is_some() || value.children().any(|n| n.is_element()) {
        return None;
    }
    let text: String = value
        .children()
        .filter(|n| n.is_text())
        .filter_map(|n| n.text())
        .collect();
    let text = text.trim();
    (!text.is_empty() && text.len() <= maximum && !text.chars().any(char::is_control))
        .then(|| text.to_owned())
}

fn unique_child<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
    name: &str,
) -> Option<roxmltree::Node<'a, 'input>> {
    let mut nodes = node
        .children()
        .filter(|n| n.is_element() && n.tag_name().namespace().is_none() && n.has_tag_name(name));
    let first = nodes.next()?;
    nodes.next().is_none().then_some(first)
}

fn public_article(value: &str) -> Option<String> {
    if value.len() > 8192
        || value.chars().any(|c| c.is_control() || c.is_whitespace())
        || value.contains('\\')
    {
        return None;
    }
    let mut url = url::Url::parse(value).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str() != Some("mp.weixin.qq.com")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port_or_known_default() != Some(if url.scheme() == "http" { 80 } else { 443 })
        || !(url.path() == "/s" || url.path().starts_with("/s/"))
    {
        return None;
    }
    // Keep only public article identifiers/tracking fields. Native account
    // tokens and fragment data must not be exported with the display card.
    let public_fields = [
        "__biz",
        "mid",
        "idx",
        "sn",
        "chksm",
        "scene",
        "subscene",
        "srcid",
        "from",
        "isappinstalled",
        "clicktime",
        "enterid",
        "ascene",
        "wx_header",
        "lang",
    ];
    let query: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(name, value)| {
            public_fields.contains(&name.as_ref()) && !value.chars().any(char::is_control)
        })
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    url.set_query(None);
    if !query.is_empty() {
        url.query_pairs_mut().extend_pairs(query);
    }
    url.set_fragment(None);
    url.set_scheme("https").ok()?;
    Some(url.into())
}

pub(super) fn share(doc: &roxmltree::Document<'_>) -> Option<MomentShare> {
    let root = container(doc);
    if !matches!(root.tag_name().name(), "TimeLineObject" | "TimelineObject") {
        return None;
    }
    let content = unique_child(root, "ContentObject")?;
    if let Some(finder) = unique_child(content, "finderFeed") {
        return Some(MomentShare {
            kind: "channels".into(),
            title: leaf(finder, "desc", 4096)
                .or_else(|| leaf(content, "title", 4096))
                .unwrap_or_default(),
            source: leaf(finder, "nickname", 1024).unwrap_or_default(),
            public_url: None,
        });
    }
    let address = leaf(content, "contentUrl", 8192).or_else(|| leaf(content, "url", 8192));
    let public_url = address.as_deref().and_then(public_article);
    let kind = if public_url.is_some() {
        "article"
    } else if leaf(content, "contentStyle", 20).as_deref() == Some("3") {
        "link"
    } else {
        return None;
    };
    let title = leaf(content, "title", 4096)
        .or_else(|| {
            unique_child(content, "mediaList")
                .and_then(|n| unique_child(n, "media"))
                .and_then(|n| leaf(n, "title", 4096))
        })
        .unwrap_or_default();
    let source = leaf(root, "sourceNickName", 1024)
        .or_else(|| leaf(root, "publicPhotoAccountNickName", 1024))
        .unwrap_or_default();
    Some(MomentShare {
        kind: kind.into(),
        title,
        source,
        public_url,
    })
}

// Some shared content puts its own mediaList one envelope below ContentObject.
// Admit exactly one list at depth one or two; never descend into quoted posts.
fn media_list<'a, 'input>(
    content: roxmltree::Node<'a, 'input>,
) -> Option<roxmltree::Node<'a, 'input>> {
    let mut lists = content.children().filter(|n| n.is_element()).flat_map(|n| {
        let direct = n.has_tag_name("mediaList").then_some(n);
        let nested = n.children().filter(move |v| {
            !n.has_tag_name("quote") && !n.has_tag_name("refer") && v.has_tag_name("mediaList")
        });
        direct
            .into_iter()
            .chain(nested)
            .filter(|list| list.children().any(|v| v.has_tag_name("media")))
    });
    match (lists.next(), lists.next()) {
        (Some(list), None) => Some(list),
        _ => None,
    }
}

fn container<'a, 'input>(doc: &'a roxmltree::Document<'input>) -> roxmltree::Node<'a, 'input> {
    let root = doc.root_element();
    if root.has_tag_name("TimeLineObject") || root.has_tag_name("TimelineObject") {
        return root;
    }
    // A single explicit timeline envelope is allowed; never pick one of several
    // quoted objects, nor reinterpret a quote as the outer post.
    let mut candidates = doc.descendants().filter(|n| {
        (n.has_tag_name("TimeLineObject") || n.has_tag_name("TimelineObject"))
            && !n
                .ancestors()
                .any(|a| a.has_tag_name("quote") || a.has_tag_name("refer"))
    });
    match (candidates.next(), candidates.next()) {
        (Some(node), None) => node,
        _ => root,
    }
}

pub(super) fn layout(doc: &roxmltree::Document<'_>) -> String {
    let node = doc
        .descendants()
        .find(|n| n.has_tag_name("media"))
        .unwrap_or(doc.root_element());
    let known = [
        "TimeLineObject",
        "TimelineObject",
        "ContentObject",
        "mediaList",
        "media",
        "msg",
        "objectDesc",
        "quote",
        "refer",
    ];
    let mut names = node
        .ancestors()
        .filter(|n| n.is_element())
        .take(10)
        .map(|n| {
            known
                .iter()
                .find(|name| n.has_tag_name(**name))
                .copied()
                .unwrap_or("other")
        })
        .collect::<Vec<_>>();
    names.reverse();
    format!("XML:{}", names.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moments_comparison_hosts_are_exact_and_dimensions_are_bounded() {
        for host in ["szzjwxsns.video.qq.com", "mmsns.c2c.wechat.com"] {
            assert!(media_url(&format!("https://{host}/synthetic")).is_ok());
            for bad in [
                format!("{host}.evil.invalid"),
                format!("evil.{host}"),
                format!("user@{host}"),
                format!("{host}:444"),
            ] {
                assert!(media_url(&format!("https://{bad}/synthetic")).is_err());
            }
        }
        let xml = r#"<TimeLineObject><ContentObject><mediaList><media><type>6</type><url>https://szzjwxsns.video.qq.com/fixture</url><size width="1080.000" height="1440.000"/></media></mediaList></ContentObject></TimeLineObject>"#;
        let doc = roxmltree::Document::parse(xml).unwrap();
        let media = parse(&doc);
        assert_eq!((media[0].width, media[0].height), (Some(1080), Some(1440)));
        assert!(media[0].original_available);
        for value in ["NaN", "inf", "-1", "0", "32769", "1e100"] {
            let xml = format!(r#"<media><size width="{value}" height="1080"/></media>"#);
            assert_eq!(
                dimension(
                    roxmltree::Document::parse(&xml).unwrap().root_element(),
                    "width"
                ),
                None
            );
        }
    }

    #[test]
    fn moments_article_and_channels_cards_keep_title_source_and_public_target_separate_from_cover()
    {
        let xml = r#"<TimeLineObject><sourceNickName>合成公众号</sourceNickName><ContentObject><contentStyle>3</contentStyle><title>合成文章标题</title><contentUrl><![CDATA[http://mp.weixin.qq.com/s/fixture?sn=public-signature]]></contentUrl><mediaList><media><type>2</type><url>https://mmsns.c2c.wechat.com/cover?token=private-cdn</url></media></mediaList></ContentObject></TimeLineObject>"#;
        let doc = roxmltree::Document::parse(xml).unwrap();
        let card = share(&doc).unwrap();
        assert_eq!(card.kind, "article");
        assert_eq!(card.title, "合成文章标题");
        assert_eq!(card.source, "合成公众号");
        assert_eq!(
            card.public_url.as_deref(),
            Some("https://mp.weixin.qq.com/s/fixture?sn=public-signature")
        );
        assert!(!serde_json::to_string(&card)
            .unwrap()
            .contains("private-cdn"));
        assert!(parse(&doc)[0].original_available); // Cover remains a distinct media slot.
        let xml = r#"<TimeLineObject><ContentObject><finderFeed><nickname>合成频道作者</nickname><desc>合成视频标题</desc><url>https://invalid.test/not-playback</url></finderFeed></ContentObject></TimeLineObject>"#;
        let card = share(&roxmltree::Document::parse(xml).unwrap()).unwrap();
        assert_eq!(card.kind, "channels");
        assert_eq!(card.source, "合成频道作者");
        assert_eq!(card.title, "合成视频标题");
        assert!(card.public_url.is_none());
    }

    #[test]
    fn moments_card_target_never_publishes_credential_or_quoted_locators() {
        for value in [
            "https://mp.weixin.qq.com.evil.invalid/s/fixture",
            "https://user@mp.weixin.qq.com/s/fixture",
            "https://mp.weixin.qq.com:444/s/fixture",
            "file:///tmp/fixture",
            "https://127.0.0.1/s/fixture",
        ] {
            assert!(
                public_article(value).is_none(),
                "must reject synthetic locator"
            );
        }
        assert_eq!(public_article("https://mp.weixin.qq.com/s/fixture?pass_ticket=private&access_token=private&sn=public#rd").as_deref(), Some("https://mp.weixin.qq.com/s/fixture?sn=public"));
        let doc = roxmltree::Document::parse("<msg><quote><TimeLineObject><ContentObject><title>quoted</title><contentStyle>3</contentStyle></ContentObject></TimeLineObject></quote></msg>").unwrap();
        assert!(share(&doc).is_none());
        let doc = roxmltree::Document::parse("<TimeLineObject><ContentObject><title>first</title><title>second</title><contentStyle>3</contentStyle></ContentObject></TimeLineObject>").unwrap();
        assert_eq!(share(&doc).unwrap().title, "");
    }

    #[test]
    fn moments_media_address_guard_keeps_signed_query_and_refuses_redirect_surfaces() {
        assert_eq!(
            media_url("http://mmsns.qpic.cn/mmsns/fixture/0?token=a%2Fb&x=1")
                .unwrap()
                .as_str(),
            "https://mmsns.qpic.cn/mmsns/fixture/0?token=a%2Fb&x=1"
        );
        for value in [
            "https://mmsns.qpic.cn.evil.invalid/x",
            "https://127.0.0.1/x",
            "file:///tmp/x",
            "https://user@mmsns.qpic.cn/x",
            "https://mmsns.qpic.cn:444/x",
            "https://mmsns.qpic.cn/x#fragment",
            "http://mmsns.qpic.cn:443/x",
            "https://mmsns.qpic.cn/x\n",
        ] {
            assert!(media_url(value).is_err());
        }
    }
    #[test]
    fn moments_media_xml_binds_index_preserves_two_sources_and_omits_private_locators() {
        let xml = r#"<TimeLineObject><ContentObject><mediaList><media><type>2</type><url><![CDATA[http://mmsns.qpic.cn/mmsns/original/0?token=private]]></url><thumb>https://shmmsns.qpic.cn/mmsns/preview/150?a=1&amp;b=2</thumb></media><media><type>6</type><url>https://wxsnsdy.wxs.qq.com/fixture.mp4</url></media></mediaList></ContentObject></TimeLineObject>"#;
        let doc = roxmltree::Document::parse(xml).unwrap();
        let media = parse(&doc);
        assert_eq!(media.len(), 2);
        assert_eq!(media[0].index, 0);
        assert_eq!(media[1].media_type, Some(6));
        assert!(media[0].source(false).unwrap().contains("token=private"));
        assert!(media[0].source(true).unwrap().ends_with("?a=1&b=2"));
        let view = serde_json::to_string(&media).unwrap();
        assert!(
            view.contains("qpic.cn")
                && !view.contains("token")
                && !view.contains("https://")
                && !view.contains("/mmsns/")
        );
        assert!(view.contains("preview_available"));
    }
    #[test]
    fn moments_media_xml_does_not_admit_nested_quotes_or_unapproved_sources() {
        let doc=roxmltree::Document::parse("<TimeLineObject><quote><ContentObject><mediaList><media><url>https://mmsns.qpic.cn/x</url></media></mediaList></ContentObject></quote></TimeLineObject>").unwrap();
        assert!(parse(&doc).is_empty());
        let doc=roxmltree::Document::parse("<TimeLineObject><ContentObject><mediaList><media><url>https://private.invalid/secret</url></media></mediaList></ContentObject></TimeLineObject>").unwrap();
        let media = parse(&doc);
        assert_eq!(media.len(), 1);
        assert!(!media[0].original_available);
        assert!(media[0].source(false).is_none());
    }
    #[test]
    fn moments_media_single_timeline_envelope_is_supported_without_quote_selection() {
        let doc=roxmltree::Document::parse("<msg><TimelineObject><ContentObject><mediaList><media><url>https://mmsns.qpic.cn/mmsns/fixture/0</url></media></mediaList></ContentObject></TimelineObject></msg>").unwrap();
        assert_eq!(parse(&doc).len(), 1);
        let doc=roxmltree::Document::parse("<msg><quote><TimelineObject><ContentObject><mediaList><media><url>https://mmsns.qpic.cn/mmsns/fixture/0</url></media></mediaList></ContentObject></TimelineObject></quote></msg>").unwrap();
        assert!(parse(&doc).is_empty());
        assert_eq!(
            layout(&doc),
            "XML:msg/quote/TimelineObject/ContentObject/mediaList/media"
        );
    }
    #[test]
    fn moments_media_diagnostics_retain_only_domains_and_known_layout_tags() {
        let doc=roxmltree::Document::parse("<private_tag><ContentObject><mediaList><media><url>https://cdn.example.invalid/private/account?token=secret</url></media></mediaList></ContentObject></private_tag>").unwrap();
        let media = parse(&doc);
        assert_eq!(media[0].source_hosts, ["cdn.example.invalid"]);
        assert_eq!(
            media[0].unavailable_reason.as_deref(),
            Some("host_or_address_rejected")
        );
        let view = serde_json::to_string(&media).unwrap();
        for secret in ["secret", "/private/", "token", "private_tag"] {
            assert!(!view.contains(secret));
        }
        assert_eq!(layout(&doc), "XML:other/ContentObject/mediaList/media");
        assert!(media[0].source(false).is_none());
    }
    #[test]
    fn moments_media_single_nested_list_rejects_quotes_and_ambiguity() {
        for wrapper in ["sharedContent", "musicInfo"] {
            let xml = format!("<TimeLineObject><ContentObject><{wrapper}><mediaList><media><url>https://mmsns.qpic.cn/fixture</url></media></mediaList></{wrapper}></ContentObject></TimeLineObject>");
            assert_eq!(parse(&roxmltree::Document::parse(&xml).unwrap()).len(), 1);
        }
        for inner in [
            "<quote><mediaList><media/></mediaList></quote>",
            "<refer><mediaList><media/></mediaList></refer>",
            "<a><b><mediaList><media/></mediaList></b></a>",
            "<a><mediaList><media/></mediaList></a><b><mediaList><media/></mediaList></b>",
            "<mediaList><media/></mediaList><b><mediaList><media/></mediaList></b>",
        ] {
            let xml =
                format!("<TimeLineObject><ContentObject>{inner}</ContentObject></TimeLineObject>");
            assert!(parse(&roxmltree::Document::parse(&xml).unwrap()).is_empty());
        }
    }
    #[test]
    fn moments_media_admits_exact_regional_video_host_only() {
        assert!(media_url(
            "http://shzjwxsns.video.qq.com/102/fixture?encfilekey=synthetic&token=a%2Fb"
        )
        .is_ok());
        for host in [
            "shzjwxsns.video.qq.com.evil.invalid",
            "evil.shzjwxsns.video.qq.com",
        ] {
            assert!(media_url(&format!("https://{host}/fixture")).is_err());
        }
    }
    #[test]
    fn moments_sns_source_query_uses_attributes_and_keeps_separate_preview_key() {
        let xml = r#"<TimeLineObject><ContentObject><mediaList><media><type>2</type><url key="99" enc_idx="3" token="private-original-token">http://shmmsns.qpic.cn/mmsns/fixture/0?keep=%2F</url><thumb key="42" enc_idx="2" token="a+/=">http://shmmsns.qpic.cn/mmsns/fixture/150?keep=%2F</thumb></media></mediaList></ContentObject></TimeLineObject>"#;
        let doc = roxmltree::Document::parse(xml).unwrap();
        let media = parse(&doc);
        assert_eq!(
            media[0].source(true).unwrap(),
            "https://shmmsns.qpic.cn/mmsns/fixture/150?keep=%2F&idx=2&token=a%2B%2F%3D"
        );
        assert_eq!(media[0].material(true).unwrap().key.as_deref(), Some(&42));
        assert_eq!(media[0].material(false).unwrap().key.as_deref(), Some(&99));
        let view = serde_json::to_string(&media).unwrap();
        for secret in [
            "a+/=",
            "private-original-token",
            "enc_idx",
            "keep",
            "token",
            "/mmsns/",
        ] {
            assert!(!view.contains(secret));
        }
    }
    #[test]
    fn moments_sns_source_conditions_conflicts_and_explicit_zero_key() {
        for (attributes, expected, key) in [
            (
                "key='7' enc_idx='2'",
                "https://mmsns.qpic.cn/x?idx=2",
                Some(0),
            ),
            (
                "key='0' enc_idx='2' token='secret'",
                "https://mmsns.qpic.cn/x",
                None,
            ),
            (
                "key='7' enc_idx='0' token='secret'",
                "https://mmsns.qpic.cn/x",
                Some(0),
            ),
            (
                "key='7' enc_idx='-1' token='secret'",
                "https://mmsns.qpic.cn/x?idx=-1&token=secret",
                None,
            ),
        ] {
            let xml = format!("<url {attributes}>http://mmsns.qpic.cn/x</url>");
            let doc = roxmltree::Document::parse(&xml).unwrap();
            let source =
                source_material(doc.root_element(), doc.root_element().text().unwrap(), None)
                    .unwrap();
            assert_eq!(source.url(), expected);
            assert_eq!(source.key.as_deref().copied(), key);
        }
        for raw in [
            "https://mmsns.qpic.cn/x?idx=3",
            "https://mmsns.qpic.cn/x?token=wrong",
            "https://mmsns.qpic.cn/x?idx=2&idx=2",
        ] {
            let doc =
                roxmltree::Document::parse("<url key='7' enc_idx='2' token='secret'/>").unwrap();
            assert!(source_material(doc.root_element(), raw, None).is_err());
        }
        let doc = roxmltree::Document::parse("<url key='7' enc_idx='2' token='secret'/>").unwrap();
        let raw = "https://mmsns.qpic.cn/x?idx=2&token=secret";
        assert_eq!(
            source_material(doc.root_element(), raw, None)
                .unwrap()
                .url(),
            raw
        );
        let zero = source_material(doc.root_element(), "https://mmsns.qpic.cn/x", Some(0)).unwrap();
        assert_eq!(zero.key.as_deref(), Some(&0));
    }
    #[test]
    fn moments_sns_decode_matches_independent_stream_vector_and_checks_range() {
        // Seed-one vector is shared with the independently recorded codec fixture.
        let hex = "e19ed5d2ca98af2da7a18d07cab39b52a0ab0232d180af1472b36dcf1af5e46feec16938b4f998bf9670cac455266b7798fbb5a446e47c37d55717c8e4901d40";
        let stream: Vec<u8> = hex
            .as_bytes()
            .chunks_exact(2)
            .map(|v| u8::from_str_radix(std::str::from_utf8(v).unwrap(), 16).unwrap())
            .collect();
        let doc = roxmltree::Document::parse("<url key='1' enc_idx='2' token='fixture'/>").unwrap();
        let source = source_material(doc.root_element(), "https://mmsns.qpic.cn/x", None).unwrap();
        let plain = vec![0x52; 80];
        let mut encrypted = plain.clone();
        for (b, k) in encrypted.iter_mut().zip(&stream) {
            *b ^= k;
        }
        source.decode(&mut encrypted, false, Some(64)).unwrap();
        assert_eq!(encrypted, plain);
        let mut full = stream.clone();
        source.decode(&mut full, true, None).unwrap();
        assert_eq!(full, vec![0; 64]);
        assert!(source.decode(&mut full, true, Some(1)).is_err());
        assert!(source.decode(&mut full, false, Some(0)).is_err());
        assert!(source.decode(&mut full, false, Some(65)).is_err());
        let missing = source_material(doc.root_element(), "https://mmsns.qpic.cn/x", None).unwrap();
        let missing = MomentMediaSource {
            key: None,
            ..missing
        };
        assert!(missing.decode(&mut full, true, None).is_err());
    }
    #[test]
    fn moments_nested_finder_resolves_identity_not_card_playback_url() {
        let xml = r#"<TimeLineObject><ContentObject><mediaList/><finderFeed><objectId>18446744073709551000</objectId><feedType>4</feedType><mediaCount>1</mediaCount><objectNonceId>12345678901234567890_0_private</objectNonceId><mediaList><media><mediaType>4</mediaType><url>https://wxapp.tc.qq.com/untrusted-card</url><thumbUrl>https://mmsns.qpic.cn/fixture-cover</thumbUrl></media></mediaList></finderFeed></ContentObject></TimeLineObject>"#;
        let doc = roxmltree::Document::parse(xml).unwrap();
        let media = parse(&doc);
        assert_eq!(media.len(), 1);
        assert!(media[0].original_available && media[0].preview_available);
        assert_eq!(media[0].media_type, Some(6));
        assert_eq!(
            media[0].channels_post().unwrap().object_id,
            18446744073709551000
        );
        assert_eq!(
            media[0].source(false).unwrap(),
            "https://mmsns.qpic.cn/fixture-cover"
        );
        let view = serde_json::to_string(&media).unwrap();
        for value in [
            "untrusted-card",
            "private",
            "objectNonceId",
            "18446744073709551000",
        ] {
            assert!(!view.contains(value));
        }
    }
}
