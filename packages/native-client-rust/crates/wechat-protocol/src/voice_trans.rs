//! Voice-to-text transcription wire codecs (`checkvoicetrans` CGI 546,
//! `uploadvoicefortrans` CGI 547, and `getvoicetransres` CGI 548).
//!
//! All encoders and decoders in this module are pure Rust and sans-I/O so they
//! work on native targets and `wasm32-unknown-unknown`.

use crate::{
    errors::{Service, ServiceRejected},
    protobuf as p, wire, AccountState, MAX_MESSAGE_BYTES,
};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

/// CGI number of `checkvoicetrans`.
pub const CHECK_VOICE_TRANS_CGI: u16 = 546;
/// Path of `checkvoicetrans`.
pub const CHECK_VOICE_TRANS_PATH: &str = "/cgi-bin/micromsg-bin/checkvoicetrans";
/// CGI number of `uploadvoicefortrans`.
pub const UPLOAD_VOICE_FOR_TRANS_CGI: u16 = 547;
/// Path of `uploadvoicefortrans`.
pub const UPLOAD_VOICE_FOR_TRANS_PATH: &str = "/cgi-bin/micromsg-bin/uploadvoicefortrans";
/// CGI number of `getvoicetransres`.
pub const GET_VOICE_TRANS_RES_CGI: u16 = 548;
/// Path of `getvoicetransres`.
pub const GET_VOICE_TRANS_RES_PATH: &str = "/cgi-bin/micromsg-bin/getvoicetransres";

/// Maximum chunk size accepted by [`encode_upload_voice_for_trans`].
pub const MAX_VOICE_TRANS_CHUNK_BYTES: usize = 128 * 1024;
/// Maximum byte length accepted for a voice identifier.
const MAX_VOICE_ID_BYTES: usize = 256;

/// Input metadata describing a voice message submitted for transcription.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceTransInput<'a> {
    /// Stable voice identifier carried across check, upload, and poll requests.
    pub voice_id: &'a str,
    /// Local message identifier (`MsgId`).
    pub msg_id: u32,
    /// Server message identifier (`NewMsgId`).
    pub new_msg_id: u64,
    /// Sender username.
    pub from_user: &'a str,
    /// Recipient username or room ID.
    pub to_user: &'a str,
    /// Chat scene (`1` single chat, `2` group chat, `3` official account; `0` defaults to `1`).
    pub scene: i32,
    /// Sample rate in Hz (`8000`, `16000`, or `24000`; other values default to `16000` for SILK).
    pub sample_rate: i32,
    /// Optional encoded voice payload used for format detection and `total_len`.
    pub encoded_bytes: Option<&'a [u8]>,
}

/// Decoded reply from `checkvoicetrans` (CGI 546).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CheckVoiceReply {
    /// Server status code (`1` indicates audio is already cached or accepted without upload).
    pub status: i32,
    /// Partial or final transcribed text, if already available.
    pub text: String,
    /// Non-zero once transcription is complete.
    pub end_flag: u32,
    /// Offset in bytes where audio upload should begin or resume.
    pub upload_start_pos: u32,
    /// Total upload length reported by the server.
    pub upload_total_len: u32,
    /// Suggested chunk length reported by the server.
    pub upload_data_len: u32,
    /// Suggested polling interval in seconds, clamped to `1..=5`.
    pub poll_interval_secs: u32,
}

/// Decoded reply from `uploadvoicefortrans` (CGI 547).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UploadVoiceTransReply {
    /// Next upload offset acknowledged by the server, when present.
    pub next_start_pos: Option<u32>,
}

/// Decoded reply from `getvoicetransres` (CGI 548).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct VoiceTransResult {
    /// Non-zero once transcription is complete.
    pub end_flag: u32,
    /// Transcribed text returned so far.
    pub text: String,
    /// Suggested polling interval in seconds, clamped to `1..=5`.
    pub poll_interval_secs: u32,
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

fn encode_voice_attr(sample_rate: i32, encoded_bytes: Option<&[u8]>) -> Result<Vec<u8>> {
    // AMR (#!AMR): fileType=5, encodeType=5, sampleRate=8000, bitsPerSample=16
    // SILK (#!SILK_V3 / \x02#!SILK_V3): fileType=6, encodeType=6, sampleRate=8/16/24 kHz
    let is_amr = encoded_bytes.is_some_and(|b| b.starts_with(b"#!AMR"));
    let (file_type, encode_type, sr) = if is_amr {
        (5, 5, 8000)
    } else {
        let valid_sr = match sample_rate {
            8000 | 16000 | 24000 => sample_rate,
            _ => 16000,
        };
        (6, 6, valid_sr)
    };
    p::message(&[
        p::int32(1, file_type),
        p::int32(2, encode_type),
        p::int32(3, sr),
        p::int32(4, 16),
    ])
}

fn decode_trans_res(bytes: &[u8]) -> Result<(u32, String)> {
    let f = p::decode(bytes)?;
    let end_flag = opt_u32(&f, 2).unwrap_or(0);
    let text = opt_str(&f, 3).unwrap_or_default();
    Ok((end_flag, text))
}

fn validate_voice_id(voice_id: &str) -> Result<()> {
    ensure!(
        !voice_id.is_empty() && voice_id.len() <= MAX_VOICE_ID_BYTES,
        "invalid_voice_id"
    );
    Ok(())
}

