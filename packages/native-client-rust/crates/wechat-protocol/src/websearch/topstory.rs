//! TopStory (看一看) recommendation feeds, comments, Wow ("在看"), and privacy block-list codecs.

use super::{
    clean_search_html, encode_comm_kv_str, json_str_any, json_u32_any, non_empty_http_url,
    opt_bytes, opt_str, opt_u32, opt_u64, repeated_bytes, WEB_SEARCH_CLI_VERSION,
};
use crate::errors::{Service, ServiceRejected};
use crate::protobuf as p;
use crate::wire::base_request;
use crate::AccountState;
use crate::MAX_MESSAGE_BYTES;
use anyhow::{ensure, Result};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

/// CGI ID for `mmwebrecommend`.
pub const TOPSTORY_WEB_RECOMMEND_CGI: u16 = 1943;
/// Short-link route for `mmwebrecommend`.
pub const TOPSTORY_WEB_RECOMMEND_PATH: &str = "/cgi-bin/mmsearch-bin/mmwebrecommend";
/// CGI ID for `colikepost`.
pub const TOPSTORY_COLIKE_POST_CGI: u16 = 2534;
/// Short-link route for `colikepost`.
pub const TOPSTORY_COLIKE_POST_PATH: &str = "/cgi-bin/mmsearch-bin/colikepost";
/// CGI ID for `getcolikeblocklist`.
pub const TOPSTORY_GET_COLIKE_BLOCK_LIST_CGI: u16 = 2748;
/// Short-link route for `getcolikeblocklist`.
pub const TOPSTORY_GET_COLIKE_BLOCK_LIST_PATH: &str = "/cgi-bin/mmsearch-bin/getcolikeblocklist";
/// CGI ID for `topstorypluginsetcomment`.
pub const TOPSTORY_SET_COMMENT_CGI: u16 = 2802;
/// Short-link route for `topstorypluginsetcomment`.
pub const TOPSTORY_SET_COMMENT_PATH: &str = "/cgi-bin/mmsearch-bin/topstorypluginsetcomment";
/// CGI ID for `colikeblock`.
pub const TOPSTORY_COLIKE_BLOCK_CGI: u16 = 2859;
/// Short-link route for `colikeblock`.
pub const TOPSTORY_COLIKE_BLOCK_PATH: &str = "/cgi-bin/mmsearch-bin/colikeblock";
/// CGI ID for `topstorypluginpostcomment`.
pub const TOPSTORY_POST_COMMENT_CGI: u16 = 2906;
/// Short-link route for `topstorypluginpostcomment`.
pub const TOPSTORY_POST_COMMENT_PATH: &str = "/cgi-bin/mmsearch-bin/topstorypluginpostcomment";
/// CGI ID for `usercloserecommend`.
pub const TOPSTORY_CLOSE_RECOMMEND_CGI: u16 = 4393;
/// Short-link route for `usercloserecommend`.
pub const TOPSTORY_CLOSE_RECOMMEND_PATH: &str = "/cgi-bin/mmsearch-bin/usercloserecommend";
/// CGI ID for `findertopstoryflow`.
pub const TOPSTORY_FINDER_FLOW_CGI: u16 = 7017;
/// Short-link route for `findertopstoryflow`.
pub const TOPSTORY_FINDER_FLOW_PATH: &str = "/cgi-bin/micromsg-bin/findertopstoryflow";
/// CGI ID for `searchrecommendflow`.
pub const TOPSTORY_RECOMMEND_FLOW_CGI: u16 = 8325;
/// Short-link route for `searchrecommendflow`.
pub const TOPSTORY_RECOMMEND_FLOW_PATH: &str = "/cgi-bin/mmsearch-bin/searchrecommendflow";

/// One comment on a TopStory article or video item.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TopStoryCommentItem {
    /// Server comment identifier.
    pub comment_id: String,
    /// Display nickname of the commenter.
    pub nickname: String,
    /// Commenter avatar HTTP(S) URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    /// Comment body text.
    pub content: String,
    /// Nickname being replied to, when nested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    /// Like count on the comment.
    #[serde(default)]
    pub like_count: u32,
    /// Whether the current account liked the comment.
    #[serde(default)]
    pub is_liked: bool,
    /// Unix creation timestamp in seconds.
    #[serde(default)]
    pub create_time: u32,
}

