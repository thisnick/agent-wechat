//! Multi-range `uploadvoice` (CGI 127) request builder and reply state machine.
use super::{
    base_request, clean, decode_voice_send, rejected, voice_reply, MediaQuote, MediaSendResult,
    SendStatus,
};
use crate::{protobuf as p, silk, AccountState};
use anyhow::{ensure, Result};

/// Encoded SILK bytes carried by one `uploadvoice` request. A short-link
/// request travels in one MMTLS record of at most 65,519 plaintext bytes,
/// including the route, packet header and envelope, so a 60-second note (about
/// 126-131 KB from the bundled 16 kbit/s profile) cannot use one request. 32 KiB
/// matches the `downloadvoice` range size and leaves room for that overhead.
pub const VOICE_UPLOAD_CHUNK_BYTES: usize = 32 * 1024;

/// One voice note submitted through `uploadvoice`. A note of at most
/// [`VOICE_UPLOAD_CHUNK_BYTES`] uses a single request with the end flag set.
/// A larger note is sent as consecutive byte ranges (offset/length) under the
/// same client message ID; only the last range sets the end flag, and later
/// ranges carry a server message ID returned for an earlier range. Each range
/// is submitted once: an error after any submission is an uncertain outcome.
pub struct VoiceUpload<'a> {
    destination: &'a str,
    client_id: &'a str,
    created_at: u32,
    duration_ms: u32,
    encoded: &'a [u8],
    offset: usize,
    server_msg_id: Option<u32>,
    new_msg_id: Option<u64>,
    quote: Option<MediaQuote>,
}

impl<'a> VoiceUpload<'a> {
    /// Validate a bounded SILK voice note and start an `uploadvoice` submission at offset 0.
    pub fn new(
        destination: &'a str,
        client_id: &'a str,
        created_at: u32,
        duration_ms: u32,
        encoded: &'a [u8],
    ) -> Result<Self> {
        clean(destination, 512)?;
        let client = clean(client_id, 128)?;
        ensure!(
            client.len() >= 16
                && client
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-'),
            "Invalid voice client ID"
        );
        ensure!(
            created_at > 0
                && (1..=silk::MAX_NOTE_MS).contains(&duration_ms)
                && encoded.len() >= 12
                && encoded.len() <= silk::MAX_NOTE_BYTES
                && encoded[0] == 2
                && encoded[1..10] == *b"#!SILK_V3",
            "Unsupported bounded SILK voice profile"
        );
        Ok(Self {
            destination,
            client_id,
            created_at,
            duration_ms,
            encoded,
            offset: 0,
            server_msg_id: None,
            new_msg_id: None,
            quote: None,
        })
    }

    /// Attach a compact reply reference (`<extcommoninfo><refermsg>`) carried in CGI 127 field 24
    /// on every upload piece of this voice note.
    pub fn with_quote(mut self, quote: MediaQuote) -> Self {
        self.quote = Some(quote);
        self
    }

    fn range(&self) -> std::ops::Range<usize> {
        self.offset..(self.offset + VOICE_UPLOAD_CHUNK_BYTES).min(self.encoded.len())
    }

    /// Number of requests needed for the whole note.
    pub fn request_count(&self) -> usize {
        self.encoded.len().div_ceil(VOICE_UPLOAD_CHUNK_BYTES)
    }

    /// Whether the next request carries the last range and the end flag.
    pub fn is_final(&self) -> bool {
        self.range().end == self.encoded.len()
    }

    /// Build the request for the next unsent range.
    pub fn request(&self, state: &AccountState) -> Result<Vec<u8>> {
        ensure!(
            self.quote
                .as_ref()
                .is_none_or(|quote| quote.partial_text().is_none()),
            "unsupported_quote_send_kind"
        );
        let range = self.range();
        let chunk = &self.encoded[range.clone()];
        let client = self.client_id.as_bytes();
        let mut parts = vec![
            p::bytes(1, state.own_username.as_bytes()),
            p::bytes(2, self.destination.as_bytes()),
            p::uint(3, range.start as u64),
            p::uint(4, chunk.len() as u64),
            p::bytes(5, client),
        ];
        if let Some(id) = self.server_msg_id {
            parts.push(p::uint(6, id.into()));
        }
        parts.extend([
            p::uint(7, self.duration_ms.into()),
            p::bytes(8, &p::buffer(chunk)),
            p::uint(9, self.is_final().into()),
            p::bytes(10, &base_request(&state.device, state.uin, 0)?),
            p::uint(11, 0),
            p::uint(13, 4),
            p::uint(15, 0),
            p::uint(16, 0),
            p::uint(17, self.created_at.into()),
        ]);
        // Only the first range carries this buffer; field 5 identifies every range.
        if range.start == 0 {
            parts.push(p::bytes(18, &p::buffer(client)));
        }
        parts.push(p::bytes(21, &[]));
        if let Some(quote) = &self.quote {
            // Official Android 8.0.80 sends <extcommoninfo> in CGI 127 field 24 on every piece.
            parts.push(quote.request_field(24));
        }
        p::message(&parts)
    }

    /// Apply the reply for the request built last. Returns the note's result
    /// after the final range, or `None` when the next range must be sent. A
    /// rejection after an earlier range was accepted needs review, because the
    /// server already holds part of the note under this client message ID.
    pub fn accept_reply(&mut self, input: &[u8]) -> Result<Option<MediaSendResult>> {
        let continued = self.offset > 0;
        if self.is_final() {
            let mut result = decode_voice_send(input, self.client_id)?;
            let changed = self.new_msg_id.is_some_and(|known| {
                result.server_message_id.as_deref() != Some(known.to_string().as_str())
            });
            if (continued && result.status == SendStatus::Rejected) || changed {
                result.status = SendStatus::NeedsReview;
            }
            return Ok(Some(result));
        }
        let (f, code) = voice_reply(input)?;
        if code != 0 {
            let mut result = rejected(code);
            if continued {
                result.status = SendStatus::NeedsReview;
            }
            return Ok(Some(result));
        }
        let scalar = |n| -> Result<Option<u64>> {
            Ok(match p::optional(&f, n)? {
                Some(p::Value::Varint(v)) => Some(*v),
                _ => None,
            })
        };
        for n in [3, 4, 5, 7, 8, 9] {
            if let Some(v) = scalar(n)? {
                u32::try_from(v)?;
            }
        }
        ensure!(
            scalar(9)?.unwrap_or(0) == 0,
            "Voice upload ended before its last range"
        );
        if let Some(id) = scalar(7)?.filter(|id| *id != 0) {
            let id = u32::try_from(id)?;
            ensure!(
                self.server_msg_id.is_none_or(|known| known == id),
                "Voice upload message ID changed"
            );
            self.server_msg_id = Some(id);
        }
        if let Some(id) = scalar(12)?.filter(|id| *id != 0) {
            ensure!(
                self.new_msg_id.is_none_or(|known| known == id),
                "Voice upload message ID changed"
            );
            self.new_msg_id = Some(id);
        }
        self.offset = self.range().end;
        Ok(None)
    }
}
