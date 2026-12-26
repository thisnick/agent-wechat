use super::*;
use crate::due_reminders::{
    REMINDERS_SERVICE_THREAD, SERVICE_NOTIFICATIONS_ALT_THREAD, SERVICE_NOTIFICATIONS_THREAD,
};
use md5::Digest;
use std::sync::Arc;
use wechat_protocol::protobuf as p;
use wechat_store::Store;

fn add_msg_cmd(
    kind: u32,
    from: &str,
    to: &str,
    content: &str,
    sid: u64,
    time: u32,
) -> wechat_protocol::wire::SyncCommand {
    let payload = p::message(&[
        p::uint(1, 0),
        p::bytes(2, &p::bytes(1, from.as_bytes())),
        p::bytes(3, &p::bytes(1, to.as_bytes())),
        p::uint(4, u64::from(kind)),
        p::bytes(5, &p::bytes(1, content.as_bytes())),
        p::uint(6, 3),
        p::uint(7, 1),
        p::bytes(8, &p::buffer(b"")),
        p::uint(9, u64::from(time)),
        p::bytes(10, b""),
        p::uint(12, sid),
        p::uint(13, 1),
    ])
    .unwrap();
    wechat_protocol::wire::SyncCommand { id: 5, payload }
}

fn due_reminder_xml(
    target_thread: &str,
    target_server_id: &str,
    nickname: &str,
    text: &str,
    scheduled_time: &str,
) -> String {
    format!(
        r#"<msg>
  <appmsg appid="" sdkver="0">
    <title><![CDATA[WeChat Reminders]]></title>
    <des><![CDATA[聊天名称 {nickname}
提醒内容 {text}
提醒时间 {scheduled_time}]]></des>
    <type>5</type>
    <url/>
    <mmreader>
      <category type="0" count="1">
        <item>
          <title><![CDATA[微信提醒]]></title>
          <url>essentialURL</url>
          <schedule_showall>0</schedule_showall>
          <schedule_remindsubtype><![CDATA[1]]></schedule_remindsubtype>
          <schedule_username><![CDATA[{target_thread}]]></schedule_username>
          <schedule_messvrid><![CDATA[{target_server_id}]]></schedule_messvrid>
          <schedule_content><![CDATA[{text}]]></schedule_content>
          <schedule_time><![CDATA[{scheduled_time}]]></schedule_time>
          <schedule_nickname><![CDATA[{nickname}]]></schedule_nickname>
          <schedule_favid><![CDATA[0]]></schedule_favid>
        </item>
      </category>
      <publisher><nickname><![CDATA[微信提醒]]></nickname></publisher>
      <template_header><display_name><![CDATA[WeChat Reminders]]></display_name></template_header>
      <template_detail>
        <opitems>
          <opitem>
            <word><![CDATA[Details]]></word>
            <schedule_showall>0</schedule_showall>
            <schedule_remindsubtype><![CDATA[1]]></schedule_remindsubtype>
            <schedule_username><![CDATA[{target_thread}]]></schedule_username>
            <schedule_messvrid><![CDATA[{target_server_id}]]></schedule_messvrid>
            <schedule_content><![CDATA[{text}]]></schedule_content>
            <schedule_time><![CDATA[{scheduled_time}]]></schedule_time>
            <schedule_nickname><![CDATA[{nickname}]]></schedule_nickname>
            <schedule_favid><![CDATA[0]]></schedule_favid>
            <op_type>2</op_type>
          </opitem>
          <opitem>
            <word><![CDATA[All Reminders]]></word>
            <schedule_showall>1</schedule_showall>
            <op_type>2</op_type>
          </opitem>
        </opitems>
      </template_detail>
    </mmreader>
  </appmsg>
</msg>"#
    )
}

