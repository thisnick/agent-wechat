//! What WeChat's safety check says about a message. The official Linux client
//! saves it with the message in `packed_info_data` (field 8), next to a
//! transcript and a translation.
use crate::{
    message_results::{bytes_field, change_packed_info, embedded, number_field, replace},
    projection::{proto_chunks, proto_var, MAX_PROTO_BYTES},
    KeyFile, Message, ProfileError, ProfileLocation, Result, SourceMessageId, WriteOptions,
};

/// The field of `packed_info_data` that holds the safety check.
pub(crate) const SECURITY: u64 = 8;
const BUBBLE_TYPE: u64 = 1;
const PREVIEW_TYPE: u64 = 2;
const FR_TYPE: u64 = 3;
const RISK_FILE_FLAG: u64 = 4;
const RISK_FILE_MD5_LIST: u64 = 5;
const RISK_WARNING_URL: u64 = 6;
const FOLD_REDUCE: u64 = 7;
const BLOCK_RANGE: u64 = 8;
const UNREAD_MEDIA_EXPIRED: u64 = 9;

/// The result of WeChat's safety check of a message. Each value is WeChat's
/// own signed 32-bit integer or string, named after the element that carries
/// it; `None` when WeChat didn't send it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct MessageSecurity {
    /// `bubble-type`.
    pub bubble_type: Option<i32>,
    /// `preview-type`.
    pub preview_type: Option<i32>,
    /// `fr-type`.
    pub fr_type: Option<i32>,
    /// `risk-file-flag`.
    pub risk_file_flag: Option<i32>,
    /// `risk-file-md5-list`.
    pub risk_file_md5_list: Option<String>,
    /// `risk-warning-url`.
    pub risk_warning_url: Option<String>,
    /// `fold-reduce`.
    pub fold_reduce: Option<i32>,
    /// `block-range`.
    pub block_range: Option<i32>,
    /// `unread-media-expired`.
    pub unread_media_expired: Option<i32>,
}

fn security(packed: &[u8]) -> Result<Option<MessageSecurity>> {
    if !proto_chunks(packed)?
        .iter()
        .any(|chunk| chunk.field == SECURITY)
    {
        return Ok(None);
    }
    let saved = embedded(packed, SECURITY)?;
    let mut found = MessageSecurity::default();
    for chunk in proto_chunks(&saved)? {
        let number = || -> Result<Option<i32>> {
            if chunk.wire != 0 {
                return Err(ProfileError::InvalidMetadata);
            }
            let raw = proto_var(chunk.value, &mut 0)?;
            let value = i32::try_from(raw as i64).map_err(|_| ProfileError::InvalidMetadata)?;
            Ok(Some(value))
        };
        let text = || -> Result<Option<String>> {
            let value = (chunk.wire == 2).then(|| std::str::from_utf8(chunk.value).ok());
            let value = value.flatten().ok_or(ProfileError::InvalidMetadata)?;
            Ok(Some(value.into()))
        };
        match chunk.field {
            BUBBLE_TYPE => found.bubble_type = number()?,
            PREVIEW_TYPE => found.preview_type = number()?,
            FR_TYPE => found.fr_type = number()?,
            RISK_FILE_FLAG => found.risk_file_flag = number()?,
            RISK_FILE_MD5_LIST => found.risk_file_md5_list = text()?,
            RISK_WARNING_URL => found.risk_warning_url = text()?,
            FOLD_REDUCE => found.fold_reduce = number()?,
            BLOCK_RANGE => found.block_range = number()?,
            UNREAD_MEDIA_EXPIRED => found.unread_media_expired = number()?,
            _ => {}
        }
    }
    Ok(Some(found))
}

