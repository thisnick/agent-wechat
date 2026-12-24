//! Voice-to-text transcription wire codecs (`checkvoicetrans` CGI 546,
//! `uploadvoicefortrans` CGI 547, and `getvoicetransres` CGI 548).
//!
//! All encoders and decoders in this module are pure Rust and sans-I/O so they
//! work on native targets and `wasm32-unknown-unknown`.

use crate::{
    errors::{Service, ServiceRejected},
    protobuf as p, wire, AccountState, MAX_MESSAGE_BYTES,
};
use anyhow::{ensure, Context, Result};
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

/// Largest piece of audio sent in one [`encode_upload_voice_for_trans`] request.
/// The service itself asks for pieces of 16 KiB.
pub const MAX_VOICE_TRANS_CHUNK_BYTES: usize = 16 * 1024;
/// Maximum byte length accepted for a voice identifier.
const MAX_VOICE_ID_BYTES: usize = 256;
/// `status` of a `checkvoicetrans` reply that asks for the audio.
const CHECK_STATUS_UPLOAD: i32 = 1;

/// The kind of chat a voice note was sent in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceTransScene {
    /// A chat with one person.
    Direct,
    /// A group.
    Group,
}

impl VoiceTransScene {
    fn wire(self) -> i32 {
        match self {
            Self::Direct => 1,
            Self::Group => 2,
        }
    }
}

/// One voice note submitted for transcription.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceTransInput {
    /// Caller-chosen identifier of the transcription, the same in every request for this note.
    pub voice_id: String,
    /// Local message identifier (`MsgId`).
    pub msg_id: u32,
    /// Server message identifier (`NewMsgId`).
    pub new_msg_id: u64,
    /// Sender username of the message.
    pub from_user: String,
    /// Recipient username or room ID of the message.
    pub to_user: String,
    /// The kind of chat the note was sent in.
    pub scene: VoiceTransScene,
    /// The complete encoded note: WeChat SILK (`#!SILK_V3`) or AMR-NB (`#!AMR\n`).
    pub audio: Vec<u8>,
}

/// Text the service returned for a voice note.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct VoiceTransText {
    /// Text recognised so far. Empty for a note without speech.
    pub text: String,
    /// Whether the text is final.
    pub finished: bool,
}

/// The audio the service still wants, from a `checkvoicetrans` reply.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct VoiceTransUpload {
    /// Byte offset the upload starts at.
    pub start: u32,
    /// Piece length the service asks for, at most [`MAX_VOICE_TRANS_CHUNK_BYTES`].
    pub chunk_len: u32,
}

/// Decoded reply from `checkvoicetrans` (CGI 546).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CheckVoiceReply {
    /// Set when the service asks for the audio (`status` 1). Without it, poll for the text.
    pub upload: Option<VoiceTransUpload>,
    /// Text the service already has for this voice identifier.
    pub result: VoiceTransText,
    /// Suggested polling interval in seconds, clamped to `1..=5`.
    pub poll_interval_secs: u32,
}

/// Decoded reply from `uploadvoicefortrans` (CGI 547).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UploadVoiceTransReply {
    /// Offset the service expects next. It is 0 after the last piece, so an upload ends when
    /// every byte was sent, not when this reaches the length.
    pub next_start_pos: Option<u32>,
}

/// Decoded reply from `getvoicetransres` (CGI 548).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct VoiceTransResult {
    /// The text so far.
    pub result: VoiceTransText,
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

/// Whether the service takes `audio` as it is: WeChat SILK or AMR-NB.
pub fn supported_voice_trans_audio(audio: &[u8]) -> bool {
    crate::silk::is_silk(audio) || audio.starts_with(b"#!AMR\n")
}

/// The audio description sent with every request. SILK notes are declared as 16 kHz whatever
/// rate they were recorded at: the service refuses a note declared as 24 kHz, and transcribes the
/// same bytes declared as 16 kHz.
fn encode_voice_attr(audio: &[u8]) -> Result<Vec<u8>> {
    ensure!(
        supported_voice_trans_audio(audio),
        "unsupported_voice_trans_audio"
    );
    let (file_type, encode_type, sample_rate) = if crate::silk::is_silk(audio) {
        (6, 6, 16_000)
    } else {
        (5, 5, 8_000)
    };
    p::message(&[
        p::int32(1, file_type),
        p::int32(2, encode_type),
        p::int32(3, sample_rate),
        p::int32(4, 16),
    ])
}

