//! Extended Moments protocol codecs: tags (292/290/291), sticky-on-top (11969),
//! "with-them" timeline (6843), BGM search (11030), and object search (9825).

use crate::errors::{Service, ServiceRejected};
use crate::{protobuf as p, wire, AccountState, MAX_MESSAGE_BYTES};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

/// CGI number for `mmsnstaglist`.
pub const SNS_TAG_LIST_CGI: u16 = 292;
/// Short-link path for `mmsnstaglist`.
pub const SNS_TAG_LIST_PATH: &str = "/cgi-bin/micromsg-bin/mmsnstaglist";

/// CGI number for `mmsnstagoption`.
pub const SNS_TAG_OPTION_CGI: u16 = 290;
/// Short-link path for `mmsnstagoption`.
pub const SNS_TAG_OPTION_PATH: &str = "/cgi-bin/micromsg-bin/mmsnstagoption";

/// CGI number for `mmsnstagmemberoption`.
pub const SNS_TAG_MEMBER_OPTION_CGI: u16 = 291;
/// Short-link path for `mmsnstagmemberoption`.
pub const SNS_TAG_MEMBER_OPTION_PATH: &str = "/cgi-bin/micromsg-bin/mmsnstagmemberoption";

/// CGI number for `mmsnswithtapage`.
pub const SNS_WITH_TA_PAGE_CGI: u16 = 6843;
/// Short-link path for `mmsnswithtapage`.
pub const SNS_WITH_TA_PAGE_PATH: &str = "/cgi-bin/micromsg-bin/mmsnswithtapage";

/// CGI number for `mmsnsbgmsearch`.
pub const SNS_BGM_SEARCH_CGI: u16 = 11030;
/// Short-link path for `mmsnsbgmsearch`.
pub const SNS_BGM_SEARCH_PATH: &str = "/cgi-bin/micromsg-bin/mmsnsbgmsearch";

/// CGI number for `mmsnsstickyontop`.
pub const SNS_STICKY_ON_TOP_CGI: u16 = 11969;
/// Short-link path for `mmsnsstickyontop`.
pub const SNS_STICKY_ON_TOP_PATH: &str = "/cgi-bin/micromsg-bin/mmsnsstickyontop";

/// CGI number for `mmsnssearchobject`.
pub const SNS_SEARCH_OBJECT_CGI: u16 = 9825;
/// Short-link path for `mmsnssearchobject`.
pub const SNS_SEARCH_OBJECT_PATH: &str = "/cgi-bin/micromsg-bin/mmsnssearchobject";

/// One Moments visibility tag entry.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SnsTagEntry {
    /// Server-assigned numeric tag identifier.
    pub tag_id: u64,
    /// Tag display name.
    pub tag_name: String,
    /// Member usernames in this tag.
    pub members: Vec<String>,
}

/// One feed item returned by `mmsnswithtapage` (CGI 6843).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SnsWithTaItem {
    /// String-formatted 64-bit Moments feed ID.
    pub feed_id: String,
    /// Author username.
    pub username: String,
    /// Author display nickname.
    pub nickname: String,
    /// Creation timestamp in Unix seconds.
    pub create_time: u32,
    /// Parsed `contentDesc` text from XML payload.
    pub content_desc: String,
    /// Optional HTTP(S) thumbnail URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb_url: Option<String>,
}

/// Decoded page from `mmsnswithtapage` (CGI 6843).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SnsWithTaPage {
    /// Matching feed entries on this page.
    pub items: Vec<SnsWithTaItem>,
    /// Whether additional pages remain.
    pub has_more: bool,
    /// Pagination cursor for the next page, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_feed_id: Option<String>,
}

/// One background music result returned by `mmsnsbgmsearch` (CGI 11030).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SnsBgmItem {
    /// Track identifier string.
    pub music_id: String,
    /// Song title.
    pub song_name: String,
    /// Performer name.
    pub singer_name: String,
    /// Optional HTTP(S) audio URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub music_url: Option<String>,
    /// Suggested start offset in milliseconds or seconds as returned by the server.
    pub begin_time: u32,
    /// Optional lyric lines.
    #[serde(default)]
    pub lyrics: Vec<String>,
}

