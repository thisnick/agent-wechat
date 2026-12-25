use md5::{Digest, Md5};
use rusqlite::{params, Connection};
use wechat_profile::*;

fn sample_fields(
    local_type: i64,
    time: i64,
    sort_seq: i64,
    content: &str,
    compressed: bool,
) -> RawFields {
    let mut fields = RawFields::new();
    for (k, v) in [
        ("local_type", local_type),
        ("sort_seq", sort_seq),
        ("create_time", time),
        ("status", 3),
        ("upload_status", 0),
        ("download_status", 0),
        ("server_seq", 10),
        ("origin_source", 2),
        ("WCDB_CT_message_content", if compressed { 4 } else { 0 }),
        ("WCDB_CT_source", 4),
    ] {
        fields.insert(k.into(), SqlValue::Integer(v.to_string()));
    }
    fields.insert(
        "message_content".into(),
        if compressed {
            compressed_profile_field(content.as_bytes()).unwrap()
        } else {
            SqlValue::Text(content.into())
        },
    );
    fields.insert(
        "source".into(),
        compressed_profile_field(b"<msgsource/>").unwrap(),
    );
    fields.insert("compress_content".into(), SqlValue::Text(String::new()));
    fields
}

fn write_options(intent: &str) -> WriteOptions {
    WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: intent.into(),
    }
}

fn read_options() -> ReadOptions {
    ReadOptions {
        stopped_or_consistent_snapshot: true,
        ..Default::default()
    }
}

fn open_encrypted(location: &ProfileLocation, keys: &KeyFile, relative: &str) -> Connection {
    use base64::Engine;
    let dir = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let key_path = dir.path().join("keys.json");
    keys.write_new(&key_path).unwrap();
    let encoded: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&key_path).unwrap()).unwrap();
    let entry = encoded["databases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["relativePath"].as_str() == Some(relative))
        .unwrap();
    let raw = base64::engine::general_purpose::STANDARD
        .decode(entry["rawPageKeyBase64"].as_str().unwrap())
        .unwrap();
    let salt_hex = entry["saltHex"].as_str().unwrap();
    let hex_key = format!("{}{salt_hex}", hex::encode(raw));
    let path = location.root().join("db_storage").join(relative);
    let c = Connection::open(path).unwrap();
    c.execute_batch(&format!(
        "PRAGMA key=\"x'{hex_key}'\";PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;"
    ))
    .unwrap();
    c
}

struct LegacyRow<'a> {
    peer: &'a str,
    server_id: i64,
    local_type: i64,
    time: i64,
    sort_seq: i64,
    content: &'a str,
    compressed: bool,
}

