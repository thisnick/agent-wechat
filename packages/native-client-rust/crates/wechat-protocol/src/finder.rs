//! Finder / Channels (`finder*`) feed, search, creator profile, comment, and interaction codecs.

use crate::protobuf as p;
use crate::{wire, AccountState, Service, ServiceRejected, MAX_MESSAGE_BYTES};
use anyhow::{ensure, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};

/// CGI number for `finderstream` (3901).
pub const FINDER_STREAM_CGI: u16 = 3901;
/// Short-link path for `finderstream`.
pub const FINDER_STREAM_PATH: &str = "/cgi-bin/micromsg-bin/finderstream";
/// CGI number for `finderlike` (3710).
pub const FINDER_LIKE_CGI: u16 = 3710;
/// Short-link path for `finderlike`.
pub const FINDER_LIKE_PATH: &str = "/cgi-bin/micromsg-bin/finderlike";
/// CGI number for `findercomment` (3906).
pub const FINDER_COMMENT_CGI: u16 = 3906;
/// Short-link path for `findercomment`.
pub const FINDER_COMMENT_PATH: &str = "/cgi-bin/micromsg-bin/findercomment";
/// CGI number for `finderfollow` (3867).
pub const FINDER_FOLLOW_CGI: u16 = 3867;
/// Short-link path for `finderfollow`.
pub const FINDER_FOLLOW_PATH: &str = "/cgi-bin/micromsg-bin/finderfollow";
/// CGI number for `findergetfollowlist` (713).
pub const FINDER_FOLLOW_LIST_CGI: u16 = 713;
/// Short-link path for `findergetfollowlist`.
pub const FINDER_FOLLOW_LIST_PATH: &str = "/cgi-bin/micromsg-bin/findergetfollowlist";
/// CGI number for `findergetlikedlist` (3965).
pub const FINDER_LIKED_LIST_CGI: u16 = 3965;
/// Short-link path for `findergetlikedlist`.
pub const FINDER_LIKED_LIST_PATH: &str = "/cgi-bin/micromsg-bin/findergetlikedlist";
/// CGI number for `findergethistory` (3814).
pub const FINDER_HISTORY_CGI: u16 = 3814;
/// Short-link path for `findergethistory`.
pub const FINDER_HISTORY_PATH: &str = "/cgi-bin/micromsg-bin/findergethistory";
/// CGI number for `findergettopiclist` (817).
pub const FINDER_TOPIC_LIST_CGI: u16 = 817;
/// Short-link path for `findergettopiclist`.
pub const FINDER_TOPIC_LIST_PATH: &str = "/cgi-bin/micromsg-bin/findergettopiclist";
/// CGI number for `findersearch` (3820).
pub const FINDER_SEARCH_CGI: u16 = 3820;
/// Short-link path for `findersearch`.
pub const FINDER_SEARCH_PATH: &str = "/cgi-bin/micromsg-bin/findersearch";
/// CGI number for `finderuserpage` (3736).
pub const FINDER_USER_PAGE_CGI: u16 = 3736;
/// Short-link path for `finderuserpage`.
pub const FINDER_USER_PAGE_PATH: &str = "/cgi-bin/micromsg-bin/finderuserpage";
/// CGI number for `finderuserpagepreview` (6611).
pub const FINDER_USER_PAGE_PREVIEW_CGI: u16 = 6611;
/// Short-link path for `finderuserpagepreview`.
pub const FINDER_USER_PAGE_PREVIEW_PATH: &str = "/cgi-bin/micromsg-bin/finderuserpagepreview";
/// CGI number for `findergetcommentdetail` (3763).
pub const FINDER_COMMENTS_CGI: u16 = 3763;
/// Short-link path for `findergetcommentdetail`.
pub const FINDER_COMMENTS_PATH: &str = "/cgi-bin/micromsg-bin/findergetcommentdetail";
/// CGI number for `finderfav` (3515).
pub const FINDER_FAV_CGI: u16 = 3515;
/// Short-link path for `finderfav`.
pub const FINDER_FAV_PATH: &str = "/cgi-bin/micromsg-bin/finderfav";

