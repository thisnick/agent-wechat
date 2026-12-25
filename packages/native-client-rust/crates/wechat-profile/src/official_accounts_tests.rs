use super::*;
use crate::{
    apply_message_projection, choose_message_sort_sequence, initialize_profile, MessageProjection,
    RawFields, ReadOptions, SqlValue,
};

fn fixture() -> (tempfile::TempDir, ProfileLocation, KeyFile, WriteOptions) {
    let dir = tempfile::tempdir().unwrap();
    let (location, keys, _) = initialize_profile(dir.path().join("profile"), &[42; 32]).unwrap();
    let options = WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "test-oa-refresh".into(),
    };
    (dir, location, keys, options)
}

fn reader(location: &ProfileLocation, keys: &KeyFile) -> ProfileReader {
    ProfileReader::open(
        location.clone(),
        keys.clone(),
        ReadOptions {
            allow_plaintext: false,
            stopped_or_consistent_snapshot: true,
            ..ReadOptions::default()
        },
    )
    .unwrap()
}

#[test]
fn lists_followed_gh_and_system_official_accounts_and_updates_attributes() {
    let (_dir, location, keys, options) = fixture();
    let conn = open_write(&location, "contact/contact.db", &keys, false).unwrap();
    let mut extra = Vec::new();
    extra.extend_from_slice(&[0x22, 0x0a]);
    extra.extend_from_slice(b"Daily news");
    extra.extend_from_slice(&[0x4a, 0x0c]);
    extra.extend_from_slice(b"Verified Org");
    extra.extend_from_slice(&[0xba, 0x02, 0x02, 0xde, 0xad]);

    conn.execute(
        "INSERT INTO contact(id,username,local_type,alias,encrypt_username,flag,delete_flag,\
         verify_flag,remark,remark_quan_pin,remark_pin_yin_initial,nick_name,pin_yin_initial,\
         quan_pin,big_head_url,small_head_url,head_img_md5,chat_room_notify,is_in_chat_room,\
         description,extra_buffer,chat_room_type) VALUES \
         (10,'gh_sub_1',1,'sub_one','',3,0,24,'','','','Sub One','SO','SubOne',\
          'https://img/b1','https://img/s1','',0,0,'',?1,0),\
         (11,'weixin',1,'weixin','',67,0,56,'','','','WeChat Team','WT','WeChatTeam',\
          'https://img/b2','https://img/s2','',0,0,'',?1,0),\
         (12,'gh_unfollowed',1,'old','',2,0,24,'','','','Old OA','OO','OldOA',\
          '','','',0,0,'',X'',0),\
         (13,'wxid_friend',1,'alice','',3,0,0,'','','','Alice','A','Alice',\
          '','','',0,0,'',X'',0),\
         (14,'gh_miniprogram@app',1,'mp','',3,0,24,'','','','Mini App','MA','MiniApp',\
          '','','',0,0,'',X'',0),\
         (15,'12345@kefu.openim',5,'kf','',3,0,24,'','','','Support','S','Support',\
          '','','',0,0,'',X'',0)",
        [&extra],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO biz_info(id,username,type,accept_type,child_type,home_url,version,\
         sync_version,external_info,brand_info,brand_icon_url,brand_list,brand_flag,\
         belong,ext_buffer) VALUES \
         (10,'gh_sub_1',0,0,0,'',0,'','{\"ServiceType\":0}','','https://img/i1','',0,'',X''),\
         (11,'weixin',1,0,0,'',0,'','{\"ServiceType\":1}','','https://img/i2','',0,'',X'')",
        [],
    )
    .unwrap();
    drop(conn);

    let r = reader(&location, &keys);
    let list = r.official_accounts().unwrap();
    let names: Vec<_> = list.iter().map(|r| r.username.as_str()).collect();
    assert_eq!(names, ["gh_sub_1", "weixin"]);
    assert_eq!(list[0].service_type, 0);
    assert_eq!(list[0].signature.as_deref(), Some("Daily news"));
    assert_eq!(list[0].verify_info.as_deref(), Some("Verified Org"));
    assert_eq!(list[1].service_type, 1);
    assert_eq!(list[1].flag & 0x40, 0x40);
    assert!(r.official_account("wxid_friend").unwrap().is_none());
    assert!(matches!(
        r.official_account("gh_miniprogram@app"),
        Err(ProfileError::InvalidQuery)
    ));
    assert!(matches!(
        r.official_account("12345@kefu.openim"),
        Err(ProfileError::InvalidQuery)
    ));
    assert_eq!(
        r.official_account("gh_unfollowed").unwrap().unwrap().flag & 1,
        0
    );
    drop(r);

    let updated = apply_official_account_attributes(
        &location,
        &keys,
        &OfficialAccountAttributeUpdate {
            username: "gh_sub_1".into(),
            nickname: Some("Sub One Updated".into()),
            signature: Some("Fresh intro".into()),
            verify_info: Some("Verified Org v2".into()),
            service_type: Some(0),
            external_info: Some(r#"{"ServiceType":0,"MMBizMenu":{"button_list":[]}}"#.into()),
            sync_version: Some("djEw".into()),
            ..Default::default()
        },
        &options,
    )
    .unwrap();
    assert!(updated);
    assert!(!apply_official_account_attributes(
        &location,
        &keys,
        &OfficialAccountAttributeUpdate {
            username: "wxid_friend".into(),
            nickname: Some("Should Not Write".into()),
            ..Default::default()
        },
        &options,
    )
    .unwrap());
    assert!(matches!(
        apply_official_account_attributes(
            &location,
            &keys,
            &OfficialAccountAttributeUpdate {
                username: "gh_miniprogram@app".into(),
                nickname: Some("Nope".into()),
                ..Default::default()
            },
            &options,
        ),
        Err(ProfileError::InvalidQuery)
    ));

    let r = reader(&location, &keys);
    let row = r.official_account("gh_sub_1").unwrap().unwrap();
    assert_eq!(row.nickname.as_deref(), Some("Sub One Updated"));
    assert_eq!(row.signature.as_deref(), Some("Fresh intro"));
    assert_eq!(row.verify_info.as_deref(), Some("Verified Org v2"));
    assert_eq!(row.sync_version.as_deref(), Some("djEw"));
    assert!(row.external_info.as_deref().unwrap().contains("MMBizMenu"));
    let conn = open_write(&location, "contact/contact.db", &keys, false).unwrap();
    let (saved_extra, quan_pin, pin_yin_initial): (Vec<u8>, String, String) = conn
        .query_row(
            "SELECT extra_buffer, quan_pin, pin_yin_initial FROM contact WHERE username='gh_sub_1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(quan_pin, "");
    assert_eq!(pin_yin_initial, "");
    assert!(proto_chunks(&saved_extra)
        .unwrap()
        .iter()
        .any(|c| c.field == 39 && c.value == [0xde, 0xad]));
}

#[test]
fn preserves_null_and_rejects_corrupt_extra_buffer_or_biz_info_mismatch() {
    let (_dir, location, keys, options) = fixture();
    let conn = open_write(&location, "contact/contact.db", &keys, false).unwrap();
    conn.execute(
        "INSERT INTO contact(id,username,local_type,alias,encrypt_username,flag,delete_flag,\
         verify_flag,remark,remark_quan_pin,remark_pin_yin_initial,nick_name,pin_yin_initial,\
         quan_pin,big_head_url,small_head_url,head_img_md5,chat_room_notify,is_in_chat_room,\
         description,extra_buffer,chat_room_type) VALUES \
         (20,'gh_null_extra',1,'ne','',3,0,24,'','','','Null Extra','NE','NullExtra',\
          '','','',0,0,'',NULL,0),\
         (21,'gh_corrupt_extra',1,'ce','',3,0,24,'','','','Corrupt Extra','CE','CorruptExtra',\
          '','','',0,0,'',?1,0),\
         (22,'gh_bad_biz',1,'bb','',3,0,24,'','','','Bad Biz','BB','BadBiz',\
          '','','',0,0,'',NULL,0)",
        [&[0xffu8, 0xffu8][..]],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO biz_info(id,username,type,accept_type,child_type,home_url,version,\
         sync_version,external_info,brand_info,brand_icon_url,brand_list,brand_flag,\
         belong,ext_buffer) VALUES \
         (22,'gh_other_owner',0,0,0,'',0,'','','','','',0,'',X'')",
        [],
    )
    .unwrap();
    // Service account whose extra_buffer field 13 encodes ServiceType=1 without a biz_info row
    // preserves ServiceType=1 when refresh creates the missing biz_info row without ServiceType.
    let service_extra = [0x68u8, 0x01u8]; // field 13 varint = 1
    conn.execute(
        "INSERT INTO contact(id,username,local_type,alias,encrypt_username,flag,delete_flag,\
         verify_flag,remark,remark_quan_pin,remark_pin_yin_initial,nick_name,pin_yin_initial,\
         quan_pin,big_head_url,small_head_url,head_img_md5,chat_room_notify,is_in_chat_room,\
         description,extra_buffer,chat_room_type) VALUES \
         (23,'gh_service_nobiz',1,'snb','',3,0,24,'','','','Service NoBiz','SNB','ServiceNoBiz',\
          '','','',0,0,'',?1,0)",
        [&service_extra[..]],
    )
    .unwrap();
    drop(conn);

    // Updating nickname only leaves NULL extra_buffer NULL, clears stale pinyin, and creates
    // biz_info with type 0 when neither reply nor extra_buffer has ServiceType.
    apply_official_account_attributes(
        &location,
        &keys,
        &OfficialAccountAttributeUpdate {
            username: "gh_null_extra".into(),
            nickname: Some("Null Extra Renamed".into()),
            ..Default::default()
        },
        &options,
    )
    .unwrap();
    apply_official_account_attributes(
        &location,
        &keys,
        &OfficialAccountAttributeUpdate {
            username: "gh_service_nobiz".into(),
            nickname: Some("Service NoBiz".into()),
            ..Default::default()
        },
        &options,
    )
    .unwrap();
    let conn = open_write(&location, "contact/contact.db", &keys, false).unwrap();
    let (extra, ne_quan, ne_init): (Option<Vec<u8>>, String, String) = conn
        .query_row(
            "SELECT extra_buffer, quan_pin, pin_yin_initial FROM contact WHERE username='gh_null_extra'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert!(extra.is_none());
    assert_eq!(ne_quan, "");
    assert_eq!(ne_init, "");
    let ne_biz_type: i64 = conn
        .query_row(
            "SELECT type FROM biz_info WHERE id=20 AND username='gh_null_extra'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(ne_biz_type, 0);
    let (snb_quan, snb_init): (String, String) = conn
        .query_row(
            "SELECT quan_pin, pin_yin_initial FROM contact WHERE username='gh_service_nobiz'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    // Unchanged nickname preserves existing pinyin.
    assert_eq!(snb_quan, "ServiceNoBiz");
    assert_eq!(snb_init, "SNB");
    let snb_biz_type: i64 = conn
        .query_row(
            "SELECT type FROM biz_info WHERE id=23 AND username='gh_service_nobiz'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(snb_biz_type, 1);
    drop(conn);

    // Writing an extra_buffer field against a corrupt blob fails instead of wiping it.
    assert!(matches!(
        apply_official_account_attributes(
            &location,
            &keys,
            &OfficialAccountAttributeUpdate {
                username: "gh_corrupt_extra".into(),
                signature: Some("Safe".into()),
                ..Default::default()
            },
            &options,
        ),
        Err(ProfileError::InvalidMetadata)
    ));

    // A mismatched biz_info id fails with InvalidMetadata instead of a raw SQLite constraint error.
    assert!(matches!(
        apply_official_account_attributes(
            &location,
            &keys,
            &OfficialAccountAttributeUpdate {
                username: "gh_bad_biz".into(),
                nickname: Some("Conflict".into()),
                ..Default::default()
            },
            &options,
        ),
        Err(ProfileError::InvalidMetadata)
    ));
}

fn message_fields(local_type: i64, time: i64, sort_seq: i64, content: &str) -> RawFields {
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
        ("WCDB_CT_message_content", 0),
        ("WCDB_CT_source", 0),
    ] {
        fields.insert(k.into(), SqlValue::Integer(v.to_string()));
    }
    fields.insert("message_content".into(), SqlValue::Text(content.into()));
    fields.insert("source".into(), SqlValue::Text(String::new()));
    fields.insert("compress_content".into(), SqlValue::Text(String::new()));
    fields
}

#[test]
fn official_account_messages_queries_only_requested_chats_with_keyset_pagination() {
    let (_dir, location, keys, options) = fixture();
    // Project 1 non-OA type-49 message into a group chat (message_0.db) and 3 type-49 messages
    // across two OAs (gh_alpha in biz_message_0.db, weixin in message_0.db).
    for (idx, (chat, sid, ts, body)) in [
        ("room@chatroom", "100", 1_700_000_500, "<msg>group</msg>"),
        ("gh_alpha", "101", 1_700_000_100, "<msg>alpha1</msg>"),
        ("weixin", "102", 1_700_000_200, "<msg>weixin1</msg>"),
        ("gh_alpha", "103", 1_700_000_300, "<msg>alpha2</msg>"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut opts = options.clone();
        opts.durable_intent_id = format!("test-oa-msg-{idx}");
        let sort = choose_message_sort_sequence(&location, &keys, chat, sid, ts, &opts).unwrap();
        apply_message_projection(
            &location,
            &keys,
            &MessageProjection {
                peer: chat.into(),
                sender: chat.into(),
                from: chat.into(),
                to: "self".into(),
                server_message_id: sid.into(),
                fields: message_fields(49, ts, sort, body),
                packed_other_fields: Vec::new(),
            },
            &opts,
        )
        .unwrap();
    }

    let r = reader(&location, &keys);
    let chats = vec!["gh_alpha".to_owned(), "weixin".to_owned()];
    let page1 = r
        .official_account_messages(&chats, Some("self"), Some(49), None, 2)
        .unwrap();
    assert_eq!(page1.len(), 2);
    assert_eq!(page1[0].create_time, 1_700_000_300);
    assert_eq!(page1[0].peer.as_deref(), Some("gh_alpha"));
    assert_eq!(page1[1].create_time, 1_700_000_200);
    assert_eq!(page1[1].peer.as_deref(), Some("weixin"));

    let cursor = OfficialAccountMessageCursor {
        create_time: page1[1].create_time,
        database: page1[1].id.database.clone(),
        table: page1[1].id.table.clone(),
        local_id: page1[1].id.local_id.parse().unwrap(),
    };
    let page2 = r
        .official_account_messages(&chats, Some("self"), Some(49), Some(&cursor), 2)
        .unwrap();
    assert_eq!(page2.len(), 1);
    assert_eq!(page2[0].create_time, 1_700_000_100);
    assert_eq!(page2[0].peer.as_deref(), Some("gh_alpha"));

    // Group message is never returned even though it has a newer timestamp.
    assert!(page1
        .iter()
        .chain(page2.iter())
        .all(|m| m.peer.as_deref() != Some("room@chatroom")));
}

#[test]
fn official_account_messages_tie_breaks_equal_timestamps_across_tables_and_shards() {
    let (_dir, location, keys, options) = fixture();
    let tied_ts = 1_700_000_200;
    // Equal timestamps within one table (gh_alpha x2 in biz_message_0.db),
    // across two tables in the same shard (gh_beta in biz_message_0.db),
    // and across shards (weixin in message_0.db), bracketed by older and newer rows.
    for (idx, (chat, sid, ts, body)) in [
        ("gh_alpha", "201", tied_ts - 10, "<msg>older</msg>"),
        ("gh_alpha", "202", tied_ts, "<msg>alpha-tie-1</msg>"),
        ("gh_alpha", "203", tied_ts, "<msg>alpha-tie-2</msg>"),
        ("gh_beta", "204", tied_ts, "<msg>beta-tie</msg>"),
        ("weixin", "205", tied_ts, "<msg>weixin-tie</msg>"),
        ("gh_beta", "206", tied_ts + 10, "<msg>newer</msg>"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut opts = options.clone();
        opts.durable_intent_id = format!("test-oa-tie-{idx}");
        let sort = choose_message_sort_sequence(&location, &keys, chat, sid, ts, &opts).unwrap();
        apply_message_projection(
            &location,
            &keys,
            &MessageProjection {
                peer: chat.into(),
                sender: chat.into(),
                from: chat.into(),
                to: "self".into(),
                server_message_id: sid.into(),
                fields: message_fields(49, ts, sort, body),
                packed_other_fields: Vec::new(),
            },
            &opts,
        )
        .unwrap();
    }

    let r = reader(&location, &keys);
    let chats = vec![
        "gh_alpha".to_owned(),
        "gh_beta".to_owned(),
        "weixin".to_owned(),
    ];
    let all = r
        .official_account_messages(&chats, Some("self"), Some(49), None, 20)
        .unwrap();
    assert_eq!(all.len(), 6);
    let expected: Vec<_> = all
        .iter()
        .map(|m| {
            (
                m.create_time,
                m.id.database.clone(),
                m.id.table.clone(),
                m.id.local_id.clone(),
            )
        })
        .collect();

    let mut paged = Vec::new();
    let mut cursor: Option<OfficialAccountMessageCursor> = None;
    loop {
        let page = r
            .official_account_messages(&chats, Some("self"), Some(49), cursor.as_ref(), 1)
            .unwrap();
        if page.is_empty() {
            break;
        }
        assert_eq!(page.len(), 1);
        let msg = &page[0];
        paged.push((
            msg.create_time,
            msg.id.database.clone(),
            msg.id.table.clone(),
            msg.id.local_id.clone(),
        ));
        cursor = Some(OfficialAccountMessageCursor {
            create_time: msg.create_time,
            database: msg.id.database.clone(),
            table: msg.id.table.clone(),
            local_id: msg.id.local_id.parse().unwrap(),
        });
        assert!(paged.len() <= 6, "cursor failed to terminate");
    }
    assert_eq!(paged, expected);
}

#[test]
fn followed_official_accounts_support_pin_mute_and_star_but_not_fold() {
    let (_dir, location, keys, options) = fixture();
    let conn = open_write(&location, "contact/contact.db", &keys, false).unwrap();
    conn.execute(
        "INSERT INTO contact(id,username,local_type,alias,encrypt_username,flag,delete_flag,\
         verify_flag,remark,remark_quan_pin,remark_pin_yin_initial,nick_name,pin_yin_initial,\
         quan_pin,big_head_url,small_head_url,head_img_md5,chat_room_notify,is_in_chat_room,\
         description,extra_buffer,chat_room_type) VALUES \
         (30,'gh_manage',1,'mng','',3,0,24,'','','','Manage OA','MO','ManageOA',\
          '','','',0,0,'',X'',0),\
         (31,'gh_left',1,'lft','',2,0,24,'','','','Left OA','LO','LeftOA',\
          '','','',0,0,'',X'',0)",
        [],
    )
    .unwrap();
    drop(conn);
    let sess = open_write(&location, "session/session.db", &keys, false).unwrap();
    sess.execute(
        "INSERT INTO SessionTable(username,type,unread_count,unread_first_msg_srv_id,is_hidden,\
         summary,draft,status,last_timestamp,sort_timestamp,last_clear_unread_timestamp,\
         last_msg_locald_id,last_msg_type,last_msg_sub_type,last_msg_sender,last_sender_display_name,\
         last_msg_ext_type) VALUES ('gh_manage',0,0,0,0,'','',0,1700000000,1700000000,0,0,0,0,'','',0)",
        [],
    )
    .unwrap();
    drop(sess);

    let r = reader(&location, &keys);
    let ids = vec!["gh_manage".to_owned(), "gh_left".to_owned()];
    assert_eq!(
        r.thread_pinned(&ids).unwrap().get("gh_manage"),
        Some(&Some(false))
    );
    assert_eq!(
        r.thread_muted(&ids).unwrap().get("gh_manage"),
        Some(&Some(false))
    );
    assert_eq!(r.thread_folded(&ids).unwrap().get("gh_manage"), Some(&None));
    assert_eq!(r.thread_pinned(&ids).unwrap().get("gh_left"), Some(&None));
    assert_eq!(r.thread_muted(&ids).unwrap().get("gh_left"), Some(&None));
    drop(r);

    // Pin, mute, and star patches all apply cleanly to followed Official Accounts.
    let pin = crate::apply_contact_pin_patch(
        &location,
        &keys,
        "gh_manage",
        true,
        false,
        1_700_000_100,
        &options,
    )
    .unwrap();
    assert!(pin.is_some());
    assert!(
        crate::apply_contact_mute_patch(&location, &keys, "gh_manage", true, &options)
            .unwrap()
            .is_some()
    );
    assert!(
        crate::apply_contact_flag_patch(&location, &keys, "gh_manage", 0x40, true, &options)
            .unwrap()
            .is_some()
    );

    let r = reader(&location, &keys);
    assert_eq!(
        r.thread_pinned(&ids).unwrap().get("gh_manage"),
        Some(&Some(true))
    );
    assert_eq!(
        r.thread_muted(&ids).unwrap().get("gh_manage"),
        Some(&Some(true))
    );
    let oa = r.official_account("gh_manage").unwrap().unwrap();
    assert_eq!(oa.flag & (0x40 | 0x200 | 0x800), 0x40 | 0x200 | 0x800);
}
