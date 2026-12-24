//! Global WebSearch, Pardus, guide, config, web query, Finder web search, and TTS codecs.

use super::{
    clean_search_html, encode_comm_kv_str, encode_comm_kv_uint, encode_search_child_mode,
    json_str_any, json_u32_any, json_u64_any, non_empty_http_url, opt_bytes, opt_str, opt_u32,
    repeated_bytes, WEB_SEARCH_CLI_VERSION,
};
use crate::errors::{Service, ServiceRejected};
use crate::protobuf as p;
use crate::wire::base_request;
use crate::AccountState;
use crate::MAX_MESSAGE_BYTES;
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

/// CGI ID for `mmwebsearch`.
pub const MM_WEB_SEARCH_CGI: u16 = 719;
/// Short-link route for `mmwebsearch`.
pub const MM_WEB_SEARCH_PATH: &str = "/cgi-bin/micromsg-bin/mmwebsearch";
/// CGI ID for `searchguide`.
pub const SEARCH_GUIDE_CGI: u16 = 1048;
/// Short-link route for `searchguide`.
pub const SEARCH_GUIDE_PATH: &str = "/cgi-bin/mmsearch-bin/searchguide";
/// CGI ID for `pardussearch`.
pub const PARDUS_SEARCH_CGI: u16 = 1076;
/// Short-link route for `pardussearch`.
pub const PARDUS_SEARCH_PATH: &str = "/cgi-bin/mmsearch-bin/pardussearch";
/// CGI ID for `websearchconfig`.
pub const WEB_SEARCH_CONFIG_CGI: u16 = 1948;
/// Short-link route for `websearchconfig`.
pub const WEB_SEARCH_CONFIG_PATH: &str = "/cgi-bin/mmsearch-bin/websearchconfig";
/// CGI ID for `searchwebquery`.
pub const SEARCH_WEB_QUERY_CGI: u16 = 2975;
/// Short-link route for `searchwebquery`.
pub const SEARCH_WEB_QUERY_PATH: &str = "/cgi-bin/mmsearch-bin/searchwebquery";
/// CGI ID for `mmwebfindersearch`.
pub const WEB_FINDER_SEARCH_CGI: u16 = 11451;
/// Short-link route for `mmwebfindersearch`.
pub const WEB_FINDER_SEARCH_PATH: &str = "/cgi-bin/mmsearch-bin/mmwebfindersearch";
/// CGI ID for `getttsinfo`.
pub const SEARCH_GET_TTS_INFO_CGI: u16 = 24997;
/// Short-link route for `getttsinfo`.
pub const SEARCH_GET_TTS_INFO_PATH: &str = "/cgi-bin/mmsearch-bin/getttsinfo";
/// CGI ID for `searchbaike/baike_tts_info`.
pub const SEARCH_BAIKE_TTS_INFO_CGI: u16 = 27451;
/// Short-link route for `searchbaike/baike_tts_info`.
pub const SEARCH_BAIKE_TTS_INFO_PATH: &str = "/cgi-bin/mmsearch-bin/searchbaike/baike_tts_info";
/// CGI ID for `searchbaike/baike_tts_play`.
pub const SEARCH_BAIKE_TTS_PLAY_CGI: u16 = 29764;
/// Short-link route for `searchbaike/baike_tts_play`.
pub const SEARCH_BAIKE_TTS_PLAY_PATH: &str = "/cgi-bin/mmsearch-bin/searchbaike/baike_tts_play";

