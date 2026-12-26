//! Stored-column parity tests for opt-in unsafe local message projections:
//! WCDB compression flags, system notices (type 10000), pat rows (49/62),
//! outgoing video upload_status (43), location summaries (48), and app-message
//! XML declarations / CDATA subtypes.

use super::*;
use crate::MessageDirection;
use wechat_store::Store;

fn setup_profile_core(dir: &std::path::Path) -> Arc<Core> {
    let store = Arc::new(Store::open(&dir.join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store, None).unwrap();
    let state = crate::sync_projection::encrypted_roundtrip::state();
    core.test_managed_profile("one", &state).unwrap();
    core.configure_allow_unsafe_protocol(true);
    core
}

fn read_stored(core: &Core, message_id: &str) -> wechat_profile::Message {
    let source = crate::source_message_id(message_id).unwrap();
    core.profile_reader("one")
        .unwrap()
        .message(&source, Some("synthetic_self"))
        .unwrap()
}

fn field_str<'a>(msg: &'a wechat_profile::Message, name: &str) -> &'a str {
    match msg.raw_fields.get(name) {
        Some(SqlValue::Integer(s) | SqlValue::Text(s)) => s.as_str(),
        other => panic!("unexpected field {name}: {other:?}"),
    }
}

#[tokio::test]
async fn wcdb_compression_matches_size_threshold_and_leaves_empty_source_uncompressed() {
    let dir = tempfile::tempdir().unwrap();
    let core = setup_profile_core(dir.path());

    // 1. Omitted source stays uncompressed TEXT (`WCDB_CT_source = 0`), while compressible XML compresses (`4`).
    let long_card = format!(
        "<msg><appmsg><type>33</type><title>Card</title><des>{}</des></appmsg></msg>",
        "repeated card description ".repeat(12)
    );
    let res = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: "peer".into(),
                direction: MessageDirection::Outgoing,
                sender_id: None,
                message_type: 49,
                server_id: "61001".into(),
                create_time: 1_700_001_000,
                content: long_card.clone(),
                summary: String::new(),
                source: None,
                source_push_id: None,
            },
        )
        .await
        .unwrap();
    let stored = read_stored(&core, &res.message_id);
    assert_eq!(field_str(&stored, "WCDB_CT_message_content"), "4");
    assert_eq!(field_str(&stored, "WCDB_CT_source"), "0");
    assert_eq!(
        stored.raw_fields.get("source"),
        Some(&SqlValue::Text(String::new()))
    );
    assert_eq!(stored.content.text.as_deref(), Some(long_card.as_str()));

    // 2. Short incompressible source stays uncompressed (`0`), compressible source compresses (`4`).
    let short_src = "<msgsource/>".to_owned();
    let long_src = format!(
        "<msgsource><signature>{}</signature></msgsource>",
        "repeating_source_token_".repeat(12)
    );
    let short_res = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: "peer".into(),
                direction: MessageDirection::Incoming,
                sender_id: None,
                message_type: 1,
                server_id: "61002".into(),
                create_time: 1_700_001_001,
                content: "hello".into(),
                summary: String::new(),
                source: Some(short_src.clone()),
                source_push_id: None,
            },
        )
        .await
        .unwrap();
    let short_stored = read_stored(&core, &short_res.message_id);
    assert_eq!(field_str(&short_stored, "WCDB_CT_message_content"), "0");
    assert_eq!(field_str(&short_stored, "WCDB_CT_source"), "0");
    assert_eq!(
        short_stored.source.text.as_deref(),
        Some(short_src.as_str())
    );

    let long_res = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: "peer".into(),
                direction: MessageDirection::Incoming,
                sender_id: None,
                message_type: 1,
                server_id: "61003".into(),
                create_time: 1_700_001_002,
                content: "hello 2".into(),
                summary: String::new(),
                source: Some(long_src.clone()),
                source_push_id: None,
            },
        )
        .await
        .unwrap();
    let long_stored = read_stored(&core, &long_res.message_id);
    assert_eq!(field_str(&long_stored, "WCDB_CT_source"), "4");
    assert_eq!(long_stored.source.text.as_deref(), Some(long_src.as_str()));
}