/// Insert a pre-fix legacy business-peer row directly into `message/message_0.db`,
/// simulating messages written before this fix without moving them.
fn insert_legacy_row_in_message_0(
    location: &ProfileLocation,
    keys: &KeyFile,
    row: &LegacyRow<'_>,
) -> SourceMessageId {
    let table = format!("Msg_{:x}", Md5::digest(row.peer.as_bytes()));
    let c = open_encrypted(location, keys, "message/message_0.db");
    let ddl = format!(
        "CREATE TABLE IF NOT EXISTS \"{table}\"(local_id INTEGER PRIMARY KEY AUTOINCREMENT,\
         server_id INTEGER,local_type INTEGER,sort_seq INTEGER,real_sender_id INTEGER,\
         create_time INTEGER,status INTEGER,upload_status INTEGER,download_status INTEGER,\
         server_seq INTEGER,origin_source INTEGER,source TEXT,message_content TEXT,\
         compress_content TEXT,packed_info_data BLOB,WCDB_CT_message_content INTEGER DEFAULT NULL,\
         WCDB_CT_source INTEGER DEFAULT NULL);\
         CREATE INDEX IF NOT EXISTS \"{table}_SERVERID\" ON \"{table}\"(server_id);\
         CREATE INDEX IF NOT EXISTS \"{table}_SORTSEQ\" ON \"{table}\"(sort_seq);\
         CREATE INDEX IF NOT EXISTS \"{table}_TYPE_SEQ\" ON \"{table}\"(local_type,sort_seq);\
         CREATE INDEX IF NOT EXISTS \"{table}_SENDERID\" ON \"{table}\"(real_sender_id);"
    );
    c.execute_batch(&ddl).unwrap();
    c.execute(
        "INSERT INTO Name2Id(user_name,is_session) VALUES(?1,0) ON CONFLICT(user_name) DO NOTHING",
        [row.peer],
    )
    .unwrap();
    c.execute(
        "INSERT INTO Name2Id(user_name,is_session) VALUES('synthetic_self',0) ON CONFLICT(user_name) DO NOTHING",
        [],
    )
    .unwrap();
    let from: i64 = c
        .query_row(
            "SELECT rowid FROM Name2Id WHERE user_name=?1",
            [row.peer],
            |r| r.get(0),
        )
        .unwrap();
    let to: i64 = c
        .query_row(
            "SELECT rowid FROM Name2Id WHERE user_name='synthetic_self'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let packed = vec![8u8, from as u8, 16u8, to as u8, 88u8, 0u8];
    let source = zstd::bulk::compress(b"<msgsource/>", 3).unwrap();
    if row.compressed {
        let body = zstd::bulk::compress(row.content.as_bytes(), 3).unwrap();
        c.execute(
            &format!(
                "INSERT INTO \"{table}\"(server_id,local_type,sort_seq,real_sender_id,create_time,\
                 status,upload_status,download_status,server_seq,origin_source,source,\
                 message_content,compress_content,packed_info_data,WCDB_CT_message_content,\
                 WCDB_CT_source) VALUES(?1,?2,?3,?4,?5,3,0,0,10,2,?6,?7,'',?8,4,4)"
            ),
            params![
                row.server_id,
                row.local_type,
                row.sort_seq,
                from,
                row.time,
                source,
                body,
                packed
            ],
        )
        .unwrap();
    } else {
        c.execute(
            &format!(
                "INSERT INTO \"{table}\"(server_id,local_type,sort_seq,real_sender_id,create_time,\
                 status,upload_status,download_status,server_seq,origin_source,source,\
                 message_content,compress_content,packed_info_data,WCDB_CT_message_content,\
                 WCDB_CT_source) VALUES(?1,?2,?3,?4,?5,3,0,0,10,2,?6,?7,'',?8,0,4)"
            ),
            params![
                row.server_id,
                row.local_type,
                row.sort_seq,
                from,
                row.time,
                source,
                row.content,
                packed
            ],
        )
        .unwrap();
    }
    let local_id = c.last_insert_rowid();
    SourceMessageId {
        database: "message/message_0.db".into(),
        table,
        local_id: local_id.to_string(),
    }
}

fn page_all_messages(
    reader: &ProfileReader,
    peer: &str,
) -> Vec<(Option<String>, String, Option<String>)> {
    let mut cursor = None;
    let mut seen = Vec::new();
    loop {
        let page = reader
            .messages(&MessageQuery {
                chat: Some(peer.into()),
                limit: Some(1),
                cursor: cursor.clone(),
                ..Default::default()
            })
            .unwrap();
        for m in page.items {
            seen.push((
                m.server_message_id.clone(),
                m.id.database.clone(),
                m.content.text.clone(),
            ));
        }
        cursor = page.next_cursor;
        if cursor.is_none() {
            return seen;
        }
    }
}

fn incoming_text_projection(
    peer: &str,
    server_id: &str,
    time: i64,
    sort_seq: i64,
    body: &str,
) -> MessageProjection {
    MessageProjection {
        peer: peer.into(),
        sender: peer.into(),
        from: peer.into(),
        to: "synthetic_self".into(),
        server_message_id: server_id.into(),
        fields: sample_fields(1, time, sort_seq, body, false),
        packed_other_fields: vec![88, 0],
    }
}

fn session_summary(location: &ProfileLocation, keys: &KeyFile, peer: &str) -> String {
    open_encrypted(location, keys, "session/session.db")
        .query_row(
            "SELECT summary FROM SessionTable WHERE username=?1",
            [peer],
            |r| r.get(0),
        )
        .unwrap()
}

fn unread_session_for(
    peer: &str,
    source: SourceMessageId,
    summary: &str,
) -> MessageSessionProjection {
    MessageSessionProjection {
        source,
        peer: peer.into(),
        summary: summary.into(),
        outgoing: false,
        unread: true,
        sender: Some(peer.into()),
        sender_display: None,
        created_by_this_intent: true,
    }
}

#[test]
fn official_account_and_ordinary_messages_route_to_their_official_databases() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("synthetic_account");
    let (location, keys, _) = initialize_profile(&root, &[7; 32]).unwrap();
    assert!(keys.databases.contains_key("message/biz_message_0.db"));
    assert!(keys.databases.contains_key("message/message_0.db"));

    let cases = [
        ("gh_synthetic0000", "message/biz_message_0.db"),
        ("phacct_synthetic", "message/biz_message_0.db"),
        ("newsapp", "message/biz_message_0.db"),
        ("notifymessage", "message/biz_message_0.db"),
        ("notification_messages", "message/biz_message_0.db"),
        ("brandprivatemsg@hardcode", "message/biz_message_0.db"),
        ("person@qy_u", "message/biz_message_0.db"),
        ("room@qy_g", "message/biz_message_0.db"),
        ("mphelper", "message/biz_message_0.db"),
        ("wxid_synthetic0000", "message/message_0.db"),
        ("room@chatroom", "message/message_0.db"),
        ("person@openim", "message/message_0.db"),
        ("group@im.chatroom", "message/message_0.db"),
        ("agent@kefu.openim", "message/message_0.db"),
        ("gh_synthetic0000@app", "message/message_0.db"),
        ("weixin", "message/message_0.db"),
        ("filehelper", "message/message_0.db"),
        ("brandsessionholder", "message/message_0.db"),
        ("brandservicesessionholder", "message/message_0.db"),
    ];

    for (idx, (peer, expected_db)) in cases.iter().enumerate() {
        let sid = (90_000 + idx as u64).to_string();
        let time = 1_700_000_000 + idx as i64;
        let options = write_options(&format!("intent-{idx}"));
        let sort =
            choose_message_sort_sequence(&location, &keys, peer, &sid, time, &options).unwrap();
        let applied = apply_message_projection(
            &location,
            &keys,
            &MessageProjection {
                peer: (*peer).into(),
                sender: (*peer).into(),
                from: (*peer).into(),
                to: "synthetic_self".into(),
                server_message_id: sid.clone(),
                fields: sample_fields(1, time, sort, "hello", false),
                packed_other_fields: vec![88, 0],
            },
            &options,
        )
        .unwrap();
        assert_eq!(applied.source_id.database, *expected_db, "peer {peer}");
        assert!(applied.inserted);
        assert_eq!(
            find_projected_message(&location, &keys, peer, &sid, &options).unwrap(),
            Some(applied.source_id)
        );
    }
}