/// One parsed item returned by global WebSearch, Pardus, or Finder web search.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GlobalSearchResultItem {
    /// Primary title text with HTML tags stripped.
    pub title: String,
    /// Snippet, digest, or summary text.
    pub summary: String,
    /// Destination article or page URL, if any.
    pub url: String,
    /// Display source label (account name, author, or category fallback).
    pub source: String,
    /// Requested vertical category name.
    pub category: String,
    /// Official / service account username (`gh_*`), when present.
    pub biz_username: Option<String>,
    /// Optional thumbnail or icon HTTP(S) URL.
    #[serde(default)]
    pub icon_url: Option<String>,
    /// Inferred item kind (`biz`, `serviceAccount`, `weapp`, `article`, `channel`, etc.).
    #[serde(default)]
    pub item_type: Option<String>,
    /// Mini Program username (`*@app`), when present.
    #[serde(default)]
    pub weapp_username: Option<String>,
    /// Mini Program target path, when present.
    #[serde(default)]
    pub weapp_path: Option<String>,
    /// Mini Program AppID (`wx*`), when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weapp_app_id: Option<String>,
    /// Display publish date or timestamp string.
    #[serde(default)]
    pub publish_time: Option<String>,
    /// Finder object ID for video search items.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finder_object_id: Option<String>,
    /// Finder nonce ID paired with `finder_object_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finder_nonce_id: Option<String>,
    /// Finder creator username.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finder_username: Option<String>,
    /// Whether the result represents a WeChat service account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_service_account: Option<bool>,
    /// Latest WeChat Index value for index queries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index_value: Option<u64>,
    /// Daily change rate string for WeChat Index queries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index_day_rate: Option<String>,
    /// Historical series values for WeChat Index charts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub index_series: Vec<u64>,
}

/// Decoded response from WebSearch, Pardus, search guide, config, or web query RPCs.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WebSearchReply {
    /// Parsed result items in server order.
    pub items: Vec<GlobalSearchResultItem>,
    /// Autocomplete or guide suggestion words.
    pub suggestions: Vec<String>,
    /// Related follow-up queries.
    #[serde(default)]
    pub related_queries: Vec<String>,
    /// Next pagination offset returned by the server.
    #[serde(default)]
    pub next_offset: u32,
    /// Whether more pages appear available.
    #[serde(default)]
    pub has_more: bool,
    /// Raw JSON config or query payload returned by `websearchconfig` / `searchguide`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_json: Option<String>,
}

/// Decoded Baike / WebSearch TTS synthesis metadata.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SearchTtsInfo {
    /// Synthesized audio playback URL, if returned.
    pub play_url: Option<String>,
    /// Spoken text / abstract returned alongside the audio URL.
    pub tts_text: Option<String>,
}

/// Map vertical category names to WeChat 8.0.81 `businessType` constants.
pub fn search_business_type_for_category(category: &str) -> u64 {
    match category.trim() {
        "officialAccounts" | "biz" => 1,
        "articles" | "article" => 2,
        "moments" | "timeline" => 8,
        "serviceAccounts" | "serviceAccount" => 52,
        "weapp" | "miniProgram" => 64,
        "sticker" | "emoji" => 384,
        "music" | "audio" | "ting" => 512,
        "novel" | "book" => 1024,
        "wxindex" | "index" | "wechatindex" => 8192,
        "wiki" | "baike" => 262_144,
        "channels" | "finder" | "video" => 4_194_304,
        "service" | "services" => 20_971_520,
        _ => 0,
    }
}

/// Encode a `WebSearchRequest` body for `mmwebsearch` (719) or `mmwebfindersearch` (11451).
pub fn encode_web_search_request(
    keyword: &str,
    business_type: u64,
    scene: u32,
    offset: u32,
    search_id: &str,
    session_id: &str,
    extra_kv: &[(&str, &str)],
) -> Result<Vec<u8>> {
    let is_home = u64::from(keyword.is_empty() && offset == 0);
    let mut parts = vec![
        p::uint(1, is_home),
        p::bytes(2, keyword.as_bytes()),
        p::uint(3, u64::from(offset)),
        p::uint(4, business_type),
        p::uint(5, u64::from(WEB_SEARCH_CLI_VERSION)),
        p::uint(8, u64::from(scene)),
    ];
    if !search_id.is_empty() {
        parts.push(p::bytes(9, search_id.as_bytes()));
    }
    parts.push(p::uint(10, 1));
    parts.push(p::uint(15, 2));
    parts.push(p::bytes(17, &encode_comm_kv_str("netType", "wifi")?));
    parts.push(p::bytes(17, &encode_comm_kv_str("fontSize", "1.000")?));
    parts.push(p::bytes(17, &encode_comm_kv_uint("screenHeight", 844)?));
    for (k, v) in extra_kv {
        parts.push(p::bytes(17, &encode_comm_kv_str(k, v)?));
    }
    parts.push(p::bytes(19, b"zh_CN"));
    if !session_id.is_empty() {
        parts.push(p::bytes(21, session_id.as_bytes()));
    }
    if business_type == 8 {
        parts.push(p::bytes(23, &p::message(&[p::uint(1, 0)])?));
    }
    parts.push(p::uint(26, 0));
    parts.push(p::bytes(27, &encode_search_child_mode()?));
    p::message(&parts)
}

