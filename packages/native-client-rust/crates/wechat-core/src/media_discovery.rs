//! Reading the attachments a message's XML describes into download plans.
//!
//! `discover` checks and parses the XML and picks the step for the message
//! type; each step lists the variants that type carries.
use super::*;
use wechat_error::codes;

/// The attachments a message's XML describes: checks and parses the XML, then picks the step
/// for the message type.
/// Whether `msg` carries at least one built-in downloadable attachment (such as
/// an image, video, voice note, file `49/6`, or shared sticker `49/8`).
pub(crate) fn has_discoverable_media(msg: &wechat_profile::Message, content: &str) -> bool {
    discover(msg, content).is_ok_and(|items| !items.is_empty())
}

pub(super) fn discover(
    msg: &wechat_profile::Message,
    content: &str,
) -> Result<Vec<DiscoveredMedia>> {
    ensure!(content.len() <= 1024 * 1024, codes::MEDIA_METADATA_LIMIT);
    let mut xml = content.trim_start();
    if !xml.starts_with('<')
        && msg
            .peer
            .as_ref()
            .is_some_and(|p| p.ends_with("@chatroom") || p.ends_with("@im.chatroom"))
    {
        if let Some((prefix, rest)) = xml.split_once(":\n") {
            ensure!(
                !prefix.is_empty()
                    && prefix.len() <= 128
                    && prefix
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_.@-".contains(&b)),
                codes::MEDIA_METADATA_INVALID
            );
            xml = rest;
        }
    }
    // A chat history's attachments belong to its items, each listed on its own route.
    ensure!(
        msg.message_type != 49
            || crate::quotes::forwarded_message(msg)
                .is_none_or(|history| history.history.is_none()),
        codes::CHAT_HISTORY_ITEM_REQUIRED
    );
    ensure!(
        !xml.to_ascii_uppercase().contains("<!DOCTYPE")
            && !xml.to_ascii_uppercase().contains("<!ENTITY"),
        codes::MEDIA_METADATA_INVALID
    );
    let doc = roxmltree::Document::parse(xml)
        .map_err(|_| anyhow::anyhow!(codes::MEDIA_METADATA_INVALID))?;
    ensure!(
        doc.descendants().count() <= 4096,
        codes::MEDIA_METADATA_LIMIT
    );
    let root = doc.root_element();
    let out = match msg.message_type {
        3 => image_media(root)?,
        43 => video_media(root)?,
        49 => {
            let app = crate::quotes::app_message(xml);
            // A notice's file is still on its way; the file replaces the notice when it arrives.
            let subtype = app.as_ref().map(|app| app.subtype);
            ensure!(
                !subtype.is_some_and(crate::upload_notices::is_upload_notice),
                codes::FILE_UPLOAD_PENDING
            );
            if let Some(sticker) = app.and_then(|app| app.sticker) {
                return app_sticker_media(msg, sticker);
            }
            file_media(root)?
        }
        34 => {
            let n = element(root, "voicemsg")?;
            if number(n.attribute("cancelflag")) == Some(1) {
                // Cancelled recordings have no downloadable audio.
                return Ok(vec![]);
            }
            if number(n.attribute("endflag")) == Some(0)
                && number(n.attribute("length")).unwrap_or(0) == 0
            {
                // A zero-length streaming stub has no downloadable bytes yet.
                return Ok(vec![]);
            }
            voice_media(msg, n)?
        }
        47 => sticker_media(root)?,
        _ => bail!(codes::UNSUPPORTED_MEDIA),
    };
    ensure!(!out.is_empty(), codes::UNSUPPORTED_MEDIA_TRANSPORT);
    Ok(out)
}

/// The one element called `name`, outside any namespace, under `root`.
pub(super) fn element<'a, 'input>(
    root: roxmltree::Node<'a, 'input>,
    name: &str,
) -> Result<roxmltree::Node<'a, 'input>> {
    let list = root
        .descendants()
        .filter(|n| {
            n.is_element() && n.tag_name().name() == name && n.tag_name().namespace().is_none()
        })
        .collect::<Vec<_>>();
    ensure!(list.len() == 1, codes::MEDIA_METADATA_INVALID);
    Ok(list[0])
}

