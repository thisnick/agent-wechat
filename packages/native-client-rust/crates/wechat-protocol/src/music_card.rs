//! Music cards in chat: the app message subtype `3` song card and subtype `76` music-video card.
//!
//! [`parse_music_card`] reads a received card and [`music_card_xml`] builds one to send. Neither
//! fetches the stream or the cover: every address is carried as the sender supplied it.
use crate::{media::validate_shared_link_url, xml::XmlWriter};
use anyhow::{ensure, Result};

/// App message subtype of a song card (`49/3`).
pub const SUBTYPE_MUSIC: u32 = 3;
/// App message subtype of a music-video card (`49/76`).
pub const SUBTYPE_MUSIC_VIDEO: u32 = 76;

const MAX_XML_BYTES: usize = 128 * 1024;

/// A received music card's song details. Every field is absent when the sender left it out or it
/// failed validation; addresses are kept only when they are http or https.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MusicCard {
    /// `3` for a song card, `76` for a music-video card.
    pub subtype: u32,
    /// Card title.
    pub title: Option<String>,
    /// Singer, from `musicShareItem` or else the card's `des`.
    pub singer: Option<String>,
    /// Album name.
    pub album: Option<String>,
    /// Cover address (`songalbumurl` or `mvCoverUrl`).
    pub cover_url: Option<String>,
    /// Audio stream address (`dataurl`).
    pub data_url: Option<String>,
    /// Lower-bitrate stream address (`lowdataurl`).
    pub low_data_url: Option<String>,
    /// Page the card opens (`url`).
    pub url: Option<String>,
    /// Lower-bandwidth page address (`lowurl`).
    pub low_url: Option<String>,
    /// Source app ID (`appmsg@appid`).
    pub app_id: Option<String>,
    /// Source app name (`appinfo/appname` or `sourcedisplayname`).
    pub app_name: Option<String>,
    /// Song ID in the source app.
    pub mid: Option<String>,
    /// Song length in milliseconds.
    pub duration_ms: Option<u32>,
    /// Lyrics (`songlyric`).
    pub lyric: Option<String>,
    /// Channels object ID of a music video.
    pub mv_object_id: Option<String>,
    /// Channels nonce ID of a music video.
    pub mv_nonce_id: Option<String>,
    /// Channels nickname of the music video's maker.
    pub mv_maker_nickname: Option<String>,
    /// Address that operates the music video.
    pub mv_operation_url: Option<String>,
}

fn text(node: roxmltree::Node<'_, '_>, name: &str, max: usize) -> Option<String> {
    let value = node
        .children()
        .find(|n| n.has_tag_name(name))?
        .text()?
        .trim()
        .to_owned();
    (!value.is_empty()
        && value.len() <= max
        && !value
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t')))
    .then_some(value)
}

fn web(node: roxmltree::Node<'_, '_>, name: &str) -> Option<String> {
    text(node, name, 8192).filter(|v| validate_shared_link_url(v).is_ok())
}

/// Read a received `49/3` or `49/76` card from the full message XML (without a group sender
/// prefix). Returns `None` for any other subtype or a card with no title, singer, address or cover.
pub fn parse_music_card(content: &str) -> Option<MusicCard> {
    let doc = roxmltree::Document::parse(content).ok()?;
    let root = doc.root_element();
    let app = root.children().find(|n| n.has_tag_name("appmsg"))?;
    let subtype = text(app, "type", 8)?.parse::<u32>().ok()?;
    if !matches!(subtype, SUBTYPE_MUSIC | SUBTYPE_MUSIC_VIDEO) {
        return None;
    }
    let item = app.children().find(|n| n.has_tag_name("musicShareItem"));
    let from_item = |name: &str, max: usize| item.and_then(|n| text(n, name, max));
    let from_item_web = |name: &str| item.and_then(|n| web(n, name));
    let app_name = root
        .children()
        .find(|n| n.has_tag_name("appinfo"))
        .and_then(|n| text(n, "appname", 256))
        .or_else(|| text(app, "sourcedisplayname", 256));
    let card = MusicCard {
        subtype,
        title: text(app, "title", 1024),
        singer: from_item("mvSingerName", 1024).or_else(|| text(app, "des", 1024)),
        album: from_item("mvAlbumName", 1024),
        // `thumburl` is deliberately not a fallback: it is the card's thumbnail transport address.
        cover_url: web(app, "songalbumurl").or_else(|| from_item_web("mvCoverUrl")),
        data_url: web(app, "dataurl").or_else(|| web(app, "streamdataurl")),
        low_data_url: web(app, "lowdataurl"),
        url: web(app, "url"),
        low_url: web(app, "lowurl"),
        app_id: app
            .attribute("appid")
            .map(str::trim)
            .filter(|v| !v.is_empty() && v.len() <= 64 && v.chars().all(|c| !c.is_control()))
            .map(str::to_owned),
        app_name,
        mid: from_item("mid", 256),
        duration_ms: from_item("musicDuration", 16)
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|v| *v > 0),
        lyric: text(app, "songlyric", 8192),
        mv_object_id: from_item("mvObjectId", 256),
        mv_nonce_id: from_item("mvNonceId", 256),
        mv_maker_nickname: from_item("mvMakerFinderNickname", 256),
        mv_operation_url: from_item_web("mvOperationUrl"),
    };
    (card.title.is_some()
        || card.singer.is_some()
        || card.url.is_some()
        || card.data_url.is_some()
        || card.cover_url.is_some())
    .then_some(card)
}