/// One TopStory feed card (article or video).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TopStoryItem {
    /// Document or object ID.
    pub doc_id: String,
    /// Title or video caption.
    pub title: String,
    /// Digest, snippet, or summary line.
    pub summary: String,
    /// Destination article or media URL.
    pub url: String,
    /// Source account or creator nickname.
    pub source: String,
    /// Optional source avatar HTTP(S) URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_avatar: Option<String>,
    /// Cover or thumbnail HTTP(S) URLs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub thumb_urls: Vec<String>,
    /// Wow ("在看") or like count.
    #[serde(default)]
    pub wow_count: u32,
    /// Comment count.
    #[serde(default)]
    pub comment_count: u32,
    /// Whether the current account marked this item as Wow.
    #[serde(default)]
    pub is_wow: bool,
    /// Optional display label or recommendation reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag_label: Option<String>,
    /// Item kind (`article` or `video`).
    pub item_type: String,
    /// Opaque server buffer passed back to `colikepost`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_buffer: Option<String>,
    /// Parsed comments embedded in the card, when available.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<TopStoryCommentItem>,
}

/// Decoded TopStory feed or block-list response.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TopStoryReply {
    /// Feed cards returned by this call.
    pub items: Vec<TopStoryItem>,
    /// Next numeric offset for offset-paged feeds.
    #[serde(default)]
    pub next_offset: u32,
    /// Base64-encoded continuation cursor for buffer-paged feeds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_buffer_base64: Option<String>,
    /// Whether another page can be fetched.
    #[serde(default)]
    pub has_more: bool,
    /// Optional status message or newly created comment ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Block-listed usernames from `getcolikeblocklist`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub block_usernames: Vec<String>,
    /// Server version token from `getcolikeblocklist`.
    #[serde(default)]
    pub block_version: u64,
}

/// Encode a `WebRecommendRequest` for `mmwebrecommend` (1943).
pub fn encode_web_recommend_request(
    offset: u32,
    channel_id: u32,
    scene: u32,
    count: u32,
    search_id: &str,
    session_id: &str,
) -> Result<Vec<u8>> {
    let mut parts = vec![
        p::uint(1, u64::from(offset)),
        p::uint(2, u64::from(WEB_SEARCH_CLI_VERSION)),
        p::uint(3, u64::from(offset == 0)),
        p::uint(6, u64::from(scene)),
    ];
    if !search_id.is_empty() {
        parts.push(p::bytes(7, search_id.as_bytes()));
    }
    parts.push(p::uint(8, 1));
    parts.push(p::uint(9, 2));
    parts.push(p::bytes(10, &encode_comm_kv_str("netType", "wifi")?));
    parts.push(p::bytes(10, &encode_comm_kv_str("fontSize", "1.000")?));
    if !session_id.is_empty() {
        parts.push(p::bytes(11, session_id.as_bytes()));
    }
    parts.push(p::uint(13, u64::from(channel_id)));
    parts.push(p::uint(21, u64::from(count.clamp(1, 30))));
    parts.push(p::uint(22, 1));
    p::message(&parts)
}

/// Encode a `SearchRecommendFlowReq` for `searchrecommendflow` (8325).
pub fn encode_search_recommend_flow_request(
    state: &AccountState,
    scene: u32,
    last_buffer: Option<&[u8]>,
    direction: u32,
) -> Result<Vec<u8>> {
    let mut fields = vec![
        p::bytes(1, &base_request(&state.device, state.uin, 0)?),
        p::uint(2, u64::from(scene)),
        p::uint(5, u64::from(direction)),
    ];
    if let Some(lb) = last_buffer.filter(|b| !b.is_empty()) {
        fields.push(p::bytes(4, lb));
    }
    p::message(&fields)
}