/// Summary of one Finder video/post object.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FinderFeedSummary {
    /// Decimal string of the 64-bit object ID.
    pub object_id: String,
    /// Server-issued object nonce ID.
    pub nonce_id: String,
    /// Creator Finder username (`...@finder`).
    pub username: String,
    /// Creator display nickname.
    pub nickname: String,
    /// Caption/description with HTML highlight tags stripped.
    pub description: String,
    /// Best-available HTTPS cover image URL.
    pub cover_url: Option<String>,
    /// Best-available HTTPS media URL with token attached.
    pub media_url: Option<String>,
    /// Like count.
    pub like_count: u32,
    /// Comment count.
    pub comment_count: u32,
    /// Optional CDN decryption key string.
    #[serde(default)]
    pub decode_key: Option<String>,
    /// Video duration in seconds.
    #[serde(default)]
    pub duration_secs: u32,
    /// Favorite/bookmark count.
    #[serde(default)]
    pub fav_count: u32,
    /// Whether favorited by the caller.
    #[serde(default)]
    pub fav_by_me: bool,
    /// Whether liked by the caller.
    #[serde(default)]
    pub liked_by_me: bool,
    /// Creator avatar URL.
    #[serde(default)]
    pub avatar_url: Option<String>,
}

/// Creator profile returned by `finderuserpage`, `finderuserpagepreview`, or `findergetfollowlist`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct FinderCreatorProfile {
    /// Creator Finder username.
    pub username: String,
    /// Display nickname.
    pub nickname: String,
    /// Optional avatar URL.
    pub avatar_url: Option<String>,
    /// Bio/signature text.
    pub signature: String,
    /// Whether followed by the caller.
    pub followed: bool,
    /// Follower count.
    pub fans_count: u32,
    /// Published feed count.
    pub feed_count: u32,
}

/// One comment returned by `findergetcommentdetail` (CGI 3763).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FinderCommentEntry {
    /// Decimal string of the 64-bit comment ID.
    pub comment_id: String,
    /// Commenter nickname.
    pub nickname: String,
    /// Comment body text.
    pub content: String,
    /// Creation timestamp in Unix seconds.
    pub create_time: u32,
    /// Like count on the comment.
    pub like_count: u32,
}

/// Unified reply payload returned by Finder read and mutation codecs.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FinderReply {
    /// Feed objects or creator-search hits.
    pub feeds: Vec<FinderFeedSummary>,
    /// Followed creator profiles (for `findergetfollowlist`).
    #[serde(default)]
    pub authors: Vec<FinderCreatorProfile>,
    /// Comments (for `findergetcommentdetail`).
    pub comments: Vec<FinderCommentEntry>,
    /// Resulting like state after `finderlike`.
    #[serde(default)]
    pub liked: Option<bool>,
    /// Resulting follow state after `finderfollow`.
    #[serde(default)]
    pub followed: Option<bool>,
    /// Resulting favorite state after `finderfav`.
    pub favorited: Option<bool>,
    /// Newly created comment ID after `findercomment`.
    #[serde(default)]
    pub comment_id: Option<String>,
    /// Creator profile header (for user page / contact preview).
    #[serde(default)]
    pub creator: Option<FinderCreatorProfile>,
    /// Whether additional pages exist.
    #[serde(default)]
    pub has_more: bool,
    /// Base64-encoded continuation buffer.
    #[serde(default)]
    pub last_buffer_base64: Option<String>,
    /// Next numeric offset (for `findersearch`).
    #[serde(default)]
    pub offset: u32,
}

fn opt_str(fields: &[p::Field], num: u32) -> Result<Option<String>> {
    match p::optional_data(fields, num)? {
        Some(raw) if !raw.is_empty() => Ok(Some(String::from_utf8_lossy(raw).into_owned())),
        _ => Ok(None),
    }
}

fn opt_u32(fields: &[p::Field], num: u32) -> Result<Option<u32>> {
    match p::optional(fields, num)? {
        Some(p::Value::Varint(v)) => Ok(Some(*v as u32)),
        _ => Ok(None),
    }
}

fn opt_u64(fields: &[p::Field], num: u32) -> Result<Option<u64>> {
    match p::optional(fields, num)? {
        Some(p::Value::Varint(v)) => Ok(Some(*v)),
        _ => Ok(None),
    }
}