/// One Moments search result returned by `mmsnssearchobject` (CGI 9825).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SnsSearchHit {
    /// String-formatted 64-bit Moments feed ID.
    pub feed_id: String,
    /// Author username.
    pub username: String,
    /// Author nickname.
    pub nickname: String,
    /// Creation timestamp in Unix seconds.
    pub create_time: u32,
    /// Primary display title (with English fallback when XML is empty).
    pub title: String,
    /// Secondary summary line (with English fallback when author is present).
    pub summary: String,
    /// Optional link URL from `contentObject`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_url: Option<String>,
    /// Optional HTTP(S) thumbnail URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb_url: Option<String>,
}

fn opt_str(fields: &[p::Field], tag: u32) -> Result<Option<String>> {
    Ok(p::optional_data(fields, tag)?
        .and_then(|b| std::str::from_utf8(b).ok())
        .map(str::to_owned))
}

fn opt_u64(fields: &[p::Field], tag: u32) -> Result<Option<u64>> {
    match p::optional(fields, tag)? {
        Some(p::Value::Varint(v)) => Ok(Some(*v)),
        _ => Ok(None),
    }
}

fn repeated_bytes(fields: &[p::Field], tag: u32) -> Vec<&[u8]> {
    fields
        .iter()
        .filter_map(|f| match (f.number == tag, &f.value) {
            (true, p::Value::Bytes(b)) => Some(b.as_slice()),
            _ => None,
        })
        .collect()
}

fn check_moments_base(fields: &[p::Field]) -> Result<()> {
    ServiceRejected::check(Service::Moments, p::base_code(fields)?)
}

fn sk_string(value: &str) -> Result<Vec<u8>> {
    p::message(&[p::bytes(1, value.as_bytes())])
}

fn http_url(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
        .map(str::to_owned)
}

fn strip_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .trim()
        .to_owned()
}

fn decode_xml_desc_and_thumb(xml: &str) -> (String, Option<String>) {
    let Ok(doc) = roxmltree::Document::parse(xml) else {
        return (String::new(), None);
    };
    let desc = doc
        .descendants()
        .find(|n| n.tag_name().name() == "contentDesc")
        .and_then(|n| n.text())
        .map(str::trim)
        .unwrap_or("")
        .to_owned();
    let thumb = doc
        .descendants()
        .find(|n| n.tag_name().name() == "thumb")
        .and_then(|n| n.text())
        .and_then(|s| http_url(Some(s)));
    (desc, thumb)
}

/// Encode `SnsTagListRequest` (`mmsnstaglist`, CGI 292).
pub fn encode_sns_tag_list_request(state: &AccountState, op_code: u32) -> Result<Vec<u8>> {
    let base = wire::base_request(&state.device, state.uin, 0)?;
    p::message(&[p::bytes(1, &base), p::uint(2, u64::from(op_code.max(1)))])
}

/// Decode `SnsTagListResponse` (`mmsnstaglist`, CGI 292).
pub fn decode_sns_tag_list_response(raw: &[u8]) -> Result<Vec<SnsTagEntry>> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Moments reply too large");
    let fields = p::decode(raw)?;
    check_moments_base(&fields)?;
    let mut tags = Vec::new();
    for tb in repeated_bytes(&fields, 5) {
        if let Ok(tf) = p::decode(tb) {
            let mut members = Vec::new();
            for mb in repeated_bytes(&tf, 4) {
                if let Ok(s) = std::str::from_utf8(mb) {
                    if !s.is_empty() {
                        members.push(s.to_owned());
                    }
                } else if let Ok(mf) = p::decode(mb) {
                    if let Some(s) = opt_str(&mf, 1)?.filter(|s| !s.is_empty()) {
                        members.push(s);
                    }
                }
            }
            tags.push(SnsTagEntry {
                tag_id: opt_u64(&tf, 1)?.unwrap_or(0),
                tag_name: opt_str(&tf, 2)?.unwrap_or_default(),
                members,
            });
        }
    }
    Ok(tags)
}