#[test]
fn split_chat_reads_completely_in_order_without_duplicates_and_handles_replays_and_session() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("synthetic_account");
    let (location, keys, _) = initialize_profile(&root, &[9; 32]).unwrap();
    let peer = "gh_split_chat";
    let t0 = 1_700_001_000i64;
    let t1 = 1_700_001_005i64;

    // Two pre-fix rows already stored in message_0.db (never moved or rewritten).
    let legacy_1 = insert_legacy_row_in_message_0(
        &location,
        &keys,
        &LegacyRow {
            peer,
            server_id: 100,
            local_type: 1,
            time: t0,
            sort_seq: t0 * 1000,
            content: "legacy-1",
            compressed: false,
        },
    );
    let legacy_2 = insert_legacy_row_in_message_0(
        &location,
        &keys,
        &LegacyRow {
            peer,
            server_id: 101,
            local_type: 1,
            time: t1,
            sort_seq: t1 * 1000,
            content: "legacy-2",
            compressed: false,
        },
    );
    let options = write_options("intent-legacy-session");
    apply_message_session_projection(
        &location,
        &keys,
        &unread_session_for(peer, legacy_2.clone(), "legacy-2"),
        &options,
    )
    .unwrap();

    // Replaying legacy server_id 100 must reconcile against message_0.db, never duplicate into biz_message_0.db.
    let replay_sort =
        choose_message_sort_sequence(&location, &keys, peer, "100", t0, &options).unwrap();
    assert_eq!(replay_sort, t0 * 1000);
    let replay = apply_message_projection(
        &location,
        &keys,
        &incoming_text_projection(peer, "100", t0, replay_sort, "legacy-1"),
        &options,
    )
    .unwrap();
    assert!(!replay.inserted);
    assert_eq!(replay.source_id, legacy_1);

    // New message arriving in the SAME second t1 as legacy_2 gets slot t1*1000 + 1 in biz_message_0.db (local_id = 1).
    let sort_200 =
        choose_message_sort_sequence(&location, &keys, peer, "200", t1, &options).unwrap();
    assert_eq!(sort_200, t1 * 1000 + 1);
    let new_1 = apply_message_projection(
        &location,
        &keys,
        &incoming_text_projection(peer, "200", t1, sort_200, "biz-1"),
        &options,
    )
    .unwrap();
    assert!(new_1.inserted);
    assert_eq!(new_1.source_id.database, "message/biz_message_0.db");
    assert_eq!(new_1.source_id.local_id, "1");

    // Session projection must update summary & increment unread even though old.last_msg_locald_id=2 > 1 at same second t1.
    let sess_200 = unread_session_for(peer, new_1.source_id.clone(), "biz-1");
    apply_message_session_projection(&location, &keys, &sess_200, &options).unwrap();
    apply_message_session_projection(&location, &keys, &sess_200, &options).unwrap();

    // Another new message at t1 + 10 in biz_message_0.db.
    let t2 = t1 + 10;
    let sort_201 =
        choose_message_sort_sequence(&location, &keys, peer, "201", t2, &options).unwrap();
    let new_2 = apply_message_projection(
        &location,
        &keys,
        &incoming_text_projection(peer, "201", t2, sort_201, "biz-2"),
        &options,
    )
    .unwrap();
    assert_eq!(new_2.source_id.database, "message/biz_message_0.db");
    apply_message_session_projection(
        &location,
        &keys,
        &unread_session_for(peer, new_2.source_id.clone(), "biz-2"),
        &options,
    )
    .unwrap();

    // Verify paging across split shards with limit=1 returns all 4 messages in exact order, zero duplicates.
    let reader = ProfileReader::open(location.clone(), keys.clone(), read_options()).unwrap();
    assert_eq!(
        page_all_messages(&reader, peer),
        vec![
            (
                Some("201".into()),
                "message/biz_message_0.db".into(),
                Some("biz-2".into())
            ),
            (
                Some("200".into()),
                "message/biz_message_0.db".into(),
                Some("biz-1".into())
            ),
            (
                Some("101".into()),
                "message/message_0.db".into(),
                Some("legacy-2".into())
            ),
            (
                Some("100".into()),
                "message/message_0.db".into(),
                Some("legacy-1".into())
            ),
        ]
    );

    // message_references agrees with paged order.
    let refs = reader.message_references(Some(peer), 100).unwrap();
    assert_eq!(
        refs.into_iter().map(|r| r.id).collect::<Vec<_>>(),
        vec![
            new_2.source_id.clone(),
            new_1.source_id.clone(),
            legacy_2.clone(),
            legacy_1.clone()
        ]
    );

    // latest_messages picks newest message accurately.
    let latest = reader
        .latest_messages(&[peer.into()], Some("synthetic_self"))
        .unwrap();
    assert_eq!(latest[peer].server_message_id.as_deref(), Some("201"));

    // Session unread count reflects legacy_2 + biz-1 + biz-2 = 3.
    let threads = reader.threads(&ListQuery::default()).unwrap();
    let thread = threads.items.iter().find(|t| t.username == peer).unwrap();
    assert_eq!(thread.unread_count, Some(3));
}