/// A decimal attribute; `None` when it is empty or not only digits.
pub(super) fn number(v: Option<&str>) -> Option<u64> {
    v.filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|v| v.parse::<u64>().ok())
}

/// A 16-byte AES key written as hex.
fn key(v: Option<&str>) -> Result<Vec<u8>> {
    let k = hex_decode(v.context(codes::MEDIA_KEY_MISSING)?)?;
    ensure!(k.len() == 16, codes::MEDIA_METADATA_INVALID);
    Ok(k)
}

/// An MD5 attribute, which must be 32 hex digits when it is present.
fn md5_attr(v: Option<&str>) -> Result<Option<String>> {
    match v.filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(s) => {
            ensure!(
                s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()),
                codes::MEDIA_METADATA_INVALID
            );
            Ok(Some(s.to_string()))
        }
    }
}

/// An image's original, standard and thumbnail variants (message type 3).
pub(super) fn image_media(root: roxmltree::Node<'_, '_>) -> Result<Vec<DiscoveredMedia>> {
    let mut out = vec![];
    let n = element(root, "img")?;
    let expiry = number(n.attribute("expiretime")).or_else(|| number(n.attribute("expire")));
    for (variant, cdn_url, cdn_aes, cdn_size, tp_url, tp_aes, tp_size, quality) in [
        (
            MediaVariant::Original,
            "cdnbigimgurl",
            "aeskey",
            "hdlength",
            "tphdurl",
            "aeskey",
            "tphdlength",
            MediaQuality::Original,
        ),
        (
            MediaVariant::Standard,
            "cdnmidimgurl",
            "aeskey",
            "length",
            "tpurl",
            "aeskey",
            "tplength",
            MediaQuality::Standard,
        ),
        (
            MediaVariant::Thumbnail,
            "cdnthumburl",
            "cdnthumbaeskey",
            "cdnthumblength",
            "tpthumburl",
            "tpthumbaeskey",
            "tpthumblength",
            MediaQuality::Thumbnail,
        ),
    ] {
        if let Some(file_id) = n.attribute(cdn_url).filter(|v| !v.is_empty()) {
            let bytes = number(n.attribute(cdn_size));
            if bytes == Some(0) {
                continue;
            }
            let md5 = if variant == MediaVariant::Original {
                n.attribute("md5")
                    .filter(|v| !v.is_empty())
                    .map(str::to_string)
            } else {
                None
            };
            // CDN image downloads with downpicformat=1 may transcode
            // non-JPEG originals (such as HEIC photos) into a larger
            // JPEG whose size and MD5 differ from the XML attributes.
            // Keep expected_bytes and expected_md5 so non-transcoded
            // originals stay verified while DownloadState and Core
            // accept verified transcoded JPEGs (rsppicformat=1,
            // substituteftype=1).
            out.push((
                MediaKind::Image,
                variant,
                DownloadPlan::Cdn {
                    descriptor: MediaDescriptor {
                        file_id: file_id.into(),
                        aes_key: key(n.attribute(cdn_aes))?,
                        quality,
                        expected_bytes: bytes,
                        expected_md5: md5,
                        strict_size: false,
                        expires_at: expiry,
                    },
                },
                None,
            ));
        } else if let Some(url) = n.attribute(tp_url).filter(|v| !v.is_empty()) {
            let bytes = number(n.attribute(tp_size));
            if bytes == Some(0) {
                continue;
            }
            wechat_protocol::media::validate_tp_media_url(url)?;
            let auth_key = n
                .attribute("tpauthkey")
                .filter(|v| !v.is_empty())
                .context(codes::MEDIA_METADATA_INVALID)?;
            wechat_protocol::media::validate_tp_auth_key(auth_key)?;
            let aes_attr = n.attribute(tp_aes).filter(|v| !v.is_empty()).or_else(|| {
                (tp_aes == "tpthumbaeskey")
                    .then(|| n.attribute("aeskey").filter(|v| !v.is_empty()))
                    .flatten()
            });
            let md5 = if variant == MediaVariant::Original {
                md5_attr(n.attribute("md5"))?
            } else {
                None
            };
            out.push((
                MediaKind::Image,
                variant,
                DownloadPlan::TpHttp {
                    descriptor: TpMediaDescriptor {
                        url: url.into(),
                        auth_key: auth_key.into(),
                        aes_key: key(aes_attr)?,
                        quality,
                        expected_bytes: bytes,
                        expected_md5: md5,
                        strict_size: variant == MediaVariant::Original,
                        expires_at: expiry,
                    },
                },
                None,
            ));
        }
    }
    Ok(out)
}

