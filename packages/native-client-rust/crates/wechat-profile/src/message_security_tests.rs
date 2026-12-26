use super::*;
use crate::{DecodeState, DecodedField, RawFields, SqlValue};
use base64::{engine::general_purpose::STANDARD, Engine};

// Every byte string is written out by hand from the official client's
// proto2 field layout: `42` starts field 8 on `Msg_*.packed_info_data`, and
// `0a` starts field 1 on `MessageResourceInfo.packed_info`.

/// Endpoints and field 11, as in a new text row.
const PLAIN: &[u8] = b"\x08\x07\x10\x09\x58\x00";
const FOLDED: &[u8] = b"\x08\x07\x10\x09\x42\x08\x20\x00\x32\x00\x38\x01\x40\x00\x58\x00";
const FOLDED_INNER: &[u8] = b"\x20\x00\x32\x00\x38\x01\x40\x00";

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
fn resource_packed_info_writes_field_1_and_preserves_field_2_basename() {
    let base = "0123456789abcdef0123456789abcdef";
    let mut basename_only = vec![0x12, 0x22, 0x0a, 0x20];
    basename_only.extend_from_slice(base.as_bytes());

    let combined = with_resource_security(&basename_only, FOLDED).unwrap();
    let mut expected = vec![0x0a, FOLDED_INNER.len() as u8];
    expected.extend_from_slice(FOLDED_INNER);
    expected.extend_from_slice(&basename_only);
    assert_eq!(combined, expected);
    assert_eq!(extract_resource_basename(&combined).unwrap(), base);
    assert_eq!(extract_resource_basename(&basename_only).unwrap(), base);

    // File resource packed_info allows empty or field-1-only MessageSecInfo.
    let file_packed = with_resource_security(b"", FOLDED).unwrap();
    assert_eq!(
        file_packed,
        [&[0x0a, FOLDED_INNER.len() as u8][..], FOLDED_INNER].concat()
    );
    validate_file_resource_packed(b"").unwrap();
    validate_file_resource_packed(&file_packed).unwrap();
    assert!(validate_file_resource_packed(&combined).is_err());

    // Damaged field 1 on resource packed_info is rejected.
    assert!(extract_resource_basename(
        b"\x0a\x02\x3a\x00\x12\x22\x0a\x200123456789abcdef0123456789abcdef"
    )
    .is_err());
    assert!(updated_resource_packed(b"\x0a\x02\x3a\x00", FOLDED_INNER).is_err());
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

fn open_message_fixture(
    peer: &str,
) -> (
    tempfile::TempDir,
    rusqlite::Connection,
    String,
    ProfileLocation,
    KeyFile,
    WriteOptions,
) {
    let table = format!("Msg_{:x}", Md5::digest(peer.as_bytes()));
    let directory = tempfile::tempdir().unwrap();
    let msg_dir = directory.path().join("account/db_storage/message");
    std::fs::create_dir_all(&msg_dir).unwrap();
    let db = rusqlite::Connection::open(msg_dir.join("message_0.db")).unwrap();
    db.execute_batch(include_str!("layout/message_0.db.sql"))
        .unwrap();
    db.execute_batch(&include_str!("layout/conversation.sql").replace("__MESSAGE_TABLE__", &table))
        .unwrap();
    let location = ProfileLocation::new(directory.path().join("account")).unwrap();
    let keys = KeyFile::empty("account");
    let options = WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: true,
        durable_intent_id: "synthetic".into(),
    };
    (directory, db, table, location, keys, options)
}