fn repeated_bytes(fields: &[p::Field], num: u32) -> Vec<&[u8]> {
    fields
        .iter()
        .filter(|f| f.number == num)
        .filter_map(|f| match &f.value {
            p::Value::Bytes(b) => Some(b.as_slice()),
            _ => None,
        })
        .collect()
}

fn check_base(fields: &[p::Field]) -> Result<()> {
    ServiceRejected::check(Service::Finder, p::base_code(fields)?)
}

fn strip_html(input: &str) -> String {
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
        .replace("&nbsp;", " ")
        .trim()
        .to_string()
}

/// Normalize Finder CDN URLs (`wxapp.tc.qq.com` -> `finder.video.qq.com`, `http` -> `https`).
pub fn normalize_finder_cdn_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let Ok(mut parsed) = url::Url::parse(trimmed) else {
        return trimmed.to_owned();
    };
    if matches!(parsed.scheme(), "http" | "https") {
        if parsed.host_str() == Some("wxapp.tc.qq.com") {
            let _ = parsed.set_host(Some("finder.video.qq.com"));
        }
        let _ = parsed.set_scheme("https");
    }
    parsed.to_string()
}

/// Join a Finder CDN base URL with its query token (`?token=` / `&token=`).
pub fn join_finder_token(base: &str, token: &str) -> String {
    let base = base.trim();
    let token = token.trim();
    if base.is_empty() {
        return String::new();
    }
    if token.is_empty() {
        return base.to_owned();
    }
    if token.starts_with('?') && base.contains('?') {
        format!("{base}&{}", &token[1..])
    } else if token.starts_with('&') && !base.contains('?') {
        format!("{base}?{}", &token[1..])
    } else if !token.starts_with('?') && !token.starts_with('&') && !token.starts_with('/') {
        let sep = if base.contains('?') { '&' } else { '?' };
        format!("{base}{sep}{token}")
    } else {
        format!("{base}{token}")
    }
}

fn finder_base_req(scene: u32, now_unix: u32) -> Result<Vec<u8>> {
    p::message(&[
        p::uint(1, 1),
        p::uint(2, u64::from(scene)),
        p::uint(4, 1),
        p::uint(
            6,
            u64::from(now_unix)
                .saturating_mul(1_000_000)
                .saturating_add(123),
        ),
    ])
}

fn decode_media_url(mf: &[p::Field], url_tag: u32, tok_tag: u32) -> Option<String> {
    opt_str(mf, url_tag).ok().flatten().map(|u| {
        let tok = opt_str(mf, tok_tag).ok().flatten().unwrap_or_default();
        normalize_finder_cdn_url(&join_finder_token(&u, &tok))
    })
}

