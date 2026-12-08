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

#[test]
fn contact_profile_extras_reads_literal_source_and_create_time_wire_bytes() {
    // {1: {1: "peer"}, 5: 2, 26: 9, 27: 17, 87: 1742774400}
    // Field 26 (Level=9) must be ignored in favor of field 27 (Source=17).
    let wire = hex::decode("0a060a04706565722802d00109d80111b80580c182bf06").unwrap();
    let extras = contact_profile_extras(&record("peer", &wire)).unwrap();
    assert_eq!(extras.sex, Some(2));
    assert_eq!(extras.source, Some(17));
    assert_eq!(extras.contact_create_time, Some(1_742_774_400));

    // When field 27 is absent, field 18 (AddContactScene=14) acts as fallback.
    // {1: {1: "peer"}, 18: 14, 26: 9}
    let fallback_wire = hex::decode("0a060a047065657290010ed00109").unwrap();
    let fallback = contact_profile_extras(&record("peer", &fallback_wire)).unwrap();
    assert_eq!(fallback.source, Some(14));
}

#[test]
fn contact_profile_extras_respects_controlled_flags_and_rejects_invalid_records() {
    let raw = p::message(&[
        p::bytes(1, &p::message(&[p::bytes(1, b"peer_friend")]).unwrap()),
        p::uint(5, 1),
        p::uint(7, u64::from(u32::MAX)),
        p::uint(8, 0x800000 | 0x1),
        p::bytes(19, b"Example Province"),
        p::bytes(20, b"Example City"),
        p::bytes(21, b"Example Bio"),
        p::uint(27, 17),
        p::bytes(38, b"CN"),
        p::uint(87, 1_742_774_400),
    ])
    .unwrap();
    let extras = contact_profile_extras(&record("peer_friend", &raw)).unwrap();
    assert_eq!(extras.sex, Some(1));
    assert_eq!(extras.province.as_deref(), Some("Example Province"));
    assert_eq!(extras.city.as_deref(), Some("Example City"));
    assert_eq!(extras.country.as_deref(), Some("CN"));
    assert_eq!(extras.signature.as_deref(), Some("Example Bio"));
    assert_eq!(extras.source, Some(17));
    assert_eq!(extras.contact_create_time, Some(1_742_774_400));
    assert_eq!(
        extras.friend_privacy,
        Some(crate::ContactPrivacySettings {
            chats_only: true,
            hide_my_posts: false,
            hide_their_posts: false,
        })
    );

    // Version-controlled fields 8, 27, 87 suppress friend_privacy, source(27), and create_time(87).
    let controlled_fields = p::message(&[
        p::bytes(1, &p::message(&[p::bytes(1, b"peer_friend")]).unwrap()),
        p::uint(7, u64::from(u32::MAX)),
        p::uint(8, 0x800000 | 0x1),
        p::uint(27, 17),
        p::uint(87, 1_742_774_400),
        p::bytes(
            89,
            &p::message(&[p::bytes(
                2,
                &p::message(&[
                    p::bytes(4, &p::message(&[p::uint(1, 8)]).unwrap()),
                    p::bytes(4, &p::message(&[p::uint(1, 27)]).unwrap()),
                    p::bytes(4, &p::message(&[p::uint(1, 87)]).unwrap()),
                ])
                .unwrap(),
            )])
            .unwrap(),
        ),
    ])
    .unwrap();
    let suppressed = contact_profile_extras(&record("peer_friend", &controlled_fields)).unwrap();
    assert_eq!(suppressed.friend_privacy, None);
    assert_eq!(suppressed.source, None);
    assert_eq!(suppressed.contact_create_time, None);

    // Reject groups and mismatched identities.
    assert!(contact_profile_extras(&record("g@chatroom", &raw)).is_err());
    assert!(contact_profile_extras(&record("other_peer", &raw)).is_err());
}
