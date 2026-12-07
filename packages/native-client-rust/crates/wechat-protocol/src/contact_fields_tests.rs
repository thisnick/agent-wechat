use super::*;

fn record(username: &str, raw: &[u8]) -> ContactRecord {
    ContactRecord {
        username: username.into(),
        nickname: None,
        remark: None,
        alias: None,
        large_avatar_url: None,
        small_avatar_url: None,
        raw: raw.to_vec(),
    }
}

// Byte strings below are written out by hand from the documented field
// layout, not produced by our protobuf encoder.

#[test]
fn deleted_contact_reads_the_nested_username_and_checks_fields_two_and_three() {
    // {1: {1: "synthetic"}, 2: 1, 3: 1}
    let payload = b"\x0a\x0b\x0a\x09synthetic\x10\x01\x18\x01";
    assert_eq!(decode_deleted_contact(payload).unwrap(), "synthetic");
    // Field 1 not a nested message.
    assert!(decode_deleted_contact(b"\x0a\x0anot nested").is_err());
    // Field 2 as bytes instead of a varint.
    assert!(decode_deleted_contact(b"\x0a\x0b\x0a\x09synthetic\x12\x01x").is_err());
    // Field 3 above 32 bits.
    assert!(decode_deleted_contact(b"\x0a\x0b\x0a\x09synthetic\x18\x80\x80\x80\x80\x10").is_err());
    // Empty username.
    assert!(decode_deleted_contact(b"\x0a\x02\x0a\x00").is_err());
}

#[test]
fn mute_and_pin_read_only_understood_masks() {
    // {1: {1: "peer"}, 7: 0xa00, 8: 0xa00}: direct chat muted and pinned.
    let both = b"\x0a\x06\x0a\x04peer\x38\x80\x14\x40\x80\x14";
    assert_eq!(
        contact_mute_patch(&record("peer", both)).unwrap(),
        Some(true)
    );
    assert_eq!(
        contact_pin_patch(&record("peer", both)).unwrap(),
        Some(true)
    );
    // Same bytes for a group: mute is not read from field 8, pin is ignored for 0xa00.
    assert_eq!(
        contact_mute_patch(&record("g@chatroom", both)).unwrap(),
        None
    );
    assert_eq!(
        contact_pin_patch(&record("g@chatroom", both)).unwrap(),
        None
    );
    // {1: {1: "peer"}, 7: 0x800, 8: 0}: unpinned; mute not covered by this mask.
    let unpin = b"\x0a\x06\x0a\x04peer\x38\x80\x10\x40\x00";
    assert_eq!(
        contact_pin_patch(&record("peer", unpin)).unwrap(),
        Some(false)
    );
    assert_eq!(contact_mute_patch(&record("peer", unpin)).unwrap(), None);
    // No mask at all.
    let bare = b"\x0a\x06\x0a\x04peer\x40\x80\x14";
    assert_eq!(contact_pin_patch(&record("peer", bare)).unwrap(), None);
    assert_eq!(contact_mute_patch(&record("peer", bare)).unwrap(), None);
}