/// A video's normal, original and thumbnail variants (message type 43).
pub(super) fn video_media(root: roxmltree::Node<'_, '_>) -> Result<Vec<DiscoveredMedia>> {
    let mut out = vec![];
    let n = element(root, "videomsg")?;
    let expiry = number(n.attribute("expiretime"));
    for (variant, cdn_url, cdn_aes, cdn_size, cdn_md5, tp_url, tp_aes, tp_size, tp_md5, quality) in [
        (
            MediaVariant::Normal,
            "cdnvideourl",
            "aeskey",
            "length",
            "md5",
            Some("tpvideourl"),
            "aeskey",
            "length",
            Some("md5"),
            MediaQuality::Video,
        ),
        (
            MediaVariant::Original,
            "cdnrawvideourl",
            "cdnrawvideoaeskey",
            "rawlength",
            "rawmd5",
            None,
            "",
            "",
            None,
            MediaQuality::Video,
        ),
        (
            MediaVariant::Thumbnail,
            "cdnthumburl",
            "cdnthumbaeskey",
            "cdnthumblength",
            "cdnthumbmd5",
            Some("tpthumburl"),
            "tpthumbaeskey",
            "tpthumblength",
            None,
            MediaQuality::Thumbnail,
        ),
    ] {
        let filename = Some(
            if variant == MediaVariant::Original {
                "original.mp4"
            } else if variant == MediaVariant::Thumbnail {
                "video-thumbnail.jpg"
            } else {
                "video.mp4"
            }
            .into(),
        );
        if let Some(id) = n.attribute(cdn_url).filter(|s| !s.is_empty()) {
            out.push((
                MediaKind::Video,
                variant,
                DownloadPlan::Cdn {
                    descriptor: MediaDescriptor {
                        file_id: id.into(),
                        aes_key: key(n.attribute(cdn_aes))?,
                        quality,
                        expected_bytes: number(n.attribute(cdn_size)),
                        expected_md5: n
                            .attribute(cdn_md5)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string),
                        strict_size: true,
                        expires_at: expiry,
                    },
                },
                filename,
            ));
        } else if let Some(url) =
            tp_url.and_then(|attr| n.attribute(attr).filter(|s| !s.is_empty()))
        {
            let bytes = number(n.attribute(tp_size));
            if bytes == Some(0) {
                continue;
            }
            wechat_protocol::media::validate_tp_media_url(url)?;
            let auth_key = n
                .attribute("tpauthkey")
                .filter(|v| !v.is_empty())
                .context(codes::MEDIA_METADATA_INVALID)?;
            wechat_protocol::media::validate_tp_auth_key(auth_key)?;
            let aes_attr = n.attribute(tp_aes).filter(|v| !v.is_empty()).or_else(|| {
                (tp_aes == "tpthumbaeskey")
                    .then(|| n.attribute("aeskey").filter(|v| !v.is_empty()))
                    .flatten()
            });
            out.push((
                MediaKind::Video,
                variant,
                DownloadPlan::TpHttp {
                    descriptor: TpMediaDescriptor {
                        url: url.into(),
                        auth_key: auth_key.into(),
                        aes_key: key(aes_attr)?,
                        quality,
                        expected_bytes: bytes,
                        expected_md5: md5_attr(tp_md5.and_then(|attr| n.attribute(attr)))?,
                        strict_size: true,
                        expires_at: expiry,
                    },
                },
                filename,
            ));
        }
    }
    Ok(out)
}

