//! Recommend panel emoji (`mmrecommendpanelemoji` 3793) and keyboard sticker suggestion (`keyboardsug` 4591) codecs.

use crate::protobuf as p;
use crate::{wire, AccountState, Service, ServiceRejected, MAX_MESSAGE_BYTES};
use anyhow::{ensure, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};

/// CGI number for `mmrecommendpanelemoji` (3793).
pub const RECOMMEND_PANEL_EMOJI_CGI: u16 = 3793;
/// Short-link path for `mmrecommendpanelemoji`.
pub const RECOMMEND_PANEL_EMOJI_PATH: &str = "/cgi-bin/micromsg-bin/mmrecommendpanelemoji";
/// CGI number for `keyboardsug` (4591).
pub const KEYBOARD_SUG_CGI: u16 = 4591;
/// Short-link path for `keyboardsug`.
pub const KEYBOARD_SUG_PATH: &str = "/cgi-bin/mmsearch-bin/keyboardsug";

/// One recommended emoji entry returned by `mmrecommendpanelemoji` (CGI 3793).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RecommendedEmojiItem {
    /// MD5 hex digest of the emoji asset.
    pub md5: String,
    /// Direct emoji URL, if provided.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Thumbnail URL, if provided.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb_url: Option<String>,
    /// Encrypted CDN URL, if provided.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encrypt_url: Option<String>,
    /// Hex AES key for decrypting `encrypt_url`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aes_key: Option<String>,
    /// External/HEVC asset URL, if provided.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extern_url: Option<String>,
    /// Store product ID, if the emoji belongs to a pack.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product_id: Option<String>,
    /// Caption or meaning text.
    pub meaning: String,
}

/// Paginated response from `mmrecommendpanelemoji` (CGI 3793).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RecommendPanelEmojiReply {
    /// Recommended emoji entries.
    pub items: Vec<RecommendedEmojiItem>,
    /// Server-assigned session identifier for pagination.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Base64-encoded continuation cursor for the next page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor_base64: Option<String>,
    /// Whether another page is available (`ret == 2` or non-empty continuation buffer).
    pub has_more: bool,
}

fn opt_str(fields: &[p::Field], num: u32) -> Result<Option<String>> {
    match p::optional_data(fields, num)? {
        Some(raw) if !raw.is_empty() => Ok(Some(String::from_utf8_lossy(raw).into_owned())),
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

fn decode_emoji_info(ef: &[p::Field], meaning_override: &str) -> Result<RecommendedEmojiItem> {
    let meaning = if meaning_override.is_empty() {
        opt_str(ef, 16)?.unwrap_or_default()
    } else {
        meaning_override.to_owned()
    };
    Ok(RecommendedEmojiItem {
        md5: opt_str(ef, 1)?.unwrap_or_default(),
        url: opt_str(ef, 2)?,
        thumb_url: opt_str(ef, 3)?,
        encrypt_url: opt_str(ef, 5)?,
        aes_key: opt_str(ef, 6)?,
        product_id: opt_str(ef, 7)?,
        extern_url: opt_str(ef, 8)?,
        meaning,
    })
}

/// Encode `RecommendPanelEmojiRequest` (CGI 3793, no `BaseRequest` on the wire).
pub fn encode_recommend_panel_emoji_request(
    query: &str,
    chat_id: &str,
    session_id: &str,
    page_buff: Option<&[u8]>,
    scene: u32,
    source: u32,
) -> Result<Vec<u8>> {
    let q = query.trim();
    ensure!(!q.is_empty(), "Query must not be empty");
    let mut parts = vec![
        p::bytes(1, q.as_bytes()),
        p::bytes(2, chat_id.trim().as_bytes()),
        p::bytes(3, session_id.trim().as_bytes()),
    ];
    if let Some(buf) = page_buff.filter(|b| !b.is_empty()) {
        parts.push(p::bytes(5, buf));
    }
    parts.push(p::uint(6, u64::from(scene)));
    parts.push(p::uint(9, u64::from(source)));
    p::message(&parts)
}

/// Decode `RecommendPanelEmojiResponse` (CGI 3793). Return code `2` indicates more pages.
pub fn decode_recommend_panel_emoji_response(raw: &[u8]) -> Result<RecommendPanelEmojiReply> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Recommend panel emoji reply too large"
    );
    let fields = p::decode(raw)?;
    let code = p::base_code(&fields)?;
    if code != 0 && code != 2 {
        ServiceRejected::check(Service::EmojiSearch, code)?;
    }
    let mut items = Vec::new();
    for rb in repeated_bytes(&fields, 2) {
        if let Ok(rf) = p::decode(rb) {
            let meaning = opt_str(&rf, 2)?.unwrap_or_default();
            if let Ok(Some(eb)) = p::optional_data(&rf, 1) {
                if let Ok(ef) = p::decode(eb) {
                    let item = decode_emoji_info(&ef, &meaning)?;
                    if !item.md5.is_empty()
                        || item.url.is_some()
                        || item.thumb_url.is_some()
                        || item.encrypt_url.is_some()
                        || item.extern_url.is_some()
                    {
                        items.push(item);
                    }
                }
            }
        }
    }
    let session_id = opt_str(&fields, 3)?;
    let next_cursor_base64 = p::optional_data(&fields, 4)?
        .filter(|b| !b.is_empty())
        .map(|b| STANDARD.encode(b));
    let has_more = (code == 2 || next_cursor_base64.is_some()) && !items.is_empty();
    Ok(RecommendPanelEmojiReply {
        items,
        session_id,
        next_cursor_base64,
        has_more,
    })
}

/// Encode `KeyboardSugRequest` (CGI 4591).
pub fn encode_keyboard_sug_request(account: &AccountState, query: &str) -> Result<Vec<u8>> {
    let q = query.trim();
    ensure!(!q.is_empty(), "Query must not be empty");
    let _ = account;
    let _ = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[p::bytes(1, q.as_bytes()), p::uint(3, 1)])
}

/// Decode `KeyboardSugResponse` (CGI 4591), returning suggestion keyword strings.
pub fn decode_keyboard_sug_response(raw: &[u8]) -> Result<Vec<String>> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Keyboard sug reply too large"
    );
    let fields = p::decode(raw)?;
    ServiceRejected::check(Service::EmojiSearch, p::base_code(&fields)?)?;
    let mut suggestions = Vec::new();
    for sb in repeated_bytes(&fields, 3) {
        if let Ok(s) = std::str::from_utf8(sb) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                suggestions.push(trimmed.to_owned());
            }
        } else if let Ok(sf) = p::decode(sb) {
            if let Some(s) = opt_str(&sf, 1)? {
                suggestions.push(s);
            }
        }
    }
    Ok(suggestions)
}

#[cfg(test)]
#[path = "emoji_sug_tests.rs"]
mod tests;
