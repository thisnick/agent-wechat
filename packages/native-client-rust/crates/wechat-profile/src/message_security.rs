//! What WeChat's safety check says about a message. The official client saves
//! it with the message in `packed_info_data` (field 8), next to a transcript
//! and a translation.
use crate::{
    message_results::{bytes_field, change_packed_info, embedded, number_field, replace},
    projection::{proto_chunks, proto_var, MAX_PROTO_BYTES},
    KeyFile, Message, ProfileError, ProfileLocation, Result, SourceMessageId, WriteOptions,
};

/// The field of `packed_info_data` that holds the safety check.
const SECURITY: u64 = 8;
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
/// own and is named after the element that carries it; `None` when WeChat
/// didn't send it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct MessageSecurity {
    /// `bubble-type`.
    pub bubble_type: Option<u32>,
    /// `preview-type`.
    pub preview_type: Option<u32>,
    /// `fr-type`.
    pub fr_type: Option<u32>,
    /// `risk-file-flag`.
    pub risk_file_flag: Option<u32>,
    /// `risk-file-md5-list`.
    pub risk_file_md5_list: Option<String>,
    /// `risk-warning-url`.
    pub risk_warning_url: Option<String>,
    /// `fold-reduce`.
    pub fold_reduce: Option<u32>,
    /// `block-range`.
    pub block_range: Option<u32>,
    /// `unread-media-expired`.
    pub unread_media_expired: Option<u32>,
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
        let number = || -> Result<Option<u32>> {
            if chunk.wire != 0 {
                return Err(ProfileError::InvalidMetadata);
            }
            Ok(u32::try_from(proto_var(chunk.value, &mut 0)?).ok())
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
    let mut saved = embedded(packed, SECURITY)?;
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
            saved = replace(&saved, field, &number_field(field, value.into()))?;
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
/// Changes only `packed_info_data` of that row. Applying the same result again
/// changes nothing. Returns `false`, and writes nothing, when the row is gone
/// or holds a system or recall notice.
pub fn apply_message_security(
    location: &ProfileLocation,
    keys: &KeyFile,
    source: &SourceMessageId,
    change: &MessageSecurity,
    options: &WriteOptions,
) -> Result<bool> {
    change_packed_info(location, keys, source, options, |packed| {
        updated(packed, change)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Every byte string is written out by hand from the official client's
    // field layout: `42` starts the safety check.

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
            b"\x40\x01".as_slice(),         // a number where the check is
            b"\x42\x05\x38\x01".as_slice(), // a length past the end
        ] {
            assert!(updated(damaged, &folded()).is_err());
            assert!(security(damaged).is_err());
        }
        // Text where a number is.
        assert!(security(b"\x42\x02\x3a\x00").is_err());
    }
}
