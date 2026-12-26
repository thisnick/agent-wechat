use super::*;
use crate::runtime::sync_projection::encrypted_roundtrip::{add, state};
use wechat_protocol::wire::SyncCommand;

fn fixture() -> (tempfile::TempDir, Arc<Core>) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&dir.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store, None).unwrap();
    core.test_managed_profile("one", &state()).unwrap();
    core.configure_allow_unsafe_protocol(true);
    (dir, core)
}

fn apply_real_commands(core: &Core, batch_id: &str, commands: Vec<SyncCommand>) {
    for (idx, cmd) in commands.iter().enumerate() {
        let receipt = format!("projected:{batch_id}:{idx}");
        core.apply_sync_command("one", cmd, &receipt, "live")
            .unwrap();
    }
}

fn collect_all_bytes(root: &std::path::Path) -> Vec<u8> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(bytes) = std::fs::read(&path) {
                out.extend_from_slice(&bytes);
            }
        }
    }
    out
}

fn custom_card_xml(title: &str, marker: &str) -> String {
    format!(
        "<msg><appmsg appid=\"\"><title>{title}</title><type>9999</type>\
         <custom>{marker}</custom></appmsg></msg>"
    )
}

#[tokio::test]
async fn project_outgoing_and_incoming_no_cursor_move_no_unread_no_downloads_and_no_secret_leak() {
    let (dir, core) = fixture();
    let marker = "UNSAFE_PROJ_SECRET_MARKER_948271";
    let card_xml = custom_card_xml("Custom Release Card", marker);

    let req = UnsafeMessageProjectionRequest {
        thread_id: "wxid_peer_01".into(),
        direction: crate::MessageDirection::Outgoing,
        sender_id: None,
        message_type: 49,
        server_id: "880001".into(),
        create_time: 1_700_000_100,
        content: card_xml.clone(),
        summary: "[Custom Card] Release".into(),
        source: Some("<msgsource><tag>v1</tag></msgsource>".into()),
        source_push_id: None,
    };
    assert!(!format!("{req:?}").contains(marker));

    let received_before = core.store.runtime("one", "received-cursor").unwrap();
    let projected_before = core.store.runtime("one", "projected-cursor").unwrap();

    let out = core.project_unsafe_message("one", &req).await.unwrap();
    assert!(out.created);
    assert_eq!(out.origin, UNSAFE_LOCAL_ORIGIN);
    assert_eq!(out.local_type, ((9999u64 << 32) | 49).to_string());
    assert_eq!(out.direction, crate::MessageDirection::Outgoing);

    // Sync cursors never move and no media download jobs are queued.
    assert_eq!(
        core.store.runtime("one", "received-cursor").unwrap(),
        received_before
    );
    assert_eq!(
        core.store.runtime("one", "projected-cursor").unwrap(),
        projected_before
    );
    assert!(core.store.queued_media_jobs("one").unwrap().is_empty());

    // Stored in official profile, readable via raw reader and normal message view, unread == 0.
    let saved = core.message("one", &out.message_id).unwrap();
    assert_eq!(saved["serverId"], "880001");
    assert_eq!(saved["type"], 49);
    assert_eq!(saved["appMessageType"], 9999);
    assert_eq!(saved["direction"], "outgoing");
    let raw = core
        .read_unsafe_message_raw("one", &out.message_id)
        .unwrap();
    assert_eq!(raw.content_text.as_deref(), Some(card_xml.as_str()));

    let reader = core.profile_reader_owned("one").unwrap();
    let threads = reader
        .threads(&wechat_profile::ListQuery {
            limit: Some(20),
            ..Default::default()
        })
        .unwrap();
    let thread = threads
        .items
        .iter()
        .find(|t| t.username == "wxid_peer_01")
        .unwrap();
    assert_eq!(thread.unread_count.unwrap_or(0), 0);

    // Event carries origin = "unsafe_local".
    let events = core.store.events("one", 0, 50).unwrap();
    let committed = events
        .iter()
        .find(|e| e.kind == "message.committed" && e.data["messageId"] == out.message_id)
        .unwrap();
    assert_eq!(committed.data["origin"], "unsafe_local");

    // Incoming group message automatically wraps "{sender}:\n" and stays unread=0.
    let group_req = UnsafeMessageProjectionRequest {
        thread_id: "123456@chatroom".into(),
        direction: crate::MessageDirection::Incoming,
        sender_id: Some("wxid_member_02".into()),
        message_type: 1,
        server_id: "880002".into(),
        create_time: 1_700_000_200,
        content: "Group unsafe local note".into(),
        summary: String::new(),
        source: None,
        source_push_id: Some("push_000001".into()),
    };
    let group_out = core
        .project_unsafe_message("one", &group_req)
        .await
        .unwrap();
    assert!(group_out.created);
    let group_saved = core.message("one", &group_out.message_id).unwrap();
    assert_eq!(group_saved["senderId"], "wxid_member_02");
    assert_eq!(group_saved["direction"], "incoming");
    assert_eq!(group_saved["body"], "Group unsafe local note");

    // Sidecar files under data/accounts/one/agent must NEVER contain raw content marker.
    let sidecar_bytes = collect_all_bytes(&dir.path().join("data/accounts/one/agent"));
    assert!(
        !sidecar_bytes
            .windows(marker.len())
            .any(|w| w == marker.as_bytes()),
        "sidecar must never store raw projected content bytes"
    );
}

