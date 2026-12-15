//! Single-intent sticker sends with a probe and bounded byte continuations.
use crate::{protobuf as p, AccountState};
use anyhow::{ensure, Context, Result};

/// Default continuation size for short links and the original push API. Probes carry an empty buffer.
pub const STICKER_SEND_CHUNK: usize = 8192;
/// Per-request limit shared by sticker encoding and acknowledgement validation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum StickerChunkSize {
    /// 8 KiB, used by short links and the default push method.
    #[default]
    Standard,
    /// 128 KiB on a persistent connection, split across MMTLS records as needed.
    LongLink,
}

impl StickerChunkSize {
    pub(crate) fn bytes(self) -> usize {
        match self {
            Self::Standard => STICKER_SEND_CHUNK,
            Self::LongLink => 128 * 1024,
        }
    }

    /// Validate a retained reply using the same limit used to submit this piece.
    pub fn decode_acknowledgement(
        self,
        raw: &[u8],
        chunk: &StickerSendChunk<'_>,
    ) -> Result<StickerSendAcknowledgement> {
        decode_ack(raw, chunk, self)
    }
}

/// Official CGI 175 (`sendemoji`) and `<emoji type="...">` format code derived
/// from verified sticker bytes: PNG is `1`, JPEG is `5`, and GIF, WXGF or any
/// other fallback is `2`.
pub fn sticker_wire_type(bytes: &[u8]) -> i32 {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        1
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        5
    } else {
        2
    }
}