/// Encode `SnsTagOptionRequest` (`mmsnstagoption`, CGI 290).
pub fn encode_sns_tag_option_request(
    state: &AccountState,
    op_code: u32,
    tag_id: u64,
    tag_name: &str,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&state.device, state.uin, 0)?;
    let mut parts = vec![p::bytes(1, &base), p::uint(2, u64::from(op_code.max(1)))];
    if tag_id != 0 {
        parts.push(p::uint(3, tag_id));
    }
    let trimmed = tag_name.trim();
    if !trimmed.is_empty() {
        parts.push(p::bytes(4, trimmed.as_bytes()));
    }
    p::message(&parts)
}

/// Decode `SnsTagOptionResponse` (`mmsnstagoption`, CGI 290).
pub fn decode_sns_tag_option_response(raw: &[u8]) -> Result<Option<SnsTagEntry>> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Moments reply too large");
    let fields = p::decode(raw)?;
    check_moments_base(&fields)?;
    if let Some(tb) = p::optional_data(&fields, 2)? {
        if let Ok(tf) = p::decode(tb) {
            return Ok(Some(SnsTagEntry {
                tag_id: opt_u64(&tf, 1)?.unwrap_or(0),
                tag_name: opt_str(&tf, 2)?.unwrap_or_default(),
                members: Vec::new(),
            }));
        }
    }
    Ok(None)
}

/// Encode `SnsTagMemberOptionRequest` (`mmsnstagmemberoption`, CGI 291).
pub fn encode_sns_tag_member_option_request(
    state: &AccountState,
    op_code: u32,
    tag_id: u64,
    tag_name: &str,
    members: &[String],
) -> Result<Vec<u8>> {
    let base = wire::base_request(&state.device, state.uin, 0)?;
    let mut parts = vec![
        p::bytes(1, &base),
        p::uint(2, u64::from(op_code.max(1))),
        p::uint(3, tag_id),
        p::bytes(4, tag_name.trim().as_bytes()),
        p::uint(5, members.len() as u64),
        p::uint(7, 1),
    ];
    for member in members {
        parts.push(p::bytes(6, &sk_string(member.trim())?));
    }
    p::message(&parts)
}

/// Decode `SnsTagMemberOptionResponse` (`mmsnstagmemberoption`, CGI 291).
pub fn decode_sns_tag_member_option_response(raw: &[u8]) -> Result<()> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Moments reply too large");
    let fields = p::decode(raw)?;
    check_moments_base(&fields)
}

/// Encode `SnsStickyOnTopRequest` (`mmsnsstickyontop`, CGI 11969).
pub fn encode_sns_sticky_on_top_request(
    state: &AccountState,
    feed_id: u64,
    sticky: bool,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&state.device, state.uin, 0)?;
    let action = if sticky { 1u64 } else { 2u64 };
    p::message(&[p::bytes(1, &base), p::uint(2, feed_id), p::uint(3, action)])
}

/// Decode `SnsStickyOnTopResponse` (`mmsnsstickyontop`, CGI 11969).
pub fn decode_sns_sticky_on_top_response(raw: &[u8]) -> Result<()> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Moments reply too large");
    let fields = p::decode(raw)?;
    check_moments_base(&fields)
}

/// Encode `SnsWithTaPageRequest` (`mmsnswithtapage`, CGI 6843).
pub fn encode_sns_with_ta_page_request(
    state: &AccountState,
    username: &str,
    max_feed_id: Option<u64>,
    page_size: u32,
) -> Result<Vec<u8>> {
    let trimmed = username.trim();
    ensure!(!trimmed.is_empty(), "Username must not be empty");
    let base = wire::base_request(&state.device, state.uin, 0)?;
    let mut parts = vec![
        p::bytes(1, &base),
        p::bytes(2, trimmed.as_bytes()),
        p::uint(4, u64::from(page_size.max(1))),
    ];
    if let Some(cursor) = max_feed_id.filter(|&v| v > 0) {
        parts.push(p::uint(3, cursor));
        parts.push(p::uint(5, 1));
    }
    p::message(&parts)
}

