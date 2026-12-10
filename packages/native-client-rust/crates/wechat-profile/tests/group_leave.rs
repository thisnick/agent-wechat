use rusqlite::Connection;
use std::fs;
use wechat_profile::*;

fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, sql) in [
        (
            "contact/contact.db",
            include_str!("../src/layout/contact.db.sql"),
        ),
        (
            "session/session.db",
            include_str!("../src/layout/session.db.sql"),
        ),
        (
            "message/message_0.db",
            include_str!("../src/layout/message_0.db.sql"),
        ),
    ] {
        let path = dir.path().join("account/db_storage").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        Connection::open(path).unwrap().execute_batch(sql).unwrap();
    }
    dir
}

fn options() -> WriteOptions {
    WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: true,
        durable_intent_id: "synthetic-group-leave".into(),
    }
}

fn read_options() -> ReadOptions {
    ReadOptions {
        stopped_or_consistent_snapshot: true,
        allow_plaintext: true,
        ..Default::default()
    }
}

fn seed_saved_group(
    loc: &ProfileLocation,
    keys: &KeyFile,
    opts: &WriteOptions,
    room: &str,
    initial_flag: i64,
) -> SourceMessageId {
    for name in ["self", "peer"] {
        apply_contact_patch(
            loc,
            keys,
            &ContactProjection {
                username: name.into(),
                fields: RawFields::from([("nick_name".into(), SqlValue::Text(name.into()))]),
            },
            opts,
        )
        .unwrap();
    }
    apply_contact_patch(
        loc,
        keys,
        &ContactProjection {
            username: room.into(),
            fields: RawFields::from([
                ("nick_name".into(), SqlValue::Text("Saved Group".into())),
                ("remark".into(), SqlValue::Text("Team".into())),
                ("flag".into(), SqlValue::Integer(initial_flag.to_string())),
                ("local_type".into(), SqlValue::Integer("3".into())),
                ("is_in_chat_room".into(), SqlValue::Integer("1".into())),
                ("delete_flag".into(), SqlValue::Integer("0".into())),
                ("chat_room_notify".into(), SqlValue::Integer("0".into())),
            ]),
        },
        opts,
    )
    .unwrap();
    apply_group_patch(
        loc,
        keys,
        &GroupProjection {
            username: room.into(),
            fields: RawFields::from([("owner".into(), SqlValue::Text("self".into()))]),
            detail_fields: Some(RawFields::from([
                ("username_".into(), SqlValue::Text(room.into())),
                ("announcement_".into(), SqlValue::Text("Notice".into())),
            ])),
            members: vec!["self".into(), "peer".into()],
            complete_roster: false,
        },
        opts,
    )
    .unwrap();
    let contact_db = Connection::open(loc.root().join("db_storage/contact/contact.db")).unwrap();
    contact_db
        .execute(
            "UPDATE contact SET extra_buffer=?1 WHERE username=?2",
            rusqlite::params![[0x08u8, 0x01].as_slice(), room],
        )
        .unwrap();
    // Hand-encoded ext_buffer with members "self" and "peer" plus unknown field 5.
    let packed: &[u8] = &[
        10, 6, 10, 4, b's', b'e', b'l', b'f', 10, 6, 10, 4, b'p', b'e', b'e', b'r', 42, 3, 9, 8, 7,
    ];
    contact_db
        .execute(
            "UPDATE chat_room SET ext_buffer=?1 WHERE username=?2",
            rusqlite::params![packed, room],
        )
        .unwrap();
    let mut msg_fields = RawFields::new();
    for (k, v) in [
        ("local_type", 1),
        ("sort_seq", 50_000),
        ("create_time", 50),
        ("status", 3),
        ("upload_status", 0),
        ("download_status", 0),
        ("server_seq", 8),
        ("origin_source", 2),
        ("WCDB_CT_message_content", 0),
        ("WCDB_CT_source", 0),
    ] {
        msg_fields.insert(k.into(), SqlValue::Integer(v.to_string()));
    }
    msg_fields.insert("source".into(), SqlValue::Text("<source/>".into()));
    msg_fields.insert("message_content".into(), SqlValue::Text("hello".into()));
    msg_fields.insert("compress_content".into(), SqlValue::Text(String::new()));
    let message_source = apply_message_projection(
        loc,
        keys,
        &MessageProjection {
            peer: room.into(),
            sender: "peer".into(),
            from: "peer".into(),
            to: "self".into(),
            server_message_id: "9001".into(),
            fields: msg_fields,
            packed_other_fields: vec![],
        },
        opts,
    )
    .unwrap()
    .source_id;
    let session_db = Connection::open(loc.root().join("db_storage/session/session.db")).unwrap();
    session_db
        .execute(
            "INSERT INTO SessionTable(username, type, unread_count, is_hidden, summary, \
             sort_timestamp, last_timestamp) VALUES(?1, 0, 1, 0, 'hello', 50, 50)",
            [room],
        )
        .unwrap();
    message_source
}

