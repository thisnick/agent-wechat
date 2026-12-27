//! End-to-end sync projection and profile readback tests for group-named
//! system controls (`room@chatroom:\n`) and `sysmsgtemplate` notices.
use crate::runtime::sync_projection::encrypted_roundtrip::{add, state};
use crate::Core;
use rusqlite::params;
use std::sync::Arc;
use wechat_profile::{ContactProjection, ListQuery, MessageProjection, RawFields, SqlValue};
use wechat_store::Store;

const ROOM: &str = "synthetic@chatroom";
const OWN: &str = "synthetic_self";

fn fixture() -> (tempfile::TempDir, Arc<Core>) {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&directory.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store, None).unwrap();
    core.test_managed_profile("one", &state()).unwrap();
    (directory, core)
}

fn joined_fixture() -> (tempfile::TempDir, Arc<Core>) {
    let (temp, core) = fixture();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let fields = [
        ("local_type", "1"),
        ("flag", "3"),
        ("delete_flag", "0"),
        ("is_in_chat_room", "1"),
    ];
    wechat_profile::apply_contact_patch(
        &location,
        &keys,
        &ContactProjection {
            username: ROOM.into(),
            fields: fields
                .into_iter()
                .map(|(k, v)| (k.into(), SqlValue::Integer(v.into())))
                .collect(),
        },
        &core.write_options("one", "room-fixture").unwrap(),
    )
    .unwrap();
    (temp, core)
}

const RENAME_XML: &str = "<sysmsg type=\"sysmsgtemplate\"><sysmsgtemplate>\
    <content_template type=\"tmpl_type_profile\">\
    <plain><![CDATA[]]></plain>\
    <template><![CDATA[\"$username$\" changed the group name to \"$remark$\"]]></template>\
    <link_list>\
    <link name=\"username\" type=\"link_profile\"><memberlist>\
    <member><username>wxid_ada</username><nickname><![CDATA[Ada]]></nickname></member>\
    </memberlist></link>\
    <link name=\"remark\" type=\"link_plain\"><plain><![CDATA[Weekend Hike]]></plain></link>\
    </link_list>\
    </content_template></sysmsgtemplate></sysmsg>";