/// The column with the values of `change` saved in it. Values it doesn't have
/// stay, as when the official client merges a later check into an earlier one.
fn updated(packed: &[u8], change: &MessageSecurity) -> Result<Vec<u8>> {
    // Reject damaged field-8 subfields before mutating the column.
    let _ = security(packed)?;
    let mut saved = embedded(packed, SECURITY)?;
    if *change == MessageSecurity::default() {
        return Ok(packed.to_vec());
    }
    for (field, value) in [
        (BUBBLE_TYPE, change.bubble_type),
        (PREVIEW_TYPE, change.preview_type),
        (FR_TYPE, change.fr_type),
        (RISK_FILE_FLAG, change.risk_file_flag),
        (FOLD_REDUCE, change.fold_reduce),
        (BLOCK_RANGE, change.block_range),
        (UNREAD_MEDIA_EXPIRED, change.unread_media_expired),
    ] {
        if let Some(value) = value {
            let encoded = number_field(field, i64::from(value) as u64);
            saved = replace(&saved, field, &encoded)?;
        }
    }
    for (field, value) in [
        (RISK_FILE_MD5_LIST, &change.risk_file_md5_list),
        (RISK_WARNING_URL, &change.risk_warning_url),
    ] {
        if let Some(value) = value {
            saved = replace(&saved, field, &bytes_field(field, value.as_bytes()))?;
        }
    }
    let changed = replace(packed, SECURITY, &bytes_field(SECURITY, &saved))?;
    // A longer column couldn't be read again.
    if changed.len() > MAX_PROTO_BYTES {
        return Err(ProfileError::ResourceLimit);
    }
    Ok(changed)
}

impl Message {
    /// The result of WeChat's safety check saved with this message, by the
    /// official client or by [`apply_message_security`]. `None` when there is
    /// none or it can't be read.
    pub fn saved_security(&self) -> Option<MessageSecurity> {
        let packed = crate::media_groups::packed_info(&self.raw_fields)?;
        security(&packed).ok().flatten()
    }
}