#[tokio::test]
async fn refuses_disabled_calls_invalid_inputs_and_non_exclusive_profile() {
    let (_dir, core) = fixture();

    // Disabled switch.
    core.configure_allow_unsafe_protocol(false);
    let base = UnsafeMessageProjectionRequest {
        thread_id: "wxid_peer".into(),
        direction: crate::MessageDirection::Outgoing,
        sender_id: None,
        message_type: 1,
        server_id: "9001".into(),
        create_time: 1_700_000_001,
        content: "hi".into(),
        summary: "hi".into(),
        source: None,
        source_push_id: None,
    };
    let err = core.project_unsafe_message("one", &base).await.unwrap_err();
    assert!(codes::UNSAFE_PROTOCOL_DISABLED.is_in(&err));
    core.configure_allow_unsafe_protocol(true);

    // Refuses type 50 (calls), 51, 10002, VoIP XML, zero serverId, missing group sender.
    let bad_cases = [
        UnsafeMessageProjectionRequest {
            message_type: 50,
            ..base.clone()
        },
        UnsafeMessageProjectionRequest {
            message_type: 10002,
            ..base.clone()
        },
        UnsafeMessageProjectionRequest {
            content: "<sysmsg type=\"ilinkvoip\"><voipmt/></sysmsg>".into(),
            ..base.clone()
        },
        UnsafeMessageProjectionRequest {
            source: Some("<msgsource><voipinvitemsg/></msgsource>".into()),
            ..base.clone()
        },
        UnsafeMessageProjectionRequest {
            server_id: "0".into(),
            ..base.clone()
        },
        UnsafeMessageProjectionRequest {
            server_id: "00123".into(),
            ..base.clone()
        },
        UnsafeMessageProjectionRequest {
            thread_id: "room@chatroom".into(),
            direction: crate::MessageDirection::Incoming,
            sender_id: None,
            ..base.clone()
        },
        UnsafeMessageProjectionRequest {
            thread_id: "room@chatroom".into(),
            direction: crate::MessageDirection::Incoming,
            sender_id: Some("synthetic_self".into()),
            ..base.clone()
        },
        UnsafeMessageProjectionRequest {
            thread_id: "wxid_peer".into(),
            direction: crate::MessageDirection::Incoming,
            sender_id: Some("synthetic_self".into()),
            ..base.clone()
        },
    ];
    for case in bad_cases {
        let err = core.project_unsafe_message("one", &case).await.unwrap_err();
        assert!(
            codes::INVALID_UNSAFE_PROJECTION.is_in(&err),
            "expected INVALID_UNSAFE_PROJECTION, got {err:?}"
        );
    }

    // Remove exclusive profile write binding -> projection & undo must fail with PROFILE_WRITES_NOT_ENABLED!
    let ok = core.project_unsafe_message("one", &base).await.unwrap();
    core.store
        .clear_runtime("one", "profile-write-binding")
        .unwrap();
    let proj_err = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                server_id: "9002".into(),
                ..base.clone()
            },
        )
        .await
        .unwrap_err();
    assert!(codes::PROFILE_WRITES_NOT_ENABLED.is_in(&proj_err));
    let undo_err = core
        .undo_unsafe_projection("one", &ok.projection_id)
        .await
        .unwrap_err();
    assert!(codes::PROFILE_WRITES_NOT_ENABLED.is_in(&undo_err));
}

#[tokio::test]
async fn source_push_idempotency_conflict_and_real_row_protection() {
    let (_dir, core) = fixture();

    // Real sync writes serverId 7001 first.
    apply_real_commands(
        &core,
        "real-seed",
        vec![add(
            1,
            "peer",
            "synthetic_self",
            b"Authoritative real",
            7001,
            1_700_000_000,
        )],
    );

    // Unsafe projection cannot overwrite or claim an existing real WeChat row.
    let conflict = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: "peer".into(),
                direction: crate::MessageDirection::Incoming,
                sender_id: Some("peer".into()),
                message_type: 1,
                server_id: "7001".into(),
                create_time: 1_700_000_000,
                content: "Fake replacement".into(),
                summary: "Fake".into(),
                source: None,
                source_push_id: None,
            },
        )
        .await
        .unwrap_err();
    assert!(codes::UNSAFE_PROJECTION_CONFLICT.is_in(&conflict));

    // Idempotent repeat with same sourcePushId returns created=false with same IDs.
    let req = UnsafeMessageProjectionRequest {
        thread_id: "peer".into(),
        direction: crate::MessageDirection::Incoming,
        sender_id: Some("peer".into()),
        message_type: 1,
        server_id: "7002".into(),
        create_time: 1_700_000_123,
        content: "From unrecognized push".into(),
        summary: "From unrecognized push".into(),
        source: None,
        source_push_id: Some("push_000042".into()),
    };
    let first = core.project_unsafe_message("one", &req).await.unwrap();
    let second = core.project_unsafe_message("one", &req).await.unwrap();
    assert!(first.created);
    assert!(!second.created);
    assert_eq!(first.projection_id, second.projection_id);
    assert_eq!(first.message_id, second.message_id);

    // Different payload with same sourcePushId fails with 409 conflict.
    let mut changed = req.clone();
    changed.content = "Different body".into();
    let err = core
        .project_unsafe_message("one", &changed)
        .await
        .unwrap_err();
    assert!(codes::UNSAFE_PROJECTION_CONFLICT.is_in(&err));

    // A pre-existing recall marker for (threadId, serverId) blocks new unsafe projection.
    let recall_xml = "<sysmsg type=\"revokemsg\"><revokemsg><session>peer</session>\
                      <newmsgid>7009</newmsgid><replacemsg><![CDATA[\"Peer\" recalled a message]]></replacemsg></revokemsg></sysmsg>";
    apply_real_commands(
        &core,
        "pre-recall",
        vec![add(
            10002,
            "peer",
            "synthetic_self",
            recall_xml.as_bytes(),
            7099,
            1_700_000_200,
        )],
    );
    let recalled_err = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                server_id: "7009".into(),
                source_push_id: None,
                ..req.clone()
            },
        )
        .await
        .unwrap_err();
    assert!(codes::UNSAFE_PROJECTION_CONFLICT.is_in(&recalled_err));
}