/// Decode a protobuf `FinderObject` message into a [`FinderFeedSummary`].
pub fn decode_finder_object(bytes: &[u8]) -> Option<FinderFeedSummary> {
    let of = p::decode(bytes).ok()?;
    let oid_v = opt_u64(&of, 1).ok().flatten().unwrap_or(0);
    let nick = strip_html(&opt_str(&of, 2).ok().flatten().unwrap_or_default());
    let uname = opt_str(&of, 3).ok().flatten().unwrap_or_default();
    if oid_v == 0 && nick.is_empty() {
        return None;
    }
    let mut description = String::new();
    let mut cover_url = None;
    let mut media_entries = Vec::new();
    if let Ok(Some(desc_bytes)) = p::optional_data(&of, 4) {
        if let Ok(df) = p::decode(desc_bytes) {
            description = strip_html(&opt_str(&df, 1).ok().flatten().unwrap_or_default());
            for mb in repeated_bytes(&df, 2) {
                if let Ok(mf) = p::decode(mb) {
                    let mtype = opt_u32(&mf, 3).ok().flatten().unwrap_or(0);
                    let raw_media =
                        decode_media_url(&mf, 1, 13).or_else(|| decode_media_url(&mf, 23, 29));
                    let dkey = opt_str(&mf, 12)
                        .ok()
                        .flatten()
                        .filter(|s| s.trim() != "0")
                        .map(|s| s.trim().to_owned());
                    let dur = opt_u32(&mf, 4).ok().flatten().unwrap_or(0);
                    let entry_cover = decode_media_url(&mf, 11, 15)
                        .or_else(|| decode_media_url(&mf, 2, 14))
                        .or_else(|| decode_media_url(&mf, 30, 31))
                        .or_else(|| decode_media_url(&mf, 21, 22));
                    if cover_url.is_none() {
                        cover_url = entry_cover.clone();
                    }
                    if let Some(murl) = raw_media {
                        media_entries.push((mtype, murl, dkey, dur, entry_cover));
                    }
                }
            }
        }
    }
    let (mut media_url, mut decode_key, mut duration_secs) = (None, None, 0);
    if let Some((_, murl, dkey, dur, mcov)) = media_entries
        .iter()
        .find(|(mt, _, _, _, _)| *mt == 4)
        .or_else(|| media_entries.first())
    {
        media_url = Some(murl.clone());
        decode_key = dkey.clone();
        duration_secs = *dur;
        if cover_url.is_none() {
            cover_url = mcov.clone();
        }
    }
    Some(FinderFeedSummary {
        object_id: oid_v.to_string(),
        nonce_id: opt_str(&of, 25).ok().flatten().unwrap_or_default(),
        username: uname,
        nickname: nick,
        description,
        cover_url,
        media_url,
        like_count: opt_u32(&of, 14).ok().flatten().unwrap_or(0),
        comment_count: opt_u32(&of, 15).ok().flatten().unwrap_or(0),
        decode_key,
        duration_secs,
        fav_count: opt_u32(&of, 38).ok().flatten().unwrap_or(0),
        fav_by_me: opt_u32(&of, 39).ok().flatten().unwrap_or(0) != 0,
        liked_by_me: opt_u32(&of, 6).ok().flatten().unwrap_or(0) != 0,
        avatar_url: p::optional_data(&of, 10)
            .ok()
            .flatten()
            .and_then(|b| p::decode(b).ok())
            .and_then(|cf| opt_str(&cf, 3).ok().flatten()),
    })
}

fn decode_contact_profile(
    cf: &[p::Field],
    fans_override: Option<u32>,
    feed_override: Option<u32>,
) -> Result<Option<FinderCreatorProfile>> {
    let uname = opt_str(cf, 1)?.or(opt_str(cf, 25)?).unwrap_or_default();
    let nick = opt_str(cf, 2)?.unwrap_or_default();
    if uname.is_empty() && nick.is_empty() {
        return Ok(None);
    }
    Ok(Some(FinderCreatorProfile {
        username: uname,
        nickname: nick,
        avatar_url: opt_str(cf, 3)?,
        signature: opt_str(cf, 5)?.unwrap_or_default(),
        followed: opt_u32(cf, 6)?.unwrap_or(0) != 0,
        fans_count: fans_override.or(opt_u32(cf, 24)?).unwrap_or(0),
        feed_count: feed_override.or(opt_u32(cf, 27)?).unwrap_or(0),
    }))
}

/// Encode `FinderStreamRequest` (CGI 3901).
pub fn encode_finder_stream_request(
    account: &AccountState,
    tab_type: u32,
    last_buffer: Option<&[u8]>,
    now_unix: u32,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let fbase = finder_base_req(0, now_unix)?;
    let lb = last_buffer.filter(|b| !b.is_empty());
    let mut parts = vec![
        p::bytes(1, &base),
        p::uint(5, if lb.is_some() { 2 } else { 0 }),
        p::bytes(6, &fbase),
        p::uint(13, u64::from(tab_type)),
    ];
    if let Some(b) = lb {
        parts.push(p::bytes(3, b));
    }
    p::message(&parts)
}

/// Decode `FinderStreamResponse` (CGI 3901).
pub fn decode_finder_stream_response(raw: &[u8]) -> Result<FinderReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Finder reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    let feeds = repeated_bytes(&f, 2)
        .into_iter()
        .filter_map(decode_finder_object)
        .collect();
    Ok(FinderReply {
        feeds,
        has_more: opt_u32(&f, 24)?.unwrap_or(0) != 0,
        last_buffer_base64: p::optional_data(&f, 3)?
            .filter(|b| !b.is_empty())
            .map(|b| STANDARD.encode(b)),
        ..Default::default()
    })
}