/// The sticker an application message shares (message type 49).
pub(super) fn app_sticker_media(
    msg: &wechat_profile::Message,
    sticker: crate::stickers::SharedSticker,
) -> Result<Vec<DiscoveredMedia>> {
    let mut out = vec![];
    let stored = msg.local_type.parse::<u64>().ok().map(|v| v >> 32);
    ensure!(matches!(stored, Some(0 | 8)), codes::MEDIA_METADATA_INVALID);
    if let Some(descriptor) = sticker.original {
        out.push((
            MediaKind::Sticker,
            MediaVariant::Original,
            DownloadPlan::Sticker { descriptor },
            None,
        ));
    }
    if let Some(source) = sticker.thumbnail {
        out.push((
            MediaKind::Sticker,
            MediaVariant::Thumbnail,
            DownloadPlan::LinkThumbnail { source },
            None,
        ));
    }
    Ok(out)
}

/// The file an application message attaches (message type 49).
pub(super) fn file_media(root: roxmltree::Node<'_, '_>) -> Result<Vec<DiscoveredMedia>> {
    let mut out = vec![];
    let app = element(root, "appmsg")?;
    let child = |name: &str| {
        app.children()
            .find(|n| n.is_element() && n.tag_name().name() == name)
    };
    ensure!(
        child("type").and_then(|n| n.text()) == Some("6"),
        codes::UNSUPPORTED_APPLICATION_MEDIA
    );
    let attach = child("appattach").context(codes::MEDIA_METADATA_INVALID)?;
    let value = |name: &str| {
        attach
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == name)
            .and_then(|n| n.text())
            .filter(|s| !s.is_empty())
    };
    let encryption = match attach
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "encryver")
    {
        None => 1,
        Some(version) => number(version.text()).context(codes::MEDIA_METADATA_INVALID)?,
    };
    // Both observed versions use the supplied AES key and file CDN
    // transport. Version 0 files still require full size/digest checks.
    ensure!(
        matches!(encryption, 0 | 1),
        codes::UNSUPPORTED_ATTACHMENT_ENCRYPTION
    );
    let filename = child("title")
        .and_then(|n| n.text())
        .filter(|s| {
            s.len() <= 255 && !s.contains(['/', '\\']) && !s.chars().any(|c| c.is_control())
        })
        .map(str::to_string);
    let expected_bytes = number(value("totallen"));
    let quality = file_upload_quality(usize::try_from(expected_bytes.unwrap_or(0))?);
    let expected_md5 = child("md5")
        .and_then(|n| n.text())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let expires_at = number(value("expiretime"));
    let plan = if let Some(file_id) = value("cdnattachurl") {
        DownloadPlan::Cdn {
            descriptor: MediaDescriptor {
                file_id: file_id.into(),
                aes_key: key(value("aeskey"))?,
                quality,
                expected_bytes,
                expected_md5,
                strict_size: true,
                expires_at,
            },
        }
    } else if let Some(url) = value("tpurl") {
        wechat_protocol::media::validate_tp_media_url(url)?;
        let auth_key = value("tpauthkey").context(codes::UNSUPPORTED_ATTACHMENT_TRANSPORT)?;
        wechat_protocol::media::validate_tp_auth_key(auth_key)?;
        let expected_md5 = md5_attr(expected_md5.as_deref())?;
        DownloadPlan::TpHttp {
            descriptor: TpMediaDescriptor {
                url: url.into(),
                auth_key: auth_key.into(),
                aes_key: key(value("aeskey"))?,
                quality,
                expected_bytes,
                expected_md5,
                strict_size: true,
                expires_at,
            },
        }
    } else {
        bail!(codes::UNSUPPORTED_ATTACHMENT_TRANSPORT);
    };
    out.push((MediaKind::File, MediaVariant::Original, plan, filename));
    Ok(out)
}