#[tokio::test]
async fn real_sync_wins_over_different_body_different_type_and_different_time() {
    let (_dir, core) = fixture();

    // Case 1: Different body (same type=1, same time=1_700_000_000).
    let p_body = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: "peer".into(),
                direction: crate::MessageDirection::Incoming,
                sender_id: Some("peer".into()),
                message_type: 1,
                server_id: "8101".into(),
                create_time: 1_700_000_000,
                content: "Projected wrong body".into(),
                summary: "Projected wrong body".into(),
                source: None,
                source_push_id: Some("upush_body".into()),
            },
        )
        .await
        .unwrap();

    // Case 2: Different type (projected type=1, real sync arrives as type=49 link).
    let p_type = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: "peer".into(),
                direction: crate::MessageDirection::Incoming,
                sender_id: Some("peer".into()),
                message_type: 1,
                server_id: "8102".into(),
                create_time: 1_700_000_010,
                content: "Projected as plain text".into(),
                summary: "Projected as plain text".into(),
                source: None,
                source_push_id: None,
            },
        )
        .await
        .unwrap();

    // Case 3: Different create_time (projected 1_700_000_500 vs real 1_700_000_020).
    let p_time = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: "peer".into(),
                direction: crate::MessageDirection::Incoming,
                sender_id: Some("peer".into()),
                message_type: 1,
                server_id: "8103".into(),
                create_time: 1_700_000_500,
                content: "Same body wrong timestamp".into(),
                summary: "Same body wrong timestamp".into(),
                source: None,
                source_push_id: None,
            },
        )
        .await
        .unwrap();

    let real_card = "<msg><appmsg appid=\"\"><title>Real Card</title><type>5</type><url>https://example.invalid</url></appmsg></msg>";
    apply_real_commands(
        &core,
        "real-wins-batch",
        vec![
            add(
                1,
                "peer",
                "synthetic_self",
                b"Authoritative body",
                8101,
                1_700_000_000,
            ),
            add(
                49,
                "peer",
                "synthetic_self",
                real_card.as_bytes(),
                8102,
                1_700_000_010,
            ),
            add(
                1,
                "peer",
                "synthetic_self",
                b"Same body wrong timestamp",
                8103,
                1_700_000_020,
            ),
        ],
    );

    // All three real rows exist with authoritative values and no duplicate rows.
    let listed = core.messages("one", "peer", Some(20), None).unwrap();
    let items = listed["items"].as_array().unwrap();
    assert_eq!(items.len(), 3);
    let m1 = items.iter().find(|m| m["serverId"] == "8101").unwrap();
    assert_eq!(m1["body"], "Authoritative body");
    let m2 = items.iter().find(|m| m["serverId"] == "8102").unwrap();
    assert_eq!(m2["type"], 49);
    assert_eq!(m2["appMessageType"], 5);
    let m3 = items.iter().find(|m| m["serverId"] == "8103").unwrap();
    assert_eq!(m3["createdAt"], "2023-11-14T22:13:40+00:00");

    // message.updated was emitted for superseded items.
    let events = core.store.events("one", 0, 100).unwrap();
    assert!(
        events
            .iter()
            .filter(|e| e.kind == "message.updated")
            .count()
            >= 3
    );

    // Undo after real sync superseded returns UNSAFE_PROJECTION_SUPERSEDED and keeps real rows.
    for id in [
        &p_body.projection_id,
        &p_type.projection_id,
        &p_time.projection_id,
    ] {
        let err = core.undo_unsafe_projection("one", id).await.unwrap_err();
        assert!(codes::UNSAFE_PROJECTION_SUPERSEDED.is_in(&err));
    }
    assert_eq!(
        core.messages("one", "peer", Some(20), None).unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        3
    );

    // Replaying the same sourcePushId after supersede stays idempotent and returns real messageId.
    let replay = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: "peer".into(),
                direction: crate::MessageDirection::Incoming,
                sender_id: Some("peer".into()),
                message_type: 1,
                server_id: "8101".into(),
                create_time: 1_700_000_000,
                content: "Projected wrong body".into(),
                summary: "Projected wrong body".into(),
                source: None,
                source_push_id: Some("upush_body".into()),
            },
        )
        .await
        .unwrap();
    assert!(!replay.created);
    assert_eq!(replay.message_id, m1["id"].as_str().unwrap());
}