/// Encode `FinderSearchRequest` (CGI 3820).
pub fn encode_finder_search_request(
    account: &AccountState,
    query: &str,
    offset: u32,
    last_buffer: Option<&[u8]>,
    now_unix: u32,
) -> Result<Vec<u8>> {
    let q = query.trim();
    ensure!(!q.is_empty(), "Search query must not be empty");
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let fbase = finder_base_req(0, now_unix)?;
    let mut parts = vec![
        p::bytes(1, &base),
        p::bytes(2, q.as_bytes()),
        p::uint(3, u64::from(offset)),
    ];
    if let Some(lb) = last_buffer.filter(|b| !b.is_empty()) {
        parts.push(p::bytes(4, lb));
    }
    parts.push(p::uint(5, 0));
    parts.push(p::bytes(7, &fbase));
    p::message(&parts)
}

/// Decode `FinderSearchResponse` (CGI 3820).
pub fn decode_finder_search_response(raw: &[u8], req_offset: u32) -> Result<FinderReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Finder reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    let mut feeds: Vec<FinderFeedSummary> = repeated_bytes(&f, 5)
        .into_iter()
        .filter_map(decode_finder_object)
        .collect();
    for ib in repeated_bytes(&f, 2) {
        if let Ok(inf) = p::decode(ib) {
            let contact = p::optional_data(&inf, 1)?.and_then(|cb| p::decode(cb).ok());
            let uname = contact
                .as_ref()
                .and_then(|c| opt_str(c, 1).ok().flatten())
                .unwrap_or_default();
            let nick = opt_str(&inf, 2)?
                .or_else(|| contact.as_ref().and_then(|c| opt_str(c, 2).ok().flatten()))
                .map(|s| strip_html(&s))
                .unwrap_or_default();
            let desc = opt_str(&inf, 3)?
                .or_else(|| contact.as_ref().and_then(|c| opt_str(c, 5).ok().flatten()))
                .map(|s| strip_html(&s))
                .unwrap_or_default();
            let cover = contact.as_ref().and_then(|c| opt_str(c, 3).ok().flatten());
            if !uname.is_empty() || !nick.is_empty() {
                feeds.push(FinderFeedSummary {
                    username: uname,
                    nickname: nick,
                    description: desc,
                    cover_url: cover,
                    like_count: opt_u32(&inf, 4)?.unwrap_or(0),
                    ..Default::default()
                });
            }
        }
    }
    let resp_offset = opt_u64(&f, 3)?.unwrap_or(0) as u32;
    let last_buffer_base64 = p::optional_data(&f, 6)?
        .filter(|b| !b.is_empty())
        .map(|b| STANDARD.encode(b));
    let has_more = (opt_u64(&f, 4)?.unwrap_or(0) != 0 || opt_u64(&f, 9)?.unwrap_or(0) != 0)
        && (last_buffer_base64.is_some() || resp_offset > req_offset);
    Ok(FinderReply {
        feeds,
        has_more,
        last_buffer_base64,
        offset: resp_offset,
        ..Default::default()
    })
}

/// Encode `FinderUserPageRequest` (CGI 3736).
pub fn encode_finder_user_page_request(
    account: &AccountState,
    finder_username: &str,
    max_id: u64,
    last_buffer: Option<&[u8]>,
    now_unix: u32,
) -> Result<Vec<u8>> {
    let uname = finder_username.trim();
    ensure!(!uname.is_empty(), "Finder username must not be empty");
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let fbase = finder_base_req(0, now_unix)?;
    let mut parts = vec![
        p::bytes(1, &base),
        p::bytes(2, uname.as_bytes()),
        p::uint(3, max_id),
        p::uint(6, 1),
        p::bytes(7, &fbase),
    ];
    if let Some(lb) = last_buffer.filter(|b| !b.is_empty()) {
        parts.push(p::bytes(8, lb));
    }
    p::message(&parts)
}

/// Decode `FinderUserPageResponse` (CGI 3736).
pub fn decode_finder_user_page_response(raw: &[u8]) -> Result<FinderReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Finder reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    let feeds = repeated_bytes(&f, 2)
        .into_iter()
        .filter_map(decode_finder_object)
        .collect();
    let creator = match p::optional_data(&f, 5)? {
        Some(cb) => p::decode(cb).ok().and_then(|cf| {
            decode_contact_profile(
                &cf,
                opt_u32(&f, 9).ok().flatten(),
                opt_u32(&f, 6).ok().flatten(),
            )
            .ok()
            .flatten()
        }),
        None => None,
    };
    Ok(FinderReply {
        feeds,
        creator,
        has_more: opt_u32(&f, 7)?.unwrap_or(0) != 0,
        last_buffer_base64: p::optional_data(&f, 10)?
            .filter(|b| !b.is_empty())
            .map(|b| STANDARD.encode(b)),
        ..Default::default()
    })
}