#[test]
fn split_chat_same_second_same_local_id_updates_session_and_latest_message() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("synthetic_account");
    let (location, keys, _) = initialize_profile(&root, &[11; 32]).unwrap();
    let peer = "gh_same_second";
    let t = 1_700_002_000i64;
    let options = write_options("intent-same-second");

    // Single legacy row in message_0.db gets local_id = 1, sort_seq = t*1000.
    let legacy = insert_legacy_row_in_message_0(
        &location,
        &keys,
        &LegacyRow {
            peer,
            server_id: 500,
            local_type: 1,
            time: t,
            sort_seq: t * 1000,
            content: "old-in-message-0",
            compressed: false,
        },
    );
    assert_eq!(legacy.local_id, "1");
    apply_message_session_projection(
        &location,
        &keys,
        &MessageSessionProjection {
            source: legacy,
            peer: peer.into(),
            summary: "old-in-message-0".into(),
            outgoing: false,
            unread: true,
            sender: Some(peer.into()),
            sender_display: None,
            created_by_this_intent: true,
        },
        &options,
    )
    .unwrap();

    // First row in biz_message_0.db ALSO gets local_id = 1 at SAME second t, sort_seq = t*1000 + 1.
    let sort = choose_message_sort_sequence(&location, &keys, peer, "501", t, &options).unwrap();
    assert_eq!(sort, t * 1000 + 1);
    let newer = apply_message_projection(
        &location,
        &keys,
        &MessageProjection {
            peer: peer.into(),
            sender: peer.into(),
            from: peer.into(),
            to: "synthetic_self".into(),
            server_message_id: "501".into(),
            fields: sample_fields(1, t, sort, "new-in-biz-0", false),
            packed_other_fields: vec![88, 0],
        },
        &options,
    )
    .unwrap();
    assert_eq!(newer.source_id.database, "message/biz_message_0.db");
    assert_eq!(newer.source_id.local_id, "1");

    let sess = MessageSessionProjection {
        source: newer.source_id.clone(),
        peer: peer.into(),
        summary: "new-in-biz-0".into(),
        outgoing: false,
        unread: true,
        sender: Some(peer.into()),
        sender_display: None,
        created_by_this_intent: true,
    };
    apply_message_session_projection(&location, &keys, &sess, &options).unwrap();
    apply_message_session_projection(&location, &keys, &sess, &options).unwrap();

    let reader = ProfileReader::open(location, keys, read_options()).unwrap();
    let latest = reader
        .latest_messages(&[peer.into()], Some("synthetic_self"))
        .unwrap();
    assert_eq!(latest[peer].server_message_id.as_deref(), Some("501"));
    assert_eq!(latest[peer].id.database, "message/biz_message_0.db");

    let threads = reader.threads(&ListQuery::default()).unwrap();
    let thread = threads.items.iter().find(|t| t.username == peer).unwrap();
    assert_eq!(thread.unread_count, Some(2));
}