#[tokio::test]
async fn undo_restores_session_cannot_delete_real_or_modified_rows_and_survives_crash() {
    let (_dir, core) = fixture();

    // Seed one authoritative real message so SessionTable has a prior message to restore to.
    apply_real_commands(
        &core,
        "seed-prior",
        vec![add(
            1,
            "peer",
            "synthetic_self",
            b"Prior real message",
            6001,
            1_700_000_000,
        )],
    );

    // Project a newer unsafe message on top.
    let proj = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: "peer".into(),
                direction: crate::MessageDirection::Outgoing,
                sender_id: None,
                message_type: 1,
                server_id: "6002".into(),
                create_time: 1_700_000_500,
                content: "Temporary projected message".into(),
                summary: "Temporary projected message".into(),
                source: None,
                source_push_id: None,
            },
        )
        .await
        .unwrap();

    // Unknown projection ID cannot delete anything.
    let err = core
        .undo_unsafe_projection("one", "uproj_000000000000000000000000")
        .await
        .unwrap_err();
    assert!(codes::UNSAFE_PROJECTION_NOT_FOUND.is_in(&err));

    // Simulate crash during undo: row was already removed from message_0.db, leaving
    // SessionTable with empty summary and provenance still intact in the sidecar.
    let (options, location, keys) = core
        .message_write_profile("one", "sim-undo-crash", Some("peer"))
        .unwrap();
    let source = crate::profile::source_message_id(&proj.message_id).unwrap();
    assert!(
        wechat_profile::delete_projected_message(&location, &keys, &source, 1, &options).unwrap()
    );
    // Retry undo after the simulated crash: completes SessionTable summary restore and cleanup.
    let undone = core
        .undo_unsafe_projection("one", &proj.projection_id)
        .await
        .unwrap();
    assert!(!undone.deleted);
    assert_eq!(undone.origin, "unsafe_local");
    let reader = core.profile_reader_owned("one").unwrap();
    let thread = reader
        .threads(&wechat_profile::ListQuery {
            limit: Some(20),
            ..Default::default()
        })
        .unwrap()
        .items
        .into_iter()
        .find(|t| t.username == "peer")
        .unwrap();
    assert_eq!(
        thread.raw_fields.get("summary"),
        Some(&SqlValue::Text("Prior real message".into()))
    );
    // Prior real message is untouched; second undo returns NOT_FOUND.
    assert_eq!(
        core.messages("one", "peer", Some(20), None).unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let err2 = core
        .undo_unsafe_projection("one", &proj.projection_id)
        .await
        .unwrap_err();
    assert!(codes::UNSAFE_PROJECTION_NOT_FOUND.is_in(&err2));
}

#[tokio::test]
async fn real_sync_wins_survives_crash_between_delete_and_insert() {
    let (_dir, core) = fixture();
    let p_a = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: "peer".into(),
                direction: crate::MessageDirection::Incoming,
                sender_id: Some("peer".into()),
                message_type: 1,
                server_id: "9501".into(),
                create_time: 1_700_000_900,
                content: "Projected A".into(),
                summary: "Projected A".into(),
                source: None,
                source_push_id: None,
            },
        )
        .await
        .unwrap();
    let (options, location, keys) = core
        .message_write_profile("one", "crash-a", Some("peer"))
        .unwrap();
    let deleted = core
        .prepare_supersede_unsafe_projection(
            "one",
            "projected:batch-a:0",
            (&location, &keys, &options),
            "peer",
            "9501",
            Some("synthetic_self"),
        )
        .unwrap();
    assert!(deleted.is_some());
    // Now real sync retries from scratch.
    apply_real_commands(
        &core,
        "batch-a",
        vec![add(
            1,
            "peer",
            "synthetic_self",
            b"Real A wins",
            9501,
            1_700_000_100,
        )],
    );
    let items_a = core.messages("one", "peer", Some(20), None).unwrap();
    let real_a = items_a["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["serverId"] == "9501")
        .unwrap();
    assert_eq!(real_a["body"], "Real A wins");
    assert!(codes::UNSAFE_PROJECTION_SUPERSEDED.is_in(
        &core
            .undo_unsafe_projection("one", &p_a.projection_id)
            .await
            .unwrap_err()
    ));
}