#[tokio::test]
async fn system_notice_and_pat_rows_match_official_fields() {
    let dir = tempfile::tempdir().unwrap();
    let core = setup_profile_core(dir.path());

    // 1. Type 10000 group pin notice: status 4, origin_source 2, rendered summary, empty last_msg_sender, undoable.
    let pin_xml = "<sysmsg type=\"mmchatroomtopmsg\"><mmchatroomtopmsg><op>1</op>\
        <nickname><![CDATA[Ada]]></nickname><username>ada</username></mmchatroomtopmsg></sysmsg>";
    let notice = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: "room@chatroom".into(),
                direction: MessageDirection::Outgoing,
                sender_id: None,
                message_type: 10000,
                server_id: "62001".into(),
                create_time: 1_700_002_000,
                content: pin_xml.into(),
                summary: String::new(),
                source: None,
                source_push_id: None,
            },
        )
        .await
        .unwrap();
    let notice_row = read_stored(&core, &notice.message_id);
    assert_eq!(field_str(&notice_row, "status"), "4");
    assert_eq!(field_str(&notice_row, "origin_source"), "2");
    assert_eq!(notice_row.sender.as_deref(), Some(""));
    assert_eq!(field_str(&notice_row, "WCDB_CT_message_content"), "0");
    assert_eq!(field_str(&notice_row, "WCDB_CT_source"), "0");
    let room_thread = core
        .profile_reader("one")
        .unwrap()
        .threads(&wechat_profile::ListQuery {
            limit: Some(20),
            ..Default::default()
        })
        .unwrap()
        .items
        .into_iter()
        .find(|t| t.username == "room@chatroom")
        .unwrap();
    assert_eq!(
        room_thread.raw_fields.get("summary"),
        Some(&SqlValue::Text("\"Ada\" pinned a message to top".into()))
    );
    assert_eq!(
        room_thread.raw_fields.get("last_msg_sender"),
        Some(&SqlValue::Text(String::new()))
    );
    let undone_notice = core
        .undo_unsafe_projection("one", &notice.projection_id)
        .await
        .unwrap();
    assert!(undone_notice.deleted);

    // 2. Incoming group pat (49/62): origin_source 0, status 3, empty real_sender_id, no `sender:\n` prefix.
    let pat_xml =
        "<msg><appmsg appid=\"\" sdkver=\"0\"><title>Bob tickled you</title><type>62</type>\
        <patinfo><fromusername>bob</fromusername><chatusername>room@chatroom</chatusername>\
        <pattedusername>synthetic_self</pattedusername><patsuffixversion>0</patsuffixversion>\
        <template>${bob} tickled you</template></patinfo></appmsg></msg>";
    let pat_in = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: "room@chatroom".into(),
                direction: MessageDirection::Incoming,
                sender_id: None,
                message_type: 49,
                server_id: "62002".into(),
                create_time: 1_700_002_010,
                content: pat_xml.into(),
                summary: String::new(),
                source: None,
                source_push_id: None,
            },
        )
        .await
        .unwrap();
    let pat_row = read_stored(&core, &pat_in.message_id);
    assert_eq!(
        pat_row.local_type,
        wechat_profile::PAT_LOCAL_TYPE.to_string()
    );
    assert_eq!(field_str(&pat_row, "status"), "3");
    assert_eq!(field_str(&pat_row, "origin_source"), "0");
    assert_eq!(pat_row.sender.as_deref(), Some(""));
    assert_eq!(pat_row.content.text.as_deref(), Some(pat_xml));
    let undone_pat = core
        .undo_unsafe_projection("one", &pat_in.projection_id)
        .await
        .unwrap();
    assert!(undone_pat.deleted);

    // 3. Outgoing pat (49/62): status 4, origin_source 0.
    let pat_out = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: "peer".into(),
                direction: MessageDirection::Outgoing,
                sender_id: None,
                message_type: 49,
                server_id: "62003".into(),
                create_time: 1_700_002_020,
                content: pat_xml.into(),
                summary: String::new(),
                source: None,
                source_push_id: None,
            },
        )
        .await
        .unwrap();
    let pat_out_row = read_stored(&core, &pat_out.message_id);
    assert_eq!(field_str(&pat_out_row, "status"), "4");
    assert_eq!(field_str(&pat_out_row, "origin_source"), "0");
}

#[tokio::test]
async fn video_location_and_cdata_appmsg_match_official_fields() {
    let dir = tempfile::tempdir().unwrap();
    let core = setup_profile_core(dir.path());

    // 1. Outgoing video (43) sets upload_status 3; incoming video (43) keeps upload_status 0.
    let vid_xml = "<msg><videomsg length=\"1024\" playlength=\"5\"/></msg>";
    let vid_out = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: "peer".into(),
                direction: MessageDirection::Outgoing,
                sender_id: None,
                message_type: 43,
                server_id: "62004".into(),
                create_time: 1_700_002_030,
                content: vid_xml.into(),
                summary: String::new(),
                source: None,
                source_push_id: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        field_str(&read_stored(&core, &vid_out.message_id), "upload_status"),
        "3"
    );
    let vid_in = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: "peer".into(),
                direction: MessageDirection::Incoming,
                sender_id: None,
                message_type: 43,
                server_id: "62005".into(),
                create_time: 1_700_002_031,
                content: vid_xml.into(),
                summary: String::new(),
                source: None,
                source_push_id: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        field_str(&read_stored(&core, &vid_in.message_id), "upload_status"),
        "0"
    );

    // 5. Location (48) gets `[Location] <name>` default summary; XML prolog + CDATA subtype (49) parses cleanly.
    let loc_xml =
        "<msg><location x=\"12.5\" y=\"-45.25\" scale=\"15\" label=\"Main St\" poiname=\"Town Square\"/></msg>";
    let _loc = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: "loc_peer".into(),
                direction: MessageDirection::Outgoing,
                sender_id: None,
                message_type: 48,
                server_id: "62006".into(),
                create_time: 1_700_002_040,
                content: loc_xml.into(),
                summary: String::new(),
                source: None,
                source_push_id: None,
            },
        )
        .await
        .unwrap();
    let loc_thread = core
        .profile_reader("one")
        .unwrap()
        .threads(&wechat_profile::ListQuery {
            limit: Some(20),
            ..Default::default()
        })
        .unwrap()
        .items
        .into_iter()
        .find(|t| t.username == "loc_peer")
        .unwrap();
    assert_eq!(
        loc_thread.raw_fields.get("summary"),
        Some(&SqlValue::Text("[Location] Town Square".into()))
    );

    let cdata_xml = "\n<?xml version=\"1.0\"?>\n<msg><appmsg><title><![CDATA[Custom Card]]></title><type><![CDATA[33]]></type></appmsg></msg>";
    let cdata_res = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: "peer".into(),
                direction: MessageDirection::Outgoing,
                sender_id: None,
                message_type: 49,
                server_id: "62007".into(),
                create_time: 1_700_002_050,
                content: cdata_xml.into(),
                summary: String::new(),
                source: None,
                source_push_id: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(cdata_res.local_type, ((33u64 << 32) | 49).to_string());
}

