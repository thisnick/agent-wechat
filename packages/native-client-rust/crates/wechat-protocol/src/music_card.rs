//! Music cards in chat: the app message subtype `3` song card and subtype `76` music-video card.
//!
//! The tag layout follows the official Linux 4.1.13.26 client. That client never composes a new
//! song card; it only forwards one. [`music_card_xml`] builds what its forward sends: the whole
//! `<appmsg>` followed by `<fromusername>`, with no outer `<msg>` and no `<appinfo>`, and a
//! `<musicShareItem>` that carries only `mid`, `mvSingerName`, `mvAlbumName` and
//! `musicDuration`. Send it with AppMsg type `3`, not the link card's `5`.
//!
//! The Linux client can't send, forward or show a music-video card (subtype `76`); it shows it as
//! unsupported. Its `<musicShareItem>` tags (`mvObjectId`, `mvNonceId`, `mvMakerFinderNickname`,
//! `mvMakerFinderUsername`, `mvOperationUrl`, `appIdForSourceDisplay`) are the ones the official
//! Moments codec uses, so building and sending one goes beyond what the Linux client does.
//!
//! Nothing here fetches an address: every address is carried as given.
use crate::{
    media::{validate_link_thumbnail_url, validate_shared_link_url},
    xml::XmlWriter,
    xml_read::{leaf, only_child},
};
use anyhow::{ensure, Result};

/// App message subtype of a song card (`49/3`).
pub const SUBTYPE_MUSIC: u32 = 3;
/// App message subtype of a music-video card (`49/76`).
pub const SUBTYPE_MUSIC_VIDEO: u32 = 76;

const MAX_XML_BYTES: usize = 128 * 1024;
const MAX_URL: usize = 8192;
const MAX_TEXT: usize = 1024;
const MAX_ID: usize = 256;

/// A received music card. A field is absent when the card leaves it out or it fails validation;
/// addresses are kept only when they are http or https without credentials. Where a field names
/// two tags, the second is read when the first is missing, as the official client does.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct MusicCard {
    /// `3` for a song card, `76` for a music-video card.
    pub subtype: u32,
    /// Card title: `title`, else `musicShareItem/mvAlbumName`.
    pub title: Option<String>,
    /// Singer: `musicShareItem/mvSingerName`, else `des`.
    pub singer: Option<String>,
    /// Album name (`musicShareItem/mvAlbumName`).
    pub album: Option<String>,
    /// Song cover address (`songalbumurl`). [`MusicCard::cover`] applies the official fallback.
    pub cover_url: Option<String>,
    /// The card's thumbnail address (`thumburl`), which may be signed. The official client shows it
    /// as the cover when `cover_url` is missing, and downloads the message thumbnail from it.
    pub thumbnail_url: Option<String>,
    /// Audio stream address: `dataurl`, else `lowdataurl`.
    pub data_url: Option<String>,
    /// Lower-bitrate audio address as the card states it (`lowdataurl`).
    pub low_data_url: Option<String>,
    /// Page the card opens: `url`, else `lowurl`.
    pub url: Option<String>,
    /// Lower-bandwidth page address as the card states it (`lowurl`).
    pub low_url: Option<String>,
    /// App ID (`appmsg@appid`). WeChat shows the icon and name registered under it below the card.
    pub app_id: Option<String>,
    /// App name as the card states it: `appinfo/appname`, else `sourcedisplayname`. WeChat
    /// doesn't show it.
    pub app_name: Option<String>,
    /// Song ID in the source app (`musicShareItem/mid`).
    pub mid: Option<String>,
    /// Song length as written in `musicShareItem/musicDuration`. WeChat passes the number on
    /// unchanged; the source app sets its unit, which has not been verified.
    pub duration: Option<u32>,
    /// Lyrics (`songlyric`).
    pub lyric: Option<String>,
    /// Channels object ID of a music video (`musicShareItem/mvObjectId`). Music-video cards only.
    pub mv_object_id: Option<String>,
    /// Channels nonce ID of a music video (`musicShareItem/mvNonceId`). Music-video cards only.
    pub mv_nonce_id: Option<String>,
    /// Channels nickname of the music video's maker (`musicShareItem/mvMakerFinderNickname`).
    /// Music-video cards only.
    pub mv_maker_nickname: Option<String>,
    /// Channels username of the music video's maker (`musicShareItem/mvMakerFinderUsername`).
    /// Music-video cards only.
    pub mv_maker_username: Option<String>,
    /// Address that operates the music video (`musicShareItem/mvOperationUrl`). Music-video
    /// cards only.
    pub mv_operation_url: Option<String>,
}