#[tokio::test]
async fn real_sync_wins_survives_crash_between_insert_and_cleanup() {
    let (_dir, core) = fixture();
    let (options, location, keys) = core
        .message_write_profile("one", "crash-b", Some("peer"))
        .unwrap();
    // Crash AFTER real row was inserted ({receipt}:message-started set),
    // BEFORE finish_supersede cleared unsafe-proj: and BEFORE receipt was written.
    let p_b = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: "peer".into(),
                direction: crate::MessageDirection::Incoming,
                sender_id: Some("peer".into()),
                message_type: 1,
                server_id: "9502".into(),
                create_time: 1_700_000_200,
                content: "Real B identical".into(),
                summary: "Real B identical".into(),
                source: None,
                source_push_id: None,
            },
        )
        .await
        .unwrap();
    let receipt_b = "projected:batch-b:0";
    core.prepare_supersede_unsafe_projection(
        "one",
        receipt_b,
        (&location, &keys, &options),
        "peer",
        "9502",
        Some("synthetic_self"),
    )
    .unwrap();
    core.store
        .put_runtime("one", &format!("{receipt_b}:message-started"), b"1")
        .unwrap();
    let real_sort = wechat_profile::choose_message_sort_sequence(
        &location,
        &keys,
        "peer",
        "9502",
        1_700_000_200,
        &options,
    )
    .unwrap();
    let mut fields = RawFields::new();
    for (k, v) in [
        ("local_type", 1i64),
        ("sort_seq", real_sort),
        ("create_time", 1_700_000_200),
        ("status", 3),
        ("upload_status", 0),
        ("download_status", 0),
        ("server_seq", 21),
        ("origin_source", 2),
        ("WCDB_CT_message_content", 0),
        ("WCDB_CT_source", 4),
    ] {
        fields.insert(k.into(), SqlValue::Integer(v.to_string()));
    }
    fields.insert(
        "message_content".into(),
        SqlValue::Text("Real B identical".into()),
    );
    fields.insert(
        "source".into(),
        wechat_profile::compressed_profile_field(b"").unwrap(),
    );
    fields.insert("compress_content".into(), SqlValue::Text(String::new()));
    let real_row = wechat_profile::apply_message_projection(
        &location,
        &keys,
        &MessageProjection {
            peer: "peer".into(),
            sender: "peer".into(),
            from: "peer".into(),
            to: "synthetic_self".into(),
            server_message_id: "9502".into(),
            fields,
            packed_other_fields: Vec::new(),
        },
        &options,
    )
    .unwrap();
    let real_b_id = crate::message_id(&real_row.source_id).unwrap();

    // Retry batch-b: must preserve the exact real row (not delete it!) and finish cleanup.
    apply_real_commands(
        &core,
        "batch-b",
        vec![add(
            1,
            "peer",
            "synthetic_self",
            b"Real B identical",
            9502,
            1_700_000_200,
        )],
    );
    let after_b = core.message("one", &real_b_id).unwrap();
    assert_eq!(after_b["body"], "Real B identical");
    assert!(codes::UNSAFE_PROJECTION_SUPERSEDED.is_in(
        &core
            .undo_unsafe_projection("one", &p_b.projection_id)
            .await
            .unwrap_err()
    ));
}

#[tokio::test]
async fn undo_happy_path_and_modified_row_refusal() {
    let (_dir, core) = fixture();

    // 1. Normal undo (deleted == true) removes only the projected row and restores session.
    apply_real_commands(
        &core,
        "base-real",
        vec![add(
            1,
            "peer",
            "synthetic_self",
            b"Base real msg",
            5100,
            1_700_000_000,
        )],
    );
    let p1 = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: "peer".into(),
                direction: crate::MessageDirection::Outgoing,
                sender_id: None,
                message_type: 1,
                server_id: "5101".into(),
                create_time: 1_700_000_100,
                content: "Will be undone normally".into(),
                summary: "Will be undone normally".into(),
                source: None,
                source_push_id: None,
            },
        )
        .await
        .unwrap();
    let undone = core
        .undo_unsafe_projection("one", &p1.projection_id)
        .await
        .unwrap();
    assert!(undone.deleted);
    assert_eq!(undone.origin, "unsafe_local");
    assert_eq!(
        core.messages("one", "peer", Some(20), None).unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // 2. Modified/recalled row in message_0.db refuses undo with UNSAFE_PROJECTION_SUPERSEDED.
    let p2 = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: "peer".into(),
                direction: crate::MessageDirection::Incoming,
                sender_id: Some("peer".into()),
                message_type: 1,
                server_id: "5102".into(),
                create_time: 1_700_000_200,
                content: "Original before recall".into(),
                summary: "Original before recall".into(),
                source: None,
                source_push_id: None,
            },
        )
        .await
        .unwrap();
    let recall_xml = "<sysmsg type=\"revokemsg\"><revokemsg><session>peer</session>\
                      <newmsgid>5102</newmsgid><replacemsg><![CDATA[\"Peer\" recalled a message]]></replacemsg></revokemsg></sysmsg>";
    apply_real_commands(
        &core,
        "recall-p2",
        vec![add(
            10002,
            "peer",
            "synthetic_self",
            recall_xml.as_bytes(),
            5199,
            1_700_000_250,
        )],
    );
    let mod_err = core
        .undo_unsafe_projection("one", &p2.projection_id)
        .await
        .unwrap_err();
    assert!(codes::UNSAFE_PROJECTION_SUPERSEDED.is_in(&mod_err));
}