/// Encode a `SearchGuideRequest` body for `searchguide` (1048).
pub fn encode_search_guide_request(
    business_type: u64,
    scene: u32,
    req_type: u32,
    session_id: &str,
    request_id: &str,
) -> Result<Vec<u8>> {
    p::message(&[
        p::uint(1, u64::from(scene)),
        p::uint(2, u64::from(WEB_SEARCH_CLI_VERSION)),
        p::uint(4, business_type),
        p::bytes(5, b"zh_CN"),
        p::bytes(7, session_id.as_bytes()),
        p::bytes(9, &encode_search_child_mode()?),
        p::bytes(10, &encode_comm_kv_str("netType", "wifi")?),
        p::bytes(11, request_id.as_bytes()),
        p::uint(12, u64::from(req_type)),
    ])
}

/// Encode a `WebSearchConfigRequest` body for `websearchconfig` (1948).
pub fn encode_web_search_config_request(scene: u32, business_type: u64) -> Result<Vec<u8>> {
    p::message(&[
        p::uint(1, u64::from(WEB_SEARCH_CLI_VERSION)),
        p::bytes(2, b"zh_CN"),
        p::bytes(3, b"wifi"),
        p::bytes(5, &encode_search_child_mode()?),
        p::bytes(6, b"discoverSearchEntry"),
        p::bytes(6, b"hotword"),
        p::bytes(6, b"websearch"),
        p::uint(7, u64::from(scene)),
        p::uint(8, business_type),
    ])
}

/// Encode a `SearchWebQueryRequest` body for `searchwebquery` (2975).
pub fn encode_search_web_query_request(comm_req_json: &str, request_id: &str) -> Result<Vec<u8>> {
    p::message(&[
        p::bytes(1, comm_req_json.as_bytes()),
        p::bytes(2, request_id.as_bytes()),
        p::bytes(3, &encode_comm_kv_str("netType", "wifi")?),
        p::bytes(3, &encode_comm_kv_str("fontSize", "1.000")?),
    ])
}

/// Encode a `PardusSearchRequest` body for `pardussearch` (1076).
pub fn encode_pardus_search_request(
    query: &str,
    business_type: u64,
    scene: u32,
    session_id: &str,
    request_id: &str,
) -> Result<Vec<u8>> {
    p::message(&[
        p::bytes(1, query.as_bytes()),
        p::bytes(3, session_id.as_bytes()),
        p::bytes(4, request_id.as_bytes()),
        p::uint(6, 1),
        p::uint(7, u64::from(WEB_SEARCH_CLI_VERSION)),
        p::uint(8, 0),
        p::uint(9, u64::from(scene)),
        p::uint(10, business_type),
        p::bytes(11, &encode_search_child_mode()?),
        p::uint(12, u64::from(WEB_SEARCH_CLI_VERSION)),
        p::uint(13, 1),
        p::bytes(15, &encode_comm_kv_str("fontSize", "1.000")?),
        p::bytes(15, &encode_comm_kv_uint("screenHeight", 844)?),
        p::bytes(15, &encode_comm_kv_str("netType", "wifi")?),
    ])
}