/// Encode a `FinderTopStoryFlowReq` for `findertopstoryflow` (7017).
pub fn encode_finder_topstory_flow_request(
    state: &AccountState,
    last_buffer: Option<&[u8]>,
    pull_type: u32,
    tab_type: u32,
) -> Result<Vec<u8>> {
    let finder_base = p::message(&[p::uint(1, 0), p::uint(4, 138)])?;
    let mut fields = vec![
        p::bytes(1, &base_request(&state.device, state.uin, 0)?),
        p::bytes(2, &finder_base),
        p::uint(6, u64::from(pull_type)),
        p::uint(11, u64::from(tab_type)),
    ];
    if let Some(lb) = last_buffer.filter(|b| !b.is_empty()) {
        fields.push(p::bytes(3, lb));
    }
    p::message(&fields)
}

/// Encode a `colikepost` (2534) request to mark an item as Wow ("在看").
pub fn encode_colike_post_request(
    timestamp: u32,
    object_buffer: &str,
    comment: &str,
    request_id: &str,
) -> Result<Vec<u8>> {
    p::message(&[
        p::uint(1, u64::from(timestamp)),
        p::bytes(2, object_buffer.as_bytes()),
        p::bytes(3, comment.as_bytes()),
        p::bytes(4, request_id.as_bytes()),
    ])
}

/// Encode a `topstorypluginpostcomment` (2906) request.
#[allow(clippy::too_many_arguments)]
pub fn encode_topstory_post_comment_request(
    request_id: &str,
    doc_id: &str,
    content: &str,
    doc_url: &str,
    title: &str,
    search_id: &str,
    scene: u32,
    reply_id: Option<&str>,
    sub_reply_id: Option<&str>,
) -> Result<Vec<u8>> {
    let mut fields = vec![
        p::bytes(1, request_id.as_bytes()),
        p::bytes(2, doc_id.as_bytes()),
        p::bytes(3, content.as_bytes()),
    ];
    if let Some(rid) = reply_id.filter(|s| !s.is_empty()) {
        fields.push(p::bytes(4, rid.as_bytes()));
    }
    if let Some(srid) = sub_reply_id.filter(|s| !s.is_empty()) {
        fields.push(p::bytes(5, srid.as_bytes()));
    }
    fields.push(p::bytes(6, doc_url.as_bytes()));
    fields.push(p::bytes(7, title.as_bytes()));
    fields.push(p::bytes(8, search_id.as_bytes()));
    fields.push(p::uint(9, u64::from(scene)));
    fields.push(p::uint(13, 1));
    p::message(&fields)
}

/// Encode a `topstorypluginsetcomment` (2802) request (like/delete comment).
pub fn encode_topstory_set_comment_request(
    doc_id: &str,
    comment_id: &str,
    op_type: u32,
    request_id: &str,
    search_id: &str,
) -> Result<Vec<u8>> {
    p::message(&[
        p::bytes(1, doc_id.as_bytes()),
        p::bytes(2, comment_id.as_bytes()),
        p::uint(3, u64::from(op_type)),
        p::bytes(4, request_id.as_bytes()),
        p::uint(6, 21),
        p::bytes(7, search_id.as_bytes()),
    ])
}

/// Encode a `GetColikeBlockListRequest` for `getcolikeblocklist` (2748).
pub fn encode_get_colike_block_list_request(
    block_type: u32,
    offset: u32,
    version: u64,
) -> Result<Vec<u8>> {
    p::message(&[
        p::uint(1, u64::from(block_type)),
        p::uint(2, u64::from(offset)),
        p::uint(3, version),
    ])
}

/// Encode a `ColikeBlockRequest` for `colikeblock` (2859).
pub fn encode_colike_block_request(action: u32, usernames: &[String]) -> Result<Vec<u8>> {
    let mut items = Vec::new();
    for raw in usernames {
        let u = raw.trim();
        if !u.is_empty() {
            items.push(p::bytes(
                1,
                &p::message(&[p::uint(1, u64::from(action)), p::bytes(2, u.as_bytes())])?,
            ));
        }
    }
    ensure!(!items.is_empty(), "missing_colike_usernames");
    p::message(&items)
}