#[test]
fn split_chat_recalls_and_upload_notices_work_across_both_databases() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("synthetic_account");
    let (location, keys, _) = initialize_profile(&root, &[12; 32]).unwrap();
    let peer = "gh_mutations";
    let options = write_options("intent-mutations");

    // Recall a legacy row in message_0.db and a new row in biz_message_0.db.
    let legacy = insert_legacy_row_in_message_0(
        &location,
        &keys,
        &LegacyRow {
            peer,
            server_id: 600,
            local_type: 1,
            time: 1_700_003_000,
            sort_seq: 1_700_003_000_000,
            content: "old text",
            compressed: false,
        },
    );
    let new_row = apply_message_projection(
        &location,
        &keys,
        &MessageProjection {
            peer: peer.into(),
            sender: peer.into(),
            from: peer.into(),
            to: "synthetic_self".into(),
            server_message_id: "601".into(),
            fields: sample_fields(1, 1_700_003_010, 1_700_003_010_000, "new text", false),
            packed_other_fields: vec![88, 0],
        },
        &options,
    )
    .unwrap();

    let recalled_legacy =
        apply_recall_projection(&location, &keys, peer, "600", Some(1_700_003_005), &options)
            .unwrap();
    assert_eq!(recalled_legacy, Some(legacy.clone()));
    let recalled_new =
        apply_recall_projection(&location, &keys, peer, "601", Some(1_700_003_015), &options)
            .unwrap();
    assert_eq!(recalled_new, Some(new_row.source_id.clone()));

    // Upload notice completion on a notice in biz_message_0.db and removal on a legacy notice in message_0.db.
    let notice_type = (74i64 << 32) | 49;
    let legacy_notice = insert_legacy_row_in_message_0(
        &location,
        &keys,
        &LegacyRow {
            peer,
            server_id: 700,
            local_type: notice_type,
            time: 1_700_003_020,
            sort_seq: 1_700_003_020_000,
            content: "<msg><appmsg><type>74</type></appmsg></msg>",
            compressed: true,
        },
    );
    let biz_notice = apply_message_projection(
        &location,
        &keys,
        &MessageProjection {
            peer: peer.into(),
            sender: peer.into(),
            from: peer.into(),
            to: "synthetic_self".into(),
            server_message_id: "701".into(),
            fields: sample_fields(
                notice_type,
                1_700_003_030,
                1_700_003_030_000,
                "<msg><appmsg><type>74</type></appmsg></msg>",
                true,
            ),
            packed_other_fields: vec![88, 0],
        },
        &options,
    )
    .unwrap();

    let completed = apply_file_upload_completion(
        &location,
        &keys,
        &FileUploadCompletion {
            peer: peer.into(),
            notice_server_id: "701".into(),
            file_server_id: "702".into(),
            file_subtype: 6,
            content: "<msg><appmsg><type>6</type><title>doc.pdf</title></appmsg></msg>".into(),
            source: "<msgsource/>".into(),
        },
        &options,
    )
    .unwrap();
    assert_eq!(completed, Some(biz_notice.source_id));

    let removed =
        apply_file_upload_notice_removal(&location, &keys, peer, "700", &options).unwrap();
    assert_eq!(removed, Some(legacy_notice));
}

#[test]
fn initialize_missing_biz_message_db_and_refuse_rotated_biz_shard() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("synthetic_account");
    let password = [42u8; 32];
    let (location, mut keys, _) = initialize_profile(&root, &password).unwrap();

    // Simulate a pre-fix daemon profile that has message_0.db but no biz_message_0.db.
    let biz_path = location.root().join("db_storage/message/biz_message_0.db");
    std::fs::remove_file(&biz_path).unwrap();
    keys.databases.remove(BIZ_MESSAGE_DATABASE);
    let options = write_options("intent-init-biz");

    assert!(matches!(
        apply_initialize_biz_messages(&location, &keys, &[43; 32], &options),
        Err(ProfileError::KeyMismatch(_))
    ));
    let key = apply_initialize_biz_messages(&location, &keys, &password, &options).unwrap();
    assert_eq!(key.relative_path, BIZ_MESSAGE_DATABASE);
    keys.databases.insert(key.relative_path.clone(), key);
    assert_eq!(
        verify_profile_password(&location, &keys, &password).unwrap(),
        12
    );

    // Must never overwrite an existing biz_message_0.db.
    assert!(apply_initialize_biz_messages(&location, &keys, &password, &options).is_err());

    // Adding a rotated biz_message_1.db must refuse writes to business peers while ordinary peers still work.
    std::fs::copy(
        &biz_path,
        location.root().join("db_storage/message/biz_message_1.db"),
    )
    .unwrap();
    let err = apply_message_projection(
        &location,
        &keys,
        &incoming_text_projection(
            "gh_rotated",
            "800",
            1_700_004_000,
            1_700_004_000_000,
            "blocked",
        ),
        &options,
    );
    assert!(matches!(err, Err(ProfileError::WritesUnsupported)));
    let ordinary = apply_message_projection(
        &location,
        &keys,
        &incoming_text_projection(
            "wxid_still_works",
            "801",
            1_700_004_001,
            1_700_004_001_000,
            "ok",
        ),
        &options,
    )
    .unwrap();
    assert_eq!(ordinary.source_id.database, "message/message_0.db");
    // Ordinary-chat recall also succeeds while biz_message_1.db is present (even without message_fts.db).
    let recalled_ordinary = apply_recall_projection(
        &location,
        &keys,
        "wxid_still_works",
        "801",
        Some(1_700_004_005),
        &options,
    )
    .unwrap();
    assert_eq!(recalled_ordinary, Some(ordinary.source_id));

    // Refuses initializing biz_message_0.db on a rotated ordinary shard family too.
    std::fs::remove_file(&biz_path).unwrap();
    std::fs::remove_file(location.root().join("db_storage/message/biz_message_1.db")).unwrap();
    keys.databases.remove(BIZ_MESSAGE_DATABASE);
    std::fs::copy(
        location.root().join("db_storage/message/message_0.db"),
        location.root().join("db_storage/message/message_1.db"),
    )
    .unwrap();
    assert!(matches!(
        apply_initialize_biz_messages(&location, &keys, &password, &options),
        Err(ProfileError::WritesUnsupported)
    ));
}

