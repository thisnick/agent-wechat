use super::*;

const PEER: &str = "wxid_peer";
const GROUP: &str = "0b7f3c1e-5d2a-4c8e-9f61-2a4b6c8d0e1f";

fn setup() -> (tempfile::TempDir, ProfileLocation, KeyFile, WriteOptions) {
    let dir = tempfile::tempdir().unwrap();
    let (location, keys, _) = initialize_profile(dir.path().join("profile"), &[9; 32]).unwrap();
    let options = WriteOptions {
        allow_plaintext: false,
        durable_intent_id: "intent-media-group-test".into(),
        exclusive_ownership_confirmed: true,
    };
    (dir, location, keys, options)
}

/// Store a received text at a chosen time and sort sequence.
fn insert(
    location: &ProfileLocation,
    keys: &KeyFile,
    options: &WriteOptions,
    server: &str,
    time: i64,
    sort: i64,
) {
    store(location, keys, options, server, (time, sort), None);
}

/// Store a received message; with `group`, a photo that is a member of it.
fn store(
    location: &ProfileLocation,
    keys: &KeyFile,
    options: &WriteOptions,
    server: &str,
    (time, sort): (i64, i64),
    group: Option<&MediaGroup>,
) -> SourceMessageId {
    let mut fields = RawFields::new();
    for (key, value) in [
        ("local_type", if group.is_some() { 3 } else { 1 }),
        ("sort_seq", sort),
        ("create_time", time),
        ("status", 3),
        ("upload_status", 0),
        ("download_status", 0),
        ("server_seq", 0),
        ("origin_source", 2),
        ("WCDB_CT_message_content", 0),
        ("WCDB_CT_source", 0),
    ] {
        fields.insert(key.into(), SqlValue::Integer(value.to_string()));
    }
    fields.insert("source".into(), SqlValue::Text(String::new()));
    fields.insert("compress_content".into(), SqlValue::Text(String::new()));
    let content = group.map_or_else(
        || "text".to_owned(),
        |group| format!("<msg><img length=\"1\"/>{}</msg>", group.to_xml()),
    );
    fields.insert("message_content".into(), SqlValue::Text(content));
    let mut packed_other_fields = vec![88, 0];
    if group.is_some() {
        packed_other_fields.extend_from_slice(MediaGroup::packed_field(true));
    }
    apply_message_projection(
        location,
        keys,
        &MessageProjection {
            peer: PEER.into(),
            sender: PEER.into(),
            from: PEER.into(),
            to: "wxid_self".into(),
            server_message_id: server.into(),
            fields,
            packed_other_fields,
        },
        options,
    )
    .unwrap()
    .source_id
}

fn place(
    setup: &(tempfile::TempDir, ProfileLocation, KeyFile, WriteOptions),
    server: &str,
    created_at: i64,
    now: i64,
) -> Result<GroupPlacement> {
    let (_, location, keys, options) = setup;
    let group = MediaGroup::new(GROUP, 3, 1).unwrap();
    apply_media_group_placement(
        location, keys, PEER, server, &group, created_at, now, options,
    )
}

fn message_db(location: &ProfileLocation, keys: &KeyFile) -> Connection {
    open_write(location, "message/message_0.db", keys, false).unwrap()
}