fn fixture() -> (tempfile::TempDir, Arc<Core>, wechat_protocol::AccountState) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&dir.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store.clone(), None).unwrap();
    let mut state = crate::sync_projection::encrypted_roundtrip::state();
    state.own_username = "synthetic_self".into();
    state.uin = 1001;
    state.session_key = vec![1; 16];
    state.database_password = vec![7; 32];
    state.key_info = vec![8; 32];
    core.test_managed_profile("one", &state).unwrap();
    let state_bytes = serde_json::to_vec(&state).unwrap();
    let sealed = core
        .vault
        .seal("one", "account-state", &state_bytes)
        .unwrap();
    store.put_runtime("one", "account-state", &sealed).unwrap();
    store.save_accepted_authorization("one", &sealed).unwrap();
    (dir, core, state)
}

#[test]
fn due_reminder_resolves_target_message_id_across_delivery_threads_and_reads() {
    let (_dir, core, _state) = fixture();

    // Seed original messages in a direct chat and a group chat.
    let direct_orig = add_msg_cmd(
        1,
        "wxid_peer",
        "synthetic_self",
        "Pick up keys",
        50_001,
        1000,
    );
    let group_orig = add_msg_cmd(
        1,
        "123456@chatroom",
        "synthetic_self",
        "wxid_member:\nReview notes",
        50_002,
        1010,
    );
    core.apply_sync_command("one", &direct_orig, "rem-direct-orig", "live")
        .unwrap();
    core.apply_sync_command("one", &group_orig, "rem-group-orig", "live")
        .unwrap();

    let direct_msgs = core.messages("one", "wxid_peer", Some(10), None).unwrap();
    let direct_orig_id = direct_msgs["items"][0]["id"].as_str().unwrap().to_owned();
    let group_msgs = core
        .messages("one", "123456@chatroom", Some(10), None)
        .unwrap();
    let group_orig_id = group_msgs["items"][0]["id"].as_str().unwrap().to_owned();

    // Deliver due reminders on all three supported built-in delivery threads.
    let direct_rem = add_msg_cmd(
        49,
        REMINDERS_SERVICE_THREAD,
        "synthetic_self",
        &due_reminder_xml(
            "wxid_peer",
            "50001",
            "Alice",
            "Pick up keys",
            "2026-12-25 19:06",
        ),
        60_001,
        2000,
    );
    let group_rem = add_msg_cmd(
        49,
        SERVICE_NOTIFICATIONS_THREAD,
        "synthetic_self",
        &due_reminder_xml(
            "123456@chatroom",
            "50002",
            "Team Room",
            "Review notes",
            "2026-12-25 19:10",
        ),
        60_002,
        2010,
    );
    let missing_rem = add_msg_cmd(
        49,
        SERVICE_NOTIFICATIONS_ALT_THREAD,
        "synthetic_self",
        &due_reminder_xml(
            "wxid_missing",
            "99999",
            "Ghost",
            "Not stored locally",
            "2026-12-25 19:20",
        ),
        60_003,
        2020,
    );
    let regular_template = add_msg_cmd(
        49,
        SERVICE_NOTIFICATIONS_THREAD,
        "synthetic_self",
        r#"<msg><appmsg><title>Order shipped</title><type>5</type><mmreader><template_header><title>Order shipped</title><display_name>Shop</display_name></template_header><template_detail><line_content><lines><line><key><word>Order</word></key><value><word>#99</word></value></line></lines></line_content></template_detail></mmreader></appmsg></msg>"#,
        60_004,
        2030,
    );
    for (cmd, key) in [
        (&direct_rem, "rem-direct-due"),
        (&group_rem, "rem-group-due"),
        (&missing_rem, "rem-missing-due"),
        (&regular_template, "rem-regular-template"),
    ] {
        core.apply_sync_command("one", cmd, key, "live").unwrap();
    }

    // 1. Direct-chat due reminder on gh_245d55d57927: list, catalog_page, and single reads agree.
    let list = core
        .messages("one", REMINDERS_SERVICE_THREAD, Some(10), None)
        .unwrap();
    let item = &list["items"][0];
    let catalog = core
        .catalog_page(
            "one",
            "messages",
            Some(REMINDERS_SERVICE_THREAD),
            &CatalogQuery::default(),
        )
        .unwrap();
    let catalog_item = &catalog["items"][0];
    let single = core.message("one", item["id"].as_str().unwrap()).unwrap();
    for view in [item, catalog_item, &single] {
        assert_eq!(view["summary"]["kind"], "template_notification");
        assert_eq!(view["summary"]["title"], "WeChat Reminders");
        assert_eq!(view["summary"]["accountName"], "微信提醒");
        assert!(view["summary"].get("subtitle").is_none());
        assert_eq!(view["summary"]["fields"].as_array().unwrap().len(), 3);
        assert_eq!(view["reminder"]["threadId"], "wxid_peer");
        assert_eq!(view["reminder"]["serverId"], "50001");
        assert_eq!(view["reminder"]["messageId"], direct_orig_id);
        assert_eq!(view["reminder"]["threadName"], "Alice");
        assert_eq!(view["reminder"]["text"], "Pick up keys");
        assert_eq!(view["reminder"]["scheduledTime"], "2026-12-25 19:06");
    }

    // 2. Group-chat due reminder + regular template on notifymessage.
    let notify_list = core
        .messages("one", SERVICE_NOTIFICATIONS_THREAD, Some(10), None)
        .unwrap();
    let notify_items = notify_list["items"].as_array().unwrap();
    let group_view = notify_items
        .iter()
        .find(|m| m["serverId"] == "60002")
        .unwrap();
    assert_eq!(group_view["summary"]["kind"], "template_notification");
    assert_eq!(group_view["reminder"]["threadId"], "123456@chatroom");
    assert_eq!(group_view["reminder"]["serverId"], "50002");
    assert_eq!(group_view["reminder"]["messageId"], group_orig_id);
    let template_view = notify_items
        .iter()
        .find(|m| m["serverId"] == "60004")
        .unwrap();
    assert_eq!(template_view["summary"]["kind"], "template_notification");
    assert!(template_view.get("reminder").is_none());

    // 3. Missing local target on notification_messages keeps threadId/serverId, omits messageId.
    let alt_list = core
        .messages("one", SERVICE_NOTIFICATIONS_ALT_THREAD, Some(10), None)
        .unwrap();
    let alt_item = &alt_list["items"][0];
    assert_eq!(alt_item["summary"]["kind"], "template_notification");
    assert_eq!(alt_item["reminder"]["threadId"], "wxid_missing");
    assert_eq!(alt_item["reminder"]["serverId"], "99999");
    assert!(alt_item["reminder"].get("messageId").is_none());
}