/// Save the result of WeChat's safety check with the message `source`, as the
/// official client does. Values that `change` doesn't have stay as they are.
///
/// Changes only `packed_info_data` of that row. Returns `true` when the column
/// changed, and `false` (writing nothing) when the row is gone, holds a system
/// or recall notice, or already carries the same values.
pub fn apply_message_security(
    location: &ProfileLocation,
    keys: &KeyFile,
    source: &SourceMessageId,
    change: &MessageSecurity,
    options: &WriteOptions,
) -> Result<bool> {
    let (_, wrote) = change_packed_info(location, keys, source, options, |packed| {
        updated(packed, change)
    })?;
    Ok(wrote)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DecodeState, DecodedField, RawFields, SqlValue};
    use base64::{engine::general_purpose::STANDARD, Engine};

    // Every byte string is written out by hand from the official client's
    // proto2 field layout: `42` starts field 8 (length-delimited).

    /// Endpoints and field 11, as in a new text row.
    const PLAIN: &[u8] = b"\x08\x07\x10\x09\x58\x00";
    const FOLDED: &[u8] = b"\x08\x07\x10\x09\x42\x08\x20\x00\x32\x00\x38\x01\x40\x00\x58\x00";

    fn folded() -> MessageSecurity {
        MessageSecurity {
            risk_file_flag: Some(0),
            risk_warning_url: Some(String::new()),
            fold_reduce: Some(1),
            block_range: Some(0),
            ..Default::default()
        }
    }

    #[test]
    fn a_check_is_written_and_read_in_the_official_layout() {
        assert_eq!(updated(PLAIN, &folded()).unwrap(), FOLDED);
        assert_eq!(updated(FOLDED, &folded()).unwrap(), FOLDED);
        assert_eq!(security(FOLDED).unwrap(), Some(folded()));
        assert_eq!(security(PLAIN).unwrap(), None);
        assert_eq!(security(b"").unwrap(), None);
        assert_eq!(updated(PLAIN, &MessageSecurity::default()).unwrap(), PLAIN);

        let every =
            b"\x42\x14\x08\x01\x10\x02\x18\x03\x20\x04\x2a\x01a\x32\x01b\x38\x07\x40\x08\x48\x09";
        let expected = MessageSecurity {
            bubble_type: Some(1),
            preview_type: Some(2),
            fr_type: Some(3),
            risk_file_flag: Some(4),
            risk_file_md5_list: Some("a".into()),
            risk_warning_url: Some("b".into()),
            fold_reduce: Some(7),
            block_range: Some(8),
            unread_media_expired: Some(9),
        };
        assert_eq!(security(every).unwrap(), Some(expected.clone()));
        assert_eq!(updated(b"", &expected).unwrap(), every);
    }

    #[test]
    fn negative_int32_uses_protobuf_sign_extended_varint() {
        // Proto2 `int32` encodes negative values as 10-byte two's-complement varints.
        let negative_one = b"\x42\x0b\x38\xff\xff\xff\xff\xff\xff\xff\xff\xff\x01";
        let expected_one = MessageSecurity {
            fold_reduce: Some(-1),
            ..Default::default()
        };
        assert_eq!(security(negative_one).unwrap(), Some(expected_one.clone()));
        assert_eq!(updated(b"", &expected_one).unwrap(), negative_one);

        let min_i32 = b"\x42\x0b\x38\x80\x80\x80\x80\xf8\xff\xff\xff\xff\x01";
        let expected_min = MessageSecurity {
            fold_reduce: Some(i32::MIN),
            ..Default::default()
        };
        assert_eq!(security(min_i32).unwrap(), Some(expected_min.clone()));
        assert_eq!(updated(b"", &expected_min).unwrap(), min_i32);
    }

    #[test]
    fn repeated_field_8_chunks_merge_on_read_and_write() {
        // Two separate field-8 chunks surrounding field 11.
        let split = b"\x42\x02\x20\x04\x58\x00\x42\x02\x38\x01";
        assert_eq!(
            security(split).unwrap(),
            Some(MessageSecurity {
                risk_file_flag: Some(4),
                fold_reduce: Some(1),
                ..Default::default()
            })
        );
        let merged = updated(
            split,
            &MessageSecurity {
                block_range: Some(2),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(merged, b"\x42\x06\x20\x04\x38\x01\x40\x02\x58\x00");
    }

    #[test]
    fn a_later_check_keeps_the_values_it_does_not_have() {
        let unfolded = MessageSecurity {
            fold_reduce: Some(0),
            ..Default::default()
        };
        // Field 100 is one nobody knows.
        let saved = b"\x2a\x04\x08\x03\x12\x00\x42\x07\x20\x04\x38\x01\xa0\x06\x05\x58\x00";
        assert_eq!(
            updated(saved, &unfolded).unwrap(),
            b"\x2a\x04\x08\x03\x12\x00\x42\x07\x20\x04\x38\x00\xa0\x06\x05\x58\x00"
        );
    }

    #[test]
    fn a_column_that_cannot_be_read_is_not_changed() {
        for damaged in [
            b"\x40\x01".as_slice(),                         // a number where field 8 is
            b"\x42\x05\x38\x01".as_slice(),                 // a length past the end
            b"\x42\x02\x3a\x00".as_slice(),                 // text where a number is
            b"\x42\x03\x32\x01\xff".as_slice(),             // invalid UTF-8 in URL
            b"\x42\x06\x38\x80\x80\x80\x80\x08".as_slice(), // out-of-range int32 (0x80000000)
            b"\x42\x06\x38\xff\xff\xff\xff\x0f".as_slice(), // non-sign-extended u32::MAX
        ] {
            assert!(
                matches!(security(damaged), Err(ProfileError::InvalidMetadata)),
                "{damaged:?}"
            );
            assert!(
                matches!(
                    updated(
                        damaged,
                        &MessageSecurity {
                            block_range: Some(0),
                            ..Default::default()
                        }
                    ),
                    Err(ProfileError::InvalidMetadata)
                ),
                "{damaged:?}"
            );
        }
    }

    #[test]
    fn oversized_column_returns_resource_limit() {
        let huge = MessageSecurity {
            risk_warning_url: Some("a".repeat(MAX_PROTO_BYTES)),
            ..Default::default()
        };
        assert!(matches!(
            updated(PLAIN, &huge),
            Err(ProfileError::ResourceLimit)
        ));
    }

    #[test]
    fn message_saved_security_reads_valid_column_and_ignores_missing_or_damaged() {
        let make = |packed: Option<&[u8]>| {
            let mut raw_fields = RawFields::new();
            if let Some(bytes) = packed {
                raw_fields.insert(
                    "packed_info_data".into(),
                    SqlValue::Blob(STANDARD.encode(bytes)),
                );
            }
            let empty = DecodedField {
                text: None,
                state: DecodeState::Null,
                compression_flag: None,
            };
            Message {
                id: SourceMessageId {
                    database: "message/message_0.db".into(),
                    table: "Msg_0123456789abcdef0123456789abcdef".into(),
                    local_id: "1".into(),
                },
                server_message_id: Some("1".into()),
                server_id_signed: Some("1".into()),
                peer: Some("peer".into()),
                sender: Some("peer".into()),
                outgoing: Some(false),
                message_type: 1,
                local_type: "1".into(),
                create_time: 100,
                sort_seq: Some("100000".into()),
                content: DecodedField {
                    text: Some("hi".into()),
                    state: DecodeState::Utf8,
                    compression_flag: Some(0),
                },
                source: empty,
                raw_fields,
            }
        };
        assert_eq!(make(Some(FOLDED)).saved_security(), Some(folded()));
        assert_eq!(make(Some(PLAIN)).saved_security(), None);
        assert_eq!(make(None).saved_security(), None);
        assert_eq!(make(Some(b"\x42\x02\x3a\x00")).saved_security(), None);
    }

    #[test]
    fn apply_updates_link_rows_skips_system_rows_and_reports_idempotence() {
        let directory = tempfile::tempdir().unwrap();
        let table = "Msg_0123456789abcdef0123456789abcdef";
        let folder = directory.path().join("account/db_storage/message");
        std::fs::create_dir_all(&folder).unwrap();
        let db = rusqlite::Connection::open(folder.join("message_0.db")).unwrap();
        db.execute_batch(include_str!("layout/message_0.db.sql"))
            .unwrap();
        db.execute_batch(
            &include_str!("layout/conversation.sql").replace("__MESSAGE_TABLE__", table),
        )
        .unwrap();
        let link_local_type: i64 = (5_i64 << 32) | 49;
        for (kind, packed) in [
            (link_local_type, Some(PLAIN)),
            (10_000_i64, Some(PLAIN)),
            (10_002_i64, Some(PLAIN)),
        ] {
            db.execute(
                &format!(
                    "INSERT INTO {table}(server_id,local_type,packed_info_data) VALUES(7,?1,?2)"
                ),
                rusqlite::params![kind, packed],
            )
            .unwrap();
        }
        let location = ProfileLocation::new(directory.path().join("account")).unwrap();
        let keys = KeyFile::empty("account");
        let options = WriteOptions {
            exclusive_ownership_confirmed: true,
            allow_plaintext: true,
            durable_intent_id: "synthetic".into(),
        };
        let source = |local_id: &str| SourceMessageId {
            database: "message/message_0.db".into(),
            table: table.into(),
            local_id: local_id.into(),
        };
        assert!(
            apply_message_security(&location, &keys, &source("1"), &folded(), &options).unwrap()
        );
        // Applying the same check again writes nothing and returns false.
        assert!(
            !apply_message_security(&location, &keys, &source("1"), &folded(), &options).unwrap()
        );
        // System/recalled rows and missing rows are untouched.
        assert!(
            !apply_message_security(&location, &keys, &source("2"), &folded(), &options).unwrap()
        );
        assert!(
            !apply_message_security(&location, &keys, &source("3"), &folded(), &options).unwrap()
        );
        assert!(
            !apply_message_security(&location, &keys, &source("4"), &folded(), &options).unwrap()
        );
    }
}