/// Encode a Baike or WebSearch TTS request (`getttsinfo` 24997, `baike_tts_info` 27451, `baike_tts_play` 29764).
pub fn encode_search_tts_request(
    state: &AccountState,
    query: &str,
    web_url: &str,
) -> Result<Vec<u8>> {
    let req_json = serde_json::json!({
        "query": query,
        "title": query,
        "url": web_url,
        "scene": 20,
    })
    .to_string();
    p::message(&[
        p::bytes(1, &base_request(&state.device, state.uin, 0)?),
        p::bytes(2, query.as_bytes()),
        p::bytes(3, req_json.as_bytes()),
    ])
}

fn push_unique_str(list: &mut Vec<String>, val: String, limit: usize) {
    let cleaned = clean_search_html(&val);
    if !cleaned.is_empty() && list.len() < limit && !list.iter().any(|s| s == &cleaned) {
        list.push(cleaned);
    }
}

fn push_unique_item(items: &mut Vec<GlobalSearchResultItem>, item: GlobalSearchResultItem) {
    if item.title.is_empty() || items.len() >= 60 {
        return;
    }
    let has_payload = !item.url.is_empty()
        || item.biz_username.is_some()
        || item.weapp_username.is_some()
        || item.weapp_app_id.is_some()
        || item.finder_object_id.is_some()
        || item.index_value.is_some()
        || !item.summary.trim().is_empty();
    if !has_payload {
        return;
    }
    if !items.iter().any(|it| {
        it.url == item.url
            && it.title == item.title
            && it.biz_username == item.biz_username
            && it.weapp_username == item.weapp_username
            && it.finder_object_id == item.finder_object_id
    }) {
        items.push(item);
    }
}

fn decode_comm_content(raw: &[u8]) -> (String, String, String, Option<String>, String) {
    let Ok(f) = p::decode(raw) else {
        return (
            String::new(),
            String::new(),
            String::new(),
            None,
            String::new(),
        );
    };
    let doc_id = opt_str(&f, 1).ok().flatten().unwrap_or_default();
    let title = clean_search_html(&opt_str(&f, 2).ok().flatten().unwrap_or_default());
    let desc = clean_search_html(&opt_str(&f, 3).ok().flatten().unwrap_or_default());
    let icon_url = non_empty_http_url(opt_str(&f, 4).ok().flatten());
    let source = clean_search_html(&opt_str(&f, 5).ok().flatten().unwrap_or_default());
    (doc_id, title, desc, icon_url, source)
}