/// Journaled request identity and bytes, shared by the probe and all continuations.
pub struct StickerSendChunk<'a> {
    /// Canonical lowercase sticker MD5. For a Saved WXGF alternate, this is the
    /// Saved sticker's canonical MD5 rather than the WXGF file's own MD5.
    pub id: &'a str,
    /// Intended chat identity.
    pub recipient: &'a str,
    /// Unique durable per-send identity, never a product ID.
    pub client_id: &'a str,
    /// Complete owned source; its length is the request total.
    pub source: &'a [u8],
    /// Acknowledged source offset.
    pub offset: u32,
    /// Initial empty probe; only valid at offset zero.
    pub probe: bool,
}
/// Encode a sticker send chunk after the caller validates the complete sticker
/// and identity, using [`sticker_wire_type`] for field 5 (`1` PNG, `5` JPEG,
/// `2` GIF/WXGF). Field4 is a nested buffer, not raw bytes; no source rehash
/// occurs per chunk.
pub fn sticker_send_request(state: &AccountState, chunk: &StickerSendChunk<'_>) -> Result<Vec<u8>> {
    sized_request(state, chunk, StickerChunkSize::Standard)
}
pub(crate) fn sized_request(
    state: &AccountState,
    chunk: &StickerSendChunk<'_>,
    size: StickerChunkSize,
) -> Result<Vec<u8>> {
    sticker_send_body(
        &crate::wire::base_request(&state.device, state.uin, 0)?,
        chunk,
        size,
    )
}
fn sticker_send_body(
    base: &[u8],
    chunk: &StickerSendChunk<'_>,
    size: StickerChunkSize,
) -> Result<Vec<u8>> {
    ensure!(
        chunk.id.len() == 32
            && chunk.id.bytes().all(|b| b.is_ascii_hexdigit())
            && !chunk.source.is_empty()
            && chunk.source.len() <= 16 * 1024 * 1024
            && (chunk.offset as usize) < chunk.source.len()
            && (!chunk.probe || chunk.offset == 0),
        "invalid_sticker_send_source"
    );
    for value in [chunk.recipient, chunk.client_id] {
        ensure!(
            !value.is_empty() && value.len() <= 512 && !value.chars().any(char::is_control),
            "invalid_sticker_send_identity"
        );
    }
    let offset = chunk.offset as usize;
    let bytes = if chunk.probe {
        &[][..]
    } else {
        &chunk.source[offset..(offset + size.bytes()).min(chunk.source.len())]
    };
    let item = p::message(&[
        p::bytes(1, chunk.id.as_bytes()),
        p::int32(2, chunk.offset as i32),
        p::int32(3, chunk.source.len() as i32),
        p::bytes(4, &p::buffer(bytes)),
        p::int32(5, sticker_wire_type(chunk.source)),
        p::bytes(6, chunk.recipient.as_bytes()),
        p::bytes(7, b"<gameext type=\"0\" content=\"0\" ></gameext>"),
        p::bytes(9, chunk.client_id.as_bytes()),
    ])?;
    p::message(&[p::bytes(1, base), p::int32(2, 1), p::bytes(3, &item)])
}
/// Validated progress. A server ID alone does not establish final acceptance.
pub struct StickerSendAcknowledgement {
    /// Exact acknowledged next offset within this owned source.
    pub next_offset: u32,
    /// Nonzero 64-bit server identity, required on the complete acknowledgement.
    pub server_id: Option<String>,
}
/// Validate cardinality, returns, identity, total and source range correlation.
/// Retain raw bytes before calling. A decoding failure leaves submission uncertain.
pub fn decode_sticker_send_acknowledgement(
    raw: &[u8],
    chunk: &StickerSendChunk<'_>,
) -> Result<StickerSendAcknowledgement> {
    StickerChunkSize::Standard.decode_acknowledgement(raw, chunk)
}
fn decode_ack(
    raw: &[u8],
    chunk: &StickerSendChunk<'_>,
    size: StickerChunkSize,
) -> Result<StickerSendAcknowledgement> {
    let fields = p::decode(raw)?;
    ensure!(p::base_code(&fields)? == 0, "sticker_send_rejected");
    ensure!(
        p::scalar(&fields, 2)? == 1 && fields.iter().filter(|f| f.number == 3).count() == 1,
        "sticker_send_reply_mismatch"
    );
    let item = p::decode(p::data(&fields, 3)?)?;
    ensure!(p::scalar(&item, 1)? == 0, "sticker_send_rejected");
    let next = u32::try_from(p::scalar(&item, 2)?)?;
    let total = u32::try_from(p::scalar(&item, 3)?)?;
    let identity = std::str::from_utf8(p::data(&item, 4)?)?;
    let _legacy = u32::try_from(p::scalar(&item, 5)?)?;
    ensure!(
        identity.eq_ignore_ascii_case(chunk.id)
            && total as usize == chunk.source.len()
            && next <= total
            && next >= chunk.offset,
        "sticker_send_reply_mismatch"
    );
    if !chunk.probe {
        ensure!(
            next > chunk.offset
                && next as usize <= (chunk.offset as usize + size.bytes()).min(chunk.source.len()),
            "sticker_send_reply_mismatch"
        );
    }
    let server_id = match p::optional(&item, 6)? {
        Some(p::Value::Varint(id)) if *id > 0 => Some(id.to_string()),
        None | Some(p::Value::Varint(0)) => None,
        _ => anyhow::bail!("sticker_send_reply_mismatch"),
    };
    if next == total {
        server_id
            .as_ref()
            .context("sticker_send_final_id_missing")?;
    }
    Ok(StickerSendAcknowledgement {
        next_offset: next,
        server_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independently_encoded_probe_and_final_match_field_boundaries() {
        let base = hex::decode("0a0010011a0664657669636520012a056c696e75783000").unwrap();
        let mut chunk = StickerSendChunk {
            id: "900150983cd24fb0d6963f7d28e17f72",
            recipient: "peer",
            client_id: "intent-1",
            source: b"abc",
            offset: 0,
            probe: true,
        };
        assert_eq!(hex::encode(sticker_send_body(&base,&chunk,StickerChunkSize::Standard).unwrap()),"0a170a0010011a0664657669636520012a056c696e7578300010011a690a2039303031353039383363643234666230643639363366376432386531376637321000180322040800120028023204706565723a293c67616d6565787420747970653d22302220636f6e74656e743d223022203e3c2f67616d656578743e4a08696e74656e742d31");
        chunk.probe = false;
        assert_eq!(hex::encode(sticker_send_body(&base,&chunk,StickerChunkSize::Standard).unwrap()),"0a170a0010011a0664657669636520012a056c696e7578300010011a6c0a2039303031353039383363643234666230643639363366376432386531376637321000180322070803120361626328023204706565723a293c67616d6565787420747970653d22302220636f6e74656e743d223022203e3c2f67616d656578743e4a08696e74656e742d31");
    }

    #[test]
    fn wire_type_matches_official_format_codes_for_each_sticker_format() {
        let base = hex::decode("0a0010011a0664657669636520012a056c696e75783000").unwrap();
        let cases: &[(&[u8], i32)] = &[
            (b"\x89PNG\r\n\x1a\nrest", 1),
            (b"GIF89arest", 2),
            (b"\xff\xd8\xff\xe0rest", 5),
            (b"wxgf\x12\x00\x02rest", 2),
        ];
        for &(source, expected_type) in cases {
            assert_eq!(sticker_wire_type(source), expected_type);
            let chunk = StickerSendChunk {
                id: "900150983cd24fb0d6963f7d28e17f72",
                recipient: "peer",
                client_id: "intent-1",
                source,
                offset: 0,
                probe: true,
            };
            let encoded = sticker_send_body(&base, &chunk, StickerChunkSize::Standard).unwrap();
            let outer = p::decode(&encoded).unwrap();
            let item = p::decode(p::data(&outer, 3).unwrap()).unwrap();
            assert_eq!(p::scalar(&item, 5).unwrap(), expected_type as u64);
        }
    }
    #[test]
    fn long_link_and_short_link_continue_from_the_confirmed_offset() {
        use StickerChunkSize::{LongLink, Standard};
        let source: Vec<u8> = (0..140_000).map(|i| (i % 251) as u8).collect();
        for (size, offset, probe, len) in [
            (Standard, 0, false, 8192),
            (LongLink, 0, true, 0),
            (LongLink, 0, false, 131072),
            (LongLink, 4096, false, 131072),
            (LongLink, 131072, false, 8928),
            (Standard, 131072, false, 8192),
            (LongLink, 139264, false, 736),
        ] {
            let chunk = StickerSendChunk {
                id: "900150983cd24fb0d6963f7d28e17f72",
                recipient: "peer",
                client_id: "intent-1",
                source: &source,
                offset: offset as u32,
                probe,
            };
            let encoded = sticker_send_body(b"base", &chunk, size).unwrap();
            let outer = p::decode(&encoded).unwrap();
            let item = p::decode(p::data(&outer, 3).unwrap()).unwrap();
            assert_eq!(p::scalar(&item, 2).unwrap(), offset as u64);
            assert_eq!(p::scalar(&item, 3).unwrap(), 140000);
            let buf = p::decode(p::data(&item, 4).unwrap()).unwrap();
            assert_eq!(p::scalar(&buf, 1).unwrap(), len as u64);
            assert_eq!(p::data(&buf, 2).unwrap(), &source[offset..offset + len]);
        }
    }

    #[test]
    fn incomplete_progress_is_not_acceptance_and_ranges_cannot_fast_forward() {
        let source = vec![b'a'; 131073];
        let mut chunk = StickerSendChunk {
            id: "b7652d9bca37038c342cc0c492dd70f9",
            recipient: "peer",
            client_id: "intent-1",
            source: &source,
            offset: 0,
            probe: true,
        };
        let reply = |next, server| {
            p::message(&[
                p::bytes(1, &p::int32(1, 0)),
                p::int32(2, 1),
                p::bytes(
                    3,
                    &p::message(&[
                        p::int32(1, 0),
                        p::uint(2, next),
                        p::uint(3, 131073),
                        p::bytes(4, chunk.id.as_bytes()),
                        p::uint(5, 1),
                        p::uint(6, server),
                    ])
                    .unwrap(),
                ),
            ])
            .unwrap()
        };
        assert_eq!(
            decode_sticker_send_acknowledgement(&reply(0, 42), &chunk)
                .unwrap()
                .next_offset,
            0
        );
        chunk.probe = false;
        assert!(decode_sticker_send_acknowledgement(&reply(8193, 42), &chunk).is_err());
        assert_eq!(
            decode_sticker_send_acknowledgement(&reply(8192, 42), &chunk)
                .unwrap()
                .next_offset,
            8192
        );
        let large = StickerChunkSize::LongLink;
        // Hand-encoded protobuf: one successful item, next=131072, total=131073,
        // the fixture MD5 as ASCII, legacy flag 1 and no final server ID.
        let progress = hex::decode(concat!(
            "0a02080010011a30080010808008188180082220",
            "6237363532643962636133373033386333343263633063343932646437306639",
            "28013000"
        ))
        .unwrap();
        assert_eq!(
            large
                .decode_acknowledgement(&progress, &chunk)
                .unwrap()
                .next_offset,
            131072
        );
        assert!(decode_sticker_send_acknowledgement(&progress, &chunk).is_err());
        assert!(large
            .decode_acknowledgement(&reply(131073, 42), &chunk)
            .is_err());
        for next in [8192, 131072] {
            let ack = large
                .decode_acknowledgement(&reply(next, 0), &chunk)
                .unwrap();
            assert_eq!(u64::from(ack.next_offset), next);
        }
        chunk.offset = 131072;
        assert!(large
            .decode_acknowledgement(&reply(131072, 0), &chunk)
            .is_err());
        assert!(large
            .decode_acknowledgement(&reply(131073, 0), &chunk)
            .is_err());
        assert!(decode_sticker_send_acknowledgement(&reply(131073, 0), &chunk).is_err());
        assert_eq!(
            decode_sticker_send_acknowledgement(&reply(131073, u64::MAX), &chunk)
                .unwrap()
                .server_id
                .as_deref(),
            Some("18446744073709551615")
        );
    }
}
