//! Message translation and language detection wire codecs:
//! - `gettranstext` (CGI 631): batch text translation.
//! - `textlangdetect` (CGI 15957, `/cgi-bin/spr-bin/textlangdetect`): language detection.
//! - `webtranslationh5` (CGI 4653, `/cgi-bin/spr-bin/webtranslationh5`): H5 batch translation.
//!
//! All encoders and decoders in this module are pure Rust and sans-I/O so they
//! work on native targets and `wasm32-unknown-unknown`.

use crate::{
    errors::{Service, ServiceRejected},
    protobuf as p, wire, AccountState, MAX_MESSAGE_BYTES,
};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

/// CGI number of `gettranstext`.
pub const GET_TRANS_TEXT_CGI: u16 = 631;
/// Path of `gettranstext`.
pub const GET_TRANS_TEXT_PATH: &str = "/cgi-bin/micromsg-bin/gettranstext";
/// CGI number of `textlangdetect`.
pub const TEXT_LANG_DETECT_CGI: u16 = 15957;
/// Path of `textlangdetect`.
pub const TEXT_LANG_DETECT_PATH: &str = "/cgi-bin/spr-bin/textlangdetect";
/// CGI number of `webtranslationh5`.
pub const WEB_TRANSLATION_H5_CGI: u16 = 4653;
/// Path of `webtranslationh5`.
pub const WEB_TRANSLATION_H5_PATH: &str = "/cgi-bin/spr-bin/webtranslationh5";

/// Maximum batch size accepted by [`encode_get_trans_text`].
pub const MAX_TRANSLATE_BATCH: usize = 20;
/// Maximum byte length of one text item passed to [`encode_get_trans_text`].
pub const MAX_TRANSLATE_TEXT_BYTES: usize = 16 * 1024;
/// Maximum number of source strings accepted by [`encode_web_translate_h5`].
pub const MAX_WEB_TRANSLATE_SOURCES: usize = 200;

/// One source item submitted in a `gettranstext` (CGI 631) batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslateTextInput<'a> {
    /// Client correlation identifier echoed in [`TranslatedTextItem::client_msg_id`].
    pub client_msg_id: u32,
    /// Source message text to translate.
    pub text: &'a str,
    /// Optional chat room ID providing context for group messages.
    pub chat_room_id: Option<&'a str>,
    /// Translation scene code.
    pub scene: u32,
}

/// One translated result entry returned by `gettranstext` (CGI 631).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TranslatedTextItem {
    /// Client correlation identifier echoed by the server.
    pub client_msg_id: u32,
    /// Translated text string.
    pub translated_text: String,
    /// Per-item return code (`0` on success).
    pub ret: i32,
    /// Optional attribution wording (for example, engine branding).
    pub brand_wording: Option<String>,
    /// Resolved target language tag.
    pub target_lang: String,
    /// Whether the server allows re-translating this item.
    pub can_re_trans: bool,
}

/// Decoded reply from `textlangdetect` (CGI 15957).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TextLangDetectReply {
    /// Detected language code, if returned by the server.
    pub detected_lang: Option<String>,
}

/// Decoded reply from `webtranslationh5` (CGI 4653).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WebTranslateH5Reply {
    /// Translated target strings in response order.
    pub targets: Vec<String>,
    /// Translation service status code (`0` on success).
    pub status: i32,
    /// Optional attribution wording.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brand_wording: Option<String>,
    /// Resolved target language tag, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_lang: Option<String>,
}

fn opt_bytes(fields: &[p::Field], number: u32) -> Option<&[u8]> {
    fields
        .iter()
        .rev()
        .find_map(|f| match (f.number == number, &f.value) {
            (true, p::Value::Bytes(b)) => Some(b.as_slice()),
            _ => None,
        })
}

fn opt_str(fields: &[p::Field], number: u32) -> Option<String> {
    opt_bytes(fields, number)
        .and_then(|b| std::str::from_utf8(b).ok())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 64 * 1024)
        .map(str::to_owned)
}

fn opt_u32(fields: &[p::Field], number: u32) -> Option<u32> {
    fields
        .iter()
        .rev()
        .find_map(|f| match (f.number == number, &f.value) {
            (true, p::Value::Varint(v)) => Some(*v as u32),
            _ => None,
        })
}

fn opt_i32(fields: &[p::Field], number: u32) -> Option<i32> {
    opt_u32(fields, number).map(|v| v as i32)
}