/// Encode a `usercloserecommend` (4393) dislike/close request.
pub fn encode_close_recommend_request(
    state: &AccountState,
    doc_id: &str,
    scene: u32,
) -> Result<Vec<u8>> {
    p::message(&[
        p::bytes(1, &base_request(&state.device, state.uin, 0)?),
        p::bytes(2, doc_id.as_bytes()),
        p::uint(3, u64::from(scene)),
    ])
}

fn push_unique_topstory_item(items: &mut Vec<TopStoryItem>, item: TopStoryItem) {
    if item.title.trim().is_empty() || items.len() >= 60 {
        return;
    }
    if !items.iter().any(|existing| {
        (!item.doc_id.is_empty() && existing.doc_id == item.doc_id)
            || (!item.url.is_empty() && existing.url == item.url && existing.title == item.title)
    }) {
        items.push(item);
    }
}

fn extract_topstory_json(
    val: &JsonValue,
    default_type: &str,
    items: &mut Vec<TopStoryItem>,
    depth: u8,
) {
    if depth > 8 || items.len() >= 60 {
        return;
    }
    match val {
        JsonValue::String(s) => {
            let t = s.trim();
            if (t.starts_with('{') || t.starts_with('[')) && t.len() > 2 {
                if let Ok(inner) = serde_json::from_str::<JsonValue>(t) {
                    extract_topstory_json(&inner, default_type, items, depth + 1);
                }
            }
        }
        JsonValue::Array(arr) => {
            for e in arr.iter().take(60) {
                extract_topstory_json(e, default_type, items, depth + 1);
            }
        }
        JsonValue::Object(obj) => {
            let title =
                clean_search_html(json_str_any(obj, &["title", "docTitle", "name"]).unwrap_or(""));
            let url = json_str_any(obj, &["docUrl", "url", "jumpUrl", "shareUrl"])
                .unwrap_or("")
                .to_owned();
            let doc_id = json_str_any(obj, &["docId", "id", "itemId"])
                .unwrap_or("")
                .to_owned();
            if !title.is_empty() && (!url.is_empty() || !doc_id.is_empty()) {
                let thumb = non_empty_http_url(
                    json_str_any(obj, &["thumbUrl", "coverUrl", "imgUrl"]).map(str::to_owned),
                );
                push_unique_topstory_item(
                    items,
                    TopStoryItem {
                        doc_id: if doc_id.is_empty() {
                            url.clone()
                        } else {
                            doc_id
                        },
                        title,
                        summary: clean_search_html(
                            json_str_any(obj, &["digest", "summary", "desc"]).unwrap_or(""),
                        ),
                        url,
                        source: clean_search_html(
                            json_str_any(obj, &["source", "nickName", "nickname", "author"])
                                .unwrap_or("微信看一看"),
                        ),
                        source_avatar: non_empty_http_url(
                            json_str_any(obj, &["sourceIcon", "headImgUrl", "avatarUrl"])
                                .map(str::to_owned),
                        ),
                        thumb_urls: thumb.into_iter().collect(),
                        wow_count: json_u32_any(obj, &["wowCount", "colikeCount", "likeCount"])
                            .unwrap_or(0),
                        comment_count: json_u32_any(obj, &["commentCount", "replyCount"])
                            .unwrap_or(0),
                        is_wow: obj
                            .get("isColike")
                            .or_else(|| obj.get("isWow"))
                            .and_then(JsonValue::as_bool)
                            .unwrap_or(false),
                        tag_label: json_str_any(obj, &["tag", "reason"]).map(clean_search_html),
                        item_type: default_type.to_owned(),
                        object_buffer: json_str_any(obj, &["objectBuffer", "byPass"])
                            .map(str::to_owned),
                        comments: Vec::new(),
                    },
                );
            }
            for child in obj.values() {
                if matches!(
                    child,
                    JsonValue::Object(_) | JsonValue::Array(_) | JsonValue::String(_)
                ) {
                    extract_topstory_json(child, default_type, items, depth + 1);
                }
            }
        }
        _ => {}
    }
}