#[test]
fn group_prefixed_template_notice_projects_with_empty_sender_and_zero_unread() {
    let (_temp, core) = joined_fixture();
    let content = format!("{ROOM}:\n{RENAME_XML}");
    let command = add(10002, ROOM, OWN, content.as_bytes(), 920, 400);
    // Applying twice is idempotent and leaves a single row.
    for _ in 0..2 {
        core.apply_sync_command("one", &command, "projected:tmpl:0", "live")
            .unwrap();
    }
    let reader = core.profile_reader("one").unwrap();
    let rows = reader
        .messages_by_server_id(ROOM, "920", Some(OWN))
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].local_type, "10000");
    assert_eq!(rows[0].sender.as_deref(), Some(""));
    assert_eq!(rows[0].content.text.as_deref(), Some(RENAME_XML));

    let id = crate::message_id(&rows[0].id).unwrap();
    let shown = core.message("one", &id).unwrap();
    assert_eq!(shown["type"], 10000);
    assert!(shown["senderId"].is_null());
    assert!(shown["direction"].is_null());
    assert_eq!(
        shown["body"],
        "\"Ada\" changed the group name to \"Weekend Hike\""
    );

    let threads = reader
        .threads(&ListQuery {
            search: Some(ROOM.into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(threads.items[0].unread_count, Some(0));
    assert_eq!(
        threads.items[0].raw_fields.get("last_msg_sender"),
        Some(&SqlValue::Text(String::new()))
    );
    assert_eq!(
        threads.items[0].raw_fields.get("summary"),
        Some(&SqlValue::Text(
            "\"Ada\" changed the group name to \"Weekend Hike\"".into()
        ))
    );
}

#[test]
fn official_written_zstd_prefixed_group_notices_read_cleanly() {
    let (_temp, core) = joined_fixture();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "official-seed").unwrap();

    let official_tmpl = format!("{ROOM}:\n{RENAME_XML}");
    let official_pin = format!(
        "{ROOM}:\n<sysmsg type=\"mmchatroomtopmsg\"><mmchatroomtopmsg>\
         <op>1</op><nickname><![CDATA[Ada]]></nickname><username>wxid_ada</username>\
         </mmchatroomtopmsg></sysmsg>"
    );
    for (server_id, sort_seq, create_time, raw) in [
        ("930", 401_000, 401, official_tmpl.as_str()),
        ("931", 402_000, 402, official_pin.as_str()),
    ] {
        let mut fields = RawFields::new();
        for (k, v) in [
            ("local_type", "10000"),
            ("sort_seq", &sort_seq.to_string()),
            ("create_time", &create_time.to_string()),
            ("status", "4"),
            ("upload_status", "0"),
            ("download_status", "0"),
            ("server_seq", "10"),
            ("origin_source", "2"),
            ("WCDB_CT_message_content", "4"),
            ("WCDB_CT_source", "4"),
        ] {
            fields.insert(k.into(), SqlValue::Integer(v.into()));
        }
        fields.insert(
            "message_content".into(),
            wechat_profile::compressed_profile_field(raw.as_bytes()).unwrap(),
        );
        fields.insert(
            "source".into(),
            wechat_profile::compressed_profile_field(b"<msgsource/>").unwrap(),
        );
        fields.insert("compress_content".into(), SqlValue::Text(String::new()));
        wechat_profile::apply_message_projection(
            &location,
            &keys,
            &MessageProjection {
                peer: ROOM.into(),
                sender: String::new(),
                from: ROOM.into(),
                to: OWN.into(),
                server_message_id: server_id.into(),
                fields,
                packed_other_fields: vec![],
            },
            &options,
        )
        .unwrap();
    }

    let listed = core.messages("one", ROOM, Some(10), None).unwrap();
    let items = listed["items"].as_array().unwrap();
    let by_server = |sid: &str| {
        items
            .iter()
            .find(|item| item["serverId"].as_str() == Some(sid))
            .unwrap()
    };
    assert_eq!(
        by_server("930")["body"],
        "\"Ada\" changed the group name to \"Weekend Hike\""
    );
    assert_eq!(by_server("931")["body"], "\"Ada\" pinned a message to top");
}

#[test]
fn unsupported_template_without_pc_plain_is_skipped_and_with_pc_plain_is_stored() {
    let (_temp, core) = joined_fixture();
    let dropped = format!(
        "{ROOM}:\n<sysmsg type=\"sysmsgtemplate\"><sysmsgtemplate>\
         <content_template type=\"tmpl_type_mobile_only\">\
         <template><![CDATA[Phone-only $action$]]></template>\
         </content_template></sysmsgtemplate></sysmsg>"
    );
    let kept = format!(
        "{ROOM}:\n<sysmsg type=\"sysmsgtemplate\"><sysmsgtemplate>\
         <content_template type=\"tmpl_type_mobile_only\">\
         <template><![CDATA[Phone-only $action$]]></template>\
         <pc_plain><![CDATA[View this notice on your phone.]]></pc_plain>\
         </content_template></sysmsgtemplate></sysmsg>"
    );
    core.apply_sync_command(
        "one",
        &add(10002, ROOM, OWN, dropped.as_bytes(), 940, 410),
        "projected:tmpl:drop",
        "live",
    )
    .unwrap();
    core.apply_sync_command(
        "one",
        &add(10002, ROOM, OWN, kept.as_bytes(), 941, 411),
        "projected:tmpl:keep",
        "live",
    )
    .unwrap();

    let reader = core.profile_reader("one").unwrap();
    assert!(reader
        .messages_by_server_id(ROOM, "940", Some(OWN))
        .unwrap()
        .is_empty());
    let skipped: serde_json::Value = serde_json::from_slice(
        &core
            .store
            .runtime("one", "skipped-control:projected:tmpl:drop")
            .unwrap()
            .expect("unsupported template notice should be recorded as skipped"),
    )
    .unwrap();
    assert_eq!(skipped["reason"], "unsupported_sync_control");
    assert_eq!(skipped["systemKind"], "sysmsgtemplate");

    let kept_rows = reader
        .messages_by_server_id(ROOM, "941", Some(OWN))
        .unwrap();
    assert_eq!(kept_rows.len(), 1);
    let shown = core
        .message("one", &crate::message_id(&kept_rows[0].id).unwrap())
        .unwrap();
    assert_eq!(shown["body"], "View this notice on your phone.");
}

#[test]
fn group_named_pin_notice_envelope_is_accepted_not_skipped() {
    let (_temp, core) = joined_fixture();
    let content = format!(
        "{ROOM}:\n<sysmsg type=\"mmchatroomtopmsg\"><mmchatroomtopmsg>\
         <op>1</op><nickname><![CDATA[Ada]]></nickname><username>wxid_ada</username>\
         </mmchatroomtopmsg></sysmsg>"
    );
    core.apply_sync_command(
        "one",
        &add(10002, ROOM, OWN, content.as_bytes(), 950, 420),
        "projected:pin:env",
        "live",
    )
    .unwrap();
    let rows = core
        .profile_reader("one")
        .unwrap()
        .messages_by_server_id(ROOM, "950", Some(OWN))
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].sender.as_deref(), Some(""));
    let shown = core
        .message("one", &crate::message_id(&rows[0].id).unwrap())
        .unwrap();
    assert_eq!(shown["body"], "\"Ada\" pinned a message to top");
}