#[test]
fn due_reminder_thread_preview_keeps_bounded_template_summary_without_reminder() {
    let (_dir, core, _state) = fixture();
    let direct_rem = add_msg_cmd(
        49,
        REMINDERS_SERVICE_THREAD,
        "synthetic_self",
        &due_reminder_xml(
            "wxid_peer",
            "50001",
            "Alice",
            "Pick up keys",
            "2026-12-25 19:06",
        ),
        60_001,
        2000,
    );
    core.apply_sync_command("one", &direct_rem, "rem-preview", "live")
        .unwrap();

    let threads = core
        .threads("one", &wechat_profile::ListQuery::default())
        .unwrap();
    let rem_thread = threads["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == REMINDERS_SERVICE_THREAD)
        .unwrap();
    assert_eq!(
        rem_thread["lastMessage"]["text"],
        "[Notification] WeChat Reminders"
    );
    assert_eq!(
        rem_thread["lastMessage"]["summary"]["kind"],
        "template_notification"
    );
    assert_eq!(
        rem_thread["lastMessage"]["summary"]["fields"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(rem_thread["lastMessage"].get("reminder").is_none());
}

#[test]
fn untrusted_chat_outgoing_and_self_referencing_reminders_omit_target() {
    let (_dir, core, _state) = fixture();

    let secret_orig = add_msg_cmd(
        1,
        "wxid_secret",
        "synthetic_self",
        "Private note",
        70_001,
        1000,
    );
    let forged_in_peer_chat = add_msg_cmd(
        49,
        "wxid_untrusted",
        "synthetic_self",
        &due_reminder_xml(
            "wxid_secret",
            "70001",
            "Secret",
            "Private note",
            "2026-12-25 19:06",
        ),
        70_002,
        1010,
    );
    let outgoing_on_service = add_msg_cmd(
        49,
        "synthetic_self",
        REMINDERS_SERVICE_THREAD,
        &due_reminder_xml(
            "wxid_secret",
            "70001",
            "Secret",
            "Private note",
            "2026-12-25 19:06",
        ),
        70_003,
        1020,
    );
    let self_ref_on_service = add_msg_cmd(
        49,
        REMINDERS_SERVICE_THREAD,
        "synthetic_self",
        &due_reminder_xml(
            REMINDERS_SERVICE_THREAD,
            "70004",
            "WeChat Reminders",
            "Loop",
            "2026-12-25 19:06",
        ),
        70_004,
        1030,
    );
    for (cmd, key) in [
        (&secret_orig, "sec-orig"),
        (&forged_in_peer_chat, "sec-forged"),
        (&outgoing_on_service, "sec-out"),
        (&self_ref_on_service, "sec-self"),
    ] {
        core.apply_sync_command("one", cmd, key, "live").unwrap();
    }

    for (thread, sid) in [
        ("wxid_untrusted", "70002"),
        (REMINDERS_SERVICE_THREAD, "70003"),
        (REMINDERS_SERVICE_THREAD, "70004"),
    ] {
        let list = core.messages("one", thread, Some(10), None).unwrap();
        let row = list["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["serverId"] == sid)
            .unwrap();
        let single = core.message("one", row["id"].as_str().unwrap()).unwrap();
        for view in [row, &single] {
            assert_eq!(view["summary"]["kind"], "template_notification");
            assert!(
                view.get("reminder").is_none(),
                "expected no reminder target for thread={thread} sid={sid}: {view}"
            );
        }
    }
}

#[test]
fn ambiguous_target_omits_message_id_and_recalled_reminder_strips_reminder() {
    let (_dir, core, state) = fixture();

    // Seed one original message in wxid_dup, then insert a second row with the
    // exact same server_id to simulate an ambiguous target.
    let dup_orig = add_msg_cmd(1, "wxid_dup", "synthetic_self", "Dup text", 80_001, 1000);
    core.apply_sync_command("one", &dup_orig, "dup-orig", "live")
        .unwrap();

    let (location, _) = core.profile_location_keys("one").unwrap();
    let conn = rusqlite::Connection::open(location.root().join("db_storage/message/message_0.db"))
        .unwrap();
    assert_eq!(
        unsafe {
            rusqlite::ffi::sqlite3_key(conn.handle(), state.database_password.as_ptr().cast(), 32)
        },
        0
    );
    conn.execute_batch(
        "PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;",
    )
    .unwrap();
    let table = format!("Msg_{:x}", md5::Md5::digest(b"wxid_dup"));
    conn.execute(
        &format!(
            "INSERT INTO {table}(local_id,server_id,local_type,sort_seq,real_sender_id,\
             create_time,status,upload_status,download_status,server_seq,origin_source,\
             source,message_content,compress_content,packed_info_data,\
             WCDB_CT_message_content,WCDB_CT_source) \
             SELECT local_id + 1, server_id, local_type, sort_seq + 1, real_sender_id,\
             create_time + 1, status, upload_status, download_status, server_seq, origin_source,\
             source, message_content, compress_content, packed_info_data,\
             WCDB_CT_message_content, WCDB_CT_source FROM {table} LIMIT 1"
        ),
        [],
    )
    .unwrap();
    drop(conn);

    let rem = add_msg_cmd(
        49,
        REMINDERS_SERVICE_THREAD,
        "synthetic_self",
        &due_reminder_xml("wxid_dup", "80001", "Dup", "Dup text", "2026-12-25 19:30"),
        80_002,
        2000,
    );
    core.apply_sync_command("one", &rem, "dup-rem", "live")
        .unwrap();

    let list = core
        .messages("one", REMINDERS_SERVICE_THREAD, Some(10), None)
        .unwrap();
    let item = &list["items"][0];
    let single = core.message("one", item["id"].as_str().unwrap()).unwrap();
    for view in [item, &single] {
        assert_eq!(view["reminder"]["threadId"], "wxid_dup");
        assert_eq!(view["reminder"]["serverId"], "80001");
        assert!(
            view["reminder"].get("messageId").is_none(),
            "ambiguous target must omit messageId: {view}"
        );
    }

    // Recalling the reminder card itself strips both summary and reminder.
    let recall_xml = format!(
        r#"<sysmsg type="revokemsg"><revokemsg><session>{REMINDERS_SERVICE_THREAD}</session><newmsgid>80002</newmsgid><replacemsg><![CDATA[Recalled]]></replacemsg><revoketime>2010</revoketime></revokemsg></sysmsg>"#
    );
    let recall = add_msg_cmd(
        10_002,
        REMINDERS_SERVICE_THREAD,
        "synthetic_self",
        &recall_xml,
        80_003,
        2010,
    );
    core.apply_sync_command("one", &recall, "dup-rem-recall", "live")
        .unwrap();
    let recalled_list = core
        .messages("one", REMINDERS_SERVICE_THREAD, Some(10), None)
        .unwrap();
    let recalled_item = &recalled_list["items"][0];
    let recalled_single = core
        .message("one", recalled_item["id"].as_str().unwrap())
        .unwrap();
    for view in [recalled_item, &recalled_single] {
        assert_eq!(view["body"], crate::recalls::RECALLED_BODY);
        assert!(view.get("summary").is_none());
        assert!(view.get("reminder").is_none());
    }
}

#[test]
fn due_reminder_resolves_unsigned_64bit_server_id_above_i64_max() {
    let (_dir, core, _state) = fixture();
    let high_sid: u64 = 18_446_744_073_709_551_610;
    let high_sid_str = high_sid.to_string();

    let orig = add_msg_cmd(
        1,
        "wxid_high_sid",
        "synthetic_self",
        "High u64 id message",
        high_sid,
        1000,
    );
    core.apply_sync_command("one", &orig, "high-sid-orig", "live")
        .unwrap();
    let orig_list = core
        .messages("one", "wxid_high_sid", Some(10), None)
        .unwrap();
    let orig_id = orig_list["items"][0]["id"].as_str().unwrap().to_owned();

    let rem = add_msg_cmd(
        49,
        REMINDERS_SERVICE_THREAD,
        "synthetic_self",
        &due_reminder_xml(
            "wxid_high_sid",
            &high_sid_str,
            "High Peer",
            "High u64 id message",
            "2026-12-25 21:00",
        ),
        90_001,
        2000,
    );
    core.apply_sync_command("one", &rem, "high-sid-rem", "live")
        .unwrap();

    let list = core
        .messages("one", REMINDERS_SERVICE_THREAD, Some(10), None)
        .unwrap();
    let item = &list["items"][0];
    let single = core.message("one", item["id"].as_str().unwrap()).unwrap();
    for view in [item, &single] {
        assert_eq!(view["reminder"]["threadId"], "wxid_high_sid");
        assert_eq!(view["reminder"]["serverId"], high_sid_str);
        assert_eq!(view["reminder"]["messageId"], orig_id);
    }
}