/// Every `MessageGroupTimeInfo` row: group ID, time, initial sort sequence
/// and birth time.
fn group_times(location: &ProfileLocation, keys: &KeyFile) -> Vec<(String, i64, i64, i64)> {
    message_db(location, keys)
        .prepare(
            "SELECT group_id,create_time,initial_sort_seq,birth_time \
             FROM MessageGroupTimeInfo ORDER BY rowid",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<std::result::Result<_, _>>()
        .unwrap()
}

#[test]
fn parses_group_info_as_the_official_client_stores_it() {
    // Received from a phone: a 32-hex ID, the elements in the order id, count,
    // type, and a count above the nine a sender can choose.
    let received = "<msg><img aeskey=\"a\" cdnmidimgurl=\"m\" length=\"1\"/><extcommoninfo>\
        <groupinfo><id>0123456789abcdef0123456789abcdef</id><count>16</count><type>1</type>\
        </groupinfo></extcommoninfo></msg>";
    let group = MediaGroup::parse(received).unwrap();
    assert_eq!(
        (group.id.as_str(), group.count, group.kind),
        ("0123456789abcdef0123456789abcdef", 16, 1)
    );
    // In a group chat the sender's username comes first, up to 512 bytes.
    let in_room = format!("wxid_sender:\n{received}");
    assert_eq!(MediaGroup::parse(&in_room), Some(group.clone()));
    let max_sender = format!("{}:\n{received}", "a".repeat(512));
    assert_eq!(MediaGroup::parse(&max_sender), Some(group.clone()));
    // A recalled member's notice keeps the group.
    let recalled = "<sysmsg type=\"revokemsg\"><revokemsg><content>\"Peer\" recalled a message\
        </content></revokemsg><extcommoninfo><groupinfo><id>0123456789abcdef0123456789abcdef\
        </id><count>16</count><type>1</type></groupinfo></extcommoninfo></sysmsg>";
    assert_eq!(MediaGroup::parse(recalled), Some(group.clone()));
    assert_eq!(group.media_expire_at, None);
    // The shape of rows the official Linux 4.1.13.26 client stored in the lab
    // (synthetic values): a received photo with the server's tab-indented
    // `<extcommoninfo>` and its `<media_expire_at>`, and the sender's own
    // recalled member, which keeps both.
    let delivered =
        "<msg><img length=\"1\"/><extcommoninfo>\n\t\t<groupinfo>\n\t\t\t<type>1</type>\
        \n\t\t\t<id>4f1c2d3e-5a6b-4c7d-8e9f-0a1b2c3d4e5f</id>\n\t\t\t<count>3</count>\n\t\t\
        </groupinfo>\n\t\t<media_expire_at>1700432000</media_expire_at>\n\t</extcommoninfo></msg>";
    let delivered = MediaGroup::parse(delivered).unwrap();
    assert_eq!(
        (delivered.id.as_str(), delivered.count, delivered.kind),
        ("4f1c2d3e-5a6b-4c7d-8e9f-0a1b2c3d4e5f", 3, 1)
    );
    assert_eq!(delivered.media_expire_at, Some(1_700_432_000));
    let own_recall = "<?xml version=\"1.0\"?><sysmsg type=\"revokemsg\"><revokemsg><content>You \
        recalled a message.</content><revoketime>1700000100</revoketime></revokemsg>\
        <extcommoninfo><groupinfo><type>1</type><id>4f1c2d3e-5a6b-4c7d-8e9f-0a1b2c3d4e5f</id>\
        <count>3</count></groupinfo><media_expire_at>1701209600</media_expire_at>\
        </extcommoninfo></sysmsg>";
    assert_eq!(
        MediaGroup::parse(own_recall).and_then(|group| group.media_expire_at),
        Some(1_701_209_600)
    );
    for absent in [
        "<msg><img length=\"1\"/></msg>",
        "<msg><extcommoninfo><groupinfo><id> </id></groupinfo></extcommoninfo></msg>",
        "<msg><groupinfo><id>x</id></groupinfo></msg>",
        "<!DOCTYPE msg [<!ENTITY a \"x\">]><msg><extcommoninfo><groupinfo><id>&a;</id>\
         </groupinfo></extcommoninfo></msg>",
        "plain text",
    ] {
        assert_eq!(MediaGroup::parse(absent), None, "{absent}");
    }
}

#[test]
fn writes_group_info_in_send_order_and_reads_it_back() {
    let group = MediaGroup::new("a<b", 3, 1).unwrap();
    assert_eq!(
        group.to_xml(),
        "<extcommoninfo><groupinfo><type>1</type><id>a&lt;b</id><count>3</count>\
         </groupinfo></extcommoninfo>"
    );
    let content = format!("<msg><img length=\"1\"/>{}</msg>", group.to_xml());
    assert_eq!(MediaGroup::parse(&content), Some(group.clone()));
    // `<media_expire_at>` follows `<groupinfo>`, as in the official sender's row.
    let expiring = group.with_media_expire_at(1_701_209_600);
    assert_eq!(
        expiring.to_xml(),
        "<extcommoninfo><groupinfo><type>1</type><id>a&lt;b</id><count>3</count>\
         </groupinfo><media_expire_at>1701209600</media_expire_at></extcommoninfo>"
    );
    let content = format!("<msg><img length=\"1\"/>{}</msg>", expiring.to_xml());
    assert_eq!(MediaGroup::parse(&content), Some(expiring.clone()));
    assert_eq!(expiring.with_media_expire_at(0).media_expire_at, None);
    assert!(MediaGroup::new("", 3, 1).is_err());
    assert!(MediaGroup::new("   ", 3, 1).is_err());
    assert!(MediaGroup::new(" a ", 3, 1).is_err());
    assert!(MediaGroup::new("a\nb", 3, 1).is_err());
    assert!(MediaGroup::new("a\u{fffe}b", 3, 1).is_err());
    assert!(MediaGroup::new("a\u{ffff}b", 3, 1).is_err());
    assert!(MediaGroup::new("x".repeat(129), 3, 1).is_err());
}

#[test]
fn group_member_flag_matches_official_packed_info() {
    // A received photo's `packed_info_data` as the official Linux 4.1 client
    // stores it: from and to IDs, image info, field 11, and field 13 with
    // flag 1 (a member) and flag 2 ("not opened yet") set. It clears flag 2
    // on every member when the group is opened, and its own sends start with
    // it clear.
    let received = [
        0x08, 0x05, 0x10, 0x07, 0x1a, 0x02, 0x08, 0x01, 0x58, 0x00, 0x6a, 0x04, 0x08, 0x01, 0x10,
        0x01,
    ];
    assert!(grouped_row(3, Some(&received)));
    assert!(grouped_row(43, Some(&received)));
    assert!(grouped_row(10000, Some(&received)));
    assert!(grouped_row((1 << 32) | 3, Some(&received)));
    assert!(!grouped_row(1, Some(&received)));
    assert!(!grouped_row(3, Some(&received[..10])));
    assert!(!grouped_row(3, None));
    let cleared = [0x08, 0x05, 0x10, 0x07, 0x6a, 0x04, 0x08, 0x00, 0x10, 0x01];
    assert!(!grouped_row(3, Some(&cleared)));
    // Protobuf merge semantics: a later field 13 clearing field 1 overrides an earlier one;
    // a later field 13 that only carries field 2 keeps field 1 set.
    let overridden = [0x6a, 0x04, 0x08, 0x01, 0x10, 0x01, 0x6a, 0x02, 0x08, 0x00];
    assert!(!grouped_row(3, Some(&overridden)));
    let merged = [0x6a, 0x04, 0x08, 0x01, 0x10, 0x01, 0x6a, 0x02, 0x10, 0x00];
    assert!(grouped_row(3, Some(&merged)));
    for unopened in [true, false] {
        let written = [
            &[0x08, 0x05, 0x10, 0x07, 0x58, 0x00][..],
            MediaGroup::packed_field(unopened),
        ]
        .concat();
        assert!(grouped_row(3, Some(&written)));
    }
    assert_eq!(MediaGroup::packed_field(true), &received[10..]);
    assert_eq!(
        MediaGroup::packed_field(false),
        [0x6a, 0x04, 0x08, 0x01, 0x10, 0x00]
    );
}

#[test]
fn group_time_table_matches_the_profile_layout() {
    let layout = include_str!("layout/message_0.db.sql");
    for statement in GROUP_TIME_DDL {
        assert!(layout.contains(&format!("{statement};")), "{statement}");
    }
}

#[test]
fn members_share_the_first_members_time_and_take_consecutive_slots() {
    let s = setup();
    let (_, location, keys, options) = &s;
    let first = place(&s, "1", 1000, 5000).unwrap();
    assert_eq!((first.create_time, first.sort_seq), (1000, 1_000_000));
    insert(
        location,
        keys,
        options,
        "1",
        first.create_time,
        first.sort_seq,
    );
    // Later members keep the first member's time, whatever theirs is.
    let second = place(&s, "2", 1003, 5001).unwrap();
    assert_eq!((second.create_time, second.sort_seq), (1000, 1_000_001));
    insert(
        location,
        keys,
        options,
        "2",
        second.create_time,
        second.sort_seq,
    );
    let third = place(&s, "3", 999, 5002).unwrap();
    assert_eq!((third.create_time, third.sort_seq), (1000, 1_000_002));
    // Placing a stored member again returns what its row holds.
    assert_eq!(place(&s, "1", 1000, 5003).unwrap(), first);
    let chat: i64 = message_db(location, keys)
        .query_row(
            "SELECT rowid FROM Name2Id WHERE user_name=?1",
            [PEER],
            |r| r.get(0),
        )
        .unwrap();
    let mapped: i64 = message_db(location, keys)
        .query_row("SELECT chatname_id FROM MessageGroupTimeInfo", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(mapped, chat);
    assert_eq!(
        group_times(location, keys),
        [(GROUP.into(), 1000, 1_000_000, 5000)]
    );
}

#[test]
fn a_group_time_expires_after_thirty_days() {
    let s = setup();
    let (_, location, keys, options) = &s;
    let first = place(&s, "1", 1000, 5000).unwrap();
    insert(
        location,
        keys,
        options,
        "1",
        first.create_time,
        first.sort_seq,
    );
    let at_limit = place(&s, "2", 1003, 5000 + MEDIA_GROUP_TIME_SECONDS).unwrap();
    assert_eq!(at_limit.create_time, 1000);
    let late = 5001 + MEDIA_GROUP_TIME_SECONDS;
    let expired = place(&s, "3", late, late).unwrap();
    assert_eq!((expired.create_time, expired.sort_seq), (late, late * 1000));
    // The expired row stays; the new one is used from now on.
    let times = group_times(location, keys);
    assert_eq!(times.len(), 2);
    assert_eq!(times[1], (GROUP.into(), late, late * 1000, late));
}

#[test]
fn a_first_member_moves_past_a_newer_message_within_two_seconds() {
    let s = setup();
    let (_, location, keys, options) = &s;
    insert(location, keys, options, "10", 1001, 1_001_500);
    let first = place(&s, "1", 1000, 5000).unwrap();
    assert_eq!((first.create_time, first.sort_seq), (1000, 1_002_000));
    assert_eq!(group_times(location, keys)[0].2, 1_002_000);

    let s = setup();
    let (_, location, keys, options) = &s;
    insert(location, keys, options, "10", 1003, 1_003_000);
    let first = place(&s, "1", 1000, 5000).unwrap();
    assert_eq!((first.create_time, first.sort_seq), (1000, 1_000_000));
    // So does a message in the group's own second.
    let s = setup();
    let (_, location, keys, options) = &s;
    insert(location, keys, options, "10", 900, 1_000_000);
    let first = place(&s, "1", 1000, 5000).unwrap();
    assert_eq!(first.sort_seq, 1_001_000);
}

#[test]
fn ordinary_messages_skip_a_second_a_group_started_in() {
    let s = setup();
    let (_, location, keys, options) = &s;
    let first = place(&s, "1", 1000, 5000).unwrap();
    insert(
        location,
        keys,
        options,
        "1",
        first.create_time,
        first.sort_seq,
    );
    let sort = choose_message_sort_sequence(location, keys, PEER, "20", 1000, options).unwrap();
    assert_eq!(sort, 1_001_000);
    let other = choose_message_sort_sequence(location, keys, "wxid_other", "21", 1000, options);
    assert_eq!(other.unwrap(), 1_000_000);
}

#[test]
fn creates_the_group_time_table_and_refuses_another_shape() {
    let s = setup();
    let (_, location, keys, _) = &s;
    message_db(location, keys)
        .execute_batch("DROP TABLE MessageGroupTimeInfo")
        .unwrap();
    place(&s, "1", 1000, 5000).unwrap();
    let created: Vec<String> = message_db(location, keys)
        .prepare("SELECT sql FROM sqlite_master WHERE tbl_name=?1 ORDER BY type DESC")
        .unwrap()
        .query_map([GROUP_TIME_TABLE], |r| r.get(0))
        .unwrap()
        .collect::<std::result::Result<_, _>>()
        .unwrap();
    assert_eq!(created, GROUP_TIME_DDL);

    for shape in [
        "CREATE TABLE MessageGroupTimeInfo(chatname_id INTEGER, group_id TEXT, create_time \
         INTEGER, initial_sort_seq INTEGER, birth_time INTEGER, extra INTEGER);\
         CREATE INDEX MessageGroupTimeInfoINDEX_CHAT_GROUP ON MessageGroupTimeInfo(chatname_id, group_id)",
        "CREATE TABLE MessageGroupTimeInfo(chatname_id INTEGER, group_id TEXT, create_time \
         INTEGER, initial_sort_seq INTEGER, birth_time INTEGER)",
        "CREATE TABLE MessageGroupTimeInfo(chatname_id INTEGER, group_id TEXT, create_time \
         INTEGER, initial_sort_seq INTEGER, birth_time INTEGER);\
         CREATE UNIQUE INDEX MessageGroupTimeInfoINDEX_CHAT_GROUP ON MessageGroupTimeInfo(chatname_id, group_id)",
    ] {
        let s = setup();
        let (_, location, keys, _) = &s;
        let c = message_db(location, keys);
        c.execute_batch("DROP TABLE MessageGroupTimeInfo").unwrap();
        c.execute_batch(shape).unwrap();
        drop(c);
        assert!(
            matches!(place(&s, "1", 1000, 5000), Err(ProfileError::UnsupportedSchema(_))),
            "{shape}"
        );
    }
}

#[test]
fn a_chat_page_runs_on_to_the_end_of_a_group() {
    let s = setup();
    let (_, location, keys, options) = &s;
    let group = MediaGroup::new(GROUP, 3, 1).unwrap();
    // Newest first: text 5, photos 4, 3 and 2 of one group, text 1.
    insert(location, keys, options, "1", 999, 999_000);
    let mut members = Vec::new();
    for (server, sort) in [("2", 1_000_000), ("3", 1_000_001), ("4", 1_000_002)] {
        members.push(store(
            location,
            keys,
            options,
            server,
            (1000, sort),
            Some(&group),
        ));
    }
    insert(location, keys, options, "5", 1001, 1_001_000);
    let reader = ProfileReader::open(
        location.clone(),
        keys.clone(),
        ReadOptions {
            stopped_or_consistent_snapshot: true,
            ..Default::default()
        },
    )
    .unwrap();
    let page = |cursor| {
        reader
            .messages(&MessageQuery {
                chat: Some(PEER.into()),
                limit: Some(2),
                cursor,
                ..Default::default()
            })
            .unwrap()
    };
    let first = page(None);
    let servers = |page: &Page<Message>| {
        page.items
            .iter()
            .map(|m| m.server_message_id.clone().unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(servers(&first), ["5", "4", "3", "2"]);
    assert!(first.items[1..]
        .iter()
        .all(|m| m.media_group() == Some(group.clone())));
    assert_eq!(first.items[0].media_group(), None);
    let second = page(first.next_cursor.clone());
    assert_eq!(servers(&second), ["1"]);
    assert!(second.next_cursor.is_none());
    // References come in the same order, and the extent covers the rest of
    // the group after a page that ends on its newest member.
    let references = reader.message_references(Some(PEER), 10).unwrap();
    let ids: Vec<_> = references.into_iter().map(|r| r.id).collect();
    assert_eq!(
        ids[1..4],
        [members[2].clone(), members[1].clone(), members[0].clone()]
    );
    assert_eq!(reader.media_group_extent(&ids[1..]).unwrap(), 2);
    assert_eq!(reader.media_group_extent(&ids[2..]).unwrap(), 1);
    assert_eq!(reader.media_group_extent(&ids[..3]).unwrap(), 0);
    assert_eq!(reader.media_group_extent(&ids[3..]).unwrap(), 0);
    assert_eq!(reader.media_group_extent(&[]).unwrap(), 0);
}

#[test]
fn a_page_runs_on_by_at_most_the_tail_limit() {
    let s = setup();
    let (_, location, keys, options) = &s;
    let group = MediaGroup::new(GROUP, 0, 1).unwrap();
    let members = MAX_MEDIA_GROUP_TAIL + 2;
    for index in 0..members {
        let sort = 1_000_000 + index as i64;
        store(
            location,
            keys,
            options,
            &(index + 1).to_string(),
            (1000, sort),
            Some(&group),
        );
    }
    let reader = ProfileReader::open(
        location.clone(),
        keys.clone(),
        ReadOptions {
            stopped_or_consistent_snapshot: true,
            ..Default::default()
        },
    )
    .unwrap();
    let page = reader
        .messages(&MessageQuery {
            chat: Some(PEER.into()),
            limit: Some(1),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(page.items.len(), 1 + MAX_MEDIA_GROUP_TAIL);
    assert!(page.next_cursor.is_some());
    let ids: Vec<_> = reader
        .message_references(Some(PEER), members)
        .unwrap()
        .into_iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(
        reader
            .media_group_extent(&ids[..=MAX_MEDIA_GROUP_TAIL])
            .unwrap(),
        MAX_MEDIA_GROUP_TAIL
    );
    assert!(reader.media_group_extent(&ids).is_err());
    // `messages_by_ids` resolves a full extended page (200 + MAX_MEDIA_GROUP_TAIL)
    // and refuses one extra ID.
    let at_cap = vec![ids[0].clone(); 200 + MAX_MEDIA_GROUP_TAIL];
    assert_eq!(
        reader.messages_by_ids(&at_cap, None).unwrap().len(),
        at_cap.len()
    );
    let over_cap = vec![ids[0].clone(); 200 + MAX_MEDIA_GROUP_TAIL + 1];
    assert!(matches!(
        reader.messages_by_ids(&over_cap, None),
        Err(ProfileError::InvalidQuery)
    ));
}

#[test]
fn nullable_group_time_rows_and_newest_live_row_win() {
    let s = setup();
    let (_, location, keys, options) = &s;
    // Seed Name2Id for peer via one message.
    insert(location, keys, options, "1", 500, 500_000);
    let db = message_db(location, keys);
    let chat: i64 = db
        .query_row(
            "SELECT rowid FROM Name2Id WHERE user_name=?1",
            [PEER],
            |r| r.get(0),
        )
        .unwrap();
    // Row 1: older live row.
    db.execute(
        "INSERT INTO MessageGroupTimeInfo(chatname_id,group_id,create_time,initial_sort_seq,birth_time) \
         VALUES(?1,?2,1000,1000000,5000)",
        params![chat, GROUP],
    )
    .unwrap();
    // Row 2: newer live row with NULL initial_sort_seq (falls back to create_time * 1000).
    db.execute(
        "INSERT INTO MessageGroupTimeInfo(chatname_id,group_id,create_time,initial_sort_seq,birth_time) \
         VALUES(?1,?2,1200,NULL,5001)",
        params![chat, GROUP],
    )
    .unwrap();
    // Row 3: corrupt NULL create_time / birth_time must be skipped, not fail sync.
    db.execute(
        "INSERT INTO MessageGroupTimeInfo(chatname_id,group_id,create_time,initial_sort_seq,birth_time) \
         VALUES(?1,?2,NULL,NULL,NULL)",
        params![chat, GROUP],
    )
    .unwrap();
    drop(db);
    let placed = place(&s, "2", 1500, 5002).unwrap();
    assert_eq!((placed.create_time, placed.sort_seq), (1200, 1_200_000));
}

#[test]
fn overflow_bounds_and_slot_999_fallback() {
    let s = setup();
    let (_, location, keys, options) = &s;
    let boundary = i64::MAX / 1000;
    assert!(matches!(
        place(&s, "1", boundary, 5000),
        Err(ProfileError::ResourceLimit)
    ));
    assert!(matches!(
        choose_message_sort_sequence(location, keys, PEER, "2", boundary, options),
        Err(ProfileError::ResourceLimit)
    ));
    // If slot 999 in the group's second is already occupied, a later member
    // falls back to an earlier unused slot in [base..base+999) instead of failing.
    let first = place(&s, "10", 2000, 5000).unwrap();
    insert(
        location,
        keys,
        options,
        "10",
        first.create_time,
        first.sort_seq,
    );
    insert(location, keys, options, "11", 2000, 2_000_999);
    let next = place(&s, "12", 2001, 5001).unwrap();
    assert_eq!((next.create_time, next.sort_seq), (2000, 2_000_001));
}

#[test]
fn session_projection_counts_late_group_member_via_unread_time() {
    let s = setup();
    let (_, location, keys, options) = &s;
    let group = MediaGroup::new(GROUP, 2, 1).unwrap();
    let first = store(
        location,
        keys,
        options,
        "1",
        (1000, 1_000_000),
        Some(&group),
    );
    apply_message_session_projection(
        location,
        keys,
        &MessageSessionProjection {
            source: first,
            peer: PEER.into(),
            summary: "[Photo]".into(),
            outgoing: false,
            unread: true,
            sender: Some(PEER.into()),
            sender_display: None,
            created_by_this_intent: true,
        },
        options,
    )
    .unwrap();
    mark_read_thread(location, keys, PEER, 1000, options).unwrap();
    let second = store(
        location,
        keys,
        options,
        "2",
        (1000, 1_000_001),
        Some(&group),
    );
    let projection = MessageSessionProjection {
        source: second,
        peer: PEER.into(),
        summary: "[Photo]".into(),
        outgoing: false,
        unread: true,
        sender: Some(PEER.into()),
        sender_display: None,
        created_by_this_intent: true,
    };
    assert!(apply_message_session_projection_with_unread_time(
        location,
        keys,
        &projection,
        -1,
        options
    )
    .is_err());
    apply_message_session_projection_with_unread_time(location, keys, &projection, 1003, options)
        .unwrap();
    let reader = ProfileReader::open(
        location.clone(),
        keys.clone(),
        ReadOptions {
            stopped_or_consistent_snapshot: true,
            ..Default::default()
        },
    )
    .unwrap();
    let thread = reader
        .threads(&ListQuery::default())
        .unwrap()
        .items
        .into_iter()
        .find(|t| t.username == PEER)
        .unwrap();
    assert_eq!(thread.unread_count, Some(1));
}