/// Decode `SnsWithTaPageResponse` (`mmsnswithtapage`, CGI 6843).
pub fn decode_sns_with_ta_page_response(raw: &[u8]) -> Result<SnsWithTaPage> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Moments reply too large");
    let fields = p::decode(raw)?;
    check_moments_base(&fields)?;
    let mut items = Vec::new();
    for ob in repeated_bytes(&fields, 2) {
        if let Ok(of) = p::decode(ob) {
            let fid = opt_u64(&of, 1)?.unwrap_or(0);
            let username = opt_str(&of, 2)?.unwrap_or_default();
            let nickname = opt_str(&of, 3)?.unwrap_or_default();
            let create_time = opt_u64(&of, 4)?.unwrap_or(0) as u32;
            let xml = p::optional_data(&of, 5)?
                .and_then(|b| p::unbuffer(b).ok())
                .and_then(|b| String::from_utf8(b).ok())
                .unwrap_or_default();
            let (content_desc, thumb_url) = decode_xml_desc_and_thumb(&xml);
            if fid != 0 || !content_desc.is_empty() || thumb_url.is_some() {
                items.push(SnsWithTaItem {
                    feed_id: fid.to_string(),
                    username,
                    nickname,
                    create_time,
                    content_desc,
                    thumb_url,
                });
            }
        }
    }
    let min_feed_id = opt_u64(&fields, 4)?
        .filter(|&v| v > 0)
        .map(|v| v.to_string())
        .or_else(|| items.last().map(|i| i.feed_id.clone()));
    let has_more = opt_u64(&fields, 5)?.unwrap_or(0) != 0;
    Ok(SnsWithTaPage {
        items,
        has_more,
        min_feed_id,
    })
}

/// Encode `SnsBgmSearchRequest` (`mmsnsbgmsearch`, CGI 11030).
pub fn encode_sns_bgm_search_request(state: &AccountState, query: &str) -> Result<Vec<u8>> {
    let trimmed = query.trim();
    ensure!(!trimmed.is_empty(), "Search query must not be empty");
    let base = wire::base_request(&state.device, state.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        p::uint(2, 1),
        p::bytes(3, trimmed.as_bytes()),
    ])
}

/// Decode `SnsBgmSearchResponse` (`mmsnsbgmsearch`, CGI 11030).
pub fn decode_sns_bgm_search_response(raw: &[u8]) -> Result<Vec<SnsBgmItem>> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Moments reply too large");
    let fields = p::decode(raw)?;
    check_moments_base(&fields)?;
    let mut items = Vec::new();
    for mb in repeated_bytes(&fields, 2)
        .into_iter()
        .chain(repeated_bytes(&fields, 3))
    {
        if let Ok(mf) = p::decode(mb) {
            let music_id = opt_str(&mf, 1)?.unwrap_or_default();
            let music_url = http_url(opt_str(&mf, 2)?.as_deref());
            let begin_time = opt_u64(&mf, 3)?.unwrap_or(0) as u32;
            let song_name = opt_str(&mf, 4)?.or(opt_str(&mf, 1)?).unwrap_or_default();
            let singer_name = opt_str(&mf, 5)?.unwrap_or_default();
            let lyrics = repeated_bytes(&mf, 6)
                .into_iter()
                .filter_map(|b| std::str::from_utf8(b).ok().map(|s| s.trim().to_owned()))
                .filter(|s| !s.is_empty())
                .collect();
            if !song_name.is_empty() || music_url.is_some() {
                items.push(SnsBgmItem {
                    music_id,
                    song_name,
                    singer_name,
                    music_url,
                    begin_time,
                    lyrics,
                });
            }
        }
    }
    Ok(items)
}

/// Encode `SnsSearchObjectRequest` (`mmsnssearchobject`, CGI 9825).
pub fn encode_sns_search_object_request(
    state: &AccountState,
    query: &str,
    cursor: &str,
    filter: &str,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&state.device, state.uin, 0)?;
    let mut parts = vec![p::bytes(1, &base), p::bytes(2, query.as_bytes())];
    if !cursor.is_empty() {
        parts.push(p::bytes(3, cursor.as_bytes()));
    }
    if !filter.is_empty() {
        parts.push(p::bytes(4, filter.as_bytes()));
    }
    p::message(&parts)
}