/// Decode a `mmwebrecommend` (1943) response payload.
pub fn decode_web_recommend_response(raw: &[u8]) -> Result<TopStoryReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "topstory_too_large");
    let fields = p::decode(raw)?;
    ServiceRejected::check(Service::TopStory, p::base_code(&fields)?)?;
    let next_offset = opt_u32(&fields, 3)?.unwrap_or(0);
    let mut items = Vec::new();
    if let Some(js) = opt_str(&fields, 4)? {
        if let Ok(val) = serde_json::from_str::<JsonValue>(js.trim()) {
            extract_topstory_json(&val, "article", &mut items, 0);
        }
    }
    let has_more = next_offset > 0 && !items.is_empty();
    Ok(TopStoryReply {
        items,
        next_offset,
        has_more,
        ..Default::default()
    })
}

/// Decode a `searchrecommendflow` (8325) response payload.
pub fn decode_search_recommend_flow_response(raw: &[u8]) -> Result<TopStoryReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "topstory_flow_too_large");
    let fields = p::decode(raw)?;
    ServiceRejected::check(Service::TopStory, p::base_code(&fields)?)?;
    let mut items = Vec::new();
    for ib in repeated_bytes(&fields, 2) {
        let Ok(it) = p::decode(ib) else { continue };
        let item_id = opt_str(&it, 6).ok().flatten().unwrap_or_default();
        let top_text = opt_str(&it, 5)
            .ok()
            .flatten()
            .filter(|s| !s.trim().is_empty());
        let tail_text = opt_str(&it, 4)
            .ok()
            .flatten()
            .filter(|s| !s.trim().is_empty());
        let ext_info = opt_str(&it, 7).ok().flatten();
        if let Ok(Some(lb)) = opt_bytes(&it, 2) {
            if let Ok(lf) = p::decode(lb) {
                if let Ok(Some(ab)) = opt_bytes(&lf, 3) {
                    if let Ok(af) = p::decode(ab) {
                        let url = opt_str(&af, 1).ok().flatten().unwrap_or_default();
                        let title =
                            clean_search_html(&opt_str(&af, 2).ok().flatten().unwrap_or_default());
                        let nick =
                            clean_search_html(&opt_str(&af, 3).ok().flatten().unwrap_or_default());
                        if !title.is_empty() {
                            push_unique_topstory_item(
                                &mut items,
                                TopStoryItem {
                                    doc_id: if item_id.is_empty() {
                                        url.clone()
                                    } else {
                                        item_id.clone()
                                    },
                                    title,
                                    summary: tail_text.clone().unwrap_or_default(),
                                    url,
                                    source: if nick.is_empty() {
                                        "微信看一看".into()
                                    } else {
                                        nick
                                    },
                                    tag_label: top_text.clone(),
                                    item_type: "article".into(),
                                    object_buffer: ext_info.clone(),
                                    ..Default::default()
                                },
                            );
                        }
                    }
                }
            }
        }
        if let Ok(Some(fb)) = opt_bytes(&it, 1) {
            if let Ok(ff) = p::decode(fb) {
                let ext = opt_str(&ff, 2).ok().flatten().unwrap_or_default();
                if let Ok(val) = serde_json::from_str::<JsonValue>(ext.trim()) {
                    extract_topstory_json(&val, "video", &mut items, 0);
                }
            }
        }
    }
    let last_buffer_base64 = opt_bytes(&fields, 3)?
        .filter(|b| !b.is_empty())
        .map(|b| STANDARD.encode(b));
    let has_more = opt_u32(&fields, 4)?.unwrap_or(0) != 0 && last_buffer_base64.is_some();
    Ok(TopStoryReply {
        items,
        last_buffer_base64,
        has_more,
        ..Default::default()
    })
}