#[tokio::test]
async fn secmsg_saved_on_projected_row_survives_real_sync_replace_and_undo() {
    use crate::sync_projection::encrypted_roundtrip::add;

    let tmp = tempfile::tempdir().unwrap();
    let core = setup_profile_core(tmp.path());
    let room = "secmsg_room@chatroom";
    let secmsg_cmd = |target_sid: u64, control_sid: u64| {
        let xml = format!(
            "{room}:\n<sysmsg type=\"secmsg\"><secmsg><session>{room}</session>\
             <newmsgid>{target_sid}</newmsgid><sec_msg_node><fold-reduce>1</fold-reduce>\
             <block-range>2</block-range><risk-file-flag>1</risk-file-flag>\
             <risk-warning-url><![CDATA[https://example.invalid/warn]]></risk-warning-url>\
             </sec_msg_node></secmsg></sysmsg>"
        );
        add(
            10002,
            room,
            "synthetic_self",
            xml.as_bytes(),
            control_sid,
            1_700_000_701,
        )
    };
    let expected_security = serde_json::json!({
        "foldReduce": 1,
        "blockRange": 2,
        "riskFileFlag": 1,
        "riskWarningUrl": "https://example.invalid/warn"
    });

    // Case 1: project -> secmsg saved on projected row -> real sync replaces row and retains secmsg.
    let p1 = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: room.into(),
                direction: MessageDirection::Incoming,
                sender_id: Some("peer".into()),
                message_type: 1,
                server_id: "5401".into(),
                create_time: 1_700_000_700,
                content: "projected before real".into(),
                summary: String::new(),
                source: None,
                source_push_id: None,
            },
        )
        .await
        .unwrap();
    core.apply_sync_command("one", &secmsg_cmd(5401, 5402), "secmsg-5401", "live")
        .unwrap();
    let real_cmd1 = add(
        1,
        room,
        "synthetic_self",
        b"peer:\nreal message 5401",
        5401,
        1_700_000_700,
    );
    core.apply_sync_command("one", &real_cmd1, "real-5401", "live")
        .unwrap();
    let rows1 = core.messages("one", room, Some(20), None).unwrap();
    let real1 = rows1["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["serverId"] == "5401")
        .expect("real 5401 row");
    assert_eq!(real1["body"], "real message 5401");
    assert_eq!(real1["security"], expected_security);
    assert!(codes::UNSAFE_PROJECTION_SUPERSEDED.is_in(
        &core
            .undo_unsafe_projection("one", &p1.projection_id)
            .await
            .unwrap_err()
    ));

    // Case 2: project -> secmsg saved on projected row -> undo -> real sync still receives secmsg.
    let p2 = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: room.into(),
                direction: MessageDirection::Incoming,
                sender_id: Some("peer".into()),
                message_type: 1,
                server_id: "5411".into(),
                create_time: 1_700_000_710,
                content: "projected then undone".into(),
                summary: String::new(),
                source: None,
                source_push_id: None,
            },
        )
        .await
        .unwrap();
    core.apply_sync_command("one", &secmsg_cmd(5411, 5412), "secmsg-5411", "live")
        .unwrap();
    core.undo_unsafe_projection("one", &p2.projection_id)
        .await
        .unwrap();
    let real_cmd2 = add(
        1,
        room,
        "synthetic_self",
        b"peer:\nreal message 5411",
        5411,
        1_700_000_710,
    );
    core.apply_sync_command("one", &real_cmd2, "real-5411", "live")
        .unwrap();
    let rows2 = core.messages("one", room, Some(20), None).unwrap();
    let real2 = rows2["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["serverId"] == "5411")
        .expect("real 5411 row");
    assert_eq!(real2["body"], "real message 5411");
    assert_eq!(real2["security"], expected_security);
}