fn text(node: roxmltree::Node<'_, '_>, name: &str, max: usize) -> Option<String> {
    let value = leaf(only_child(node, name)?)?;
    let value = value.trim();
    (!value.is_empty()
        && value.len() <= max
        && !value
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t')))
    .then(|| value.to_owned())
}

fn web(node: roxmltree::Node<'_, '_>, name: &str) -> Option<String> {
    text(node, name, MAX_URL).filter(|v| validate_shared_link_url(v).is_ok())
}

/// Read a received `49/3` or `49/76` card from the full `<msg>` XML, after any group sender
/// prefix has been removed. Returns `None` for any other subtype, ambiguous or oversized XML, or
/// a card with no title, singer, address or cover.
pub fn parse_music_card(content: &str) -> Option<MusicCard> {
    let upper = content.to_ascii_uppercase();
    if content.len() > 256 * 1024 || upper.contains("<!DOCTYPE") || upper.contains("<!ENTITY") {
        return None;
    }
    let doc = roxmltree::Document::parse_with_options(
        content.trim_start(),
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 4096,
            ..Default::default()
        },
    )
    .ok()?;
    let root = doc.root_element();
    if root.tag_name().name() != "msg" || root.tag_name().namespace().is_some() {
        return None;
    }
    let app = only_child(root, "appmsg")?;
    let subtype = text(app, "type", 8)?.parse::<u32>().ok()?;
    if !matches!(subtype, SUBTYPE_MUSIC | SUBTYPE_MUSIC_VIDEO) {
        return None;
    }
    let item = only_child(app, "musicShareItem");
    let from_item = |name: &str, max: usize| item.and_then(|n| text(n, name, max));
    let video = |name: &str, max: usize| {
        (subtype == SUBTYPE_MUSIC_VIDEO)
            .then(|| from_item(name, max))
            .flatten()
    };
    let album = from_item("mvAlbumName", MAX_TEXT);
    let card = MusicCard {
        subtype,
        title: text(app, "title", MAX_TEXT).or_else(|| album.clone()),
        singer: from_item("mvSingerName", MAX_TEXT).or_else(|| text(app, "des", MAX_TEXT)),
        album,
        cover_url: web(app, "songalbumurl"),
        thumbnail_url: web(app, "thumburl"),
        data_url: web(app, "dataurl").or_else(|| web(app, "lowdataurl")),
        low_data_url: web(app, "lowdataurl"),
        url: web(app, "url").or_else(|| web(app, "lowurl")),
        low_url: web(app, "lowurl"),
        app_id: app
            .attribute("appid")
            .map(str::trim)
            .filter(|v| !v.is_empty() && v.len() <= 64 && !v.chars().any(char::is_control))
            .map(str::to_owned),
        app_name: only_child(root, "appinfo")
            .and_then(|n| text(n, "appname", MAX_ID))
            .or_else(|| text(app, "sourcedisplayname", MAX_ID)),
        mid: from_item("mid", MAX_ID),
        duration: from_item("musicDuration", 16)
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|v| *v > 0),
        lyric: text(app, "songlyric", MAX_URL),
        mv_object_id: video("mvObjectId", MAX_ID),
        mv_nonce_id: video("mvNonceId", MAX_ID),
        mv_maker_nickname: video("mvMakerFinderNickname", MAX_ID),
        mv_maker_username: video("mvMakerFinderUsername", MAX_ID),
        mv_operation_url: video("mvOperationUrl", MAX_URL)
            .filter(|v| validate_shared_link_url(v).is_ok()),
    };
    (card.title.is_some()
        || card.singer.is_some()
        || card.url.is_some()
        || card.data_url.is_some()
        || card.cover().is_some())
    .then_some(card)
}

impl MusicCard {
    /// The cover the official client shows: `cover_url`, else `thumbnail_url`.
    pub fn cover(&self) -> Option<&str> {
        self.cover_url.as_deref().or(self.thumbnail_url.as_deref())
    }
}