#[tokio::test]
async fn real_call_record_and_pat_supersede_unsafe_projection() {
    let (_dir, core) = fixture();

    // 1. Real incoming call record (type 50) supersedes an active unsafe projection with same serverId.
    let p3 = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: "peer".into(),
                direction: crate::MessageDirection::Incoming,
                sender_id: Some("peer".into()),
                message_type: 1,
                server_id: "5103".into(),
                create_time: 1_700_000_300,
                content: "Provisional before call record".into(),
                summary: "Provisional before call record".into(),
                source: None,
                source_push_id: None,
            },
        )
        .await
        .unwrap();
    let call_xml = b"<voipmsg type=\"VoIPBubbleMsg\"><VoIPBubbleMsg><msg>Call duration 00:05</msg>\
                     <room_type>1</room_type><roomid>12345</roomid><inviteid>67890</inviteid></VoIPBubbleMsg></voipmsg>";
    apply_real_commands(
        &core,
        "real-call-5103",
        vec![add(
            50,
            "peer",
            "synthetic_self",
            call_xml,
            5103,
            1_700_000_310,
        )],
    );
    let msgs = core.messages("one", "peer", Some(20), None).unwrap();
    let call_row = msgs["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["serverId"] == "5103")
        .unwrap();
    assert_eq!(call_row["type"], 50);
    assert!(codes::UNSAFE_PROJECTION_SUPERSEDED.is_in(
        &core
            .undo_unsafe_projection("one", &p3.projection_id)
            .await
            .unwrap_err()
    ));

    // 4. Real incoming pat (10002 -> 49/62) supersedes an active unsafe projection with same serverId.
    let p4 = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: "peer".into(),
                direction: crate::MessageDirection::Incoming,
                sender_id: Some("peer".into()),
                message_type: 1,
                server_id: "5104".into(),
                create_time: 1_700_000_400,
                content: "Provisional before pat".into(),
                summary: "Provisional before pat".into(),
                source: None,
                source_push_id: None,
            },
        )
        .await
        .unwrap();
    let pat_xml = b"<sysmsg type=\"pat\"><pat><fromusername>peer</fromusername>\
                    <chatusername>peer</chatusername><pattedusername>synthetic_self</pattedusername>\
                    <template><![CDATA[\"${peer}\" tickled me]]></template>\
                    <createtime>1700000410</createtime><svr_msg_id>5104</svr_msg_id></pat></sysmsg>";
    apply_real_commands(
        &core,
        "real-pat-5104",
        vec![add(
            10002,
            "peer",
            "synthetic_self",
            pat_xml,
            5104,
            1_700_000_410,
        )],
    );
    let msgs2 = core.messages("one", "peer", Some(20), None).unwrap();
    let pat_row = msgs2["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["serverId"] == "5104")
        .unwrap();
    assert_eq!(pat_row["type"], 49);
    assert_eq!(pat_row["appMessageType"], 62);
    assert!(codes::UNSAFE_PROJECTION_SUPERSEDED.is_in(
        &core
            .undo_unsafe_projection("one", &p4.projection_id)
            .await
            .unwrap_err()
    ));
}

#[tokio::test]
async fn undo_records_tombstone_blocks_push_replay_resurrection_and_emits_message_updated() {
    let (_dir, core) = fixture();
    let req = UnsafeMessageProjectionRequest {
        thread_id: "peer".into(),
        direction: crate::MessageDirection::Incoming,
        sender_id: Some("peer".into()),
        message_type: 1,
        server_id: "5201".into(),
        create_time: 1_700_000_500,
        content: "Projected from push".into(),
        summary: "Projected from push".into(),
        source: None,
        source_push_id: Some("push_00000000000000000042".into()),
    };
    let proj = core.project_unsafe_message("one", &req).await.unwrap();
    assert!(proj.created);

    let undone = core
        .undo_unsafe_projection("one", &proj.projection_id)
        .await
        .unwrap();
    assert!(undone.deleted);
    assert_eq!(undone.message_id, proj.message_id);

    // Undo must emit BOTH thread.updated and message.updated (origin: unsafe_local)
    // so open UI chats drop the removed message immediately.
    let events = core.store.events("one", 0, 50).unwrap();
    assert!(events
        .iter()
        .any(|e| e.kind == "thread.updated" && e.data["origin"] == "unsafe_local"));
    assert!(events.iter().any(|e| e.kind == "message.updated"
        && e.data["origin"] == "unsafe_local"
        && e.data["messageId"] == proj.message_id));

    // Second undo returns NOT_FOUND.
    let err_undo2 = core
        .undo_unsafe_projection("one", &proj.projection_id)
        .await
        .unwrap_err();
    assert!(codes::UNSAFE_PROJECTION_NOT_FOUND.is_in(&err_undo2));

    // Replaying the same sourcePushId after undo must return 409 SUPERSEDED and never resurrect the row.
    let err_replay = core.project_unsafe_message("one", &req).await.unwrap_err();
    assert!(
        codes::UNSAFE_PROJECTION_SUPERSEDED.is_in(&err_replay),
        "expected UNSAFE_PROJECTION_SUPERSEDED, got {err_replay:?}"
    );
    let msgs = core.messages("one", "peer", Some(20), None).unwrap();
    assert!(msgs["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|m| m["serverId"] != "5201"));
}

#[tokio::test]
async fn group_pin_notice_transfer_notice_and_uploaded_file_supersede_unsafe_projections() {
    let (_dir, core) = fixture();

    // 1. Group pin notice (10002 mmchatroomtopmsg) supersedes an unsafe projection with the same serverId.
    let p_pin = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: "room@chatroom".into(),
                direction: crate::MessageDirection::Incoming,
                sender_id: Some("ada".into()),
                message_type: 1,
                server_id: "5301".into(),
                create_time: 1_700_000_600,
                content: "Fake pin placeholder".into(),
                summary: "Fake pin placeholder".into(),
                source: None,
                source_push_id: None,
            },
        )
        .await
        .unwrap();
    let pin_xml = b"<sysmsg type=\"mmchatroomtopmsg\"><mmchatroomtopmsg><op>1</op>\
                    <nickname><![CDATA[Ada]]></nickname><username>ada</username>\
                    </mmchatroomtopmsg></sysmsg>";
    apply_real_commands(
        &core,
        "real-pin-5301",
        vec![add(
            10002,
            "room@chatroom",
            "synthetic_self",
            pin_xml,
            5301,
            1_700_000_605,
        )],
    );
    let room_msgs = core
        .messages("one", "room@chatroom", Some(20), None)
        .unwrap();
    let pin_row = room_msgs["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["serverId"] == "5301")
        .expect("real group pin notice must be saved");
    assert_eq!(pin_row["type"], 10000);
    assert!(codes::UNSAFE_PROJECTION_SUPERSEDED.is_in(
        &core
            .undo_unsafe_projection("one", &p_pin.projection_id)
            .await
            .unwrap_err()
    ));

    // 2. Transfer notice (10002 paymsg PayMsgType=45) supersedes an unsafe projection with the same serverId.
    let p_pay = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: "peer".into(),
                direction: crate::MessageDirection::Incoming,
                sender_id: Some("peer".into()),
                message_type: 1,
                server_id: "5302".into(),
                create_time: 1_700_000_610,
                content: "Fake payment placeholder".into(),
                summary: "Fake payment placeholder".into(),
                source: None,
                source_push_id: None,
            },
        )
        .await
        .unwrap();
    let pay_xml = b"<sysmsg type=\"paymsg\"><paymsg><PayMsgType>45</PayMsgType>\
                    <transferid>tx_5302</transferid><transfer_msg_type>1</transfer_msg_type>\
                    <fromusername>peer</fromusername><tousername>synthetic_self</tousername>\
                    <content><![CDATA[Transfer received]]></content></paymsg></sysmsg>";
    apply_real_commands(
        &core,
        "real-pay-5302",
        vec![add(
            10002,
            "peer",
            "synthetic_self",
            pay_xml,
            5302,
            1_700_000_615,
        )],
    );
    let peer_msgs = core.messages("one", "peer", Some(20), None).unwrap();
    let pay_row = peer_msgs["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["serverId"] == "5302")
        .expect("real transfer notice must be saved");
    assert_eq!(pay_row["type"], 10000);
    assert!(codes::UNSAFE_PROJECTION_SUPERSEDED.is_in(
        &core
            .undo_unsafe_projection("one", &p_pay.projection_id)
            .await
            .unwrap_err()
    ));
}