fn extract_search_json(
    val: &JsonValue,
    category: &str,
    items: &mut Vec<GlobalSearchResultItem>,
    suggestions: &mut Vec<String>,
    related: &mut Vec<String>,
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
                    extract_search_json(&inner, category, items, suggestions, related, depth + 1);
                }
            }
        }
        JsonValue::Array(arr) => {
            for elem in arr.iter().take(60) {
                extract_search_json(elem, category, items, suggestions, related, depth + 1);
            }
        }
        JsonValue::Object(obj) => {
            for key in ["sugWords", "suggestions", "hotwords"] {
                if let Some(arr) = obj.get(key).and_then(JsonValue::as_array) {
                    for e in arr.iter().take(20) {
                        if let Some(w) = e
                            .as_str()
                            .or_else(|| e.get("word").and_then(JsonValue::as_str))
                        {
                            push_unique_str(suggestions, w.to_owned(), 20);
                        }
                    }
                }
            }
            for key in ["relatedQueries", "relWords"] {
                if let Some(arr) = obj.get(key).and_then(JsonValue::as_array) {
                    for e in arr.iter().take(16) {
                        if let Some(w) = e.as_str() {
                            push_unique_str(related, w.to_owned(), 16);
                        }
                    }
                }
            }
            let title = clean_search_html(
                json_str_any(obj, &["title", "docTitle", "nickName", "nickname", "name"])
                    .unwrap_or(""),
            );
            let url = json_str_any(obj, &["docUrl", "url", "jumpUrl", "shareUrl", "h5Url"])
                .unwrap_or("")
                .to_owned();
            let biz_username = json_str_any(obj, &["userName", "bizUserName", "username"])
                .filter(|u| u.starts_with("gh_"))
                .map(str::to_owned);
            let weapp_username = json_str_any(obj, &["weappUserName", "userName", "username"])
                .filter(|u| u.ends_with("@app"))
                .map(str::to_owned);
            let weapp_app_id = json_str_any(obj, &["appId", "weappAppId"])
                .filter(|s| s.starts_with("wx"))
                .map(str::to_owned);
            let finder_object_id =
                json_str_any(obj, &["finderObjectId", "objectId"]).map(str::to_owned);
            let index_value = json_u64_any(obj, &["indexValue", "latestIndex", "wxIndex"]);
            let summary = clean_search_html(
                json_str_any(obj, &["digest", "summary", "desc", "description"]).unwrap_or(""),
            );
            if !title.is_empty()
                && (!url.is_empty()
                    || biz_username.is_some()
                    || weapp_username.is_some()
                    || weapp_app_id.is_some()
                    || finder_object_id.is_some()
                    || index_value.is_some())
            {
                let item_type = if weapp_username.is_some() || weapp_app_id.is_some() {
                    "weapp"
                } else if finder_object_id.is_some() {
                    "channel"
                } else if biz_username.is_some() && url.is_empty() {
                    if matches!(category, "serviceAccounts" | "serviceAccount") {
                        "serviceAccount"
                    } else {
                        "biz"
                    }
                } else if index_value.is_some() {
                    "wxindex"
                } else {
                    "article"
                };
                push_unique_item(
                    items,
                    GlobalSearchResultItem {
                        title,
                        summary,
                        url,
                        source: clean_search_html(
                            json_str_any(obj, &["source", "author", "nickName"])
                                .unwrap_or("微信搜索"),
                        ),
                        category: category.to_owned(),
                        biz_username,
                        icon_url: non_empty_http_url(
                            json_str_any(obj, &["iconUrl", "headImgUrl", "thumbUrl"])
                                .map(str::to_owned),
                        ),
                        item_type: Some(item_type.to_owned()),
                        weapp_username,
                        weapp_path: json_str_any(obj, &["weappPath", "path"]).map(str::to_owned),
                        weapp_app_id,
                        publish_time: json_str_any(obj, &["date", "pubTime", "publishTime"])
                            .map(str::to_owned),
                        finder_object_id,
                        finder_nonce_id: json_str_any(obj, &["nonceId", "objectNonceId"])
                            .map(str::to_owned),
                        finder_username: json_str_any(obj, &["finderUsername"]).map(str::to_owned),
                        is_service_account: matches!(
                            category,
                            "serviceAccounts" | "serviceAccount"
                        )
                        .then_some(true),
                        index_value,
                        index_day_rate: json_str_any(obj, &["dayRate", "indexDayRate"])
                            .map(str::to_owned),
                        index_series: obj
                            .get("series")
                            .and_then(JsonValue::as_array)
                            .map(|a| {
                                a.iter()
                                    .filter_map(JsonValue::as_u64)
                                    .take(30)
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default(),
                    },
                );
            }
            for child in obj.values() {
                if matches!(
                    child,
                    JsonValue::Object(_) | JsonValue::Array(_) | JsonValue::String(_)
                ) {
                    extract_search_json(child, category, items, suggestions, related, depth + 1);
                }
            }
        }
        _ => {}
    }
}