#[test]
fn split_chat_identical_same_second_preview_recall_and_replay() {
    let dir = tempfile::tempdir().unwrap();
    let (location, keys, _) = initialize_profile(dir.path().join("synthetic"), &[15; 32]).unwrap();
    let peer = "gh_same_preview";
    let t = 1_700_005_000i64;
    let options = write_options("intent-same-preview");

    let legacy_photo = insert_legacy_row_in_message_0(
        &location,
        &keys,
        &LegacyRow {
            peer,
            server_id: 900,
            local_type: 3,
            time: t,
            sort_seq: t * 1000,
            content: "<msg><img md5=\"a\"/></msg>",
            compressed: false,
        },
    );
    apply_message_session_projection(
        &location,
        &keys,
        &unread_session_for(peer, legacy_photo.clone(), "[Photo]"),
        &options,
    )
    .unwrap();

    // Second photo in biz_message_0.db at SAME second and SAME local_id=1 with IDENTICAL summary "[Photo]".
    let sort_901 =
        choose_message_sort_sequence(&location, &keys, peer, "901", t, &options).unwrap();
    let biz_photo = apply_message_projection(
        &location,
        &keys,
        &MessageProjection {
            peer: peer.into(),
            sender: peer.into(),
            from: peer.into(),
            to: "synthetic_self".into(),
            server_message_id: "901".into(),
            fields: sample_fields(3, t, sort_901, "<msg><img md5=\"b\"/></msg>", false),
            packed_other_fields: vec![88, 0],
        },
        &options,
    )
    .unwrap();
    assert_eq!(biz_photo.source_id.local_id, "1");
    let sess_901 = unread_session_for(peer, biz_photo.source_id.clone(), "[Photo]");
    apply_message_session_projection(&location, &keys, &sess_901, &options).unwrap();
    apply_message_session_projection(&location, &keys, &sess_901, &options).unwrap();
    let reader = ProfileReader::open(location.clone(), keys.clone(), read_options()).unwrap();
    let thread = reader
        .threads(&ListQuery::default())
        .unwrap()
        .items
        .into_iter()
        .find(|t| t.username == peer)
        .unwrap();
    assert_eq!(thread.unread_count, Some(2));
    drop(reader);

    // Recalling the older legacy row (local_id=1, T) must NOT overwrite SessionTable showing newer biz row (local_id=1, T).
    apply_recall_projection(&location, &keys, peer, "900", Some(t + 1), &options).unwrap();
    assert_eq!(session_summary(&location, &keys, peer), "[Photo]");

    // Out-of-order replay of biz row 1 (local_id=1, T) must not overwrite SessionTable backwards from biz row 2 (local_id=2, T).
    let _legacy_2 = insert_legacy_row_in_message_0(
        &location,
        &keys,
        &LegacyRow {
            peer,
            server_id: 902,
            local_type: 1,
            time: t,
            sort_seq: t * 1000,
            content: "legacy-2",
            compressed: false,
        },
    );
    let sort_903 =
        choose_message_sort_sequence(&location, &keys, peer, "903", t, &options).unwrap();
    let biz_2 = apply_message_projection(
        &location,
        &keys,
        &incoming_text_projection(peer, "903", t, sort_903, "newest"),
        &options,
    )
    .unwrap();
    assert_eq!(biz_2.source_id.local_id, "2");
    apply_message_session_projection(
        &location,
        &keys,
        &unread_session_for(peer, biz_2.source_id, "newest"),
        &options,
    )
    .unwrap();
    apply_message_session_projection(&location, &keys, &sess_901, &options).unwrap();
    assert_eq!(session_summary(&location, &keys, peer), "newest");
}

