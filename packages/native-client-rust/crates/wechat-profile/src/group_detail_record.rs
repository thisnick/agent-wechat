//! The pin list and versions a group's detail record holds.
//!
//! The official Linux 4.1.13.26 client keeps a group's pinned messages in
//! `contact.db` `chat_room_info_detail.ext_buffer_`, a plain protobuf message:
//! field 1 is the pin list as WeChat sent it, field 3 the latest known version
//! of the details and field 4 the version fetched last. It also holds local
//! state, such as the pins a member dismissed (field 7), which a refresh keeps.
use crate::projection::{proto_bytes, proto_chunks, var_out};
use crate::*;
use rusqlite::OptionalExtension;

const PIN_LIST: u64 = 1;
const LATEST_VERSION: u64 = 3;
const FETCHED_VERSION: u64 = 4;

/// Apply fetched group details to a saved `ext_buffer_` value: replace the pin
/// list and both versions, and keep every other field's bytes. `pin_list` is
/// the encoded list from WeChat; an empty one removes the saved list.
pub fn merge_group_detail_record(saved: &[u8], pin_list: &[u8], version: u32) -> Result<Vec<u8>> {
    let mut merged = Vec::with_capacity(saved.len() + pin_list.len() + 16);
    if !pin_list.is_empty() {
        proto_bytes(PIN_LIST, pin_list, &mut merged);
    }
    let chunks = proto_chunks(saved)?;
    let keep = |merged: &mut Vec<u8>, after_versions: bool| {
        for chunk in &chunks {
            let replaced = matches!(chunk.field, PIN_LIST | LATEST_VERSION | FETCHED_VERSION);
            if !replaced && (chunk.field > FETCHED_VERSION) == after_versions {
                merged.extend_from_slice(chunk.raw);
            }
        }
    };
    keep(&mut merged, false);
    for field in [LATEST_VERSION, FETCHED_VERSION] {
        var_out(field << 3, &mut merged);
        var_out(version.into(), &mut merged);
    }
    keep(&mut merged, true);
    Ok(merged)
}

/// The encoded pin list in a saved `ext_buffer_` value. Empty when it has none.
pub fn group_detail_pin_list(saved: &[u8]) -> Result<Vec<u8>> {
    let mut lists = proto_chunks(saved)?
        .into_iter()
        .filter(|chunk| chunk.field == PIN_LIST);
    match (lists.next(), lists.next()) {
        (None, _) => Ok(vec![]),
        (Some(list), None) if list.wire == 2 => Ok(list.value.to_vec()),
        _ => Err(ProfileError::InvalidMetadata),
    }
}

impl ProfileReader {
    /// A group's saved `chat_room_info_detail.ext_buffer_`, for
    /// [`group_detail_pin_list`] and [`merge_group_detail_record`]. Empty when
    /// the group's details were never saved.
    pub fn group_detail_record(&self, group: &str) -> Result<Vec<u8>> {
        let db = self.snapshot.open(self.role("contact.db", "groups")?)?;
        crate::known_tables::check_known_table(&db, "chat_room_info_detail")?;
        let saved = db
            .query_row(
                "SELECT ext_buffer_ FROM chat_room_info_detail WHERE username_=?1",
                [group],
                |row| row.get::<_, Option<Vec<u8>>>(0),
            )
            .optional()?;
        Ok(saved.flatten().unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hand-written, not produced by our encoder: a pin list, the unused
    /// fields 2 and 5, versions 6 and 5, a read time, a dismissed pin and an
    /// unknown field 20.
    #[rustfmt::skip]
    const SAVED: &[u8] = &[
        0x0a, 0x04, 0x0a, 0x02, 0x08, 0x04,
        0x10, 0x01,
        0x18, 0x06,
        0x20, 0x05,
        0x2a, 0x01, b'x',
        0x30, 0x2a,
        0x38, 0x03,
        0xa0, 0x01, 0x09,
    ];

    #[test]
    fn fetched_details_replace_only_the_pin_list_and_versions() {
        assert_eq!(
            group_detail_pin_list(SAVED).unwrap(),
            [0x0a, 0x02, 0x08, 0x04]
        );
        let merged = merge_group_detail_record(SAVED, &[0x0a, 0x02, 0x08, 0x07], 300).unwrap();
        #[rustfmt::skip]
        assert_eq!(merged, [
            0x0a, 0x04, 0x0a, 0x02, 0x08, 0x07,
            0x10, 0x01,
            0x18, 0xac, 0x02,
            0x20, 0xac, 0x02,
            0x2a, 0x01, b'x',
            0x30, 0x2a,
            0x38, 0x03,
            0xa0, 0x01, 0x09,
        ]);
        // Nothing pinned any more.
        let merged = merge_group_detail_record(&merged, &[], 7).unwrap();
        assert_eq!(merged[..6], [0x10, 0x01, 0x18, 0x07, 0x20, 0x07]);
        assert!(group_detail_pin_list(&merged).unwrap().is_empty());
        assert_eq!(
            merge_group_detail_record(&[], &[], 1).unwrap(),
            [0x18, 0x01, 0x20, 0x01]
        );
    }

    #[test]
    fn a_record_that_cannot_be_read_is_an_error() {
        // A length past the end, and a pin list that is a number.
        assert!(merge_group_detail_record(&[0x0a, 0x05, 0x00], &[], 1).is_err());
        assert!(group_detail_pin_list(&[0x08, 0x01]).is_err());
    }
}