/// A voice note's WAV and encoded variants (message type 34), once it has audio.
pub(super) fn voice_media(
    msg: &wechat_profile::Message,
    n: roxmltree::Node<'_, '_>,
) -> Result<Vec<DiscoveredMedia>> {
    let mut out = vec![];
    let length =
        u32::try_from(number(n.attribute("length")).context(codes::MEDIA_VOICE_LENGTH_MISSING)?)?;
    ensure!(
        length > 0 && length <= 16 * 1024 * 1024,
        codes::UNSUPPORTED_VOICE_SIZE
    );
    let voice_format = number(n.attribute("voiceformat")).and_then(|v| u32::try_from(v).ok());
    let cdn = n
        .attribute("voiceurl")
        .map(str::trim)
        .filter(|v| !v.is_empty() && v.len() <= 8192 && !v.chars().any(char::is_control))
        .and_then(|file_id| {
            let aes_key = key(n
                .attribute("aeskey")
                .map(str::trim)
                .filter(|v| !v.is_empty()))
            .ok()?;
            Some(wechat_protocol::media::VoiceCdnDescriptor {
                file_id: file_id.into(),
                aes_key,
                expected_bytes: Some(u64::from(length)),
            })
        });
    let server_id = msg
        .server_message_id
        .as_ref()
        .context(codes::MEDIA_SERVER_ID_MISSING)?
        .parse()?;
    for (variant, as_wav) in [(MediaVariant::Normal, true), (MediaVariant::Encoded, false)] {
        out.push((
            MediaKind::Voice,
            variant,
            DownloadPlan::Voice {
                server_id,
                length,
                inline: None,
                as_wav,
                voice_format,
                cdn: cdn.clone(),
            },
            None,
        ));
    }
    Ok(out)
}

/// A sticker message's original (message type 47).
pub(super) fn sticker_media(root: roxmltree::Node<'_, '_>) -> Result<Vec<DiscoveredMedia>> {
    let mut out = vec![];
    let n = element(root, "emoji")?;
    let length = number(n.attribute("len")).context(codes::MEDIA_METADATA_INVALID)?;
    let md5 = n
        .attribute("md5")
        .filter(|v| !v.is_empty())
        .context(codes::MEDIA_METADATA_INVALID)?;
    let expires_at = number(n.attribute("expiretime"));
    if let Some(url) = n.attribute("cdnurl").filter(|v| !v.is_empty()) {
        wechat_protocol::media::validate_sticker_url(url)?;
        out.push((
            MediaKind::Sticker,
            MediaVariant::Original,
            DownloadPlan::Sticker {
                descriptor: StickerDescriptor {
                    url: url.into(),
                    expected_bytes: length,
                    expected_md5: md5.into(),
                    expires_at,
                },
            },
            None,
        ));
    } else if let Some(url) = n.attribute("tpurl").filter(|v| !v.is_empty()) {
        ensure!(
            length > 0 && length <= 16 * 1024 * 1024,
            codes::MEDIA_METADATA_INVALID
        );
        let md5 = md5_attr(Some(md5))?.context(codes::MEDIA_METADATA_INVALID)?;
        wechat_protocol::media::validate_tp_media_url(url)?;
        let auth_key = n
            .attribute("tpauthkey")
            .filter(|v| !v.is_empty())
            .context(codes::MEDIA_METADATA_INVALID)?;
        wechat_protocol::media::validate_tp_auth_key(auth_key)?;
        out.push((
            MediaKind::Sticker,
            MediaVariant::Original,
            DownloadPlan::TpHttp {
                descriptor: TpMediaDescriptor {
                    url: url.into(),
                    auth_key: auth_key.into(),
                    aes_key: key(n.attribute("aeskey").filter(|v| !v.is_empty()))?,
                    quality: MediaQuality::Thumbnail,
                    expected_bytes: Some(length),
                    expected_md5: Some(md5),
                    strict_size: true,
                    expires_at,
                },
            },
            None,
        ));
    } else {
        bail!(codes::UNSUPPORTED_STICKER_SOURCE);
    }
    Ok(out)
}