/// Encode `FinderUserPagePreviewRequest` (CGI 6611).
pub fn encode_finder_user_page_preview_request(
    account: &AccountState,
    wx_username: &str,
    finder_username: &str,
    scene: u32,
    now_unix: u32,
) -> Result<Vec<u8>> {
    ensure!(
        !wx_username.trim().is_empty() || !finder_username.trim().is_empty(),
        "Username must not be empty"
    );
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let fbase = finder_base_req(79, now_unix)?;
    let mut parts = vec![p::bytes(1, &base), p::bytes(2, &fbase)];
    if !wx_username.trim().is_empty() {
        parts.push(p::bytes(3, wx_username.trim().as_bytes()));
    }
    if !finder_username.trim().is_empty() {
        parts.push(p::uint(4, 3));
        parts.push(p::bytes(5, finder_username.trim().as_bytes()));
        parts.push(p::uint(6, if scene == 1 { 6 } else { u64::from(scene) }));
    } else {
        parts.push(p::uint(6, u64::from(scene)));
    }
    p::message(&parts)
}

/// Decode `FinderUserPagePreviewResponse` (CGI 6611).
pub fn decode_finder_user_page_preview_response(raw: &[u8]) -> Result<FinderReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Finder reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    let hide_feeds = opt_u32(&f, 3)?.unwrap_or(0) == 1;
    let creator = match p::optional_data(&f, 2)? {
        Some(cb) => p::decode(cb)
            .ok()
            .and_then(|cf| decode_contact_profile(&cf, None, None).ok().flatten()),
        None => None,
    };
    let feeds = if hide_feeds {
        Vec::new()
    } else {
        repeated_bytes(&f, 4)
            .into_iter()
            .filter_map(decode_finder_object)
            .collect()
    };
    Ok(FinderReply {
        feeds,
        creator,
        ..Default::default()
    })
}

/// Encode `FinderGetCommentDetailRequest` (CGI 3763).
pub fn encode_finder_comments_request(
    account: &AccountState,
    object_id: u64,
    nonce_id: &str,
    username: &str,
    last_buffer: Option<&[u8]>,
    now_unix: u32,
) -> Result<Vec<u8>> {
    ensure!(object_id != 0, "Object ID must not be zero");
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let fbase = finder_base_req(0, now_unix)?;
    let mut parts = vec![p::bytes(1, &base), p::uint(2, object_id), p::uint(4, 1)];
    if let Some(lb) = last_buffer.filter(|b| !b.is_empty()) {
        parts.push(p::bytes(5, lb));
        parts.push(p::uint(10, 2));
    }
    if !username.trim().is_empty() {
        parts.push(p::bytes(7, username.trim().as_bytes()));
    }
    parts.push(p::uint(9, 146));
    if !nonce_id.trim().is_empty() {
        parts.push(p::bytes(12, nonce_id.trim().as_bytes()));
    }
    parts.push(p::bytes(13, &fbase));
    p::message(&parts)
}

/// Decode `FinderGetCommentDetailResponse` (CGI 3763).
pub fn decode_finder_comments_response(raw: &[u8]) -> Result<FinderReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Finder reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    let feeds = p::optional_data(&f, 3)?
        .and_then(decode_finder_object)
        .into_iter()
        .collect();
    let mut comments = Vec::new();
    for cb in repeated_bytes(&f, 2) {
        if let Ok(cf) = p::decode(cb) {
            let content = opt_str(&cf, 3)?.unwrap_or_default();
            if !content.is_empty() {
                comments.push(FinderCommentEntry {
                    comment_id: opt_u64(&cf, 4)?.unwrap_or(0).to_string(),
                    nickname: opt_str(&cf, 2)?.unwrap_or_default(),
                    content,
                    create_time: opt_u32(&cf, 9)?.unwrap_or(0),
                    like_count: opt_u32(&cf, 13)?.unwrap_or(0),
                });
            }
        }
    }
    let last_buffer_base64 = p::optional_data(&f, 4)?
        .filter(|b| !b.is_empty())
        .map(|b| STANDARD.encode(b));
    let has_more = opt_u32(&f, 7)?.unwrap_or(0) != 0 && last_buffer_base64.is_some();
    Ok(FinderReply {
        feeds,
        comments,
        has_more,
        last_buffer_base64,
        ..Default::default()
    })
}