#[test]
fn pre_upgrade_system_notice_with_group_sender_replays_cleanly() {
    let (_temp, core) = joined_fixture();
    let receipt = "projected:legacy:0";
    let command = add(10002, ROOM, OWN, RENAME_XML.as_bytes(), 960, 430);
    core.apply_sync_command("one", &command, receipt, "live")
        .unwrap();
    let rows = core
        .profile_reader("one")
        .unwrap()
        .messages_by_server_id(ROOM, "960", Some(OWN))
        .unwrap();
    let source = &rows[0].id;
    // Simulate a row written before this change with real_sender_id = Name2Id(ROOM)
    // and an unfinished receipt replay.
    let (location, _) = core.profile_location_keys("one").unwrap();
    let db_path = location.root().join("db_storage").join(&source.database);
    let db = rusqlite::Connection::open(&db_path).unwrap();
    let raw_key = &state().database_password;
    assert_eq!(
        unsafe { rusqlite::ffi::sqlite3_key(db.handle(), raw_key.as_ptr().cast(), 32) },
        0
    );
    db.execute_batch(
        "PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;",
    )
    .unwrap();
    let room_id: i64 = db
        .query_row(
            "SELECT rowid FROM Name2Id WHERE user_name=?1",
            [ROOM],
            |r| r.get(0),
        )
        .unwrap();
    db.execute(
        &format!(
            "UPDATE {} SET real_sender_id=?1 WHERE local_id=?2",
            source.table
        ),
        params![room_id, source.local_id.parse::<i64>().unwrap()],
    )
    .unwrap();
    drop(db);
    core.store.clear_runtime("one", receipt).unwrap();
    core.apply_sync_command("one", &command, receipt, "live")
        .unwrap();
}

#[test]
fn revokemsg_holds_batch_only_with_member_envelope_not_group_envelope() {
    let (_temp, core) = joined_fixture();
    let group_enveloped = format!("{ROOM}:\n<sysmsg type=\"revokemsg\"/>");
    core.apply_sync_command(
        "one",
        &add(10002, ROOM, OWN, group_enveloped.as_bytes(), 970, 440),
        "projected:revoke:group-env",
        "live",
    )
    .unwrap();
    let skipped: serde_json::Value = serde_json::from_slice(
        &core
            .store
            .runtime("one", "skipped-control:projected:revoke:group-env")
            .unwrap()
            .expect("group-enveloped revokemsg should be skipped, not hold the batch"),
    )
    .unwrap();
    assert_eq!(skipped["reason"], "invalid_sync_control_metadata");
    assert!(skipped["systemKind"].is_null());

    let member_enveloped = "wxid_ada:\n<sysmsg type=\"revokemsg\"/>";
    let err = core
        .apply_sync_command(
            "one",
            &add(10002, ROOM, OWN, member_enveloped.as_bytes(), 971, 441),
            "projected:revoke:member-env",
            "live",
        )
        .unwrap_err();
    assert!(
        wechat_error::codes::UNSUPPORTED_RECALL_CONTROL.is_in(&err),
        "member-enveloped unsupported revokemsg must still hold the batch: {err:#}"
    );
    assert!(core
        .store
        .runtime("one", "skipped-control:projected:revoke:member-env")
        .unwrap()
        .is_none());
}