/// The app message subtype to send for `content`: the card's own `3` or `76`, else `5` (a link).
pub fn content_subtype(content: &str) -> u32 {
    // The send path may pass the bare `<appmsg>` and `<fromusername>` pair or a full `<msg>`.
    let wrapped;
    let content = if content.trim_start().starts_with("<msg") {
        content
    } else {
        wrapped = format!("<msg>{content}</msg>");
        &wrapped
    };
    roxmltree::Document::parse(content)
        .ok()
        .and_then(|doc| {
            let app = doc
                .root_element()
                .descendants()
                .find(|n| n.has_tag_name("appmsg"))?;
            let kind = text(app, "type", 8)?.parse::<u32>().ok()?;
            matches!(kind, SUBTYPE_MUSIC | SUBTYPE_MUSIC_VIDEO).then_some(kind)
        })
        .unwrap_or(5)
}

/// A music card to send. Only `title` and `url` are required.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MusicCardDraft {
    /// `3` for a song card (default) or `76` for a music-video card.
    pub subtype: u32,
    /// Card title.
    pub title: String,
    /// Page the card opens. An http or https address.
    pub url: String,
    /// Singer.
    pub singer: Option<String>,
    /// Album name.
    pub album: Option<String>,
    /// Cover address.
    pub cover_url: Option<String>,
    /// Audio stream the card plays.
    pub data_url: Option<String>,
    /// Lower-bitrate stream.
    pub low_data_url: Option<String>,
    /// Lower-bandwidth page address.
    pub low_url: Option<String>,
    /// Source app ID (letters, digits, `_` and `-`).
    pub app_id: Option<String>,
    /// Source app name shown under the card.
    pub app_name: Option<String>,
    /// Song ID in the source app.
    pub mid: Option<String>,
    /// Song length in milliseconds.
    pub duration_ms: Option<u32>,
    /// Lyrics.
    pub lyric: Option<String>,
    /// Channels object ID (music video).
    pub mv_object_id: Option<String>,
    /// Channels nonce ID (music video).
    pub mv_nonce_id: Option<String>,
    /// Channels nickname of the maker (music video).
    pub mv_maker_nickname: Option<String>,
    /// Address that operates the music video.
    pub mv_operation_url: Option<String>,
}

fn field<'a>(value: &'a Option<String>, max: usize, name: &str) -> Result<&'a str> {
    let Some(raw) = value else { return Ok("") };
    let ok = raw.len() <= max
        && raw.trim() == raw
        && !raw
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'));
    ensure!(ok, "invalid_music_card: {name}");
    Ok(raw)
}

fn address<'a>(value: &'a Option<String>, name: &str) -> Result<&'a str> {
    let raw = field(value, 8192, name)?;
    if !raw.is_empty() {
        ensure!(
            validate_shared_link_url(raw).is_ok(),
            "invalid_music_card: {name}"
        );
    }
    Ok(raw)
}