#[test]
fn leave_clears_saved_bit_sets_local_type_two_and_preserves_other_columns_and_history() {
    let dir = fixture();
    let loc = ProfileLocation::new(dir.path().join("account")).unwrap();
    let keys = KeyFile::empty("account");
    let opts = options();
    let room = "123456@chatroom";
    // Saved + contact bit 1 + mute (0x200) + pin (0x800) + fold (0x10000000).
    let initial_flag: i64 = 3 | 0x200 | 0x800 | 0x1000_0000;
    let message_source = seed_saved_group(&loc, &keys, &opts, room, initial_flag);

    apply_native_group_edit(
        &loc,
        &keys,
        room,
        NativeGroupEdit::Leave { own: "self" },
        &opts,
    )
    .unwrap();

    let contact_db = Connection::open(loc.root().join("db_storage/contact/contact.db")).unwrap();
    type ContactRow = (i64, i64, i64, i64, String, String, i64, Vec<u8>);
    let row: ContactRow = contact_db
        .query_row(
            "SELECT is_in_chat_room, flag, local_type, delete_flag, nick_name, remark, \
             chat_room_notify, extra_buffer FROM contact WHERE username=?1",
            [room],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(row.0, 2);
    assert_eq!(row.1, initial_flag & !1);
    assert_eq!(row.2, 2);
    assert_eq!(row.3, 0);
    assert_eq!(row.4, "Saved Group");
    assert_eq!(row.5, "Team");
    assert_eq!(row.6, 0);
    assert_eq!(row.7, vec![0x08, 0x01]);

    let (owner, after_ext): (String, Vec<u8>) = contact_db
        .query_row(
            "SELECT owner, ext_buffer FROM chat_room WHERE username=?1",
            [room],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(owner, "self");
    assert!(after_ext.ends_with(&[42, 3, 9, 8, 7]));

    let announcement: String = contact_db
        .query_row(
            "SELECT announcement_ FROM chat_room_info_detail WHERE username_=?1",
            [room],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(announcement, "Notice");

    let reader = ProfileReader::open(loc, keys, read_options()).unwrap();
    let members = reader.group_members(room, &ListQuery::default()).unwrap();
    assert_eq!(
        members
            .items
            .iter()
            .map(|member| member.username.as_str())
            .collect::<Vec<_>>(),
        ["peer"]
    );
    assert_eq!(
        reader
            .message(&message_source, None)
            .unwrap()
            .server_message_id
            .as_deref(),
        Some("9001")
    );
    let threads = reader.threads(&ListQuery::default()).unwrap();
    assert!(threads.items.iter().any(|t| t.username == room));
}

#[test]
fn leave_handles_null_flag_and_missing_chat_room_row() {
    let dir = fixture();
    let loc = ProfileLocation::new(dir.path().join("account")).unwrap();
    let keys = KeyFile::empty("account");
    let opts = options();
    let room = "orphan@chatroom";

    apply_contact_patch(
        &loc,
        &keys,
        &ContactProjection {
            username: room.into(),
            fields: RawFields::from([
                ("local_type".into(), SqlValue::Integer("3".into())),
                ("is_in_chat_room".into(), SqlValue::Integer("1".into())),
                ("delete_flag".into(), SqlValue::Integer("0".into())),
            ]),
        },
        &opts,
    )
    .unwrap();

    apply_native_group_edit(
        &loc,
        &keys,
        room,
        NativeGroupEdit::Leave { own: "self" },
        &opts,
    )
    .unwrap();

    let contact_db = Connection::open(loc.root().join("db_storage/contact/contact.db")).unwrap();
    let (in_room, flag, local_type, delete_flag): (i64, i64, i64, i64) = contact_db
        .query_row(
            "SELECT is_in_chat_room, flag, local_type, delete_flag FROM contact WHERE username=?1",
            [room],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!((in_room, flag, local_type, delete_flag), (2, 0, 2, 0));
}
