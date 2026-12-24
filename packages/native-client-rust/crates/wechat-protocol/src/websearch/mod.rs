//! Global WebSearch (`mmsearch-bin` / `mmwebsearch`) and TopStory (看一看) protobuf codecs.
//!
//! Covers 18 CGIs:
//! - Ordinary `/cgi-bin/micromsg-bin/` routes: `mmwebsearch` (719), `findertopstoryflow` (7017).
//! - Exact allowlisted `/cgi-bin/mmsearch-bin/` routes: `searchguide` (1048),
//!   `pardussearch` (1076), `mmwebrecommend` (1943), `websearchconfig` (1948),
//!   `colikepost` (2534), `getcolikeblocklist` (2748), `topstorypluginsetcomment` (2802),
//!   `colikeblock` (2859), `topstorypluginpostcomment` (2906), `searchwebquery` (2975),
//!   `usercloserecommend` (4393), `searchrecommendflow` (8325), `mmwebfindersearch` (11451),
//!   `getttsinfo` (24997), `searchbaike/baike_tts_info` (27451),
//!   `searchbaike/baike_tts_play` (29764).

mod search;
mod topstory;

#[cfg(test)]
mod tests;

pub use search::*;
pub use topstory::*;

use crate::protobuf as p;
use anyhow::Result;

/// WeChat 8.0.81 H5/client search bundle version reported in WebSearch and TopStory requests.
pub const WEB_SEARCH_CLI_VERSION: u32 = 80_214_302;

pub(crate) fn opt_bytes(fields: &[p::Field], tag: u32) -> Result<Option<&[u8]>> {
    p::optional_data(fields, tag)
}

pub(crate) fn opt_str(fields: &[p::Field], tag: u32) -> Result<Option<String>> {
    Ok(p::optional_data(fields, tag)?.map(|b| String::from_utf8_lossy(b).into_owned()))
}

pub(crate) fn opt_u32(fields: &[p::Field], tag: u32) -> Result<Option<u32>> {
    Ok(opt_u64(fields, tag)?.and_then(|v| u32::try_from(v).ok()))
}

pub(crate) fn opt_u64(fields: &[p::Field], tag: u32) -> Result<Option<u64>> {
    match p::optional(fields, tag)? {
        Some(p::Value::Varint(v)) => Ok(Some(*v)),
        None => Ok(None),
        _ => anyhow::bail!("Invalid varint field {tag}"),
    }
}

pub(crate) fn repeated_bytes(fields: &[p::Field], tag: u32) -> Vec<&[u8]> {
    fields
        .iter()
        .filter(|f| f.number == tag)
        .filter_map(|f| match &f.value {
            p::Value::Bytes(b) => Some(b.as_slice()),
            _ => None,
        })
        .collect()
}

pub(crate) fn encode_comm_kv_str(key: &str, val: &str) -> Result<Vec<u8>> {
    p::message(&[p::bytes(1, key.as_bytes()), p::bytes(3, val.as_bytes())])
}

pub(crate) fn encode_comm_kv_uint(key: &str, val: u64) -> Result<Vec<u8>> {
    p::message(&[p::bytes(1, key.as_bytes()), p::uint(2, val)])
}

pub(crate) fn encode_search_child_mode() -> Result<Vec<u8>> {
    p::message(&[p::uint(1, 0), p::uint(2, 0), p::uint(3, 0), p::uint(4, 0)])
}

/// Strip simple HTML tags and common entities from search titles, snippets, and comments.
pub(crate) fn clean_search_html(input: &str) -> String {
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
    out.replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .trim()
        .to_owned()
}

pub(crate) fn non_empty_http_url(raw: Option<String>) -> Option<String> {
    raw.map(|s| s.trim().to_owned())
        .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
}

pub(crate) fn json_str_any<'a>(
    obj: &'a serde_json::Map<String, serde_json::Value>,
    keys: &[&str],
) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| obj.get(*k).and_then(|v| v.as_str()).map(str::trim))
        .filter(|s| !s.is_empty())
}

pub(crate) fn json_u32_any(
    obj: &serde_json::Map<String, serde_json::Value>,
    keys: &[&str],
) -> Option<u32> {
    json_u64_any(obj, keys).and_then(|n| u32::try_from(n).ok())
}

pub(crate) fn json_i64_any(
    obj: &serde_json::Map<String, serde_json::Value>,
    keys: &[&str],
) -> Option<i64> {
    keys.iter().find_map(|k| {
        obj.get(*k).and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_u64().and_then(|n| i64::try_from(n).ok()))
                .or_else(|| {
                    v.as_str()
                        .and_then(|s| s.trim().replace(',', "").parse::<i64>().ok())
                })
        })
    })
}

pub(crate) fn json_u64_any(
    obj: &serde_json::Map<String, serde_json::Value>,
    keys: &[&str],
) -> Option<u64> {
    keys.iter().find_map(|k| {
        obj.get(*k).and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_i64().and_then(|n| u64::try_from(n).ok()))
                .or_else(|| {
                    v.as_f64()
                        .filter(|f| f.is_finite() && *f >= 0.0)
                        .map(|f| f.round() as u64)
                })
                .or_else(|| {
                    v.as_str()
                        .and_then(|s| s.trim().replace(',', "").parse::<u64>().ok())
                })
        })
    })
}
