//! Compressed message columns (`message_content` and `source` with
//! `WCDB_CT_*` = 4).
use crate::{ProfileError, RawFields, Result, SqlValue};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::io::Read;

const MAX_BYTES: usize = 4 * 1024 * 1024;
const FRAME_MAGIC: [u8; 4] = [0x28, 0xb5, 0x2f, 0xfd];
/// Each compressible message column with the column that marks it compressed.
pub(crate) const COMPRESSIBLE: [(&str, &str); 2] = [
    ("message_content", "WCDB_CT_message_content"),
    ("source", "WCDB_CT_source"),
];

/// Compress a value into one Zstandard frame that states its uncompressed
/// size. WCDB, the official client's database library, allocates its output
/// from that size and fails the whole query on a frame without it, so a
/// streaming encoder, which doesn't know the size, must not be used here.
pub(crate) fn compress(bytes: &[u8]) -> Result<Vec<u8>> {
    if bytes.len() > MAX_BYTES {
        return Err(ProfileError::ResourceLimit);
    }
    zstd::bulk::compress(bytes, 3).map_err(|_| ProfileError::InvalidMetadata)
}

/// WCDB compression state 4 observed on the supported fields. Compression is
/// independent of media type; raw protocol bytes stay in the durable sidecar.
pub fn compressed_profile_field(bytes: &[u8]) -> Result<SqlValue> {
    Ok(SqlValue::Blob(STANDARD.encode(compress(bytes)?)))
}

/// Whether the bytes are a frame whose header leaves the content size out.
pub(crate) fn lacks_size(frame: &[u8]) -> bool {
    matches!(zstd::zstd_safe::get_frame_content_size(frame), Ok(None))
}

/// The content of a frame, with or without a stated size. `None` when the
/// bytes are not a complete frame or hold more than a profile field may.
pub(crate) fn decompress(frame: &[u8]) -> Option<Vec<u8>> {
    if !frame.starts_with(&FRAME_MAGIC) {
        return None;
    }
    let mut content = Vec::new();
    zstd::stream::read::Decoder::new(frame)
        .ok()?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut content)
        .ok()?;
    (content.len() <= MAX_BYTES).then_some(content)
}

/// Whether a stored message row holds the wanted fields. Two compressed values
/// are equal when their contents are: rows saved by older versions have frames
/// without a size, and another writer may compress the same text differently.
pub(crate) fn same_message_fields(stored: &RawFields, wanted: &RawFields) -> bool {
    stored.len() == wanted.len()
        && wanted.iter().all(|(name, value)| {
            let Some(old) = stored.get(name) else {
                return false;
            };
            old == value
                || COMPRESSIBLE
                    .iter()
                    .any(|(column, flag)| name == column && is_compressed(wanted, flag))
                    && same_content(old, value)
        })
}

fn is_compressed(fields: &RawFields, flag: &str) -> bool {
    matches!(fields.get(flag), Some(SqlValue::Integer(state)) if state == "4")
}

fn same_content(left: &SqlValue, right: &SqlValue) -> bool {
    let content = |value: &SqlValue| match value {
        SqlValue::Blob(encoded) => STANDARD
            .decode(encoded)
            .ok()
            .and_then(|bytes| decompress(&bytes)),
        _ => None,
    };
    content(left).is_some_and(|left| Some(left) == content(right))
}

#[cfg(test)]
#[path = "compression_writers_tests.rs"]
mod writers_tests;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const SOURCE: &str = concat!(
        "<msgsource><alnode><fr>1</fr></alnode>",
        "<signature>N0_V1_example|v1_example</signature>",
        "<tmp_node><publisher-id></publisher-id></tmp_node></msgsource>"
    );
    /// `SOURCE` and `synthetic message ` × 20, each compressed by a separate
    /// libzstd's one-shot `ZSTD_compress` at level 3, called from C bindings. Our
    /// own frames may differ from these after the header with another version.
    const SOURCE_FRAME: &str = concat!(
        "28b52ffd2093fd0200f2c4111880b53a2036db924c5b71acc57e7528e52215809430306384",
        "99d7a3045e40ab65c4571e83cf0706bb1e33822da42803a1cb119a9654e795519e28a3eb1e",
        "d796b9eec1d1756af607000bb365a90d90d92b57e31db55b2e056fc4cc03"
    );
    const REPEATED_FRAME: &str =
        "28b52ffd606800cd00009073796e746865746963206d657373616765200100a64a9d61";

    fn fields(content: SqlValue, state: &str) -> RawFields {
        RawFields::from([
            ("message_content".into(), content),
            (
                "WCDB_CT_message_content".into(),
                SqlValue::Integer(state.into()),
            ),
        ])
    }

    /// The frame older versions wrote: complete, but without its content size.
    #[expect(clippy::disallowed_methods)]
    pub(crate) fn frame_without_size(content: &[u8]) -> Vec<u8> {
        let frame = zstd::stream::encode_all(content, 3).unwrap();
        assert_eq!(stated_size(&frame), None);
        frame
    }

    fn stated_size(frame: &[u8]) -> Option<u64> {
        zstd::zstd_safe::get_frame_content_size(frame).unwrap()
    }

    #[test]
    fn a_compressed_field_has_the_header_a_one_shot_encoder_writes() {
        let repeated = "synthetic message ".repeat(20);
        // Magic number, descriptor and content size: one byte for a size below
        // 256, two above.
        for (content, expected, header) in
            [(SOURCE, SOURCE_FRAME, 6), (&repeated, REPEATED_FRAME, 7)]
        {
            let expected = hex::decode(expected).unwrap();
            assert_eq!(decompress(&expected).unwrap(), content.as_bytes());
            let frame = compress(content.as_bytes()).unwrap();
            assert_eq!(frame[..header], expected[..header]);
            assert_eq!(stated_size(&frame), Some(content.len() as u64));
            assert_eq!(decompress(&frame).unwrap(), content.as_bytes());
        }
    }

    #[test]
    fn every_size_of_content_is_stated() {
        for length in [0, 1, 255, 256, 65_791, 65_792, MAX_BYTES] {
            let frame = compress(&vec![b'x'; length]).unwrap();
            assert_eq!(stated_size(&frame), Some(length as u64), "{length} bytes");
        }
        assert!(matches!(
            compress(&vec![b'x'; MAX_BYTES + 1]),
            Err(ProfileError::ResourceLimit)
        ));
    }

    #[test]
    fn rows_match_by_content_only_when_the_field_is_compressed() {
        let blob = |bytes: &[u8]| SqlValue::Blob(STANDARD.encode(bytes));
        let older = blob(&frame_without_size(SOURCE.as_bytes()));
        let current = compressed_profile_field(SOURCE.as_bytes()).unwrap();
        let other = compressed_profile_field(b"other").unwrap();
        assert_ne!(older, current);
        let wanted = fields(current.clone(), "4");
        assert!(same_message_fields(&fields(older.clone(), "4"), &wanted));
        assert!(!same_message_fields(&fields(other, "4"), &wanted));
        assert!(!same_message_fields(&fields(blob(b"broken"), "4"), &wanted));
        assert!(!same_message_fields(&fields(older.clone(), "0"), &wanted));
        assert!(!same_message_fields(
            &fields(older, "0"),
            &fields(current, "0")
        ));
        assert!(!same_message_fields(&RawFields::new(), &wanted));
    }
}