/// Build the `<appmsg>` XML of a song or music-video card, ready for `share_send_request`.
pub fn music_card_xml(sender: &str, draft: &MusicCardDraft) -> Result<String> {
    let subtype = if draft.subtype == 0 {
        SUBTYPE_MUSIC
    } else {
        draft.subtype
    };
    ensure!(
        matches!(subtype, SUBTYPE_MUSIC | SUBTYPE_MUSIC_VIDEO)
            && !sender.is_empty()
            && sender.len() <= 256
            && !sender.chars().any(char::is_control)
            && !draft.title.is_empty()
            && draft.title.trim() == draft.title
            && draft.title.len() <= 1024
            && validate_shared_link_url(&draft.url).is_ok()
            && draft.duration_ms != Some(0),
        "invalid_music_card"
    );
    ensure!(
        !draft.title.chars().any(|c| c.is_control()),
        "invalid_music_card: title"
    );
    let singer = field(&draft.singer, 1024, "singer")?;
    let album = field(&draft.album, 1024, "album")?;
    let cover = address(&draft.cover_url, "coverUrl")?;
    let data_url = address(&draft.data_url, "dataUrl")?;
    let low_data_url = address(&draft.low_data_url, "lowDataUrl")?;
    let low_url = address(&draft.low_url, "lowUrl")?;
    let app_name = field(&draft.app_name, 256, "appName")?;
    let mid = field(&draft.mid, 256, "mid")?;
    let lyric = field(&draft.lyric, 8192, "lyric")?;
    let mv_object_id = field(&draft.mv_object_id, 256, "mvObjectId")?;
    let mv_nonce_id = field(&draft.mv_nonce_id, 256, "mvNonceId")?;
    let mv_maker = field(&draft.mv_maker_nickname, 256, "mvMakerNickname")?;
    let mv_operation_url = address(&draft.mv_operation_url, "mvOperationUrl")?;
    let app_id = draft.app_id.as_deref().unwrap_or("");
    ensure!(
        app_id.len() <= 64
            && app_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
        "invalid_music_card: appId"
    );
    let subtype_text = subtype.to_string();
    let duration = draft.duration_ms.map(|v| v.to_string()).unwrap_or_default();
    let with_item = subtype == SUBTYPE_MUSIC_VIDEO
        || [
            mid,
            singer,
            album,
            cover,
            mv_object_id,
            mv_nonce_id,
            mv_maker,
            mv_operation_url,
            &duration,
        ]
        .iter()
        .any(|v| !v.is_empty());
    let mut w = XmlWriter::new();
    w.element("appmsg", &[("appid", app_id), ("sdkver", "0")], |w| {
        w.text_elements(&[
            ("title", &draft.title),
            ("des", singer),
            ("action", "view"),
            ("type", &subtype_text),
            ("showtype", "0"),
            ("soundtype", "0"),
            ("mediatagname", ""),
            ("messageext", ""),
            ("messageaction", ""),
            ("content", ""),
            ("contentattr", "0"),
            ("url", &draft.url),
            ("lowurl", low_url),
            ("dataurl", data_url),
            ("lowdataurl", low_data_url),
            ("songalbumurl", cover),
            ("songlyric", lyric),
            ("thumburl", cover),
            ("sourcedisplayname", app_name),
        ]);
        if with_item {
            w.element("musicShareItem", &[], |w| {
                w.text_element("mid", mid);
                w.text_element("mvSingerName", singer);
                w.text_element("mvAlbumName", album);
                if !duration.is_empty() {
                    w.text_element("musicDuration", &duration);
                }
                w.text_element("mvCoverUrl", cover);
                for (tag, value) in [
                    ("mvObjectId", mv_object_id),
                    ("mvNonceId", mv_nonce_id),
                    ("mvMakerFinderNickname", mv_maker),
                    ("mvOperationUrl", mv_operation_url),
                    ("appIdForSourceDisplay", app_id),
                ] {
                    if !value.is_empty() {
                        w.text_element(tag, value);
                    }
                }
            });
        }
    });
    w.text_element("fromusername", sender);
    if !app_name.is_empty() {
        w.element("appinfo", &[], |w| {
            w.text_elements(&[("version", "1"), ("appname", app_name)]);
        });
    }
    let xml = w.into_string();
    ensure!(
        xml.len() <= MAX_XML_BYTES && !xml.contains('\0'),
        "invalid_music_card"
    );
    Ok(xml)
}

#[cfg(test)]
#[path = "music_card_tests.rs"]
mod tests;