#[test]
fn apply_updates_link_rows_mirrors_message_resource_db_and_skips_system_rows() {
    let peer = "peer_chat";
    let (directory, db, table, location, keys, options) = open_message_fixture(peer);
    let link_local_type: i64 = (5_i64 << 32) | 49;
    let file_local_type: i64 = (6_i64 << 32) | 49;
    for (server_id, kind, time, packed) in [
        (7_i64, link_local_type, 100_i64, Some(PLAIN)),
        (8_i64, file_local_type, 200_i64, Some(PLAIN)),
        (9_i64, 10_000_i64, 300_i64, Some(PLAIN)),
        (10_i64, 10_002_i64, 400_i64, Some(PLAIN)),
    ] {
        db.execute(
            &format!(
                "INSERT INTO {table}(server_id,local_type,create_time,packed_info_data) \
                 VALUES(?1,?2,?3,?4)"
            ),
            rusqlite::params![server_id, kind, time, packed],
        )
        .unwrap();
    }

    let res_dir = directory.path().join("account/db_storage/message_resource");
    std::fs::create_dir_all(&res_dir).unwrap();
    let res = rusqlite::Connection::open(res_dir.join("message_resource.db")).unwrap();
    res.execute_batch(include_str!("layout/message_resource.db.sql"))
        .unwrap();
    res.execute("INSERT INTO ChatName2Id(user_name) VALUES(?1)", [peer])
        .unwrap();
    let chat_id = res.last_insert_rowid();
    // Row 2 has an existing MessageResourceInfo entry with a field-2 basename; row 1 has none.
    let base = "abcdef0123456789abcdef0123456789";
    let mut existing_res_packed = vec![0x12, 0x22, 0x0a, 0x20];
    existing_res_packed.extend_from_slice(base.as_bytes());
    let insert_resource = || {
        res.execute(
            "INSERT INTO MessageResourceInfo(chat_id,sender_id,message_local_type,\
             message_create_time,message_local_id,message_svr_id,message_origin_source,packed_info) \
             VALUES(?1,1,?2,200,2,8,0,?3)",
            rusqlite::params![chat_id, file_local_type, existing_res_packed],
        )
        .unwrap();
    };
    insert_resource();

    let source = |local_id: &str| SourceMessageId {
        database: "message/message_0.db".into(),
        table: table.clone(),
        local_id: local_id.into(),
    };

    // Row 1 (no MessageResourceInfo row): updates message_0.db and does not insert a resource row.
    assert!(
        apply_message_security(&location, &keys, peer, &source("1"), &folded(), &options).unwrap()
    );
    assert!(
        !apply_message_security(&location, &keys, peer, &source("1"), &folded(), &options).unwrap()
    );
    let count: i64 = res
        .query_row("SELECT COUNT(*) FROM MessageResourceInfo", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 1);

    // Row 2 (has existing MessageResourceInfo row): updates both DBs and keeps field-2 basename.
    assert!(
        apply_message_security(&location, &keys, peer, &source("2"), &folded(), &options).unwrap()
    );
    let updated_res_packed: Vec<u8> = res
        .query_row(
            "SELECT packed_info FROM MessageResourceInfo WHERE message_local_id=2",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let mut expected_res_packed = vec![0x0a, FOLDED_INNER.len() as u8];
    expected_res_packed.extend_from_slice(FOLDED_INNER);
    expected_res_packed.extend_from_slice(&existing_res_packed);
    assert_eq!(updated_res_packed, expected_res_packed);
    assert_eq!(
        extract_resource_basename(&updated_res_packed).unwrap(),
        base
    );

    // Mismatched peer/table is rejected; system/recalled/missing rows are untouched.
    assert!(matches!(
        apply_message_security(
            &location,
            &keys,
            "other_peer",
            &source("1"),
            &folded(),
            &options
        ),
        Err(ProfileError::InvalidQuery)
    ));
    for local_id in ["3", "4", "5"] {
        assert!(!apply_message_security(
            &location,
            &keys,
            peer,
            &source(local_id),
            &folded(),
            &options
        )
        .unwrap());
    }

    // Two stock-alias MessageResourceInfo rows are both updated; three rows abort both DBs.
    insert_resource();
    let unfolded = MessageSecurity {
        fold_reduce: Some(0),
        ..Default::default()
    };
    assert!(
        apply_message_security(&location, &keys, peer, &source("2"), &unfolded, &options).unwrap()
    );
    let alias_blobs: Vec<Vec<u8>> = res
        .prepare(
            "SELECT packed_info FROM MessageResourceInfo WHERE message_local_id=2 ORDER BY message_id",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<std::result::Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(alias_blobs.len(), 2);
    assert_eq!(alias_blobs[0], alias_blobs[1]);
    assert_eq!(extract_resource_basename(&alias_blobs[0]).unwrap(), base);

    insert_resource();
    assert!(matches!(
        apply_message_security(&location, &keys, peer, &source("2"), &folded(), &options),
        Err(ProfileError::InvalidMetadata)
    ));
    let msg2_packed: Vec<u8> = db
        .query_row(
            &format!("SELECT packed_info_data FROM {table} WHERE local_id=2"),
            [],
            |r| r.get(0),
        )
        .unwrap();
    let mut expected_unfolded = folded();
    expected_unfolded.fold_reduce = Some(0);
    assert_eq!(security(&msg2_packed).unwrap(), Some(expected_unfolded));
}

#[test]
fn apply_message_security_handles_missing_resource_db_and_missing_chat_entry() {
    let peer = "peer_without_resource";
    let (directory, db, table, location, keys, options) = open_message_fixture(peer);
    db.execute(
        &format!(
            "INSERT INTO {table}(server_id,local_type,create_time,packed_info_data) \
             VALUES(77,1,100,X'')"
        ),
        [],
    )
    .unwrap();
    let source = SourceMessageId {
        database: "message/message_0.db".into(),
        table: table.clone(),
        local_id: "1".into(),
    };

    // Absent message_resource.db still updates message_0.db.
    assert!(apply_message_security(&location, &keys, peer, &source, &folded(), &options).unwrap());

    // Present message_resource.db without a ChatName2Id entry for `peer` updates message_0.db
    // without inserting into ChatName2Id or MessageResourceInfo.
    let res = rusqlite::Connection::open(
        directory
            .path()
            .join("account/db_storage/message/message_resource.db"),
    )
    .unwrap();
    res.execute_batch(include_str!("layout/message_resource.db.sql"))
        .unwrap();
    let cleared = MessageSecurity {
        fold_reduce: Some(0),
        ..Default::default()
    };
    assert!(apply_message_security(&location, &keys, peer, &source, &cleared, &options).unwrap());
    let chats: i64 = res
        .query_row("SELECT COUNT(*) FROM ChatName2Id", [], |r| r.get(0))
        .unwrap();
    assert_eq!(chats, 0);
}

#[test]
fn apply_message_security_treats_altered_or_duplicate_resource_db_as_no_mirror() {
    // Altered MessageResourceInfo layout: updates message_0.db and never writes to the unknown DB.
    let peer = "peer_altered_resource";
    let (directory, db, table, location, keys, options) = open_message_fixture(peer);
    db.execute(
        &format!(
            "INSERT INTO {table}(server_id,local_type,create_time,packed_info_data) \
             VALUES(88,1,100,X'')"
        ),
        [],
    )
    .unwrap();
    let res_path = directory
        .path()
        .join("account/db_storage/message/message_resource.db");
    let res = rusqlite::Connection::open(&res_path).unwrap();
    res.execute_batch(include_str!("layout/message_resource.db.sql"))
        .unwrap();
    res.execute_batch("ALTER TABLE MessageResourceInfo ADD COLUMN extra_col INTEGER;")
        .unwrap();
    res.execute("INSERT INTO ChatName2Id(user_name) VALUES(?1)", [peer])
        .unwrap();
    let chat_id = res.last_insert_rowid();
    res.execute(
        "INSERT INTO MessageResourceInfo(chat_id,sender_id,message_local_type,\
         message_create_time,message_local_id,message_svr_id,message_origin_source,packed_info) \
         VALUES(?1,1,1,100,1,88,0,X'')",
        [chat_id],
    )
    .unwrap();
    drop(res);
    let altered_before = std::fs::read(&res_path).unwrap();

    let source = SourceMessageId {
        database: "message/message_0.db".into(),
        table: table.clone(),
        local_id: "1".into(),
    };
    assert!(apply_message_security(&location, &keys, peer, &source, &folded(), &options).unwrap());
    let msg_packed: Vec<u8> = db
        .query_row(
            &format!("SELECT packed_info_data FROM {table} WHERE local_id=1"),
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(security(&msg_packed).unwrap(), Some(folded()));
    assert_eq!(std::fs::read(&res_path).unwrap(), altered_before);

    // Duplicate message_resource.db (two valid copies): updates message_0.db, writes neither copy.
    let (dup_dir, dup_db, dup_table, dup_loc, dup_keys, dup_opts) = open_message_fixture(peer);
    dup_db
        .execute(
            &format!(
                "INSERT INTO {dup_table}(server_id,local_type,create_time,packed_info_data) \
                 VALUES(89,1,100,X'')"
            ),
            [],
        )
        .unwrap();
    let first = dup_dir
        .path()
        .join("account/db_storage/message/message_resource.db");
    let second_dir = dup_dir.path().join("account/db_storage/message_resource");
    std::fs::create_dir_all(&second_dir).unwrap();
    let second = second_dir.join("message_resource.db");
    for path in [&first, &second] {
        let conn = rusqlite::Connection::open(path).unwrap();
        conn.execute_batch(include_str!("layout/message_resource.db.sql"))
            .unwrap();
        conn.execute("INSERT INTO ChatName2Id(user_name) VALUES(?1)", [peer])
            .unwrap();
        let cid = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO MessageResourceInfo(chat_id,sender_id,message_local_type,\
             message_create_time,message_local_id,message_svr_id,message_origin_source,packed_info) \
             VALUES(?1,1,1,100,1,89,0,X'')",
            [cid],
        )
        .unwrap();
    }
    let first_before = std::fs::read(&first).unwrap();
    let second_before = std::fs::read(&second).unwrap();
    let dup_source = SourceMessageId {
        database: "message/message_0.db".into(),
        table: dup_table.clone(),
        local_id: "1".into(),
    };
    assert!(
        apply_message_security(&dup_loc, &dup_keys, peer, &dup_source, &folded(), &dup_opts)
            .unwrap()
    );
    let dup_packed: Vec<u8> = dup_db
        .query_row(
            &format!("SELECT packed_info_data FROM {dup_table} WHERE local_id=1"),
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(security(&dup_packed).unwrap(), Some(folded()));
    assert_eq!(std::fs::read(&first).unwrap(), first_before);
    assert_eq!(std::fs::read(&second).unwrap(), second_before);
}

#[test]
fn apply_message_security_treats_damaged_resource_page_as_no_mirror() {
    let peer = "peer_damaged_resource";
    let (directory, db, table, location, keys, options) = open_message_fixture(peer);
    db.execute(
        &format!(
            "INSERT INTO {table}(server_id,local_type,create_time,packed_info_data) \
             VALUES(91,1,100,X'')"
        ),
        [],
    )
    .unwrap();
    let res_path = directory
        .path()
        .join("account/db_storage/message/message_resource.db");
    let (pages, page_size): (Vec<usize>, usize) = {
        let res = rusqlite::Connection::open(&res_path).unwrap();
        res.execute_batch(include_str!("layout/message_resource.db.sql"))
            .unwrap();
        res.execute("INSERT INTO ChatName2Id(user_name) VALUES(?1)", [peer])
            .unwrap();
        let chat_id = res.last_insert_rowid();
        res.execute(
            "INSERT INTO MessageResourceInfo(chat_id,sender_id,message_local_type,\
             message_create_time,message_local_id,message_svr_id,message_origin_source,packed_info) \
             VALUES(?1,1,1,100,1,91,0,X'')",
            [chat_id],
        )
        .unwrap();
        let pages: Vec<usize> = res
            .prepare(
                "SELECT rootpage FROM sqlite_master \
                 WHERE name IN ('MessageResourceInfo','MessageResourceInfo_CCL_INDEX','MessageResourceInfo_CS_INDEX')",
            )
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        let page_size: usize = res.query_row("PRAGMA page_size", [], |r| r.get(0)).unwrap();
        (pages, page_size)
    };
    assert_eq!(pages.len(), 3);
    let mut raw = std::fs::read(&res_path).unwrap();
    // Corrupt MessageResourceInfo's B-tree table and index headers while leaving page 1 intact.
    for rootpage in pages {
        assert!(rootpage > 1);
        let page_start = (rootpage - 1) * page_size;
        raw[page_start..page_start + 8].fill(0xff);
    }
    std::fs::write(&res_path, &raw).unwrap();

    // Confirm open + schema check succeed while querying MessageResourceInfo fails with corruption.
    {
        let check = rusqlite::Connection::open(&res_path).unwrap();
        check_known_table(&check, "MessageResourceInfo").unwrap();
        let err = check
            .query_row(
                "SELECT message_id,packed_info FROM MessageResourceInfo \
                 WHERE chat_id=1 AND message_create_time=100 AND message_local_id=1 AND message_svr_id=91",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_err();
        assert!(is_sqlite_corruption(&err), "unexpected error: {err:?}");
    }

    let source = SourceMessageId {
        database: "message/message_0.db".into(),
        table: table.clone(),
        local_id: "1".into(),
    };
    assert!(apply_message_security(&location, &keys, peer, &source, &folded(), &options).unwrap());
    let msg_packed: Vec<u8> = db
        .query_row(
            &format!("SELECT packed_info_data FROM {table} WHERE local_id=1"),
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(security(&msg_packed).unwrap(), Some(folded()));
    assert_eq!(std::fs::read(&res_path).unwrap(), raw);

    // Also verify a damaged ChatName2Id page is treated as no-mirror on the first query.
    let chat_root: usize = {
        let res = rusqlite::Connection::open(&res_path).unwrap();
        res.query_row(
            "SELECT rootpage FROM sqlite_master WHERE type='table' AND name='ChatName2Id'",
            [],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert!(chat_root > 1);
    let chat_start = (chat_root - 1) * page_size;
    raw[chat_start] = 0xff;
    raw[chat_start + 1..chat_start + 8].fill(0xff);
    std::fs::write(&res_path, &raw).unwrap();
    let cleared = MessageSecurity {
        fold_reduce: Some(0),
        ..Default::default()
    };
    assert!(apply_message_security(&location, &keys, peer, &source, &cleared, &options).unwrap());
    assert_eq!(std::fs::read(&res_path).unwrap(), raw);
}