fn decode_pardus_bucket(br_raw: &[u8], category: &str, items: &mut Vec<GlobalSearchResultItem>) {
    let Ok(brf) = p::decode(br_raw) else { return };
    for b_raw in repeated_bytes(&brf, 2) {
        if let Ok(bf) = p::decode(b_raw) {
            if let Some(cc) = opt_bytes(&bf, 1).ok().flatten() {
                let (doc_id, title, summary, icon_url, source) = decode_comm_content(cc);
                let is_svc = matches!(category, "serviceAccounts" | "serviceAccount");
                push_unique_item(
                    items,
                    GlobalSearchResultItem {
                        title,
                        summary,
                        source: if source.is_empty() {
                            "公众号".into()
                        } else {
                            source
                        },
                        category: category.to_owned(),
                        biz_username: doc_id.starts_with("gh_").then_some(doc_id),
                        icon_url,
                        item_type: Some(if is_svc { "serviceAccount" } else { "biz" }.into()),
                        is_service_account: is_svc.then_some(true),
                        ..Default::default()
                    },
                );
            }
        }
    }
    for w_raw in repeated_bytes(&brf, 3) {
        if let Ok(wf) = p::decode(w_raw) {
            if let Some(cc) = opt_bytes(&wf, 1).ok().flatten() {
                let (_, title, summary, icon_url, source) = decode_comm_content(cc);
                push_unique_item(
                    items,
                    GlobalSearchResultItem {
                        title,
                        summary,
                        source: if source.is_empty() {
                            "小程序".into()
                        } else {
                            source
                        },
                        category: category.to_owned(),
                        icon_url,
                        item_type: Some("weapp".into()),
                        weapp_username: opt_str(&wf, 2).ok().flatten().filter(|s| !s.is_empty()),
                        weapp_app_id: opt_str(&wf, 3).ok().flatten().filter(|s| !s.is_empty()),
                        ..Default::default()
                    },
                );
            }
        }
    }
    for d_raw in repeated_bytes(&brf, 4) {
        if let Ok(df) = p::decode(d_raw) {
            if let Some(cc) = opt_bytes(&df, 1).ok().flatten() {
                let (_, title, summary, icon_url, source) = decode_comm_content(cc);
                let uname = opt_str(&df, 5).ok().flatten().filter(|s| !s.is_empty());
                push_unique_item(
                    items,
                    GlobalSearchResultItem {
                        title,
                        summary,
                        url: opt_str(&df, 2).ok().flatten().unwrap_or_default(),
                        source: if source.is_empty() {
                            "微信文章".into()
                        } else {
                            source
                        },
                        category: category.to_owned(),
                        biz_username: uname.as_ref().filter(|u| u.starts_with("gh_")).cloned(),
                        weapp_username: uname.as_ref().filter(|u| u.ends_with("@app")).cloned(),
                        weapp_path: opt_str(&df, 6).ok().flatten().filter(|s| !s.is_empty()),
                        publish_time: opt_str(&df, 3).ok().flatten().filter(|s| !s.is_empty()),
                        icon_url,
                        item_type: Some("article".into()),
                        ..Default::default()
                    },
                );
            }
        }
    }
}

/// Decode a `pardussearch` (1076) response payload.
pub fn decode_pardus_search_response(raw: &[u8], category: &str) -> Result<WebSearchReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "pardus_response_too_large");
    let fields = p::decode(raw)?;
    ServiceRejected::check(Service::WebSearch, p::base_code(&fields)?)?;
    let mut items = Vec::new();
    let mut suggestions = Vec::new();
    let mut related_queries = Vec::new();
    if let Some(sug_raw) = opt_bytes(&fields, 3)? {
        if let Ok(sf) = p::decode(sug_raw) {
            for item_raw in repeated_bytes(&sf, 1) {
                if let Ok(itf) = p::decode(item_raw) {
                    if let Some(word) = opt_str(&itf, 1).ok().flatten() {
                        push_unique_str(&mut suggestions, word, 20);
                    }
                    if let Some(cache) = opt_str(&itf, 4).ok().flatten() {
                        if let Ok(val) = serde_json::from_str::<JsonValue>(cache.trim()) {
                            extract_search_json(
                                &val,
                                category,
                                &mut items,
                                &mut suggestions,
                                &mut related_queries,
                                0,
                            );
                        }
                    }
                }
            }
        }
    }
    if let Some(rel_raw) = opt_bytes(&fields, 8)? {
        if let Ok(rf) = p::decode(rel_raw) {
            for item_raw in repeated_bytes(&rf, 1) {
                if let Ok(itf) = p::decode(item_raw) {
                    if let Some(word) = opt_str(&itf, 1).ok().flatten() {
                        push_unique_str(&mut related_queries, word, 16);
                    }
                }
            }
        }
    }
    for br_raw in repeated_bytes(&fields, 4) {
        decode_pardus_bucket(br_raw, category, &mut items);
    }
    let raw_json = opt_str(&fields, 9)?;
    if let Some(js) = raw_json.as_deref() {
        if let Ok(val) = serde_json::from_str::<JsonValue>(js.trim()) {
            extract_search_json(
                &val,
                category,
                &mut items,
                &mut suggestions,
                &mut related_queries,
                0,
            );
        }
    }
    Ok(WebSearchReply {
        items,
        suggestions,
        related_queries,
        next_offset: 0,
        has_more: false,
        raw_json,
    })
}