/// Encode a `checkvoicetrans` (CGI 546) request.
pub fn encode_check_voice_trans(
    state: &AccountState,
    input: &VoiceTransInput<'_>,
) -> Result<Vec<u8>> {
    validate_voice_id(input.voice_id)?;
    let total_len = input
        .encoded_bytes
        .map_or(0, |b| u32::try_from(b.len()).unwrap_or(u32::MAX));
    let scene = if input.scene == 0 { 1 } else { input.scene };
    let mut fields = vec![
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, input.voice_id.as_bytes()),
        p::uint(3, u64::from(total_len)),
        p::uint(4, u64::from(input.msg_id)),
        p::bytes(
            5,
            &encode_voice_attr(input.sample_rate, input.encoded_bytes)?,
        ),
        p::uint(6, input.new_msg_id),
        p::int32(7, scene),
    ];
    if !input.from_user.is_empty() {
        fields.push(p::bytes(8, input.from_user.as_bytes()));
    }
    if !input.to_user.is_empty() {
        fields.push(p::bytes(9, input.to_user.as_bytes()));
    }
    p::message(&fields)
}

/// Decode a `checkvoicetrans` (CGI 546) reply.
pub fn decode_check_voice_trans(raw: &[u8]) -> Result<CheckVoiceReply> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "voice_trans_response_too_large"
    );
    let f = p::decode(raw)?;
    ServiceRejected::check(Service::VoiceTranscription, p::base_code(&f)?)?;
    let status = opt_i32(&f, 2).unwrap_or(0);
    let (end_flag, text) = match opt_bytes(&f, 3) {
        Some(b) => decode_trans_res(b)?,
        None => (0, String::new()),
    };
    let (upload_total_len, upload_start_pos, upload_data_len) = match opt_bytes(&f, 4) {
        Some(b) => {
            let uf = p::decode(b)?;
            (
                opt_u32(&uf, 1).unwrap_or(0),
                opt_u32(&uf, 2).unwrap_or(0),
                opt_u32(&uf, 3).unwrap_or(0),
            )
        }
        None => (0, 0, 0),
    };
    let poll_interval_secs = match opt_bytes(&f, 5) {
        Some(b) => opt_u32(&p::decode(b)?, 1).unwrap_or(1),
        None => 1,
    };
    Ok(CheckVoiceReply {
        status,
        text,
        end_flag,
        upload_start_pos,
        upload_total_len,
        upload_data_len,
        poll_interval_secs: poll_interval_secs.clamp(1, 5),
    })
}

/// Encode an `uploadvoicefortrans` (CGI 547) chunk request.
pub fn encode_upload_voice_for_trans(
    state: &AccountState,
    input: &VoiceTransInput<'_>,
    total_len: u32,
    start_pos: u32,
    chunk: &[u8],
) -> Result<Vec<u8>> {
    validate_voice_id(input.voice_id)?;
    ensure!(
        !chunk.is_empty() && chunk.len() <= MAX_VOICE_TRANS_CHUNK_BYTES,
        "invalid_voice_chunk"
    );
    let upload_ctx = p::message(&[
        p::uint(1, u64::from(total_len)),
        p::uint(2, u64::from(start_pos)),
        p::uint(3, u64::from(u32::try_from(chunk.len())?)),
    ])?;
    let scene = if input.scene == 0 { 1 } else { input.scene };
    let mut fields = vec![
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, input.voice_id.as_bytes()),
        p::bytes(
            3,
            &encode_voice_attr(input.sample_rate, input.encoded_bytes)?,
        ),
        p::bytes(4, &upload_ctx),
        p::bytes(5, &p::buffer(chunk)),
        p::int32(6, scene),
    ];
    if !input.from_user.is_empty() {
        fields.push(p::bytes(7, input.from_user.as_bytes()));
    }
    if !input.to_user.is_empty() {
        fields.push(p::bytes(8, input.to_user.as_bytes()));
    }
    p::message(&fields)
}

/// Decode an `uploadvoicefortrans` (CGI 547) reply.
pub fn decode_upload_voice_for_trans(raw: &[u8]) -> Result<UploadVoiceTransReply> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "voice_trans_response_too_large"
    );
    let f = p::decode(raw)?;
    ServiceRejected::check(Service::VoiceTranscription, p::base_code(&f)?)?;
    let next_start_pos = match opt_bytes(&f, 2) {
        Some(b) => opt_u32(&p::decode(b)?, 2),
        None => None,
    };
    Ok(UploadVoiceTransReply { next_start_pos })
}

/// Encode a `getvoicetransres` (CGI 548) polling request.
pub fn encode_get_voice_trans_res(state: &AccountState, voice_id: &str) -> Result<Vec<u8>> {
    validate_voice_id(voice_id)?;
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, voice_id.as_bytes()),
    ])
}

/// Decode a `getvoicetransres` (CGI 548) polling reply.
pub fn decode_get_voice_trans_res(raw: &[u8]) -> Result<VoiceTransResult> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "voice_trans_response_too_large"
    );
    let f = p::decode(raw)?;
    ServiceRejected::check(Service::VoiceTranscription, p::base_code(&f)?)?;
    let (end_flag, text) = match opt_bytes(&f, 2) {
        Some(b) => decode_trans_res(b)?,
        None => (0, String::new()),
    };
    let interval = match opt_bytes(&f, 3) {
        Some(b) => opt_u32(&p::decode(b)?, 1).unwrap_or(1),
        None => 1,
    };
    Ok(VoiceTransResult {
        end_flag,
        text,
        poll_interval_secs: interval.clamp(1, 5),
    })
}

#[cfg(test)]
#[path = "voice_trans_tests.rs"]
mod tests;