/// A music card to send. Only `subtype`, `title` and `url` are required; the `mv_` fields belong
/// to a music-video card and are refused on a song card.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MusicCardDraft {
    /// [`SUBTYPE_MUSIC`] for a song card or [`SUBTYPE_MUSIC_VIDEO`] for a music-video card.
    pub subtype: u32,
    /// Card title.
    pub title: String,
    /// Page the card opens (`url`). An http or https address.
    pub url: String,
    /// Singer (`des`, and `musicShareItem/mvSingerName`).
    pub singer: Option<String>,
    /// Album name (`musicShareItem/mvAlbumName`).
    pub album: Option<String>,
    /// Cover image address, written to both `songalbumurl` and `thumburl`. An http or https
    /// address without a port, a fragment or a private IP address.
    pub cover_url: Option<String>,
    /// Audio stream the card plays (`dataurl`).
    pub data_url: Option<String>,
    /// Lower-bitrate audio stream (`lowdataurl`).
    pub low_data_url: Option<String>,
    /// Lower-bandwidth page address (`lowurl`).
    pub low_url: Option<String>,
    /// App ID (`appmsg@appid`): letters, digits, `_` and `-`. WeChat shows the icon and name
    /// registered under it below the card.
    pub app_id: Option<String>,
    /// Song ID in the source app (`musicShareItem/mid`).
    pub mid: Option<String>,
    /// Song length, written as given to `musicShareItem/musicDuration`. The source app sets its
    /// unit, which has not been verified.
    pub duration: Option<u32>,
    /// Lyrics (`songlyric`).
    pub lyric: Option<String>,
    /// Channels object ID of the music video (`mvObjectId`). Required on a music-video card.
    pub mv_object_id: Option<String>,
    /// Channels nonce ID of the music video (`mvNonceId`). Required on a music-video card.
    pub mv_nonce_id: Option<String>,
    /// Channels nickname of the music video's maker (`mvMakerFinderNickname`).
    pub mv_maker_nickname: Option<String>,
    /// Channels username of the music video's maker (`mvMakerFinderUsername`).
    pub mv_maker_username: Option<String>,
    /// Address that operates the music video (`mvOperationUrl`).
    pub mv_operation_url: Option<String>,
}

/// An optional text field; an empty value counts as absent.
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

fn address<'a>(
    value: &'a Option<String>,
    name: &str,
    check: fn(&str) -> Result<url::Url>,
) -> Result<&'a str> {
    let raw = field(value, MAX_URL, name)?;
    ensure!(
        raw.is_empty() || check(raw).is_ok(),
        "invalid_music_card: {name}"
    );
    Ok(raw)
}

/// Build the wire XML of a song or music-video card: `<appmsg>…</appmsg>` followed by
/// `<fromusername>`, with no outer `<msg>`. Send it with AppMsg type `draft.subtype`, and store
/// the account's own copy wrapped in `<msg>`.
pub fn music_card_xml(sender: &str, draft: &MusicCardDraft) -> Result<String> {
    let subtype = draft.subtype;
    ensure!(
        matches!(subtype, SUBTYPE_MUSIC | SUBTYPE_MUSIC_VIDEO)
            && !sender.is_empty()
            && sender.len() <= MAX_ID
            && !sender.chars().any(char::is_control),
        "invalid_music_card"
    );
    ensure!(
        !draft.title.is_empty()
            && draft.title.len() <= MAX_TEXT
            && draft.title.trim() == draft.title
            && !draft.title.chars().any(char::is_control),
        "invalid_music_card: title"
    );
    ensure!(
        validate_shared_link_url(&draft.url).is_ok(),
        "invalid_music_card: url"
    );
    let singer = field(&draft.singer, MAX_TEXT, "singer")?;
    let album = field(&draft.album, MAX_TEXT, "album")?;
    let cover = address(&draft.cover_url, "coverUrl", validate_link_thumbnail_url)?;
    let data_url = address(&draft.data_url, "dataUrl", validate_shared_link_url)?;
    let low_data_url = address(&draft.low_data_url, "lowDataUrl", validate_shared_link_url)?;
    let low_url = address(&draft.low_url, "lowUrl", validate_shared_link_url)?;
    let mid = field(&draft.mid, MAX_ID, "mid")?;
    let lyric = field(&draft.lyric, MAX_URL, "lyric")?;
    let app_id = draft.app_id.as_deref().unwrap_or("");
    ensure!(
        app_id.len() <= 64
            && app_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
        "invalid_music_card: appId"
    );
    let video = VideoFields {
        object_id: field(&draft.mv_object_id, MAX_ID, "mvObjectId")?,
        nonce_id: field(&draft.mv_nonce_id, MAX_ID, "mvNonceId")?,
        maker_nickname: field(&draft.mv_maker_nickname, MAX_ID, "mvMakerNickname")?,
        maker_username: field(&draft.mv_maker_username, MAX_ID, "mvMakerUsername")?,
        operation_url: address(
            &draft.mv_operation_url,
            "mvOperationUrl",
            validate_shared_link_url,
        )?,
    };
    if subtype == SUBTYPE_MUSIC_VIDEO {
        ensure!(
            !video.object_id.is_empty() && !video.nonce_id.is_empty(),
            "invalid_music_card: a music-video card needs mvObjectId and mvNonceId"
        );
    } else {
        ensure!(
            video.is_empty(),
            "invalid_music_card: mv fields need a music-video card"
        );
    }
    let duration = draft.duration.map(|v| v.to_string());
    let song = SongFields {
        mid,
        singer,
        album,
        duration: duration.as_deref(),
    };
    let subtype_text = subtype.to_string();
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
            ("template_id", ""),
        ]);
        w.element("appattach", &[], |w| {
            w.text_elements(&[
                ("totallen", "0"),
                ("attachid", ""),
                ("emoticonmd5", ""),
                ("fileext", ""),
                ("aeskey", ""),
            ]);
        });
        // The cover goes to `thumburl` as well: the official client loads the bubble cover from
        // `songalbumurl` and the message thumbnail from `thumburl` into the same picture.
        w.text_elements(&[
            ("extinfo", ""),
            ("sourceusername", ""),
            ("sourcedisplayname", ""),
            ("thumburl", cover),
            ("md5", ""),
            ("statextstr", ""),
        ]);
        if subtype == SUBTYPE_MUSIC_VIDEO {
            write_video_item(w, &song, &video, cover, app_id);
        } else if !song.is_empty() {
            write_song_item(w, &song);
        }
    });
    w.text_element("fromusername", sender);
    let xml = w.into_string();
    ensure!(
        xml.len() <= MAX_XML_BYTES && !xml.contains('\0'),
        "invalid_music_card"
    );
    Ok(xml)
}