#[test]
fn split_chat_media_group_and_resource_variants() {
    let dir = tempfile::tempdir().unwrap();
    let (location, keys, _) = initialize_profile(dir.path().join("synthetic"), &[16; 32]).unwrap();
    let peer = "gh_split_album";
    let t = 1_700_006_000i64;
    let options = write_options("intent-split-album");
    let group = MediaGroup::new("0123456789abcdef0123456789abcdef", 2, 1).unwrap();
    let xml = "<msg><img md5=\"a\"/><extcommoninfo><groupinfo><type>1</type>\
               <id>0123456789abcdef0123456789abcdef</id><count>2</count></groupinfo></extcommoninfo></msg>";

    let legacy = insert_legacy_row_in_message_0(
        &location,
        &keys,
        &LegacyRow {
            peer,
            server_id: 910,
            local_type: 3,
            time: t,
            sort_seq: t * 1000,
            content: xml,
            compressed: false,
        },
    );
    // Mark legacy row as grouped in packed_info_data and seed MessageGroupTimeInfo in message_0.db.
    let c = open_encrypted(&location, &keys, "message/message_0.db");
    let mut packed: Vec<u8> = c
        .query_row(
            &format!(
                "SELECT packed_info_data FROM \"{}\" WHERE local_id=1",
                legacy.table
            ),
            [],
            |r| r.get(0),
        )
        .unwrap();
    packed.extend_from_slice(MediaGroup::packed_field(true));
    c.execute(
        &format!(
            "UPDATE \"{}\" SET packed_info_data=?1 WHERE local_id=1",
            legacy.table
        ),
        [packed],
    )
    .unwrap();
    let chat_id: i64 = c
        .query_row(
            "SELECT rowid FROM Name2Id WHERE user_name=?1",
            [peer],
            |r| r.get(0),
        )
        .unwrap();
    c.execute(
        "INSERT INTO MessageGroupTimeInfo(chatname_id,group_id,create_time,initial_sort_seq,birth_time) \
         VALUES(?1,?2,?3,?4,?5)",
        params![chat_id, group.id, t, t * 1000, t],
    )
    .unwrap();
    drop(c);

    // Second album photo lands in biz_message_0.db at SAME local_id=1 and SAME group time t.
    let placement = apply_media_group_placement(
        &location,
        &keys,
        peer,
        "911",
        &group,
        t + 5,
        t + 10,
        &options,
    )
    .unwrap();
    assert_eq!(placement.create_time, t);
    assert_eq!(placement.sort_seq, t * 1000 + 1);
    let mut packed_other = vec![88, 0];
    packed_other.extend_from_slice(MediaGroup::packed_field(true));
    let second = apply_message_projection(
        &location,
        &keys,
        &MessageProjection {
            peer: peer.into(),
            sender: peer.into(),
            from: peer.into(),
            to: "synthetic_self".into(),
            server_message_id: "911".into(),
            fields: sample_fields(3, placement.create_time, placement.sort_seq, xml, false),
            packed_other_fields: packed_other,
        },
        &options,
    )
    .unwrap();
    assert_eq!(second.source_id.database, "message/biz_message_0.db");
    assert_eq!(second.source_id.local_id, "1");

    // Both same-second, same-local_id rows cache MessageResourceInfo independently by message_svr_id.
    for source in [&legacy, &second.source_id] {
        apply_media_resource_variants(
            &location,
            &keys,
            &MediaResourceProjection {
                source: source.clone(),
                chat: peer.into(),
                packed_info: vec![],
                details: vec![],
            },
            &options,
        )
        .unwrap();
    }

    // Paging with limit=1 keeps the split media group together on one page.
    let reader = ProfileReader::open(location, keys, read_options()).unwrap();
    let page = reader
        .messages(&MessageQuery {
            chat: Some(peer.into()),
            limit: Some(1),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(page.items.len(), 2);
    assert_eq!(
        reader
            .media_group_extent(&[second.source_id, legacy])
            .unwrap(),
        1
    );
}

#[test]
fn split_chat_pat_deletion_and_ordinary_chat_without_biz_key() {
    let dir = tempfile::tempdir().unwrap();
    let (location, keys, _) = initialize_profile(dir.path().join("synthetic"), &[17; 32]).unwrap();
    let options = write_options("intent-pat-split");

    // Ordinary chat deletion succeeds even if KeyFile omits biz_message_0.db.
    let ord = apply_message_projection(
        &location,
        &keys,
        &MessageProjection {
            peer: "room@chatroom".into(),
            sender: String::new(),
            from: "room@chatroom".into(),
            to: "room@chatroom".into(),
            server_message_id: "920".into(),
            fields: sample_fields(
                PAT_LOCAL_TYPE as i64,
                1_700_007_000,
                1_700_007_000_000,
                "pat",
                false,
            ),
            packed_other_fields: vec![],
        },
        &options,
    )
    .unwrap();
    apply_message_session_projection(
        &location,
        &keys,
        &unread_session_for("room@chatroom", ord.source_id.clone(), "pat"),
        &options,
    )
    .unwrap();
    let mut partial_keys = keys.clone();
    partial_keys.databases.remove(BIZ_MESSAGE_DATABASE);
    assert!(delete_projected_message(
        &location,
        &partial_keys,
        &ord.source_id,
        PAT_LOCAL_TYPE,
        &options
    )
    .unwrap());

    // Split business chat: deleting older legacy pat at (local_id=1, T) does not clobber newer biz pat at (local_id=1, T).
    let peer = "room@qy_g";
    let t = 1_700_007_100i64;
    let legacy_pat = insert_legacy_row_in_message_0(
        &location,
        &keys,
        &LegacyRow {
            peer,
            server_id: 921,
            local_type: PAT_LOCAL_TYPE as i64,
            time: t,
            sort_seq: t * 1000,
            content: "old pat",
            compressed: false,
        },
    );
    let biz_pat = apply_message_projection(
        &location,
        &keys,
        &MessageProjection {
            peer: peer.into(),
            sender: String::new(),
            from: peer.into(),
            to: peer.into(),
            server_message_id: "922".into(),
            fields: sample_fields(PAT_LOCAL_TYPE as i64, t, t * 1000 + 1, "new pat", false),
            packed_other_fields: vec![],
        },
        &options,
    )
    .unwrap();
    apply_message_session_projection(
        &location,
        &keys,
        &unread_session_for(peer, biz_pat.source_id, "new pat"),
        &options,
    )
    .unwrap();
    assert!(
        delete_projected_message(&location, &keys, &legacy_pat, PAT_LOCAL_TYPE, &options).unwrap()
    );
    assert_eq!(session_summary(&location, &keys, peer), "new pat");
}

#[test]
fn apply_incoming_text_reconciles_legacy_and_writes_new_to_biz_shard() {
    let dir = tempfile::tempdir().unwrap();
    let (location, keys, _) = initialize_profile(dir.path().join("synthetic"), &[18; 32]).unwrap();
    let peer = "gh_incoming_text";
    let t = 1_700_008_000i64;
    let options = write_options("intent-incoming-text");

    // Seed an existing row in message_0.db, plus an initialized table/Name2Id in biz_message_0.db & SessionTable.
    let legacy = insert_legacy_row_in_message_0(
        &location,
        &keys,
        &LegacyRow {
            peer,
            server_id: 930,
            local_type: 1,
            time: t,
            sort_seq: t * 1000,
            content: "legacy text",
            compressed: false,
        },
    );
    apply_message_session_projection(
        &location,
        &keys,
        &unread_session_for(peer, legacy.clone(), "legacy text"),
        &options,
    )
    .unwrap();
    let seed_biz = apply_message_projection(
        &location,
        &keys,
        &incoming_text_projection(peer, "929", t - 10, (t - 10) * 1000, "older biz"),
        &options,
    )
    .unwrap();
    assert_eq!(seed_biz.source_id.database, "message/biz_message_0.db");

    // Replaying legacy server_id 930 must reconcile against message_0.db without duplicating into biz_message_0.db.
    let replayed = apply_incoming_text(
        &location,
        &keys,
        &IncomingText {
            peer: peer.into(),
            own_username: "synthetic_self".into(),
            server_message_id: "930".into(),
            server_sequence: 10,
            create_time: t,
            content: "legacy text".into(),
            source_xml: "<msgsource/>".into(),
            unread: true,
        },
        &options,
    )
    .unwrap();
    assert!(!replayed.message_inserted);
    assert_eq!(replayed.source_id, legacy);

    // Same-second collision against legacy row in message_0.db is refused.
    let collision = apply_incoming_text(
        &location,
        &keys,
        &IncomingText {
            peer: peer.into(),
            own_username: "synthetic_self".into(),
            server_message_id: "931".into(),
            server_sequence: 11,
            create_time: t,
            content: "collide".into(),
            source_xml: "<msgsource/>".into(),
            unread: true,
        },
        &options,
    );
    assert!(matches!(collision, Err(ProfileError::WritesUnsupported)));

    // New second writes into biz_message_0.db.
    let fresh = apply_incoming_text(
        &location,
        &keys,
        &IncomingText {
            peer: peer.into(),
            own_username: "synthetic_self".into(),
            server_message_id: "932".into(),
            server_sequence: 12,
            create_time: t + 1,
            content: "fresh text".into(),
            source_xml: "<msgsource/>".into(),
            unread: true,
        },
        &options,
    )
    .unwrap();
    assert!(fresh.message_inserted);
    assert_eq!(fresh.source_id.database, "message/biz_message_0.db");
}

#[test]
fn cross_shard_duplicate_server_id_prefers_biz_shard_while_intra_shard_duplicate_fails() {
    let dir = tempfile::tempdir().unwrap();
    let (location, keys, _) = initialize_profile(dir.path().join("synthetic"), &[19; 32]).unwrap();
    let peer = "gh_cross_dup";
    let t = 1_700_009_000i64;
    let options = write_options("intent-cross-dup");

    // Pre-existing taken-over profile state: same server_id 940 exists once in biz_message_0.db
    // (written by official client) and once in message_0.db (written by older daemon).
    let biz_row = apply_message_projection(
        &location,
        &keys,
        &incoming_text_projection(peer, "940", t, t * 1000, "same body"),
        &options,
    )
    .unwrap();
    assert_eq!(biz_row.source_id.database, "message/biz_message_0.db");
    let _legacy_dup = insert_legacy_row_in_message_0(
        &location,
        &keys,
        &LegacyRow {
            peer,
            server_id: 940,
            local_type: 1,
            time: t,
            sort_seq: t * 1000,
            content: "same body",
            compressed: false,
        },
    );

    // Lookup, sort-sequence choice, and replay all prefer the canonical biz_message_0.db row.
    assert_eq!(
        find_projected_message(&location, &keys, peer, "940", &options).unwrap(),
        Some(biz_row.source_id.clone())
    );
    assert_eq!(
        choose_message_sort_sequence(&location, &keys, peer, "940", t, &options).unwrap(),
        t * 1000
    );
    let replayed = apply_message_projection(
        &location,
        &keys,
        &incoming_text_projection(peer, "940", t, t * 1000, "same body"),
        &options,
    )
    .unwrap();
    assert!(!replayed.inserted);
    assert_eq!(replayed.source_id, biz_row.source_id);

    // A second copy within the SAME file (message_0.db) still fails with InvalidMetadata.
    let _second_in_legacy = insert_legacy_row_in_message_0(
        &location,
        &keys,
        &LegacyRow {
            peer,
            server_id: 940,
            local_type: 1,
            time: t,
            sort_seq: t * 1000 + 1,
            content: "same body",
            compressed: false,
        },
    );
    assert!(matches!(
        find_projected_message(&location, &keys, peer, "940", &options),
        Err(ProfileError::InvalidMetadata)
    ));
}