/// The CDN code that tells a chat-history item's download to try its `retry` file type.
pub(super) const CHAT_HISTORY_RETRY_CODE: i32 = -5_103_017;

/// A chat-history item key: 32 hex digits, or a 64-digit form. The official client hex-decodes
/// a key once and decrypts with the first 16 bytes of the result, for both forms.
fn item_key(v: Option<&str>) -> Result<Vec<u8>> {
    let text = v.context(codes::MEDIA_KEY_MISSING)?;
    ensure!(
        matches!(text.len(), 32 | 64) && text.bytes().all(|b| b.is_ascii_hexdigit()),
        codes::MEDIA_METADATA_INVALID
    );
    (0..32)
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).map_err(Into::into))
        .collect()
}

/// What one item inside a chat history (Combine and Forward, 49/19) offers for download: an
/// image's original, a video or a file, plus an image's or video's thumbnail. CDN file types
/// follow the official client: image 1 (then 2 when the CDN answers -5103017), video 4, file 5
/// up to 25 MiB and 7 above, and a thumbnail its `thumbfiletype` or 1 (then 3). The official
/// client checks no digest after these downloads; sizes and content are still checked here.
/// Other items, such as text, list nothing.
pub(super) fn chat_history_item_media(
    item: &crate::ChatHistoryItem,
    media: &crate::chat_history::ItemMedia,
) -> Result<Vec<DiscoveredMedia>> {
    use crate::ChatHistoryItemKind as Item;
    let (kind, variant, quality, retry, filename) = match item.kind {
        Item::Image => (
            MediaKind::Image,
            MediaVariant::Original,
            MediaQuality::Original,
            Some(MediaQuality::Standard),
            None,
        ),
        Item::Video => (
            MediaKind::Video,
            MediaVariant::Normal,
            MediaQuality::Video,
            None,
            Some("video.mp4".to_owned()),
        ),
        Item::File => (
            MediaKind::File,
            MediaVariant::Original,
            file_upload_quality(
                media
                    .data_size
                    .and_then(|size| usize::try_from(size).ok())
                    .unwrap_or(0),
            ),
            None,
            item.title.clone().filter(|name| {
                name.len() <= 255
                    && !name.contains(['/', '\\'])
                    && !name.chars().any(char::is_control)
            }),
        ),
        _ => return Ok(vec![]),
    };
    if media.data_url.is_none() && media.thumb_url.is_none() {
        return chat_history_item_tp_media(kind, variant, quality, filename, media);
    }
    // Each copy is planned on its own: a bad key on one copy leaves the other listed. Only when
    // no copy can be planned is the first problem returned.
    let mut out = vec![];
    let mut problem = None;
    if let Some(file_id) = media.data_url.as_deref() {
        match item_key(media.data_key.as_deref()) {
            Ok(aes_key) => out.push((
                kind,
                variant,
                DownloadPlan::ChatHistoryCdn {
                    descriptor: MediaDescriptor {
                        file_id: file_id.into(),
                        aes_key,
                        quality,
                        expected_bytes: media.data_size.filter(|size| *size > 0),
                        expected_md5: None,
                        strict_size: kind == MediaKind::File,
                        expires_at: None,
                    },
                    retry,
                },
                filename,
            )),
            Err(error) => problem = Some(error),
        }
    }
    // The thumbnail asks for its `thumbfiletype` when it is one an image copy uses (1-3), else
    // 1, then 3 when the CDN refuses. A thumbnail stored as another type is not offered.
    let thumb_quality = match media.thumb_file_type {
        None | Some(1) => Some(MediaQuality::Original),
        Some(2) => Some(MediaQuality::Standard),
        Some(3) => Some(MediaQuality::Thumbnail),
        Some(_) => None,
    };
    if let (Some(file_id), MediaKind::Image | MediaKind::Video, Some(quality)) =
        (media.thumb_url.as_deref(), kind, thumb_quality)
    {
        match item_key(media.thumb_key.as_deref().or(media.data_key.as_deref())) {
            Ok(aes_key) => out.push((
                kind,
                MediaVariant::Thumbnail,
                DownloadPlan::ChatHistoryCdn {
                    descriptor: MediaDescriptor {
                        file_id: file_id.into(),
                        aes_key,
                        quality,
                        expected_bytes: media.thumb_size.filter(|size| *size > 0),
                        expected_md5: None,
                        strict_size: false,
                        expires_at: None,
                    },
                    retry: (quality != MediaQuality::Thumbnail).then_some(MediaQuality::Thumbnail),
                },
                (kind == MediaKind::Video).then(|| "video-thumbnail.jpg".to_owned()),
            )),
            Err(error) => {
                problem.get_or_insert(error);
            }
        }
    }
    match problem {
        Some(error) if out.is_empty() => Err(error),
        _ => Ok(out),
    }
}

