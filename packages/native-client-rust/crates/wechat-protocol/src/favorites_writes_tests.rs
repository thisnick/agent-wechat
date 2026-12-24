use super::*;

/// Hex with spaces for readability.
fn hex(text: &str) -> Vec<u8> {
    hex::decode(text.split_whitespace().collect::<String>()).unwrap()
}

// The byte strings passed to `hex(...)` below are hand-built from the official
// client's field layout for each message, field by field, not produced by this
// crate's encoder. A lab capture will be added later.

const BASE: [u8; 2] = [0x10, 0x2a];

fn binding(item: u32, tag: u32, name: &str, operation: FavoriteTagOperation) -> FavoriteTagBinding {
    FavoriteTagBinding {
        item,
        tag,
        name: name.into(),
        operation,
    }
}

fn result(id: u32, ret: Option<i32>) -> FavoriteChangeResult {
    FavoriteChangeResult { id, ret }
}

#[test]
fn delete_request_packs_up_to_ten_ids() {
    assert_eq!(
        delete_body(BASE.to_vec(), &[5, 300, 0x8000_0001]).unwrap(),
        hex("0a02 102a 1003 1a08 05 ac02 8180808008")
    );
    let full: Vec<u32> = (1..=DELETE_LIMIT as u32).collect();
    assert!(delete_body(vec![], &full).is_ok());
    let over: Vec<u32> = (1..=DELETE_LIMIT as u32 + 1).collect();
    let invalid: [&[u32]; 4] = [&[], &over, &[1, 1], &[0]];
    for ids in invalid {
        assert!(delete_body(vec![], ids).is_err());
    }
}