#[tokio::test]
async fn uploaded_file_supersedes_non_notice_unsafe_projection_at_notice_id() {
    let (_dir, core) = fixture();

    // Uploaded file (49/6 naming overwrite_newmsgid=5303) supersedes a non-notice
    // unsafe projection holding serverId 5303 and saves the real file (serverId 5304).
    let p_notice = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: "peer".into(),
                direction: crate::MessageDirection::Incoming,
                sender_id: Some("peer".into()),
                message_type: 1,
                server_id: "5303".into(),
                create_time: 1_700_000_620,
                content: "Non-notice placeholder at notice serverId".into(),
                summary: "Non-notice placeholder at notice serverId".into(),
                source: None,
                source_push_id: None,
            },
        )
        .await
        .unwrap();
    let file_xml = b"<msg><appmsg><title>spec.pdf</title><type>6</type>\
                     <appattach><totallen>2048</totallen><attachid>att_5304</attachid>\
                     <fileext>pdf</fileext><overwrite_newmsgid>5303</overwrite_newmsgid>\
                     </appattach></appmsg></msg>";
    apply_real_commands(
        &core,
        "real-file-5304",
        vec![add(
            49,
            "peer",
            "synthetic_self",
            file_xml,
            5304,
            1_700_000_625,
        )],
    );
    let peer_msgs2 = core.messages("one", "peer", Some(20), None).unwrap();
    let items2 = peer_msgs2["items"].as_array().unwrap();
    assert!(
        items2.iter().all(|m| m["serverId"] != "5303"),
        "projected placeholder at notice serverId must be removed"
    );
    let file_row = items2
        .iter()
        .find(|m| m["serverId"] == "5304")
        .expect("real uploaded file must be saved rather than dropped as TARGET_NOT_NOTICE");
    assert_eq!(file_row["type"], 49);
    assert_eq!(file_row["appMessageType"], 6);
    assert!(codes::UNSAFE_PROJECTION_SUPERSEDED.is_in(
        &core
            .undo_unsafe_projection("one", &p_notice.projection_id)
            .await
            .unwrap_err()
    ));
    let events = core.store.events("one", 0, 100).unwrap();
    assert!(
        events.iter().any(|ev| {
            ev.kind == "message.updated"
                && ev.data["messageId"] == p_notice.message_id
                && ev.data["origin"] == UNSAFE_LOCAL_ORIGIN
        }),
        "removing a projected row at notice_id must emit message.updated naming the removed row"
    );
}