/// Encode a `gettranstext` (CGI 631) batch translation request.
pub fn encode_get_trans_text(
    state: &AccountState,
    items: &[TranslateTextInput<'_>],
    target_lang: &str,
) -> Result<Vec<u8>> {
    ensure!(
        !items.is_empty() && items.len() <= MAX_TRANSLATE_BATCH,
        "invalid_translate_batch"
    );
    let trimmed_lang = target_lang.trim();
    ensure!(trimmed_lang.len() <= 16, "invalid_target_lang");
    let mut parts = vec![
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::uint(2, items.len() as u64),
    ];
    for item in items {
        ensure!(
            !item.text.trim().is_empty() && item.text.len() <= MAX_TRANSLATE_TEXT_BYTES,
            "invalid_translate_text"
        );
        let mut msg_fields = vec![
            p::uint(1, u64::from(item.client_msg_id)),
            p::bytes(2, item.text.as_bytes()),
        ];
        if let Some(room) = item.chat_room_id.filter(|r| !r.is_empty()) {
            msg_fields.push(p::bytes(3, room.as_bytes()));
        }
        // TranslateOrgMsg tag 4 is scene (tag 5 is cookie bytes).
        msg_fields.push(p::uint(4, u64::from(item.scene)));
        parts.push(p::bytes(3, &p::message(&msg_fields)?));
    }
    if !trimmed_lang.is_empty() {
        parts.push(p::bytes(4, trimmed_lang.as_bytes()));
    }
    p::message(&parts)
}

/// Decode a `gettranstext` (CGI 631) batch translation reply.
pub fn decode_get_trans_text(raw: &[u8], fallback_lang: &str) -> Result<Vec<TranslatedTextItem>> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "translate_response_too_large"
    );
    let f = p::decode(raw)?;
    ServiceRejected::check(Service::Translation, p::base_code(&f)?)?;
    let to_lang = opt_str(&f, 4).unwrap_or_else(|| fallback_lang.to_owned());
    let mut out = Vec::new();
    for item_bytes in f
        .iter()
        .filter_map(|field| match (&field.value, field.number) {
            (p::Value::Bytes(b), 3) => Some(b.as_slice()),
            _ => None,
        })
    {
        let tf = p::decode(item_bytes)?;
        out.push(TranslatedTextItem {
            client_msg_id: opt_u32(&tf, 1).unwrap_or(0),
            translated_text: opt_str(&tf, 2).unwrap_or_default(),
            ret: opt_i32(&tf, 3).unwrap_or(0),
            brand_wording: opt_str(&tf, 4),
            target_lang: to_lang.clone(),
            can_re_trans: opt_i32(&tf, 6).unwrap_or(0) != 0,
        });
    }
    Ok(out)
}

/// Encode a `textlangdetect` (CGI 15957) request.
pub fn encode_text_lang_detect(state: &AccountState, text: &str) -> Result<Vec<u8>> {
    let trimmed = text.trim();
    ensure!(
        !trimmed.is_empty() && trimmed.len() <= MAX_TRANSLATE_TEXT_BYTES,
        "invalid_detect_text"
    );
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, trimmed.as_bytes()),
        p::uint(3, 1),
        p::uint(5, 1),
    ])
}

/// Decode a `textlangdetect` (CGI 15957) reply.
pub fn decode_text_lang_detect(raw: &[u8]) -> Result<TextLangDetectReply> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "lang_detect_response_too_large"
    );
    let f = p::decode(raw)?;
    ServiceRejected::check(Service::Translation, p::base_code(&f)?)?;
    Ok(TextLangDetectReply {
        detected_lang: opt_str(&f, 3),
    })
}

/// Encode a `webtranslationh5` (CGI 4653) request.
pub fn encode_web_translate_h5(
    state: &AccountState,
    url: &str,
    sources: &[String],
    from_lang: &str,
    to_lang: &str,
) -> Result<Vec<u8>> {
    ensure!(
        !sources.is_empty() && sources.len() <= MAX_WEB_TRANSLATE_SOURCES,
        "invalid_translate_sources"
    );
    let clean_sources: Vec<&str> = sources
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    ensure!(!clean_sources.is_empty(), "empty_translate_sources");
    let fl = if from_lang.trim().is_empty() {
        "auto"
    } else {
        from_lang.trim()
    };
    let tl = if to_lang.trim().is_empty() {
        "zh_CN"
    } else {
        to_lang.trim()
    };
    ensure!(fl.len() <= 16 && tl.len() <= 16, "invalid_target_lang");
    let mut fields = vec![
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::uint(2, clean_sources.len() as u64),
    ];
    for src in clean_sources {
        fields.push(p::bytes(3, src.as_bytes()));
    }
    fields.push(p::bytes(4, fl.as_bytes()));
    fields.push(p::bytes(5, tl.as_bytes()));
    fields.push(p::uint(6, 1));
    let trimmed_url = url.trim();
    if !trimmed_url.is_empty() {
        fields.push(p::bytes(7, trimmed_url.as_bytes()));
    }
    p::message(&fields)
}

/// Decode a `webtranslationh5` (CGI 4653) reply.
pub fn decode_web_translate_h5(raw: &[u8]) -> Result<WebTranslateH5Reply> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "web_translate_h5_too_large");
    let f = p::decode(raw)?;
    ServiceRejected::check(Service::Translation, p::base_code(&f)?)?;
    let targets = f
        .iter()
        .filter_map(|field| match (field.number, &field.value) {
            (3, p::Value::Bytes(b)) => std::str::from_utf8(b).ok().map(str::to_owned),
            _ => None,
        })
        .collect();
    Ok(WebTranslateH5Reply {
        targets,
        status: opt_i32(&f, 4).unwrap_or(0),
        brand_wording: opt_str(&f, 5),
        to_lang: opt_str(&f, 6),
    })
}

#[cfg(test)]
#[path = "msg_translate_tests.rs"]
mod tests;