/// Decode a `findertopstoryflow` (7017) response payload.
pub fn decode_finder_topstory_flow_response(raw: &[u8]) -> Result<TopStoryReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "finder_topstory_too_large");
    let fields = p::decode(raw)?;
    ServiceRejected::check(Service::TopStory, p::base_code(&fields)?)?;
    let mut items = Vec::new();
    for ob in repeated_bytes(&fields, 2) {
        let Ok(of) = p::decode(ob) else { continue };
        let object_id = opt_u64(&of, 1)
            .ok()
            .flatten()
            .filter(|&v| v != 0)
            .map(|v| v.to_string())
            .unwrap_or_default();
        if object_id.is_empty() {
            continue;
        }
        let nickname = opt_str(&of, 3).ok().flatten().unwrap_or_default();
        let mut description = String::new();
        let mut cover_url = None;
        let mut media_url = None;
        if let Ok(Some(db)) = opt_bytes(&of, 4) {
            if let Ok(df) = p::decode(db) {
                description = opt_str(&df, 1).ok().flatten().unwrap_or_default();
                if let Ok(Some(mb)) = opt_bytes(&df, 2) {
                    if let Ok(mf) = p::decode(mb) {
                        media_url = non_empty_http_url(opt_str(&mf, 1).ok().flatten());
                        cover_url = non_empty_http_url(opt_str(&mf, 2).ok().flatten());
                    }
                }
            }
        }
        push_unique_topstory_item(
            &mut items,
            TopStoryItem {
                doc_id: object_id,
                title: if !description.is_empty() {
                    description
                } else {
                    nickname.clone()
                },
                url: media_url.or_else(|| cover_url.clone()).unwrap_or_default(),
                source: if nickname.is_empty() {
                    "视频号".into()
                } else {
                    nickname
                },
                thumb_urls: cover_url.into_iter().collect(),
                wow_count: opt_u32(&of, 14).ok().flatten().unwrap_or(0),
                comment_count: opt_u32(&of, 15).ok().flatten().unwrap_or(0),
                item_type: "video".into(),
                ..Default::default()
            },
        );
    }
    let last_buffer_base64 = opt_bytes(&fields, 3)?
        .filter(|b| !b.is_empty())
        .map(|b| STANDARD.encode(b));
    let has_more = opt_u32(&fields, 4)?.unwrap_or(0) != 0 && last_buffer_base64.is_some();
    Ok(TopStoryReply {
        items,
        last_buffer_base64,
        has_more,
        ..Default::default()
    })
}

/// Decode a `getcolikeblocklist` (2748) response payload.
pub fn decode_get_colike_block_list_response(raw: &[u8]) -> Result<TopStoryReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "colike_block_too_large");
    let fields = p::decode(raw)?;
    ServiceRejected::check(Service::TopStory, p::base_code(&fields)?)?;
    let mut block_usernames = Vec::new();
    for ib in repeated_bytes(&fields, 2) {
        if let Ok(it) = p::decode(ib) {
            if let Some(u) = opt_str(&it, 1)?
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
            {
                if !block_usernames.contains(&u) {
                    block_usernames.push(u);
                }
            }
        }
    }
    let has_more = opt_u32(&fields, 3)?.unwrap_or(0) != 0;
    let block_version = opt_u64(&fields, 6)?.unwrap_or(0);
    let next_offset = opt_u32(&fields, 7)?.unwrap_or(block_usernames.len() as u32);
    Ok(TopStoryReply {
        block_usernames,
        block_version,
        next_offset,
        has_more,
        ..Default::default()
    })
}

/// Validate BaseResponse for simple TopStory mutation RPCs (`colikepost`, `topstorypluginsetcomment`, `colikeblock`, `usercloserecommend`).
pub fn decode_topstory_ok_response(raw: &[u8]) -> Result<()> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "topstory_too_large");
    let fields = p::decode(raw)?;
    ServiceRejected::check(Service::TopStory, p::base_code(&fields)?)?;
    Ok(())
}

/// Decode a `topstorypluginpostcomment` (2906) response, returning the created comment ID when present.
pub fn decode_topstory_post_comment_response(raw: &[u8]) -> Result<Option<String>> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "topstory_too_large");
    let fields = p::decode(raw)?;
    ServiceRejected::check(Service::TopStory, p::base_code(&fields)?)?;
    Ok(opt_str(&fields, 2)?.filter(|s| !s.is_empty()))
}