#[test]
fn plain_system_notice_updates_preview_without_raising_unread() {
    let (_temp, core) = joined_fixture();
    let notice = b"You changed the group name to \"Sprint -> Q2\"";
    core.apply_sync_command(
        "one",
        &add(10000, ROOM, OWN, notice, 980, 450),
        "projected:plain:rename",
        "live",
    )
    .unwrap();
    let reader = core.profile_reader("one").unwrap();
    let rows = reader
        .messages_by_server_id(ROOM, "980", Some(OWN))
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].local_type, "10000");
    assert_eq!(rows[0].sender.as_deref(), Some(""));

    let id = crate::message_id(&rows[0].id).unwrap();
    let shown = core.message("one", &id).unwrap();
    assert_eq!(shown["type"], 10000);
    assert_eq!(
        shown["body"],
        "You changed the group name to \"Sprint -> Q2\""
    );
    assert!(shown["senderId"].is_null());
    assert!(shown["direction"].is_null());

    let threads = reader
        .threads(&ListQuery {
            search: Some(ROOM.into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(threads.items[0].unread_count, Some(0));
    assert_eq!(
        threads.items[0].raw_fields.get("last_msg_sender"),
        Some(&SqlValue::Text(String::new()))
    );
    assert_eq!(
        threads.items[0].raw_fields.get("summary"),
        Some(&SqlValue::Text(
            "You changed the group name to \"Sprint -> Q2\"".into()
        ))
    );
    let page = core
        .catalog_page("one", "threads", None, &Default::default())
        .unwrap();
    let preview = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == ROOM)
        .unwrap();
    assert_eq!(
        preview["lastMessage"]["text"],
        "You changed the group name to \"Sprint -> Q2\""
    );
}

#[test]
fn template_and_plain_notices_accept_xml_1_0_controls_in_names_and_reject_disallowed_chars() {
    let (_temp, core) = joined_fixture();
    let names = ['\u{007f}', '\u{0085}', '\u{009f}'];
    for (index, ch) in names.into_iter().enumerate() {
        let server_id = 990 + index as u64;
        let xml = RENAME_XML
            .replace("Ada", &format!("{ch}Ada"))
            .replace("Weekend Hike", &format!("{ch}Team"));
        let content = format!("{ROOM}:\n{xml}");
        let receipt = format!("projected:tmpl:xml-ctrl:{index}");
        core.apply_sync_command(
            "one",
            &add(
                10002,
                ROOM,
                OWN,
                content.as_bytes(),
                server_id,
                460 + index as u32,
            ),
            &receipt,
            "live",
        )
        .unwrap();
        assert!(core
            .store
            .runtime("one", &format!("skipped-control:{receipt}"))
            .unwrap()
            .is_none());
        let reader = core.profile_reader("one").unwrap();
        let rows = reader
            .messages_by_server_id(ROOM, &server_id.to_string(), Some(OWN))
            .unwrap();
        assert_eq!(rows.len(), 1);
        let id = crate::message_id(&rows[0].id).unwrap();
        let expected = format!("\"{ch}Ada\" changed the group name to \"{ch}Team\"");
        assert_eq!(core.message("one", &id).unwrap()["body"], expected);
    }

    // A plain notice is text rather than XML, so it may also hold the two noncharacters.
    let names = names.into_iter().chain(['\u{fffe}', '\u{ffff}']);
    for (index, ch) in names.enumerate() {
        let plain_server_id = 1000 + index as u64;
        let plain = format!("\"{ch}Ada\" joined the group chat");
        core.apply_sync_command(
            "one",
            &add(
                10000,
                ROOM,
                OWN,
                plain.as_bytes(),
                plain_server_id,
                470 + index as u32,
            ),
            &format!("projected:plain:xml-ctrl:{index}"),
            "live",
        )
        .unwrap();
        let plain_rows = core
            .profile_reader("one")
            .unwrap()
            .messages_by_server_id(ROOM, &plain_server_id.to_string(), Some(OWN))
            .unwrap();
        let plain_id = crate::message_id(&plain_rows[0].id).unwrap();
        assert_eq!(core.message("one", &plain_id).unwrap()["body"], plain);
    }

    for bad in [
        '\u{0000}', '\u{0001}', '\u{000b}', '\u{001f}', '\u{fffe}', '\u{ffff}',
    ] {
        let plain = format!("\"{bad}Ada\" joined the group chat");
        let shown = crate::profile::plain_system_notice(&plain);
        assert_eq!(shown.is_some(), bad >= '\u{fffe}', "U+{:04X}", bad as u32);
        let xml = RENAME_XML.replace("Ada", &format!("{bad}Ada"));
        assert!(crate::template_notices::stored_notice(&xml).is_none());
    }
}

/// A notice with a web link keeps its original content in the message row, and
/// the body, the stored chat-list summary and the preview are its sentence.
#[test]
fn linked_system_notice_stores_and_previews_its_sentence() {
    let (_temp, core) = joined_fixture();
    let notice = "Your account has been restricted from chatting in this group. \
        Tap <a href=\"https://security.wechat.com/security/acct/x?t=unban/index&scene_type=0\">\
        Learn More</a>.";
    let sentence = "Your account has been restricted from chatting in this group. Tap Learn More.";
    core.apply_sync_command(
        "one",
        &add(10000, ROOM, OWN, notice.as_bytes(), 980, 450),
        "projected:linked:notice",
        "live",
    )
    .unwrap();
    let reader = core.profile_reader("one").unwrap();
    let rows = reader
        .messages_by_server_id(ROOM, "980", Some(OWN))
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].content.text.as_deref(), Some(notice));

    let id = crate::message_id(&rows[0].id).unwrap();
    assert_eq!(core.message("one", &id).unwrap()["body"], sentence);

    let threads = reader
        .threads(&ListQuery {
            search: Some(ROOM.into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        threads.items[0].raw_fields.get("summary"),
        Some(&SqlValue::Text(sentence.into()))
    );
    let page = core
        .catalog_page("one", "threads", None, &Default::default())
        .unwrap();
    let preview = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == ROOM)
        .unwrap();
    assert_eq!(preview["lastMessage"]["text"], sentence);
}

