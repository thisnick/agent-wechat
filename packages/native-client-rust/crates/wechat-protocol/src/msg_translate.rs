//! Message translation and language detection wire codecs:
//! - `gettranstext` (CGI 631): batch text translation.
//! - `textlangdetect` (CGI 15957, `/cgi-bin/spr-bin/textlangdetect`): language detection.
//!
//! All encoders and decoders in this module are pure Rust and sans-I/O so they
//! work on native targets and `wasm32-unknown-unknown`.

use crate::{
    errors::{Service, ServiceRejected},
    protobuf as p, wire, AccountState, MAX_MESSAGE_BYTES,
};
use anyhow::{bail, ensure, Result};
use serde::{Deserialize, Serialize};

/// CGI number of `gettranstext`.
pub const GET_TRANS_TEXT_CGI: u16 = 631;
/// Path of `gettranstext`.
pub const GET_TRANS_TEXT_PATH: &str = "/cgi-bin/micromsg-bin/gettranstext";
/// CGI number of `textlangdetect`.
pub const TEXT_LANG_DETECT_CGI: u16 = 15957;
/// Path of `textlangdetect`.
pub const TEXT_LANG_DETECT_PATH: &str = "/cgi-bin/spr-bin/textlangdetect";

/// Maximum batch size accepted by [`encode_get_trans_text`].
pub const MAX_TRANSLATE_BATCH: usize = 20;
/// Maximum byte length of one text item passed to [`encode_get_trans_text`].
pub const MAX_TRANSLATE_TEXT_BYTES: usize = 16 * 1024;

/// One text submitted in a `gettranstext` (CGI 631) batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslateTextInput {
    /// Caller-chosen number the reply repeats in [`TranslatedText::client_msg_id`].
    pub client_msg_id: u32,
    /// Text to translate.
    pub text: String,
    /// Group the text was written in, if any.
    pub chat_room_id: Option<String>,
}

/// One translated text returned by `gettranstext` (CGI 631).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TranslatedText {
    /// The number the request gave this text.
    pub client_msg_id: u32,
    /// The translation.
    pub text: String,
    /// The service's result for this text: 0 when it was translated.
    pub ret: i32,
    /// The credit the official client shows with the translation, such as
    /// "Translated by Weixin".
    pub credit: Option<String>,
    /// Language the text was translated from.
    pub source_lang: Option<String>,
}

/// Decoded reply from `gettranstext` (CGI 631).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TranslateReply {
    /// One entry per submitted text.
    pub items: Vec<TranslatedText>,
    /// Language the texts were translated to, when the service names it.
    pub target_lang: Option<String>,
}

/// Decoded reply from `textlangdetect` (CGI 15957).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TextLangDetectReply {
    /// Detected language code, if returned by the server.
    pub detected_lang: Option<String>,
}

/// An optional text as the service sent it, with its spaces and line breaks.
fn opt_text(fields: &[p::Field], number: u32) -> Result<Option<String>> {
    p::optional_data(fields, number)?
        .filter(|text| !text.is_empty())
        .map(|text| Ok(std::str::from_utf8(text)?.to_owned()))
        .transpose()
}

/// An optional name or caption, without spaces around it.
fn opt_name(fields: &[p::Field], number: u32) -> Result<Option<String>> {
    let name = opt_text(fields, number)?;
    Ok(name
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty()))
}

fn opt_varint(fields: &[p::Field], number: u32) -> Result<Option<u64>> {
    p::optional(fields, number)?
        .map(|_| p::scalar(fields, number))
        .transpose()
}

/// An `int32`, whose negative values are sent sign-extended to 64 bits.
fn int32(value: u64) -> Result<i32> {
    Ok(i32::try_from(value as i64)?)
}

/// Encode a `gettranstext` (CGI 631) batch translation request.
pub fn encode_get_trans_text(
    state: &AccountState,
    items: &[TranslateTextInput],
    target_lang: &str,
) -> Result<Vec<u8>> {
    ensure!(
        !items.is_empty() && items.len() <= MAX_TRANSLATE_BATCH,
        "invalid_translate_batch"
    );
    let trimmed_lang = target_lang.trim();
    ensure!(
        !trimmed_lang.is_empty() && trimmed_lang.len() <= 16,
        "invalid_target_lang"
    );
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
        if let Some(room) = item.chat_room_id.as_deref().filter(|r| !r.is_empty()) {
            msg_fields.push(p::bytes(3, room.as_bytes()));
        }
        // Scene 0, a message in a chat.
        msg_fields.push(p::uint(4, 0));
        parts.push(p::bytes(3, &p::message(&msg_fields)?));
    }
    parts.push(p::bytes(4, trimmed_lang.as_bytes()));
    p::message(&parts)
}

/// Decode a `gettranstext` (CGI 631) batch translation reply.
pub fn decode_get_trans_text(raw: &[u8]) -> Result<TranslateReply> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "translate_response_too_large"
    );
    let f = p::decode(raw)?;
    ServiceRejected::check(Service::Translation, p::base_code(&f)?)?;
    let mut items: Vec<TranslatedText> = Vec::new();
    for field in f.iter().filter(|field| field.number == 3) {
        let p::Value::Bytes(item) = &field.value else {
            bail!("invalid_translated_text");
        };
        let item = p::decode(item)?;
        let client_msg_id = u32::try_from(p::scalar(&item, 1)?)?;
        ensure!(
            items.iter().all(|item| item.client_msg_id != client_msg_id),
            "repeated_translated_text"
        );
        items.push(TranslatedText {
            client_msg_id,
            text: opt_text(&item, 2)?.unwrap_or_default(),
            ret: int32(opt_varint(&item, 3)?.unwrap_or(0))?,
            credit: opt_name(&item, 4)?,
            source_lang: opt_name(&item, 8)?,
        });
    }
    Ok(TranslateReply {
        items,
        target_lang: opt_name(&f, 4)?,
    })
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
        detected_lang: opt_name(&f, 3)?,
    })
}

#[cfg(test)]
#[path = "msg_translate_tests.rs"]
mod tests;