#[tokio::test]
async fn uploaded_file_from_other_group_sender_preserves_projected_notice_id() {
    let (_dir, core) = fixture();

    // Member A has a projected row at serverId 5305 in a group.
    let p_member_a = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: "room@chatroom".into(),
                direction: crate::MessageDirection::Incoming,
                sender_id: Some("member_a".into()),
                message_type: 1,
                server_id: "5305".into(),
                create_time: 1_700_000_630,
                content: "Member A projected message".into(),
                summary: "Member A projected message".into(),
                source: None,
                source_push_id: Some("push_group_5305".into()),
            },
        )
        .await
        .unwrap();

    // Member B sends a real uploaded file (5306) whose overwrite_newmsgid names 5305.
    let file_xml = b"member_b:\n<msg><appmsg><title>b-file.pdf</title><type>6</type>\
                     <appattach><totallen>1024</totallen><attachid>att_5306</attachid>\
                     <fileext>pdf</fileext><overwrite_newmsgid>5305</overwrite_newmsgid>\
                     </appattach></appmsg></msg>";
    apply_real_commands(
        &core,
        "real-group-file-5306",
        vec![add(
            49,
            "room@chatroom",
            "synthetic_self",
            file_xml,
            5306,
            1_700_000_635,
        )],
    );

    let group_msgs = core
        .messages("one", "room@chatroom", Some(20), None)
        .unwrap();
    let items = group_msgs["items"].as_array().unwrap();
    assert!(
        items.iter().any(|m| m["serverId"] == "5305"),
        "member A's projection must remain untouched when another sender names its serverId"
    );
    let file_row = items
        .iter()
        .find(|m| m["serverId"] == "5306")
        .expect("member B's real file must still be saved");
    assert_eq!(file_row["type"], 49);
    assert_eq!(file_row["appMessageType"], 6);

    // Member A's projection is still active and undoable while no real message
    // for serverId 5305 has arrived.
    let undone = core
        .undo_unsafe_projection("one", &p_member_a.projection_id)
        .await
        .unwrap();
    assert!(undone.deleted);

    // If Member B's real upload notice (5305) later arrives in a subsequent
    // batch, `remember_handled_notice` causes `reconcile_notice` to drop it
    // instead of saving a stale upload notice beside the finished file 5306.
    let late_notice_xml = b"member_b:\n<msg><appmsg><title>b-file.pdf</title><type>74</type>\
                            <appattach><totallen>1024</totallen><fileext>pdf</fileext></appattach>\
                            </appmsg></msg>";
    apply_real_commands(
        &core,
        "real-group-late-notice-5305",
        vec![add(
            49,
            "room@chatroom",
            "synthetic_self",
            late_notice_xml,
            5305,
            1_700_000_632,
        )],
    );
    let after_late = core
        .messages("one", "room@chatroom", Some(20), None)
        .unwrap();
    let after_items = after_late["items"].as_array().unwrap();
    assert!(
        after_items.iter().all(|m| m["serverId"] != "5305"),
        "late upload notice 5305 from member B must be dropped as already handled"
    );
    assert!(after_items.iter().any(|m| m["serverId"] == "5306"));
}

#[tokio::test]
async fn uploaded_file_reconciliation_supersedes_projection_at_file_server_id() {
    let (_dir, core) = fixture();

    // 1. Real upload notice (49/74) arrives at serverId 5310 from peer.
    let notice_xml = b"<msg><appmsg><title>report.pdf</title><type>74</type>\
                       <appattach><totallen>4096</totallen><fileext>pdf</fileext></appattach>\
                       </appmsg></msg>";
    apply_real_commands(
        &core,
        "real-upload-notice-5310",
        vec![add(
            49,
            "peer",
            "synthetic_self",
            notice_xml,
            5310,
            1_700_000_640,
        )],
    );

    // 2. An unsafe local projection occupies the file's own serverId 5311.
    let p_file = core
        .project_unsafe_message(
            "one",
            &UnsafeMessageProjectionRequest {
                thread_id: "peer".into(),
                direction: crate::MessageDirection::Incoming,
                sender_id: Some("peer".into()),
                message_type: 1,
                server_id: "5311".into(),
                create_time: 1_700_000_642,
                content: "Placeholder at file serverId".into(),
                summary: "Placeholder at file serverId".into(),
                source: None,
                source_push_id: None,
            },
        )
        .await
        .unwrap();

    // 3. Real uploaded file (49/6) arrives at serverId 5311 naming notice 5310,
    // exercising `complete_upload` with `superseded = Some(...)`.
    let file_xml = b"<msg><appmsg><title>report.pdf</title><type>6</type>\
                     <appattach><totallen>4096</totallen><attachid>att_5311</attachid>\
                     <fileext>pdf</fileext><overwrite_newmsgid>5310</overwrite_newmsgid>\
                     </appattach></appmsg></msg>";
    apply_real_commands(
        &core,
        "real-upload-file-5311",
        vec![add(
            49,
            "peer",
            "synthetic_self",
            file_xml,
            5311,
            1_700_000_645,
        )],
    );

    let peer_msgs = core.messages("one", "peer", Some(20), None).unwrap();
    let items = peer_msgs["items"].as_array().unwrap();
    assert!(
        items.iter().all(|m| m["serverId"] != "5310"),
        "real upload notice 5310 must be replaced by uploaded file 5311"
    );
    let file_row = items
        .iter()
        .find(|m| m["serverId"] == "5311")
        .expect("real uploaded file 5311 must replace the unsafe projection");
    assert_eq!(file_row["type"], 49);
    assert_eq!(file_row["appMessageType"], 6);
    assert!(codes::UNSAFE_PROJECTION_SUPERSEDED.is_in(
        &core
            .undo_unsafe_projection("one", &p_file.projection_id)
            .await
            .unwrap_err()
    ));
}