/// Decode a JSON-or-protobuf response from `mmwebsearch` (719), `mmwebfindersearch` (11451),
/// `searchguide` (1048), `websearchconfig` (1948), or `searchwebquery` (2975).
pub fn decode_web_search_response(raw: &[u8], category: &str) -> Result<WebSearchReply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "search_response_too_large");
    let fields = p::decode(raw)?;
    ServiceRejected::check(Service::WebSearch, p::base_code(&fields)?)?;
    let next_offset = opt_u32(&fields, 3)?.unwrap_or(0);
    let mut items = Vec::new();
    let mut suggestions = Vec::new();
    let mut related_queries = Vec::new();
    let mut has_more = false;
    let mut raw_json = None;
    for field in &fields {
        if let p::Value::Bytes(b) = &field.value {
            if let Ok(text) = std::str::from_utf8(b) {
                let trimmed = text.trim();
                if trimmed.starts_with('{') || trimmed.starts_with('[') {
                    if let Ok(val) = serde_json::from_str::<JsonValue>(trimmed) {
                        if let Some(obj) = val.as_object() {
                            if let Some(code) = json_u32_any(obj, &["ret", "retCode", "errCode"])
                                .filter(|&c| c != 0)
                            {
                                return Err(
                                    ServiceRejected::new(Service::WebSearch, code as i32).into()
                                );
                            }
                            if obj
                                .get("continueFlag")
                                .and_then(JsonValue::as_u64)
                                .unwrap_or(0)
                                != 0
                                || obj
                                    .get("hasMore")
                                    .and_then(JsonValue::as_bool)
                                    .unwrap_or(false)
                            {
                                has_more = true;
                            }
                        }
                        if raw_json.is_none() {
                            raw_json = Some(trimmed.to_owned());
                        }
                        extract_search_json(
                            &val,
                            category,
                            &mut items,
                            &mut suggestions,
                            &mut related_queries,
                            0,
                        );
                    }
                }
            }
        }
    }
    Ok(WebSearchReply {
        items,
        suggestions,
        related_queries,
        next_offset,
        has_more,
        raw_json,
    })
}

/// Decode a Baike or WebSearch TTS response (`getttsinfo`, `baike_tts_info`, `baike_tts_play`).
pub fn decode_search_tts_response(raw: &[u8]) -> Result<SearchTtsInfo> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "search_tts_too_large");
    let fields = p::decode(raw)?;
    ServiceRejected::check(Service::WebSearch, p::base_code(&fields)?)?;
    let mut info = SearchTtsInfo::default();
    for field in &fields {
        if let p::Value::Bytes(b) = &field.value {
            if let Ok(text) = std::str::from_utf8(b) {
                let t = text.trim();
                if (t.starts_with("http://") || t.starts_with("https://"))
                    && info.play_url.is_none()
                {
                    info.play_url = Some(t.to_owned());
                } else if t.starts_with('{') {
                    if let Ok(JsonValue::Object(m)) = serde_json::from_str::<JsonValue>(t) {
                        if info.play_url.is_none() {
                            info.play_url =
                                json_str_any(&m, &["playUrl", "audioUrl", "ttsUrl", "url"])
                                    .map(str::to_owned);
                        }
                        if info.tts_text.is_none() {
                            info.tts_text =
                                json_str_any(&m, &["text", "ttsText", "abstract", "summary"])
                                    .map(clean_search_html);
                        }
                    }
                }
            }
        }
    }
    Ok(info)
}
