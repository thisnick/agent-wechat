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
fn field_controls_keep_each_entry_with_its_version_and_bytes() {
    // ModContact {89: {1: 2, 2: {1: 1, 2: 7, 3: 3, 4: {1: 10}, 4: {1: 11}, 4: {1: 12}},
    // 2: {1: 4, 2: 9, 3: 1, 4: {1: 87}}}}. The first entry has the shape the official
    // Linux 4.1.13.26 client saved in a contact's extra_buffer field 43 (remark fields
    // in group 1); the group and version numbers are made up.
    let first = hex::decode("0801100718032202080a2202080b2202080c").unwrap();
    let second = hex::decode("08041009180122020857").unwrap();
    let raw = hex::decode(concat!(
        "ca0522",
        "0802",
        "1212",
        "0801100718032202080a2202080b2202080c",
        "120a",
        "08041009180122020857"
    ))
    .unwrap();
    let controls = contact_field_controls(&raw).unwrap().unwrap();
    assert_eq!(controls.len(), 2);
    assert_eq!(
        (
            controls[0].group_id,
            controls[0].version,
            &controls[0].fields[..]
        ),
        (1, 7, &[10, 11, 12][..])
    );
    assert_eq!(controls[0].raw, first);
    assert_eq!(
        (
            controls[1].group_id,
            controls[1].version,
            &controls[1].fields[..]
        ),
        (4, 9, &[87][..])
    );
    assert_eq!(controls[1].raw, second);
    assert_eq!(controlled_contact_fields(&raw).unwrap(), [10, 11, 12, 87]);
}

#[test]
fn field_controls_read_like_linux_and_reject_only_malformed_lists() {
    // {2: {1: "x"}}: a ModContact without field 89.
    assert_eq!(
        contact_field_controls(&hex::decode("12030a0178").unwrap()).unwrap(),
        None
    );
    // {89: {1: 0}}: an empty list is present, not absent.
    assert_eq!(
        contact_field_controls(&hex::decode("ca05020800").unwrap()).unwrap(),
        Some(vec![])
    );
    // An entry without a version reads as version 0.
    let unversioned = contact_field_controls(&hex::decode("ca05080801120408011800").unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(
        (unversioned[0].version, unversioned[0].fields.len()),
        (0, 0)
    );
    // Counts that don't match (list says 7, entry says 5) and field numbers
    // Linux keeps nothing for (9, 999) are read as they are.
    let loose = contact_field_controls(
        &hex::decode("ca05130807120f08031002180522020809220308e707").unwrap(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        loose,
        vec![ContactFieldControl {
            group_id: 3,
            version: 2,
            fields: vec![9, 999],
            raw: hex::decode("08031002180522020809220308e707").unwrap(),
        }]
    );
    for bad in [
        "ca0504120208ff",               // truncated entry
        "ca05030a0178",                 // list count is text
        "ca050b12090801100122030a0178", // field number is text
    ] {
        assert!(
            contact_field_controls(&hex::decode(bad).unwrap()).is_err(),
            "{bad}"
        );
    }
}
