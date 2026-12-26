use super::*;
use wechat_protocol::favorites::{
    FavoriteSkipReason, FavoriteSkippedCommand, FavoriteSyncSelector,
};
use wechat_protocol::wire::SyncCommand;

fn test_core() -> (tempfile::TempDir, Arc<Core>) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&dir.path().join("data")).unwrap());
    store.create_account("acct").unwrap();
    let core = Core::new(store, None).unwrap();
    (dir, core)
}

#[test]
fn pre_switch_skipped_pushes_stay_out_of_live_inbox_until_explicitly_requested() {
    let (_dir, core) = test_core();
    let pre_cmd = SyncCommand {
        id: 777,
        payload: b"PRE_SWITCH_SECRET_MARKER_001".to_vec(),
    };
    let blocked = sync_projection::ProjectionBlocked {
        command_id: 777,
        message_type: None,
        classification: "unknown_native_command",
        operation_ids: vec![],
        system_kind: None,
        peer_kind: None,
        reason: "unsupported_sync_control",
    };

    // Captured while switch is OFF.
    core.skip_unsupported_command("acct", &pre_cmd, "projected:b0:0", "live", &blocked)
        .unwrap();
    assert_eq!(core.store.unsafe_push_counts("acct").unwrap(), (0, 0));

    // Enabling switch later must NOT deliver pre-switch skipped pushes to live inbox.
    core.configure_allow_unsafe_protocol(true);
    let default_list = core
        .list_unsafe_pushes("acct", &UnsafePushListQuery::default())
        .unwrap();
    assert!(default_list.items.is_empty());
    assert_eq!(default_list.pending_count, 0);

    // Explicit includeRetained=true reveals the pre-switch retained sample read-only.
    let with_retained = core
        .list_unsafe_pushes(
            "acct",
            &UnsafePushListQuery {
                include_retained: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(with_retained.items.len(), 1);
    assert!(with_retained.items[0].retained);
    assert_eq!(with_retained.items[0].state, UnsafePushItemState::Retained);
    let detail = core
        .get_unsafe_push("acct", &with_retained.items[0].id)
        .unwrap();
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&detail.payload_base64)
        .unwrap();
    assert_eq!(decoded, b"PRE_SWITCH_SECRET_MARKER_001");
    // Debug must redact raw payload bytes.
    assert!(!format!("{detail:?}").contains("PRE_SWITCH_SECRET_MARKER_001"));
    assert!(!format!("{detail:?}").contains(&detail.payload_base64));
}

#[test]
fn call_signaling_pushes_are_excluded_from_live_inbox_and_retained_listing() {
    let (_dir, core) = test_core();
    core.configure_allow_unsafe_protocol(true);

    // Type 50 call record command
    let call_type_blocked = sync_projection::ProjectionBlocked {
        command_id: 5,
        message_type: Some(crate::call_records::CALL_RECORD_TYPE),
        classification: "message",
        operation_ids: vec![],
        system_kind: None,
        peer_kind: Some("ordinary"),
        reason: "unsupported_message_projection_type",
    };
    core.skip_unsupported_command(
        "acct",
        &SyncCommand {
            id: 5,
            payload: b"call-50-payload".to_vec(),
        },
        "projected:call50:0",
        "live",
        &call_type_blocked,
    )
    .unwrap();

    // <sysmsg type="ilinkvoip"> system control (real AddMsg protobuf)
    let voip_blocked = sync_projection::ProjectionBlocked {
        command_id: 5,
        message_type: Some(10002),
        classification: "system_control",
        operation_ids: vec![],
        system_kind: Some("ilinkvoip"),
        peer_kind: Some("ordinary"),
        reason: "unsupported_sync_control",
    };
    core.skip_unsupported_command(
        "acct",
        &SyncCommand {
            id: 5,
            payload: b"<sysmsg type=\"ilinkvoip\"><voipmt/></sysmsg>".to_vec(),
        },
        "projected:voip1:0",
        "live",
        &voip_blocked,
    )
    .unwrap();

    // Non-call XML tag disguised as unknown system control
    let voip_xml_blocked = sync_projection::ProjectionBlocked {
        command_id: 5,
        message_type: Some(10002),
        classification: "system_control",
        operation_ids: vec![],
        system_kind: Some("unknown"),
        peer_kind: Some("ordinary"),
        reason: "unsupported_sync_control",
    };
    core.skip_unsupported_command(
        "acct",
        &SyncCommand {
            id: 5,
            payload: b"<voipinvitemsg><roomid>123</roomid></voipinvitemsg>".to_vec(),
        },
        "projected:voip2:0",
        "live",
        &voip_xml_blocked,
    )
    .unwrap();

    let list = core
        .list_unsafe_pushes(
            "acct",
            &UnsafePushListQuery {
                state: Some(UnsafePushState::All),
                include_retained: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(
        list.items.is_empty(),
        "call signaling must never appear in live or retained unsafe pushes: {:?}",
        list.items
    );
}

#[test]
fn real_add_msg_voip_protobufs_are_excluded_and_non_call_sysmsg_is_captured() {
    use crate::sync_projection::encrypted_roundtrip::add;

    let (_dir, core) = test_core();
    core.configure_allow_unsafe_protocol(true);

    // Real AddMsg(10002) protobufs carrying multivoip, wxvoip, malformed ilinkvoip,
    // and undecodable command-5 bytes must all be excluded from both live and retained reads.
    let unlabelled = sync_projection::ProjectionBlocked {
        command_id: 5,
        message_type: Some(10002),
        classification: "system_control",
        operation_ids: vec![],
        system_kind: None,
        peer_kind: Some("ordinary"),
        reason: "unsupported_sync_control",
    };
    for (idx, payload) in [
        add(
            10002,
            "wxid_alice",
            "synthetic_self",
            b"<sysmsg type=\"multivoip\"><roomid>1</roomid></sysmsg>",
            800_001,
            1_700_000_001,
        )
        .payload,
        add(
            10002,
            "wxid_alice",
            "synthetic_self",
            b"<sysmsg type=\"wxvoip\"><invite>1</invite></sysmsg>",
            800_002,
            1_700_000_002,
        )
        .payload,
        add(
            10002,
            "wxid_alice",
            "synthetic_self",
            b"<sysmsg type=\"ilinkvoip\"><unclosed",
            800_003,
            1_700_000_003,
        )
        .payload,
        vec![0xff, 0xfe, 0xfd, 0x00, 0x01],
    ]
    .into_iter()
    .enumerate()
    {
        core.skip_unsupported_command(
            "acct",
            &SyncCommand { id: 5, payload },
            &format!("projected:voip-pb:{idx}"),
            "live",
            &unlabelled,
        )
        .unwrap();
    }

    let list = core
        .list_unsafe_pushes(
            "acct",
            &UnsafePushListQuery {
                state: Some(UnsafePushState::All),
                include_retained: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(
        list.items.is_empty(),
        "real AddMsg VoIP protobufs must stay excluded from live and retained reads: {:?}",
        list.items
    );

    // Positive control: a real AddMsg(10002) protobuf with a non-call sysmsg IS captured.
    let non_call = add(
        10002,
        "wxid_alice",
        "synthetic_self",
        b"<sysmsg type=\"custom_notice\"><k>v</k></sysmsg>",
        800_010,
        1_700_000_010,
    );
    core.skip_unsupported_command(
        "acct",
        &non_call,
        "projected:non-call-pb:0",
        "live",
        &unlabelled,
    )
    .unwrap();
    let after = core
        .list_unsafe_pushes("acct", &UnsafePushListQuery::default())
        .unwrap();
    assert_eq!(after.items.len(), 1);
    assert_eq!(after.items[0].message_type, Some(10002));
}

#[test]
fn live_pushes_stream_ack_idempotently_omit_oversized_inline_and_redact_markers() {
    let (_dir, core) = test_core();
    core.configure_allow_unsafe_protocol(true);

    let (_guard, mut rx, hello) = core.subscribe_unsafe_pushes("acct").unwrap();
    assert_eq!(hello.listeners, 1);
    assert_eq!(hello.pending_count, 0);

    let marker = b"UNSAFE_PUSH_RAW_SECRET_MARKER_XYZ";
    let blocked = sync_projection::ProjectionBlocked {
        command_id: 888,
        message_type: None,
        classification: "unknown_native_command",
        operation_ids: vec![],
        system_kind: None,
        peer_kind: None,
        reason: "unsupported_sync_control",
    };
    core.skip_unsupported_command(
        "acct",
        &SyncCommand {
            id: 888,
            payload: marker.to_vec(),
        },
        "projected:live1:0",
        "live",
        &blocked,
    )
    .unwrap();
    let notified_seq = rx.try_recv().expect("broadcast notification");
    assert_eq!(notified_seq, 1);

    // Enqueue a favorite skip too.
    core.enqueue_unsafe_favorite_push(
        "acct",
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        FavoriteSyncSelector::Items,
        &FavoriteSkippedCommand {
            id: 42,
            payload: b"fav-raw-bytes".to_vec(),
            reason: FavoriteSkipReason::Malformed,
        },
    )
    .unwrap();
    assert_eq!(rx.try_recv().expect("fav notification"), 2);

    // Enqueue an oversized (>512 KiB) moments skip to verify SSE inline omission.
    let big = vec![b'Z'; MAX_UNSAFE_PUSH_SSE_INLINE_BYTES + 128];
    core.enqueue_unsafe_moments_push(
        "acct",
        "moments:big:0",
        Some(99),
        &big,
        "moments_unknown",
        "unsupported_moments_command",
    )
    .unwrap();
    let big_seq = rx.try_recv().expect("big notification");
    assert_eq!(big_seq, 3);

    // Normal list metadata never includes raw marker.
    let listed = core
        .list_unsafe_pushes("acct", &UnsafePushListQuery::default())
        .unwrap();
    assert_eq!(listed.items.len(), 3);
    assert!(!serde_json::to_string(&listed)
        .unwrap()
        .contains("UNSAFE_PUSH_RAW_SECRET_MARKER_XYZ"));

    // Stream event carries small payload inline and omits oversized payload.
    let ev1 = core.unsafe_push_stream_event("acct", 1).unwrap().unwrap();
    assert!(!ev1.payload_omitted);
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(ev1.payload_base64.as_deref().unwrap())
            .unwrap(),
        marker
    );
    assert!(!format!("{ev1:?}").contains("UNSAFE_PUSH_RAW_SECRET_MARKER_XYZ"));

    let ev3 = core.unsafe_push_stream_event("acct", 3).unwrap().unwrap();
    assert!(ev3.payload_omitted);
    assert!(ev3.payload_base64.is_none());
    // Detail endpoint still returns full oversized payload.
    let detail3 = core.get_unsafe_push("acct", &ev3.item.id).unwrap();
    assert!(!detail3.payload_omitted);
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(&detail3.payload_base64)
            .unwrap()
            .len(),
        big.len()
    );

    // Explicit ack is idempotent and moves item from pending -> handled.
    let ack1 = core
        .ack_unsafe_push("acct", &ev1.item.id, UnsafePushAckOutcome::Projected)
        .unwrap();
    assert_eq!(ack1.state, UnsafePushItemState::Handled);
    assert_eq!(ack1.outcome, UnsafePushAckOutcome::Projected);
    let ack1_again = core
        .ack_unsafe_push("acct", &ev1.item.id, UnsafePushAckOutcome::Ignored)
        .unwrap();
    assert_eq!(ack1_again.outcome, UnsafePushAckOutcome::Projected);
    assert!(core.unsafe_push_stream_event("acct", 1).unwrap().is_none());

    // Zero events emitted to the normal `/events` log!
    assert!(core.store.events("acct", 0, 50).unwrap().is_empty());

    // Listener guard decrements count cleanly on drop.
    let (guard2, _rx2, hello2) = core.subscribe_unsafe_pushes("acct").unwrap();
    assert_eq!(hello2.listeners, 2);
    drop(guard2);
    let (_guard3, _rx3, hello3) = core.subscribe_unsafe_pushes("acct").unwrap();
    assert_eq!(hello3.listeners, 2);
}

#[test]
fn call_signaling_xml_helper_detects_all_voip_forms() {
    assert!(is_call_signaling_xml(
        "<sysmsg type=\"ilinkvoip\"><voipmt/></sysmsg>"
    ));
    assert!(is_call_signaling_xml(
        "<?xml version=\"1.0\"?><sysmsg type=\"voip_room\"><roomid>1</roomid></sysmsg>"
    ));
    assert!(is_call_signaling_xml(
        "wxid_sender:\n<sysmsg type='voipmt'><cancel/></sysmsg>"
    ));
    assert!(is_call_signaling_xml(
        "<voipinvitemsg><roomid>1</roomid></voipinvitemsg>"
    ));
    assert!(is_call_signaling_xml(
        "<voipbubblemsg><msg>Call</msg></voipbubblemsg>"
    ));
    assert!(is_call_signaling_xml("<msg><voipnotifymsg/></msg>"));
    assert!(is_call_signaling_xml("<msg><voipinfo/></msg>"));
    assert!(!is_call_signaling_xml(
        "<msg><appmsg><title>Card</title><type>9999</type></appmsg></msg>"
    ));
}

#[test]
fn supported_type_49_files_and_shared_stickers_do_not_enqueue_and_missing_raw_returns_not_found() {
    use crate::sync_projection::encrypted_roundtrip::{add, state};

    let tmp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&tmp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store.clone(), None).unwrap();
    core.test_managed_profile("one", &state()).unwrap();
    core.configure_allow_unsafe_protocol(true);

    let file_xml = "<msg><appmsg><title>report.pdf</title><type>6</type>\
        <appattach><totallen>1024</totallen><attachid>att_1</attachid>\
        <cdnattachurl>3057020100</cdnattachurl><aeskey>0123456789abcdef0123456789abcdef</aeskey>\
        <fileext>pdf</fileext></appattach><md5>0123456789abcdef0123456789abcdef</md5></appmsg></msg>";
    let emoji_md5 = "fedcba9876543210fedcba9876543210";
    let emoji_info_pb = wechat_protocol::protobuf::message(&[
        wechat_protocol::protobuf::bytes(1, emoji_md5.as_bytes()),
        wechat_protocol::protobuf::bytes(2, b"https://snsvideo.c2c.wechat.com/a"),
    ])
    .unwrap();
    let emoji_info_b64 = base64::engine::general_purpose::STANDARD.encode(&emoji_info_pb);
    let sticker_xml = format!(
        "<msg><appmsg><title></title><type>8</type>\
        <appattach><cdnattachurl>3057020100</cdnattachurl>\
        <aeskey>0123456789abcdef0123456789abcdef</aeskey><totallen>512</totallen>\
        <emoticonmd5>{emoji_md5}</emoticonmd5><emojiinfo>{emoji_info_b64}</emojiinfo></appattach></appmsg></msg>"
    );
    let unknown_xml =
        "<msg><appmsg><title></title><type>9999</type><custom>1</custom></appmsg></msg>";

    for (idx, (sid, xml)) in [
        (700_001u64, file_xml),
        (700_002u64, sticker_xml.as_str()),
        (700_003u64, unknown_xml),
    ]
    .into_iter()
    .enumerate()
    {
        let cmd = add(
            49,
            "wxid_alice",
            "synthetic_self",
            xml.as_bytes(),
            sid,
            1_700_000_000 + idx as u32,
        );
        core.apply_sync_command("one", &cmd, &format!("projected:app49:{idx}"), "live")
            .unwrap();
    }

    let list = core
        .list_unsafe_pushes("one", &UnsafePushListQuery::default())
        .unwrap();
    assert_eq!(
        list.items.len(),
        1,
        "only unknown 49/9999 should enqueue; supported 49/6 file and 49/8 sticker must not: {:?}",
        list.items
    );
    assert_eq!(list.items[0].app_message_type, Some(9999));

    // Missing message ID on raw-message read must report MESSAGE_NOT_FOUND, not media_not_cached.
    let err = core
        .read_unsafe_message_raw("one", "not-a-real-message-id")
        .unwrap_err();
    assert!(
        codes::MESSAGE_NOT_FOUND.is_in(&err),
        "expected MESSAGE_NOT_FOUND, got {err:?}"
    );
}

#[test]
fn offline_trim_preview_respects_allow_unsafe_protocol_flag() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let store = Arc::new(Store::open(&data).unwrap());
    store.create_account("acct").unwrap();
    let core = Core::new(store.clone(), None).unwrap();
    core.configure_allow_unsafe_protocol(true);

    let blocked = sync_projection::ProjectionBlocked {
        command_id: 901,
        message_type: None,
        classification: "unknown_native_command",
        operation_ids: vec![],
        system_kind: None,
        peer_kind: None,
        reason: "unsupported_sync_control",
    };
    for i in 0..45u64 {
        core.skip_unsupported_command(
            "acct",
            &SyncCommand {
                id: 901,
                payload: format!("pending-{i}").into_bytes(),
            },
            &format!("projected:trim:{i}"),
            "live",
            &blocked,
        )
        .unwrap();
    }
    let db_path = data.join("accounts/acct/agent/control.sqlite");
    let media_dir = data.join("accounts/acct/agent/media");
    let storage_key = data.join("storage-key");
    let now = chrono::Utc::now().timestamp();
    core.store.close().unwrap();
    drop(core);
    drop(store);

    let enabled_preview =
        crate::preview_account_trim_offline(&db_path, &media_dir, &storage_key, "acct", now, true)
            .unwrap()
            .expect("preview report");
    let disabled_preview =
        crate::preview_account_trim_offline(&db_path, &media_dir, &storage_key, "acct", now, false)
            .unwrap()
            .expect("preview report");
    assert!(
        disabled_preview.total_rows_removed > enabled_preview.total_rows_removed,
        "allowUnsafeProtocol=true preview must preserve >32 same-form pending pushes while false trims them"
    );
}

#[test]
fn handled_skip_reasons_never_enter_unsafe_pushes_or_retained_list() {
    use crate::sync_projection::encrypted_roundtrip::{add, state};

    let tmp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&tmp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store.clone(), None).unwrap();
    core.test_managed_profile("one", &state()).unwrap();

    // 1. Pre-switch handled skips must stay out of includeRetained=true.
    let notice_cmd = add(
        49,
        "wxid_alice",
        "synthetic_self",
        b"<msg><appmsg><type>74</type></appmsg></msg>",
        710_001,
        1_700_000_001,
    );
    let superseded = sync_projection::ProjectionBlocked {
        command_id: 5,
        message_type: Some(49),
        classification: "message",
        operation_ids: vec![],
        system_kind: None,
        peer_kind: None,
        reason: "file_upload_notice_superseded",
    };
    core.skip_unsupported_command(
        "one",
        &notice_cmd,
        "projected:pre-sup:0",
        "live",
        &superseded,
    )
    .unwrap();

    // 2. Enable switch and verify BOTH superseded upload notice and redelivered saved message stay out.
    core.configure_allow_unsafe_protocol(true);
    core.skip_unsupported_command(
        "one",
        &notice_cmd,
        "projected:live-sup:0",
        "live",
        &superseded,
    )
    .unwrap();

    let text_cmd = add(
        1,
        "wxid_alice",
        "synthetic_self",
        b"PRIVATE_TEXT_NEVER_UNSAFE_PUSH",
        710_002,
        1_700_000_002,
    );
    core.apply_sync_command("one", &text_cmd, "projected:dup:0", "live")
        .unwrap();
    // Redelivery hits `message_already_in_profile`.
    core.apply_sync_command("one", &text_cmd, "projected:dup:1", "live")
        .unwrap();

    let listed = core
        .list_unsafe_pushes(
            "one",
            &UnsafePushListQuery {
                state: Some(UnsafePushState::All),
                include_retained: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(
        listed.items.is_empty(),
        "handled skip reasons must never appear in unsafe pushes: {:?}",
        listed.items
    );
}

#[test]
fn recalled_unsupported_card_push_is_scrubbed_refused_and_never_streamed() {
    use crate::sync_projection::encrypted_roundtrip::{add, state};

    let tmp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&tmp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store.clone(), None).unwrap();
    core.test_managed_profile("one", &state()).unwrap();
    core.configure_allow_unsafe_protocol(true);

    let card_xml =
        "<msg><appmsg><title></title><type>9999</type><secret>RECALLED_CARD_SECRET</secret></appmsg></msg>";
    let card_cmd = add(
        49,
        "wxid_alice",
        "synthetic_self",
        card_xml.as_bytes(),
        720_001,
        1_700_000_001,
    );
    core.apply_sync_command("one", &card_cmd, "projected:card:0", "live")
        .unwrap();

    let list_before = core
        .list_unsafe_pushes("one", &UnsafePushListQuery::default())
        .unwrap();
    assert_eq!(list_before.items.len(), 1);
    let push_id = list_before.items[0].id.clone();
    let seq = list_before.items[0].seq;
    assert!(core.unsafe_push_stream_event("one", seq).unwrap().is_some());

    // Incoming recall arrives for server ID 720001.
    let revoke_xml = "<sysmsg type=\"revokemsg\"><revokemsg>\
        <session>wxid_alice</session><msgid>1</msgid><newmsgid>720001</newmsgid>\
        <replacemsg><![CDATA[\"Alice\" recalled a message]]></replacemsg>\
        </revokemsg></sysmsg>";
    let revoke_cmd = add(
        10002,
        "wxid_alice",
        "synthetic_self",
        revoke_xml.as_bytes(),
        720_002,
        1_700_000_005,
    );
    core.apply_sync_command("one", &revoke_cmd, "projected:recall:0", "live")
        .unwrap();

    // Pending count is immediately 0, SSE will not stream it, raw bytes are scrubbed,
    // and GET returns MESSAGE_RECALLED.
    assert_eq!(core.unsafe_push_pending_count("one").unwrap(), 0);
    assert!(core.unsafe_push_stream_event("one", seq).unwrap().is_none());
    assert!(core.store.get_unsafe_push("one", seq).unwrap().is_none());
    let err = core.get_unsafe_push("one", &push_id).unwrap_err();
    assert!(
        codes::MESSAGE_RECALLED.is_in(&err),
        "expected MESSAGE_RECALLED, got {err:?}"
    );
}

#[test]
fn include_retained_sets_retained_truncated_when_page_limit_omits_retained_samples() {
    let (_dir, core) = test_core();
    let blocked = sync_projection::ProjectionBlocked {
        command_id: 777,
        message_type: None,
        classification: "unknown_native_command",
        operation_ids: vec![],
        system_kind: None,
        peer_kind: None,
        reason: "unsupported_sync_control",
    };
    for i in 0..3u64 {
        core.skip_unsupported_command(
            "acct",
            &SyncCommand {
                id: 777,
                payload: format!("pre-{i}").into_bytes(),
            },
            &format!("projected:ret:{i}"),
            "live",
            &blocked,
        )
        .unwrap();
    }
    core.configure_allow_unsafe_protocol(true);

    // Limit 2 leaves 1 retained sample omitted -> retained_truncated == true.
    let page = core
        .list_unsafe_pushes(
            "acct",
            &UnsafePushListQuery {
                limit: Some(2),
                include_retained: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(page.items.len(), 2);
    assert!(page.retained_truncated);

    // Limit 5 fits all 3 retained samples -> retained_truncated == false.
    let full = core
        .list_unsafe_pushes(
            "acct",
            &UnsafePushListQuery {
                limit: Some(5),
                include_retained: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(full.items.len(), 3);
    assert!(!full.retained_truncated);
}

#[test]
fn pre_switch_moments_skip_stays_visible_in_include_retained_and_get() {
    let (_dir, core) = test_core();
    let receipt = "moments:pre-batch:0";
    let raw_key = format!("sync-control:{receipt}");
    let sealed = core
        .vault
        .seal("acct", &raw_key, b"PRE_SWITCH_MOMENTS_RAW_BYTES")
        .unwrap();
    core.store.put_runtime("acct", &raw_key, &sealed).unwrap();
    let label = serde_json::json!({
        "commandId": 99,
        "classification": "moments_unknown_command",
        "reason": "unsupported_moments_command",
    });
    core.store
        .put_runtime(
            "acct",
            &format!("skipped-control:{receipt}"),
            &serde_json::to_vec(&label).unwrap(),
        )
        .unwrap();

    core.configure_allow_unsafe_protocol(true);
    let listed = core
        .list_unsafe_pushes(
            "acct",
            &UnsafePushListQuery {
                include_retained: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(listed.items.len(), 1);
    assert!(listed.items[0].retained);
    assert_eq!(listed.items[0].stream, "moments");
    assert_eq!(
        listed.items[0].reason.as_deref(),
        Some("unsupported_moments_command")
    );
    let detail = core.get_unsafe_push("acct", &listed.items[0].id).unwrap();
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&detail.payload_base64)
        .unwrap();
    assert_eq!(decoded, b"PRE_SWITCH_MOMENTS_RAW_BYTES");
}

#[test]
fn call_filter_excludes_multitalk_and_malformed_spaced_sysmsg_but_keeps_ordinary_controls() {
    use crate::sync_projection::encrypted_roundtrip::{add, state};

    let (_dir, core) = test_core();
    core.test_managed_profile("acct", &state()).unwrap();
    core.configure_allow_unsafe_protocol(true);

    for (idx, body) in [
        b"<sysmsg type=\"multitalk\"><multitalk><invite>opaque</invite></multitalk></sysmsg>"
            .as_slice(),
        b"<sysmsg type=\"custom\"><multitalk_mode>1</multitalk_mode></sysmsg>".as_slice(),
        b"<!-- lead --><sysmsg foo=\"1\" type = \"ilinkvoip\"><broken".as_slice(),
        b"room@chatroom:\n<sysmsg type = 'voipmt'><unclosed".as_slice(),
    ]
    .into_iter()
    .enumerate()
    {
        let cmd = add(
            10002,
            "peer",
            "synthetic_self",
            body,
            88_000 + idx as u64,
            900,
        );
        core.apply_sync_command("acct", &cmd, &format!("call-mt-{idx}"), "live")
            .unwrap();
    }

    // Positive control: `subtype="multitalk"` and text mentioning "multitalk" must NOT be dropped.
    let ordinary = add(
        10002,
        "peer",
        "synthetic_self",
        b"<sysmsg subtype=\"multitalk\" type=\"custom_notice\"><note>multitalk info</note></sysmsg>",
        88_099,
        901,
    );
    core.apply_sync_command("acct", &ordinary, "call-mt-ordinary", "live")
        .unwrap();

    let listed = core
        .list_unsafe_pushes(
            "acct",
            &UnsafePushListQuery {
                include_retained: Some(true),
                limit: Some(50),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(listed.items.len(), 1);
    assert_eq!(listed.items[0].command_id, Some(5));
    assert_eq!(listed.items[0].message_type, Some(10002));
}

#[test]
fn call_filter_stays_linear_on_large_repeated_sysmsg_input() {
    // 512 KiB of repeated `<sysmsg ` tokens would scan tens of gigabytes under
    // quadratic header slicing; linear scanning finishes in milliseconds.
    let repeated_tags = "<sysmsg ".repeat(64 * 1024);
    let started = std::time::Instant::now();
    assert!(!is_call_signaling_xml(&repeated_tags));
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "repeated `<sysmsg ` scan took {:?}",
        started.elapsed()
    );

    // Same linear check for repeated ` type='` inside one unclosed `<sysmsg `.
    let mut repeated_attrs = String::from("<sysmsg ");
    repeated_attrs.push_str(&" type='".repeat(64 * 1024));
    let started_attrs = std::time::Instant::now();
    assert!(!is_call_signaling_xml(&repeated_attrs));
    assert!(
        started_attrs.elapsed() < std::time::Duration::from_secs(2),
        "repeated ` type='` scan took {:?}",
        started_attrs.elapsed()
    );

    // Trailing call marker after large repeated `<sysmsg ` noise is still caught.
    let mut with_tail_call = repeated_tags;
    with_tail_call.push_str("<sysmsg type=\"multitalk_invite\"><broken");
    assert!(is_call_signaling_xml(&with_tail_call));
}