fn decode_text(bytes: Option<&[u8]>) -> Result<VoiceTransText> {
    let Some(bytes) = bytes else {
        return Ok(VoiceTransText::default());
    };
    let f = p::decode(bytes)?;
    Ok(VoiceTransText {
        text: opt_str(&f, 3).unwrap_or_default(),
        finished: opt_u32(&f, 2).unwrap_or(0) != 0,
    })
}

fn decode_interval(bytes: Option<&[u8]>) -> Result<u32> {
    let seconds = match bytes {
        Some(b) => opt_u32(&p::decode(b)?, 1).unwrap_or(1),
        None => 1,
    };
    Ok(seconds.clamp(1, 5))
}

fn validate_voice_id(voice_id: &str) -> Result<()> {
    ensure!(
        !voice_id.is_empty() && voice_id.len() <= MAX_VOICE_ID_BYTES,
        "invalid_voice_id"
    );
    Ok(())
}

/// Encode a `checkvoicetrans` (CGI 546) request.
pub fn encode_check_voice_trans(state: &AccountState, input: &VoiceTransInput) -> Result<Vec<u8>> {
    validate_voice_id(&input.voice_id)?;
    let mut fields = vec![
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, input.voice_id.as_bytes()),
        p::uint(3, u64::from(u32::try_from(input.audio.len())?)),
        p::uint(4, u64::from(input.msg_id)),
        p::bytes(5, &encode_voice_attr(&input.audio)?),
        p::uint(6, input.new_msg_id),
        p::int32(7, input.scene.wire()),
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
    let range = opt_bytes(&f, 4)
        .map(p::decode)
        .transpose()?
        .unwrap_or_default();
    let upload = (opt_i32(&f, 2) == Some(CHECK_STATUS_UPLOAD)).then(|| VoiceTransUpload {
        start: opt_u32(&range, 2).unwrap_or(0),
        chunk_len: opt_u32(&range, 3)
            .filter(|len| (1..=MAX_VOICE_TRANS_CHUNK_BYTES as u32).contains(len))
            .unwrap_or(MAX_VOICE_TRANS_CHUNK_BYTES as u32),
    });
    Ok(CheckVoiceReply {
        upload,
        result: decode_text(opt_bytes(&f, 3))?,
        poll_interval_secs: decode_interval(opt_bytes(&f, 5))?,
    })
}

/// Encode an `uploadvoicefortrans` (CGI 547) request for `len` bytes of the note from `start`.
pub fn encode_upload_voice_for_trans(
    state: &AccountState,
    input: &VoiceTransInput,
    start: u32,
    len: u32,
) -> Result<Vec<u8>> {
    validate_voice_id(&input.voice_id)?;
    let from = start as usize;
    let chunk = from
        .checked_add(len as usize)
        .and_then(|end| input.audio.get(from..end))
        .filter(|chunk| !chunk.is_empty() && chunk.len() <= MAX_VOICE_TRANS_CHUNK_BYTES)
        .context("invalid_voice_chunk")?;
    let upload_ctx = p::message(&[
        p::uint(1, u64::from(u32::try_from(input.audio.len())?)),
        p::uint(2, u64::from(start)),
        p::uint(3, u64::from(len)),
    ])?;
    let mut fields = vec![
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, input.voice_id.as_bytes()),
        p::bytes(3, &encode_voice_attr(&input.audio)?),
        p::bytes(4, &upload_ctx),
        p::bytes(5, &p::buffer(chunk)),
        p::int32(6, input.scene.wire()),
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
    Ok(VoiceTransResult {
        result: decode_text(opt_bytes(&f, 2))?,
        poll_interval_secs: decode_interval(opt_bytes(&f, 3))?,
    })
}

#[cfg(test)]
#[path = "voice_trans_tests.rs"]
mod tests;