struct SongFields<'a> {
    mid: &'a str,
    singer: &'a str,
    album: &'a str,
    duration: Option<&'a str>,
}

impl SongFields<'_> {
    fn is_empty(&self) -> bool {
        self.mid.is_empty()
            && self.singer.is_empty()
            && self.album.is_empty()
            && self.duration.is_none()
    }
}

struct VideoFields<'a> {
    object_id: &'a str,
    nonce_id: &'a str,
    maker_nickname: &'a str,
    maker_username: &'a str,
    operation_url: &'a str,
}

impl VideoFields<'_> {
    fn is_empty(&self) -> bool {
        [
            self.object_id,
            self.nonce_id,
            self.maker_nickname,
            self.maker_username,
            self.operation_url,
        ]
        .iter()
        .all(|v| v.is_empty())
    }
}

/// A song card's `<musicShareItem>`, with the four tags the official client forwards (`mid`,
/// `mvSingerName`, `mvAlbumName`, `musicDuration`). `musicDuration` is written only when known.
///
/// The official Linux client also adds an empty `<tingListenItem>` of type `1` when it forwards
/// such a card (an artifact of its reader). A new card leaves it out: on the phone, a song card
/// carrying it did not play, while a card without it played its `dataurl`.
fn write_song_item(w: &mut XmlWriter, song: &SongFields<'_>) {
    w.element("musicShareItem", &[], |w| {
        w.text_elements(&[
            ("mid", song.mid),
            ("mvSingerName", song.singer),
            ("mvAlbumName", song.album),
        ]);
        if let Some(duration) = song.duration {
            w.text_element("musicDuration", duration);
        }
    });
}

/// A music-video card's `<musicShareItem>`, in the order the official Moments codec writes these
/// tags. Empty tags are left out.
fn write_video_item(
    w: &mut XmlWriter,
    song: &SongFields<'_>,
    video: &VideoFields<'_>,
    cover: &str,
    app_id: &str,
) {
    w.element("musicShareItem", &[], |w| {
        for (tag, value) in [
            ("mvObjectId", video.object_id),
            ("mvNonceId", video.nonce_id),
            ("mvCoverUrl", cover),
            ("mvMakerFinderNickname", video.maker_nickname),
            ("mvMakerFinderUsername", video.maker_username),
            ("mvSingerName", song.singer),
            ("mvAlbumName", song.album),
            ("musicDuration", song.duration.unwrap_or("")),
            ("mvOperationUrl", video.operation_url),
            ("mid", song.mid),
            ("appIdForSourceDisplay", app_id),
        ] {
            if !value.is_empty() {
                w.text_element(tag, value);
            }
        }
    });
}

#[cfg(test)]
#[path = "music_card_tests.rs"]
mod tests;