/// An item from a WeCom (Enterprise WeChat) sender, with `tp*` HTTPS addresses instead of CDN
/// references. The official record viewer falls back to the same addresses and sends `tpauthkey`
/// in the `authkey` header. Each copy is planned on its own, as for CDN copies.
fn chat_history_item_tp_media(
    kind: MediaKind,
    variant: MediaVariant,
    quality: MediaQuality,
    filename: Option<String>,
    media: &crate::chat_history::ItemMedia,
) -> Result<Vec<DiscoveredMedia>> {
    if media.tp_data_url.is_none() && media.tp_thumb_url.is_none() {
        return Ok(vec![]);
    }
    // A WeCom address can't be downloaded without the key its `authkey` header carries.
    let auth_key = media
        .tp_auth_key
        .as_deref()
        .context(codes::MEDIA_METADATA_INVALID)?;
    // A WeCom image item's `tpdataurl` is the image's standard copy (`tpurl`) or its original
    // (`tphdurl`), and the item doesn't say which: list it as the standard copy, so the checks
    // that only an original passes don't apply to it.
    let (variant, quality) = match kind {
        MediaKind::Image => (MediaVariant::Standard, MediaQuality::Standard),
        _ => (variant, quality),
    };
    wechat_protocol::media::validate_tp_auth_key(auth_key)?;
    let plan = |url: &str, aes: Option<&str>, quality, expected_bytes, strict_size| {
        wechat_protocol::media::validate_tp_media_url(url)?;
        anyhow::Ok(DownloadPlan::TpHttp {
            descriptor: TpMediaDescriptor {
                url: url.into(),
                auth_key: auth_key.into(),
                aes_key: item_key(aes)?,
                quality,
                expected_bytes,
                expected_md5: None,
                strict_size,
                expires_at: None,
            },
        })
    };
    let mut out = vec![];
    let mut problem = None;
    if let Some(url) = media.tp_data_url.as_deref() {
        let expected = media.data_size.filter(|size| *size > 0);
        match plan(
            url,
            media.tp_data_key.as_deref(),
            quality,
            expected,
            kind == MediaKind::File,
        ) {
            Ok(plan) => out.push((kind, variant, plan, filename)),
            Err(error) => problem = Some(error),
        }
    }
    if let (Some(url), MediaKind::Image | MediaKind::Video) = (media.tp_thumb_url.as_deref(), kind)
    {
        let aes = media
            .tp_thumb_key
            .as_deref()
            .or(media.tp_data_key.as_deref());
        let expected = media.thumb_size.filter(|size| *size > 0);
        match plan(url, aes, MediaQuality::Thumbnail, expected, false) {
            Ok(plan) => out.push((
                kind,
                MediaVariant::Thumbnail,
                plan,
                (kind == MediaKind::Video).then(|| "video-thumbnail.jpg".to_owned()),
            )),
            Err(error) => {
                problem.get_or_insert(error);
            }
        }
    }
    match problem {
        Some(error) if out.is_empty() => Err(error),
        _ => Ok(out),
    }
}