/// A delete reply for ids 5, 300 and 0x80000001: 5 deleted, 300 refused with
/// -1, an unrequested id 99, a second record for 5 (ignored) and nothing for
/// 0x80000001.
#[test]
fn delete_reply_matches_results_by_id() {
    let raw = hex("0a02 0800
         1004
         1a04 0800 1005
         1a0e 08ffffffffffffffffff01 10ac02
         1a04 0800 1063
         1a04 0807 1005");
    let reply = decode_delete(&raw, &[5, 300, 0x8000_0001]).unwrap();
    assert_eq!(
        reply.results,
        [
            result(5, Some(0)),
            result(300, Some(-1)),
            result(0x8000_0001, None)
        ]
    );
    assert!(reply.results[0].applied());
    assert!(!reply.results[1].applied() && !reply.results[2].applied());
    assert!(reply.tags.is_empty());
    assert_eq!(reply.raw, raw);
}

#[test]
fn rejected_change_requests_are_typed() {
    let rejected = hex("0a0b 08ffffffffffffffffff01");
    let errors = [
        decode_delete(&rejected, &[1]).unwrap_err(),
        decode_bind_tags(&rejected).unwrap_err(),
        decode_rename_tags(&rejected, &[1]).unwrap_err(),
        decode_delete_tags(&rejected, &[1]).unwrap_err(),
        decode_star(&rejected, 1).unwrap_err(),
    ];
    for error in errors {
        let rejected = ServiceRejected::find(&error).unwrap();
        assert_eq!((rejected.service, rejected.code), (Service::Favorites, -1));
    }
}

/// Two entries: create the tag "工作" on item 42, and remove tag 5 ("ab")
/// from item 0x80000001.
#[test]
fn bind_request_sends_every_entry_in_one_request() {
    let bindings = [
        binding(42, 0, "工作", FavoriteTagOperation::Bind),
        binding(0x8000_0001, 5, "ab", FavoriteTagOperation::Unbind),
    ];
    assert_eq!(
        bind_tags_body(BASE.to_vec(), &bindings).unwrap(),
        hex("0a02 102a 1002
             1a0e 082a 1000 1a06 e5b7a5e4bd9c 2001
             1a0e 088180808008 1005 1a02 6162 2002")
    );
}

#[test]
fn tag_names_are_checked_in_characters() {
    let longest = "标".repeat(TAG_NAME_LIMIT);
    let ok = binding(1, 0, &longest, FavoriteTagOperation::Bind);
    assert!(bind_tags_body(vec![], &[ok]).is_ok());
    let invalid = [
        binding(
            1,
            0,
            &"a".repeat(TAG_NAME_LIMIT + 1),
            FavoriteTagOperation::Bind,
        ),
        binding(1, 0, "", FavoriteTagOperation::Bind),
        binding(0, 3, "a", FavoriteTagOperation::Unbind),
    ];
    for entry in invalid {
        assert!(bind_tags_body(vec![], &[entry]).is_err());
    }
    // An existing tag keeps the name the server gave it, however long.
    let synced = binding(1, 9, &"a".repeat(40), FavoriteTagOperation::Unbind);
    assert!(bind_tags_body(vec![], &[synced]).is_ok());
    assert!(bind_tags_body(vec![], &[]).is_err());
    let rename = FavoriteTagRename {
        id: 5,
        name: "a".repeat(TAG_NAME_LIMIT + 1),
    };
    assert!(rename_tags_body(vec![], &[rename]).is_err());
}

/// A bind reply that created tag 7 "工作", plus a tag record without an id,
/// which is left out. The created tag's record has the shape the official
/// client received in a lab capture: field 3 is 1 and field 4 is 0.
#[test]
fn bind_reply_returns_the_created_tags() {
    let raw = hex("0a02 0800
         1002
         1a0e 0807 1206 e5b7a5e4bd9c 1801 2000
         1a02 0800");
    let reply = decode_bind_tags(&raw).unwrap();
    assert!(reply.results.is_empty());
    assert_eq!(
        reply.tags,
        [FavoriteTagChange {
            id: 7,
            name: "工作".into(),
            deleted: false,
            seq: 0,
        }]
    );
}

#[test]
fn rename_request_sends_id_and_name() {
    let renames = [
        FavoriteTagRename {
            id: 5,
            name: "新名".into(),
        },
        FavoriteTagRename {
            id: 6,
            name: "x".into(),
        },
    ];
    assert_eq!(
        rename_tags_body(BASE.to_vec(), &renames).unwrap(),
        hex("0a02 102a 1002 1a0a 0805 1206 e696b0e5908d 1a05 0806 1201 78")
    );
    let duplicate = [renames[0].clone(), renames[0].clone()];
    assert!(rename_tags_body(vec![], &duplicate).is_err());
}

/// A rename reply for tags 5, 6 and 7 with two packed results (0 and -2),
/// so tag 7 has none, and the renamed tag 5 "新名" (seq 12).
#[test]
fn rename_reply_matches_results_by_position() {
    let raw = hex("0a02 0800
         1003
         1a0b 00 feffffffffffffffff01
         220e 0805 1206 e696b0e5908d 1800 200c");
    let reply = decode_rename_tags(&raw, &[5, 6, 7]).unwrap();
    assert_eq!(
        reply.results,
        [result(5, Some(0)), result(6, Some(-2)), result(7, None)]
    );
    assert_eq!(
        reply.tags,
        [FavoriteTagChange {
            id: 5,
            name: "新名".into(),
            deleted: false,
            seq: 12,
        }]
    );
}

#[test]
fn delete_tags_request_packs_ids() {
    assert_eq!(
        delete_tags_body(BASE.to_vec(), &[5, 6]).unwrap(),
        hex("0a02 102a 1002 1a02 0506")
    );
    assert!(delete_tags_body(vec![], &[]).is_err());
    assert!(delete_tags_body(vec![], &[0]).is_err());
}

/// A tag delete reply for tags 5 and 6 whose results arrive unpacked: 0 and 1.
#[test]
fn delete_tags_reply_reads_unpacked_results_too() {
    let raw = hex("0a02 0800 1002 1800 1801");
    let reply = decode_delete_tags(&raw, &[5, 6]).unwrap();
    assert_eq!(reply.results, [result(5, Some(0)), result(6, Some(1))]);
    assert!(reply.tags.is_empty());
}

#[test]
fn star_request_sends_one_to_star_and_two_to_unstar() {
    assert_eq!(
        star_body(BASE.to_vec(), 5, true).unwrap(),
        hex("0a02 102a 1005 1801")
    );
    assert_eq!(
        star_body(BASE.to_vec(), 0x8000_0001, false).unwrap(),
        hex("0a02 102a 108180808008 1802")
    );
    assert!(star_body(vec![], 0, true).is_err());
}

/// A star reply in the shape WeChat sent in a lab run (an empty error message
/// in the `BaseResponse`, then the item's XML), with a synthetic item.
#[test]
fn star_reply_accepts_the_change() {
    let xml = b"<favitem type=\"1\"><startype>1</startype></favitem>";
    let raw = [&hex("0a06 0800 1202 0a00 12 32")[..], xml].concat();
    let reply = decode_star(&raw, 5).unwrap();
    assert_eq!(reply.results, [result(5, Some(0))]);
    assert!(reply.tags.is_empty());
    assert_eq!(reply.raw, raw);
    assert!(decode_star(&[], 5).is_err());
}

#[test]
fn reply_bounds_are_errors() {
    let many = vec![0u8; MAX_REPLY_RECORDS + 1];
    let raw = p::message(&[p::bytes(1, &p::uint(1, 0)), p::bytes(3, &many)]).unwrap();
    assert!(decode_delete_tags(&raw, &[1]).is_err());
    let not_int32 = p::message(&[p::bytes(1, &p::uint(1, 0)), p::uint(3, 1 << 32)]).unwrap();
    assert!(decode_rename_tags(&not_int32, &[1]).is_err());
    let record = p::bytes(3, &p::message(&[p::uint(1, 0), p::uint(2, 1)]).unwrap());
    let raw = [
        p::bytes(1, &p::uint(1, 0)),
        record.repeat(MAX_REPLY_RECORDS + 1),
    ]
    .concat();
    assert!(decode_delete(&raw, &[1]).is_err());
}