/// Encode `FinderLikeRequest` (CGI 3710).
pub fn encode_finder_like_request(
    account: &AccountState,
    object_id: u64,
    nonce_id: &str,
    cancel: bool,
    now_unix: u32,
) -> Result<Vec<u8>> {
    ensure!(object_id != 0, "Object ID must not be zero");
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let fbase = finder_base_req(0, now_unix)?;
    let mut parts = vec![
        p::bytes(1, &base),
        p::uint(2, object_id),
        p::uint(4, if cancel { 2 } else { 1 }),
        p::uint(8, 1),
        p::bytes(10, &fbase),
    ];
    if !nonce_id.trim().is_empty() {
        parts.push(p::bytes(9, nonce_id.trim().as_bytes()));
    }
    p::message(&parts)
}

/// Encode `FinderFavRequest` (CGI 3515).
pub fn encode_finder_fav_request(
    account: &AccountState,
    object_id: u64,
    nonce_id: &str,
    cancel: bool,
    now_unix: u32,
) -> Result<Vec<u8>> {
    ensure!(object_id != 0, "Object ID must not be zero");
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let fbase = finder_base_req(0, now_unix)?;
    let mut parts = vec![
        p::bytes(1, &base),
        p::bytes(2, &fbase),
        p::uint(3, object_id),
        p::uint(4, if cancel { 2 } else { 1 }),
    ];
    if !nonce_id.trim().is_empty() {
        parts.push(p::bytes(5, nonce_id.trim().as_bytes()));
    }
    p::message(&parts)
}

/// Encode `FinderCommentRequest` (CGI 3906).
pub fn encode_finder_comment_post_request(
    account: &AccountState,
    object_id: u64,
    nonce_id: &str,
    content: &str,
    client_id: &str,
    now_unix: u32,
) -> Result<Vec<u8>> {
    ensure!(object_id != 0, "Object ID must not be zero");
    ensure!(
        !content.trim().is_empty(),
        "Comment content must not be empty"
    );
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let fbase = finder_base_req(0, now_unix)?;
    let mut parts = vec![
        p::bytes(1, &base),
        p::bytes(2, account.own_username.as_bytes()),
        p::uint(3, object_id),
        p::bytes(4, content.trim().as_bytes()),
        p::uint(8, 1),
        p::bytes(9, client_id.as_bytes()),
        p::uint(11, 1),
        p::bytes(13, &fbase),
    ];
    if !nonce_id.trim().is_empty() {
        parts.push(p::bytes(12, nonce_id.trim().as_bytes()));
    }
    p::message(&parts)
}

/// Decode `FinderCommentResponse` (CGI 3906).
pub fn decode_finder_comment_post_response(raw: &[u8]) -> Result<FinderReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Finder reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    Ok(FinderReply {
        comment_id: opt_u64(&f, 2)?.map(|v| v.to_string()),
        ..Default::default()
    })
}

/// Encode `FinderFollowRequest` (CGI 3867).
pub fn encode_finder_follow_request(
    account: &AccountState,
    finder_username: &str,
    object_id: u64,
    nonce_id: &str,
    cancel: bool,
    now_unix: u32,
) -> Result<Vec<u8>> {
    let uname = finder_username.trim();
    ensure!(!uname.is_empty(), "Finder username must not be empty");
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let fbase = finder_base_req(0, now_unix)?;
    let mut parts = vec![
        p::bytes(1, &base),
        p::bytes(2, uname.as_bytes()),
        p::uint(3, if cancel { 2 } else { 1 }),
        p::uint(11, 1),
        p::bytes(7, &fbase),
    ];
    if object_id != 0 {
        parts.push(p::uint(4, object_id));
    }
    if !nonce_id.trim().is_empty() {
        parts.push(p::bytes(6, nonce_id.trim().as_bytes()));
    }
    p::message(&parts)
}