/// Decode `SnsSearchObjectResponse` (`mmsnssearchobject`, CGI 9825).
pub fn decode_sns_search_object_response(raw: &[u8]) -> Result<Vec<SnsSearchHit>> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Moments reply too large");
    let fields = p::decode(raw)?;
    check_moments_base(&fields)?;
    let mut out = Vec::new();
    for item_raw in repeated_bytes(&fields, 2) {
        let Ok(rf) = p::decode(item_raw) else {
            continue;
        };
        let Some(obj_raw) = p::optional_data(&rf, 1).ok().flatten() else {
            continue;
        };
        let Ok(of) = p::decode(obj_raw) else {
            continue;
        };
        let obj_id = opt_u64(&of, 1)?.unwrap_or(0);
        let username = opt_str(&of, 2)?.unwrap_or_default();
        let nickname = opt_str(&of, 3)?.unwrap_or_default();
        let create_time = opt_u64(&of, 4)?.unwrap_or(0) as u32;
        let highlight = opt_str(&rf, 5)?
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                repeated_bytes(&rf, 3)
                    .into_iter()
                    .chain(repeated_bytes(&rf, 4))
                    .filter_map(|b| std::str::from_utf8(b).ok())
                    .map(|s| s.trim().to_owned())
                    .find(|s| !s.is_empty())
            })
            .unwrap_or_default();
        let xml_bytes = p::optional_data(&of, 5)?
            .and_then(|env| p::unbuffer(env).ok())
            .or_else(|| p::optional_data(&of, 5).ok().flatten().map(<[u8]>::to_vec))
            .unwrap_or_default();
        let xml_str = String::from_utf8_lossy(&xml_bytes);
        let mut content_desc = String::new();
        let mut share_title = String::new();
        let mut content_url = None;
        let mut thumb_url = None;
        if let Ok(doc) = roxmltree::Document::parse(&xml_str) {
            content_desc = doc
                .descendants()
                .find(|n| n.has_tag_name("contentDesc"))
                .and_then(|n| n.text())
                .map(str::trim)
                .unwrap_or("")
                .to_owned();
            if let Some(co) = doc
                .descendants()
                .find(|n| n.has_tag_name("contentObject") || n.has_tag_name("ContentObject"))
            {
                share_title = co
                    .descendants()
                    .find(|n| n.has_tag_name("title") || n.has_tag_name("description"))
                    .and_then(|n| n.text())
                    .map(str::trim)
                    .unwrap_or("")
                    .to_owned();
                content_url = co
                    .descendants()
                    .find(|n| n.has_tag_name("contentUrl"))
                    .and_then(|n| n.text())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                thumb_url = co
                    .descendants()
                    .find(|n| n.has_tag_name("thumb") || n.has_tag_name("Thumb"))
                    .and_then(|n| n.text())
                    .and_then(|s| http_url(Some(s)))
                    .or_else(|| {
                        co.descendants()
                            .filter(|n| n.has_tag_name("media") || n.has_tag_name("Media"))
                            .find_map(|m| {
                                m.descendants()
                                    .find(|n| n.has_tag_name("thumb") || n.has_tag_name("url"))
                                    .and_then(|n| n.text())
                                    .and_then(|s| http_url(Some(s)))
                            })
                    });
            }
        }
        let clean_content = strip_html_tags(&content_desc);
        let clean_share = strip_html_tags(&share_title);
        let clean_highlight = strip_html_tags(&highlight);
        let author = if !nickname.trim().is_empty() {
            nickname.trim()
        } else {
            username.as_str()
        };
        let title = if !clean_content.is_empty() {
            clean_content
        } else if !clean_share.is_empty() {
            clean_share.clone()
        } else if !clean_highlight.is_empty() {
            clean_highlight.clone()
        } else {
            "Moments post".to_owned()
        };
        let summary = if !clean_share.is_empty() && clean_share != title {
            clean_share
        } else if !clean_highlight.is_empty() && clean_highlight != title {
            clean_highlight
        } else if !author.is_empty() {
            format!("From {author}")
        } else {
            String::new()
        };
        out.push(SnsSearchHit {
            feed_id: obj_id.to_string(),
            username,
            nickname,
            create_time,
            title,
            summary,
            content_url,
            thumb_url,
        });
    }
    Ok(out)
}

#[cfg(test)]
#[path = "moments_favorites_ext_tests.rs"]
mod tests;
