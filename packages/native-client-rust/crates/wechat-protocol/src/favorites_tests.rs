use super::*;

/// Hex with spaces for readability.
fn hex(text: &str) -> Vec<u8> {
    hex::decode(text.split_whitespace().collect::<String>()).unwrap()
}

// The byte strings passed to `hex(...)` below are hand-built from the official
// client's field layout for each message, field by field, not produced by this
// crate's encoder. A lab capture will be added later.

#[test]
fn info_reply_reads_usage_and_note_channel() {
    let raw = hex("0a02 0800
         10 c0843d
         18 8080808008
         20 07
         5a04 0803 1001");
    let info = decode_info(&raw).unwrap();
    assert_eq!(info.used_bytes, 1_000_000);
    assert_eq!(info.total_bytes, 1 << 31);
    assert!(info.new_note_upload);
    assert_eq!(info.raw, raw);

    let old_channel = hex("0a02 0800 1001 5a04 0803 1000");
    assert!(!decode_info(&old_channel).unwrap().new_note_upload);
    let no_config = hex("0a02 0800");
    let info = decode_info(&no_config).unwrap();
    assert_eq!((info.used_bytes, info.total_bytes), (0, 0));
    assert!(!info.new_note_upload);
}

#[test]
fn info_reply_rejection_is_typed() {
    let raw = hex("0a0b 08ffffffffffffffffff01");
    let error = decode_info(&raw).unwrap_err();
    let rejected = ServiceRejected::find(&error).unwrap();
    assert_eq!((rejected.service, rejected.code), (Service::Favorites, -1));
}

#[test]
fn info_request_wraps_the_base_request() {
    assert_eq!(info_body(vec![0x10, 0x2a]).unwrap(), hex("0a02 102a"));
}

#[test]
fn sync_request_sends_selector_key_and_scene_only() {
    let first = sync_request(FavoriteSyncSelector::Items, &[], FavoriteSyncScene::Opened);
    assert_eq!(first.unwrap(), hex("0801 1a04 0800 1200 2001"));
    let tags = sync_request(
        FavoriteSyncSelector::Tags,
        &[0xab, 0xcd],
        FavoriteSyncScene::Login,
    );
    assert_eq!(tags.unwrap(), hex("0804 1a06 0802 1202 abcd 2005"));
    let notified = sync_request(
        FavoriteSyncSelector::Items,
        b"k",
        FavoriteSyncScene::Notified,
    );
    assert_eq!(notified.unwrap(), hex("0801 1a05 0801 1201 6b 2004"));
    let long = vec![0; MAX_SYNC_KEY + 1];
    assert!(sync_request(
        FavoriteSyncSelector::Items,
        &long,
        FavoriteSyncScene::Opened
    )
    .is_err());
}

/// An item page with: an item whose id is 0x80000001, sent as a negative
/// int32 (ten-byte sign-extended varint); an unknown command 201; and a
/// command 200 whose payload does not parse. The reply also carries a
/// re-upload task buffer in field 6, which is ignored.
#[test]
fn item_page_applies_known_commands_and_skips_the_rest() {
    let raw = hex("0800
         123d
           0803
           1220 08c801 121b 0817 1217
                0881808080f8ffffffff01 1001 1800 2080e2cfaa06 2807
           120b 08c901 1206 0802 1202 7a7a
           120a 08c801 1205 0801 1201 ff
         1a06 0802 1202 6b31
         2001
         3204 0800 1200");
    let page = decode_sync_page(&raw, FavoriteSyncSelector::Items).unwrap();
    assert_eq!(
        page.items,
        [FavoriteItemChange {
            id: 0x8000_0001,
            kind: 1,
            flag: 0,
            update_time: 1_700_000_000,
            update_seq: 7,
        }]
    );
    assert!(!page.items[0].deleted());
    assert!(page.tags.is_empty());
    assert_eq!(
        page.skipped,
        [
            FavoriteSkippedCommand {
                id: 201,
                payload: b"zz".to_vec(),
                reason: FavoriteSkipReason::UnsupportedCommand,
            },
            FavoriteSkippedCommand {
                id: 200,
                payload: vec![0xff],
                reason: FavoriteSkipReason::Malformed,
            },
        ]
    );
    assert_eq!(page.next_key, b"k1");
    assert!(page.more && page.continues() && page.stores_key());
    assert_eq!(page.raw, raw);
}

#[test]
fn item_id_above_i32_max_reads_the_same_from_both_int32_forms() {
    let id = 0x8000_0001_u32;
    for field in [p::int32(1, id as i32), p::uint(1, u64::from(id))] {
        let payload = p::message(&[field, p::uint(2, 5), p::uint(3, 1)]).unwrap();
        let change = item_change(&payload).unwrap();
        assert_eq!(change.id, id);
        assert!(change.deleted());
    }
    // Neither a 32-bit value nor a sign-extended one.
    assert!(item_change(&p::uint(1, 1 << 32)).is_err());
    assert!(item_change(&p::uint(2, 1)).is_err());
}

/// A tag page with a named tag (UTF-8 name), a deleted tag without a name, and
/// an item command, which the tag stream does not apply.
#[test]
fn tag_page_reads_names_and_deletions() {
    let raw = hex("0800
         1239
           0803
           1217 08e501 1212 080e 120e 0805 1206 e5b7a5e4bd9c 1800 2009
           120f 08e501 120a 0806 1206 0806 1801 200a
           120b 08c801 1206 0802 1202 0801
         1a05 0801 1201 74
         2000");
    let page = decode_sync_page(&raw, FavoriteSyncSelector::Tags).unwrap();
    assert_eq!(
        page.tags,
        [
            FavoriteTagChange {
                id: 5,
                name: "工作".into(),
                deleted: false,
                seq: 9,
            },
            FavoriteTagChange {
                id: 6,
                name: String::new(),
                deleted: true,
                seq: 10,
            },
        ]
    );
    assert!(page.items.is_empty());
    assert_eq!(page.skipped.len(), 1);
    assert_eq!(page.skipped[0].id, 200);
    assert_eq!(page.skipped[0].payload, hex("0801"));
    assert_eq!(
        page.skipped[0].reason,
        FavoriteSkipReason::UnsupportedCommand
    );
    assert_eq!(page.next_key, b"t");
    assert!(!page.continues() && page.stores_key());
}

#[test]
fn empty_command_list_ends_paging_without_storing_its_key() {
    for raw in [
        hex("0800 1202 0800 1a05 0801 1201 6b 2001"),
        hex("0800 2001"),
    ] {
        let page = decode_sync_page(&raw, FavoriteSyncSelector::Items).unwrap();
        assert!(page.more);
        assert!(page.is_empty() && !page.continues() && !page.stores_key());
    }
}

#[test]
fn sync_rejection_and_broken_envelopes_fail_the_page() {
    let rejected = hex("08ffffffffffffffffff01");
    let Err(error) = decode_sync_page(&rejected, FavoriteSyncSelector::Items) else {
        panic!("a non-zero ret must fail the page");
    };
    let rejected = ServiceRejected::find(&error).unwrap();
    assert_eq!((rejected.service, rejected.code), (Service::Favorites, -1));
    // A command record that is not a message, and a key buffer whose length
    // disagrees with its bytes.
    for raw in [hex("0800 1204 1202 ffff"), hex("0800 1a05 0802 1201 6b")] {
        assert!(decode_sync_page(&raw, FavoriteSyncSelector::Items).is_err());
    }
}

#[test]
fn sync_bounds_are_errors_or_skips() {
    let command = p::bytes(2, &p::message(&[p::uint(1, 999)]).unwrap());
    let too_many = vec![command.clone(); MAX_SYNC_COMMANDS + 1].concat();
    let raw = p::message(&[p::uint(1, 0), p::bytes(2, &too_many)]).unwrap();
    assert!(decode_sync_page(&raw, FavoriteSyncSelector::Items).is_err());
    let declared = p::message(&[p::uint(1, MAX_SYNC_COMMANDS as u64 + 1), command]).unwrap();
    let raw = p::message(&[p::uint(1, 0), p::bytes(2, &declared)]).unwrap();
    assert!(decode_sync_page(&raw, FavoriteSyncSelector::Items).is_err());
    let long_key = p::bytes(3, &p::buffer(&vec![1; MAX_SYNC_KEY + 1]));
    let raw = p::message(&[p::uint(1, 0), long_key]).unwrap();
    assert!(decode_sync_page(&raw, FavoriteSyncSelector::Items).is_err());

    let long_name = vec![b'a'; MAX_TAG_NAME + 1];
    let tag = p::message(&[p::uint(1, 1), p::bytes(2, &long_name)]).unwrap();
    assert!(tag_change(&tag).is_err());
    let invalid_name = p::message(&[p::uint(1, 1), p::bytes(2, &[0xff])]).unwrap();
    assert!(tag_change(&invalid_name).is_err());
}

#[test]
fn batch_request_packs_ids_and_checks_them() {
    assert_eq!(
        batch_get_body(vec![0x10, 0x2a], &[1, 300, 0x8000_0001]).unwrap(),
        hex("0a02 102a 1003 1a08 01 ac02 8180808008")
    );
    let full: Vec<u32> = (1..=BATCH_GET_LIMIT as u32).collect();
    assert!(batch_get_body(vec![], &full).is_ok());
    let over: Vec<u32> = (1..=BATCH_GET_LIMIT as u32 + 1).collect();
    let invalid: [&[u32]; 4] = [&[], &over, &[1, 1], &[0]];
    for ids in invalid {
        assert!(batch_get_body(vec![], ids).is_err());
    }
}

/// A detail reply for ids 42, 0x80000001 and 77, in a different order: the
/// item 0x80000001 with per-item status -5, the item 42 with its XML and
/// edit count 2, an unrequested id 99, and the item 77 with XML that is not
/// UTF-8.
#[test]
fn batch_reply_matches_by_id_and_reports_per_item_results() {
    let raw = hex("0a02 0800
         1003
         1a11 088180808008 10fbffffffffffffffff01
         1a18 082a 1000 1a0a 3c6661766974656d2f3e 2000 2832 3003 3802
         1a04 0863 1000
         1a07 084d 1000 1a01 ff");
    let batch = decode_batch(&raw, &[42, 0x8000_0001, 77]).unwrap();
    assert_eq!(batch.objects.len(), 2);
    let first = &batch.objects[0];
    assert_eq!((first.id, first.status), (0x8000_0001, -5));
    assert!(first.xml.is_empty());
    let second = &batch.objects[1];
    assert_eq!(
        (second.id, second.status, second.xml.as_str()),
        (42, 0, "<favitem/>")
    );
    assert_eq!((second.update_time, second.update_seq), (50, 3));
    assert_eq!(second.edit_count, 2);
    assert_eq!(first.edit_count, 0);
    assert!(!second.deleted());
    let skipped: Vec<_> = batch
        .skipped
        .iter()
        .map(|item| (item.id, item.reason))
        .collect();
    assert_eq!(
        skipped,
        [
            (Some(99), FavoriteSkipReason::Unrequested),
            (Some(77), FavoriteSkipReason::Malformed),
        ]
    );
    assert_eq!(batch.skipped[1].record, hex("084d 1000 1a01 ff"));
    assert_eq!(batch.missing, [77]);
    assert_eq!(batch.raw, raw);
}

#[test]
fn batch_reply_reports_duplicates_and_rejections() {
    let item = p::message(&[p::uint(1, 7), p::bytes(3, b"<favitem/>")]).unwrap();
    let raw = p::message(&[
        p::bytes(1, &p::uint(1, 0)),
        p::bytes(3, &item),
        p::bytes(3, &item),
    ])
    .unwrap();
    let batch = decode_batch(&raw, &[7, 8]).unwrap();
    assert_eq!(batch.objects.len(), 1);
    assert_eq!(batch.skipped[0].reason, FavoriteSkipReason::Duplicate);
    assert_eq!(batch.missing, [8]);

    let large = vec![b'a'; MAX_ITEM_XML + 1];
    let item = p::message(&[p::uint(1, 7), p::bytes(3, &large)]).unwrap();
    let raw = p::message(&[p::bytes(1, &p::uint(1, 0)), p::bytes(3, &item)]).unwrap();
    let batch = decode_batch(&raw, &[7]).unwrap();
    assert_eq!(batch.skipped[0].reason, FavoriteSkipReason::Malformed);
    assert_eq!(batch.missing, [7]);

    let rejected = hex("0a0b 08ffffffffffffffffff01");
    let Err(error) = decode_batch(&rejected, &[7]) else {
        panic!("a non-zero BaseResponse must fail the read");
    };
    assert_eq!(
        ServiceRejected::find(&error).map(|error| error.code),
        Some(-1)
    );
}