#[test]
fn direct_chat_transfer_and_other_member_group_notices_never_raise_unread() {
    let (_temp, core) = joined_fixture();
    let peer = "wxid_synthetic_peer";

    // 1. Direct-chat plain type-10000 notice on a chat with 0 unread stays at 0,
    //    and later preserves an existing unread count without incrementing it.
    let direct_notice = b"You have added <Ada> as a friend";
    core.apply_sync_command(
        "one",
        &add(10000, peer, OWN, direct_notice, 981, 451),
        "projected:direct:notice:0",
        "live",
    )
    .unwrap();
    let unread = |chat: &str| {
        core.profile_reader("one")
            .unwrap()
            .threads(&ListQuery {
                search: Some(chat.into()),
                ..Default::default()
            })
            .unwrap()
            .items
            .into_iter()
            .find(|item| item.username == chat)
            .unwrap()
            .unread_count
    };
    let preview = |chat: &str| {
        core.catalog_page("one", "threads", None, &Default::default())
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == chat)
            .unwrap()["lastMessage"]["text"]
            .clone()
    };
    assert_eq!(unread(peer), Some(0));
    assert_eq!(preview(peer), "You have added <Ada> as a friend");

    // Incoming ordinary text raises unread to 1; a follow-up transfer notice
    // (type-10002 `<sysmsg type="paymsg">` PayMsgType 45 -> type-10000 row)
    // updates the preview without raising unread above 1.
    core.apply_sync_command(
        "one",
        &add(1, peer, OWN, b"hello", 982, 452),
        "projected:direct:text:1",
        "live",
    )
    .unwrap();
    assert_eq!(unread(peer), Some(1));

    let pay_xml = format!(
        "<sysmsg type=\"paymsg\"><paymsg>\
         <PayMsgType>45</PayMsgType>\
         <fromusername>{peer}</fromusername>\
         <tousername>{OWN}</tousername>\
         <content><![CDATA[Your <_wc_custom_link_ href=\"weixin://wxpay/transfer/synthetic\">transfer</_wc_custom_link_> expires in 2 hours]]></content>\
         <transferid><![CDATA[tr_synthetic_unread]]></transferid>\
         <transfer_msg_type>2</transfer_msg_type>\
         </paymsg></sysmsg>"
    );
    core.apply_sync_command(
        "one",
        &add(10002, peer, OWN, pay_xml.as_bytes(), 983, 453),
        "projected:direct:pay:notice",
        "live",
    )
    .unwrap();
    assert_eq!(unread(peer), Some(1));
    assert_eq!(preview(peer), "Your transfer expires in 2 hours");

    // Transfer notice on a fresh direct chat with 0 unread also stays at 0.
    let peer2 = "wxid_synthetic_peer_2";
    let pay_xml_2 = format!(
        "<sysmsg type=\"paymsg\"><paymsg>\
         <PayMsgType>45</PayMsgType>\
         <fromusername>{peer2}</fromusername>\
         <tousername>{OWN}</tousername>\
         <content><![CDATA[Your <_wc_custom_link_ href=\"weixin://wxpay/transfer/synthetic2\">transfer</_wc_custom_link_> expired]]></content>\
         <transferid><![CDATA[tr_synthetic_unread_2]]></transferid>\
         <transfer_msg_type>2</transfer_msg_type>\
         </paymsg></sysmsg>"
    );
    core.apply_sync_command(
        "one",
        &add(10002, peer2, OWN, pay_xml_2.as_bytes(), 986, 456),
        "projected:direct:pay:notice:fresh",
        "live",
    )
    .unwrap();
    assert_eq!(unread(peer2), Some(0));
    assert_eq!(preview(peer2), "Your transfer expired");

    // 2. Group notice caused by another member carrying user-typed angle brackets
    //    (`<Ada>` renaming to `Book <club>`) updates the chat preview and keeps
    //    unread unchanged after an earlier unread group message.
    core.apply_sync_command(
        "one",
        &add(1, ROOM, OWN, b"wxid_ada:\nanyone here?", 984, 454),
        "projected:group:text:1",
        "live",
    )
    .unwrap();
    assert_eq!(unread(ROOM), Some(1));

    let tag_rename = format!(
        "{ROOM}:\n<sysmsg type=\"sysmsgtemplate\"><sysmsgtemplate>\
         <content_template type=\"tmpl_type_profile\">\
         <plain><![CDATA[]]></plain>\
         <template><![CDATA[\"$username$\" changed the group name to \"$remark$\"]]></template>\
         <link_list>\
         <link name=\"username\" type=\"link_profile\"><memberlist>\
         <member><username>wxid_ada</username><nickname><![CDATA[<Ada>]]></nickname></member>\
         </memberlist></link>\
         <link name=\"remark\" type=\"link_plain\"><plain><![CDATA[Book <club>]]></plain></link>\
         </link_list>\
         </content_template></sysmsgtemplate></sysmsg>"
    );
    core.apply_sync_command(
        "one",
        &add(10002, ROOM, OWN, tag_rename.as_bytes(), 985, 455),
        "projected:group:other-member:notice",
        "live",
    )
    .unwrap();
    assert_eq!(unread(ROOM), Some(1));
    assert_eq!(
        preview(ROOM),
        "\"<Ada>\" changed the group name to \"Book <club>\""
    );
}