/// Encode `FinderGetFollowListRequest` (CGI 713).
pub fn encode_finder_follow_list_request(
    account: &AccountState,
    last_buffer: Option<&[u8]>,
    now_unix: u32,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let fbase = finder_base_req(0, now_unix)?;
    let mut parts = vec![
        p::bytes(1, &base),
        p::bytes(3, account.own_username.as_bytes()),
        p::bytes(4, &fbase),
    ];
    if let Some(lb) = last_buffer.filter(|b| !b.is_empty()) {
        parts.push(p::bytes(2, lb));
    }
    p::message(&parts)
}

/// Decode `FinderGetFollowListResponse` (CGI 713).
pub fn decode_finder_follow_list_response(raw: &[u8]) -> Result<FinderReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Finder reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    let mut authors = Vec::new();
    for cb in repeated_bytes(&f, 2) {
        if let Ok(cf) = p::decode(cb) {
            if let Some(profile) = decode_contact_profile(&cf, None, None)? {
                authors.push(profile);
            }
        }
    }
    Ok(FinderReply {
        authors,
        has_more: opt_u32(&f, 4)?.unwrap_or(0) != 0,
        last_buffer_base64: p::optional_data(&f, 3)?
            .filter(|b| !b.is_empty())
            .map(|b| STANDARD.encode(b)),
        ..Default::default()
    })
}

/// Encode `FinderGetLikedListRequest` (CGI 3965).
pub fn encode_finder_liked_list_request(
    account: &AccountState,
    last_buffer: Option<&[u8]>,
    now_unix: u32,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let fbase = finder_base_req(0, now_unix)?;
    let mut parts = vec![p::bytes(1, &base), p::bytes(5, &fbase)];
    if let Some(lb) = last_buffer.filter(|b| !b.is_empty()) {
        parts.push(p::bytes(4, lb));
    }
    p::message(&parts)
}

/// Encode `FinderGetHistoryRequest` (CGI 3814).
pub fn encode_finder_history_request(
    account: &AccountState,
    last_buffer: Option<&[u8]>,
    now_unix: u32,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let fbase = finder_base_req(0, now_unix)?;
    let mut parts = vec![p::bytes(1, &base), p::uint(5, 0), p::bytes(4, &fbase)];
    if let Some(lb) = last_buffer.filter(|b| !b.is_empty()) {
        parts.push(p::bytes(3, lb));
    }
    p::message(&parts)
}

/// Encode `FinderGetTopicListRequest` (CGI 817).
pub fn encode_finder_topic_list_request(
    account: &AccountState,
    topic: &str,
    last_buffer: Option<&[u8]>,
    now_unix: u32,
) -> Result<Vec<u8>> {
    let t = topic.trim();
    ensure!(!t.is_empty(), "Topic must not be empty");
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let fbase = finder_base_req(0, now_unix)?;
    let mut parts = vec![
        p::bytes(1, &base),
        p::bytes(2, &fbase),
        p::uint(4, 1),
        p::bytes(5, t.as_bytes()),
    ];
    if let Some(lb) = last_buffer.filter(|b| !b.is_empty()) {
        parts.push(p::bytes(3, lb));
    }
    p::message(&parts)
}

/// Decode a paginated feed list reply for liked list, history, or topic list CGIs.
pub fn decode_finder_feed_list_response(raw: &[u8]) -> Result<FinderReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Finder reply too large");
    let f = p::decode(raw)?;
    check_base(&f)?;
    let feeds = repeated_bytes(&f, 2)
        .into_iter()
        .filter_map(decode_finder_object)
        .collect();
    Ok(FinderReply {
        feeds,
        has_more: opt_u32(&f, 4)?.unwrap_or(0) != 0,
        last_buffer_base64: p::optional_data(&f, 3)?
            .filter(|b| !b.is_empty())
            .map(|b| STANDARD.encode(b)),
        ..Default::default()
    })
}

/// Decode a base-status-only Finder mutation response (`finderlike`, `finderfollow`, `finderfav`).
pub fn decode_finder_ok_response(raw: &[u8]) -> Result<()> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Finder reply too large");
    let f = p::decode(raw)?;
    check_base(&f)
}

#[cfg(test)]
#[path = "finder_tests.rs"]
mod tests;
