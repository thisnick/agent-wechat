use super::source::{pick_forward_cached_asset, pick_forward_download_candidates};
use super::*;

#[test]
fn request_validation_enforces_mode_title_bounds_and_uniqueness() {
    let valid_separate = MessageForwardRequest {
        destination: "wxid_dest".into(),
        message_ids: vec!["msg_1".into()],
        source_thread_id: Some("wxid_src".into()),
        mode: MessageForwardMode::Separate,
        title: None,
        note: Some("FYI".into()),
    };
    assert!(valid_separate.validate().is_ok());

    // Title is rejected on separate mode.
    let bad_title = MessageForwardRequest {
        title: Some("Custom".into()),
        ..valid_separate.clone()
    };
    assert!(bad_title.validate().is_err());

    // Duplicate message IDs are rejected.
    let dup_ids = MessageForwardRequest {
        message_ids: vec!["msg_1".into(), "msg_1".into()],
        ..valid_separate.clone()
    };
    assert!(dup_ids.validate().is_err());

    // Empty message IDs are rejected.
    let empty = MessageForwardRequest {
        message_ids: vec![],
        ..valid_separate.clone()
    };
    assert!(empty.validate().is_err());

    // Combine mode accepts title override.
    let valid_combine = MessageForwardRequest {
        destination: "wxid_dest".into(),
        message_ids: vec!["msg_1".into(), "msg_2".into()],
        source_thread_id: None,
        mode: MessageForwardMode::Combine,
        title: Some("Project Notes".into()),
        note: Some("See above".into()),
    };
    assert!(valid_combine.validate().is_ok());
}

#[test]
fn echo_matchers_reconcile_location_and_combined_record_normalization() {
    let loc_a = "<msg><location x=\"37.7749\" y=\"-122.4194\" scale=\"15\" label=\"Civic Center\" poiname=\"Hall\"/></msg>";
    let loc_b = "<msg><location poiname=\"Hall\" label=\"Civic Center\" scale=\"15\" y=\"-122.4194\" x=\"37.7749\"/></msg>";
    let loc_c = "<msg><location x=\"37.7750\" y=\"-122.4194\" scale=\"15\" label=\"Civic Center\" poiname=\"Hall\"/></msg>";
    assert!(location_echo_matches("wxid_peer", None, loc_a, None, loc_b));
    assert!(!location_echo_matches(
        "wxid_peer",
        None,
        loc_a,
        None,
        loc_c
    ));

    let record_cdata = "<msg><appmsg appid=\"\" sdkver=\"0\"><title>Chat History</title><des>Alice: Hi</des><type>19</type><recorditem><![CDATA[<recordinfo><title>Chat History</title><datalist count=\"1\"><dataitem datatype=\"1\"><sourcename>Alice</sourcename><datadesc>Hi</datadesc></dataitem></datalist></recordinfo>]]></recorditem></appmsg><fromusername>wxid_me</fromusername></msg>";
    let record_escaped = "<msg><appmsg appid=\"\" sdkver=\"0\"><title>Chat History</title><des>Alice: Hi</des><type>19</type><recorditem>&lt;recordinfo&gt;&lt;title&gt;Chat History&lt;/title&gt;&lt;datalist count=&quot;1&quot;&gt;&lt;dataitem datatype=&quot;1&quot;&gt;&lt;sourcename&gt;Alice&lt;/sourcename&gt;&lt;datadesc&gt;Hi&lt;/datadesc&gt;&lt;/dataitem&gt;&lt;/datalist&gt;&lt;/recordinfo&gt;</recorditem></appmsg></msg>";
    assert!(app_msg_echo_matches(
        "wxid_peer",
        None,
        record_cdata,
        None,
        record_escaped
    ));
}

#[test]
fn game_sticker_filter_allows_regular_gameext_zero_and_rejects_games() {
    let regular_zero = r#"<?xml version="1.0"?><msg><emoji md5="0123456789abcdef0123456789abcdef" type="2" len="4096" width="240" height="240"/><gameext type="0" content="0"/></msg>"#;
    let regular_no_gameext =
        r#"<msg><emoji md5="0123456789abcdef0123456789abcdef" type="1" len="2048"/></msg>"#;
    let game_rps = r#"<msg><emoji md5="0123456789abcdef0123456789abcdef" type="2" len="4096"/><gameext type="1" content="2"/></msg>"#;
    let game_dice = r#"<msg><emoji md5="0123456789abcdef0123456789abcdef" type="2" len="4096"/><gameext type="2" content="5"/></msg>"#;
    let game_md5_only =
        r#"<msg><emoji md5="9bd1281af3a31710a45b84d736363691" type="2" len="4096"/></msg>"#;

    assert!(!is_game_sticker(regular_zero));
    assert!(!is_game_sticker(regular_no_gameext));
    assert!(is_game_sticker(game_rps));
    assert!(is_game_sticker(game_dice));
    assert!(is_game_sticker(game_md5_only));
}

#[tokio::test]
async fn wait_media_job_waits_for_accepted_projection_and_repair_recovers_external_jobs() {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(crate::Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store.clone(), None).unwrap();

    // Simulate `media.rs:4729`: job enters `accepted` BEFORE `messageIds` and
    // `profileProjection: "complete"` are written by `project_media_send_receipts`.
    let job_id = "media-race-job";
    let (mut row, _) = store
        .create_media_job(
            "one",
            job_id,
            "send:k-race",
            &"a".repeat(64),
            "send",
            &serde_json::json!({
                "threadId": "wxid_dest",
                "serverMessageId": "88001",
                "result": {
                    "nativeReceipt": { "status": "server_accepted" }
                }
            }),
            b"sealed-placeholder",
        )
        .unwrap();
    row.state = "accepted".into();
    row.phase = "completed".into();
    store.save_media_job("one", &row).unwrap();

    let store_bg = store.clone();
    let updater = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(120)).await;
        let mut r = store_bg.media_job("one", job_id).unwrap();
        r.data["result"]["profileProjection"] = serde_json::json!("complete");
        r.data["result"]["messageIds"] = serde_json::json!(["msg_projected_1"]);
        store_bg.save_media_job("one", &r).unwrap();
    });

    let cancel = AtomicBool::new(false);
    let settled = core.wait_media_job("one", job_id, &cancel).await.unwrap();
    updater.await.unwrap();
    assert_eq!(settled.state, "accepted");
    assert_eq!(
        extract_media_job_message_id(&settled).as_deref(),
        Some("msg_projected_1")
    );
    assert!(media_job_projection_settled(&settled));

    // Also verify `repair_message_forwards` recovers a forward operation stuck in
    // `projecting` for an externally projected media step once its child media job has
    // populated `messageIds`.
    let op_id = "fwd-repair-media";
    let plan = ForwardPlan {
        request: MessageForwardRequest {
            destination: "wxid_dest".into(),
            message_ids: vec!["msg_src_1".into()],
            source_thread_id: Some("wxid_src".into()),
            mode: MessageForwardMode::Separate,
            title: None,
            note: None,
        },
        resolved_source_thread: Some("wxid_src".into()),
        own: "wxid_me".into(),
        uin: 1,
        authorization: [0; 32],
        owner: core.ownership_generation.clone(),
        epoch: None,
        steps: vec![ForwardStepPlan {
            index: 0,
            kind: "message".into(),
            source_message_ids: vec!["msg_src_1".into()],
            client_id: "fwd_repair_0".into(),
            payload: ForwardStepPayload::Media {
                source_message_id: "msg_src_1".into(),
                kind: MediaKind::Image,
                filename: Some("photo.jpg".into()),
            },
        }],
    };
    let receipts = ForwardReceipts {
        items: vec![ForwardStepReceipt {
            state: "accepted".into(),
            server_id: Some("88001".into()),
            local_message_id: None,
            error_code: None,
            projected_externally: true,
            media_job_id: Some(job_id.into()),
            projection_terminal: false,
        }],
    };
    let initial_result = build_result(&plan, &receipts, None, None);
    assert_eq!(initial_result.profile_projection, "pending");
    let stamp = now();
    let mut op = Operation {
        id: op_id.into(),
        account_id: "one".into(),
        kind: "message_forward".into(),
        state: "queued".into(),
        result: serde_json::to_value(&initial_result).unwrap(),
        created_at: stamp.clone(),
        updated_at: stamp,
    };
    let sealed_req = core
        .vault
        .seal(
            "one",
            &purpose(op_id, "request"),
            &serde_json::to_vec(&plan).unwrap(),
        )
        .unwrap();
    let sealed_rec = core
        .vault
        .seal(
            "one",
            &purpose(op_id, "receipts"),
            &serde_json::to_vec(&receipts).unwrap(),
        )
        .unwrap();
    store
        .create_message_forward(&op, "repair-key", &"b".repeat(64), &sealed_req, &sealed_rec)
        .unwrap();
    op.state = "running".into();
    store.advance_message_forward(&op, "projecting", 0).unwrap();

    let repaired = core.repair_message_forwards("one").unwrap();
    assert_eq!(repaired, 1);
    let done = store.operation("one", op_id).unwrap();
    assert_eq!(done.state, "succeeded");
    assert_eq!(done.result["profileProjection"], "complete");
    assert_eq!(done.result["items"][0]["localMessageId"], "msg_projected_1");
}

#[test]
fn pick_forward_assets_skips_thumbnails_and_expired_variants() {
    let mk = |id: &str, variant: MediaVariant, state: &str| crate::MediaAsset {
        id: id.into(),
        account_id: "one".into(),
        message_id: Some("m1".into()),
        item_id: None,
        kind: MediaKind::Image,
        variant,
        actual_variant: (state == "available").then_some(variant),
        state: state.into(),
        content_type: None,
        byte_length: None,
        advertised_byte_length: None,
        auto_download_allowed: None,
        sha256: None,
        filename: None,
        expires_at: None,
        reason: None,
        retryable: false,
        job_id: None,
        content_url: None,
        animation_frames: None,
        official_writeback: "unsupported".into(),
        preview: None,
    };

    // Cached thumbnail alone is NEVER picked as cached or download candidate.
    let thumb_only = vec![mk("thumb", MediaVariant::Thumbnail, "available")];
    assert!(pick_forward_cached_asset(&thumb_only).is_none());
    assert!(pick_forward_download_candidates(&thumb_only).is_empty());

    // Cached thumbnail + expired original + pending standard -> picks pending standard.
    let mixed = vec![
        mk("thumb", MediaVariant::Thumbnail, "available"),
        mk("orig", MediaVariant::Original, "expired"),
        mk("std", MediaVariant::Standard, "pending"),
    ];
    assert!(pick_forward_cached_asset(&mixed).is_none());
    let candidates = pick_forward_download_candidates(&mixed);
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].id, "std");
    assert_eq!(candidates[0].variant, MediaVariant::Standard);

    // Available original beats pending standard.
    let cached = vec![
        mk("thumb", MediaVariant::Thumbnail, "available"),
        mk("std", MediaVariant::Standard, "pending"),
        mk("orig", MediaVariant::Original, "available"),
    ];
    assert_eq!(pick_forward_cached_asset(&cached).unwrap().id, "orig");
}

#[test]
#[expect(clippy::too_many_lines)]
fn repair_message_forwards_reconciles_recovery_and_promotes_received_accepted() {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(crate::Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store.clone(), None).unwrap();

    // Case 1: 2-step forward where step 0 was accepted (externally projected) and step 1
    // crashed in `submitting`. Startup recovery marks step 1 `needs_review`; local repair
    // must keep step 1 `needs_review` (never reverting it to `queued`) while finishing step 0.
    let job_id = "media-job-partial";
    let (mut row, _) = store
        .create_media_job(
            "one",
            job_id,
            "send:k-partial-repair",
            &"c".repeat(64),
            "send",
            &serde_json::json!({
                "threadId": "wxid_dest",
                "serverMessageId": "99001",
                "result": {
                    "profileProjection": "complete",
                    "messageIds": ["msg_out_step0"]
                }
            }),
            b"sealed",
        )
        .unwrap();
    row.state = "accepted".into();
    row.phase = "completed".into();
    store.save_media_job("one", &row).unwrap();

    let plan2 = ForwardPlan {
        request: MessageForwardRequest {
            destination: "wxid_dest".into(),
            message_ids: vec!["m0".into(), "m1".into()],
            source_thread_id: Some("wxid_src".into()),
            mode: MessageForwardMode::Separate,
            title: None,
            note: None,
        },
        resolved_source_thread: Some("wxid_src".into()),
        own: "wxid_me".into(),
        uin: 1,
        authorization: [0; 32],
        owner: core.ownership_generation.clone(),
        epoch: None,
        steps: vec![
            ForwardStepPlan {
                index: 0,
                kind: "message".into(),
                source_message_ids: vec!["m0".into()],
                client_id: "c0".into(),
                payload: ForwardStepPayload::Media {
                    source_message_id: "m0".into(),
                    kind: MediaKind::Image,
                    filename: None,
                },
            },
            ForwardStepPlan {
                index: 1,
                kind: "message".into(),
                source_message_ids: vec!["m1".into()],
                client_id: "c1".into(),
                payload: ForwardStepPayload::Text {
                    text: "second".into(),
                    created_at: 1,
                    client_id_num: 2,
                },
            },
        ],
    };
    let receipts2 = ForwardReceipts {
        items: vec![
            ForwardStepReceipt {
                state: "accepted".into(),
                server_id: Some("99001".into()),
                local_message_id: None,
                error_code: None,
                projected_externally: true,
                media_job_id: Some(job_id.into()),
                projection_terminal: false,
            },
            ForwardStepReceipt {
                state: "queued".into(),
                ..Default::default()
            },
        ],
    };
    let mut op2 = Operation {
        id: "fwd-reconcile".into(),
        account_id: "one".into(),
        kind: "message_forward".into(),
        state: "queued".into(),
        result: serde_json::to_value(build_result(&plan2, &receipts2, None, None)).unwrap(),
        created_at: now(),
        updated_at: now(),
    };
    let req2 = core
        .vault
        .seal(
            "one",
            &purpose("fwd-reconcile", "request"),
            &serde_json::to_vec(&plan2).unwrap(),
        )
        .unwrap();
    let rec2 = core
        .vault
        .seal(
            "one",
            &purpose("fwd-reconcile", "receipts"),
            &serde_json::to_vec(&receipts2).unwrap(),
        )
        .unwrap();
    store
        .create_message_forward(&op2, "k-reconcile", &"d".repeat(64), &req2, &rec2)
        .unwrap();
    // Simulate step 1 having entered `submitting` and been recovered by `recover_message_forwards`.
    op2.result["items"][1]["state"] = serde_json::json!("needs_review");
    op2.result["items"][1]["errorCode"] = serde_json::json!("operation_interrupted");
    op2.result["code"] = serde_json::json!("operation_interrupted");
    op2.state = "needs_review".into();
    store
        .advance_message_forward(&op2, "needs_review", 1)
        .unwrap();

    assert_eq!(core.repair_message_forwards("one").unwrap(), 1);
    let after2 = store.operation("one", "fwd-reconcile").unwrap();
    assert_eq!(after2.state, "needs_review");
    assert_eq!(after2.result["profileProjection"], "complete");
    assert_eq!(after2.result["items"][0]["localMessageId"], "msg_out_step0");
    assert_eq!(after2.result["items"][1]["state"], "needs_review");
    assert_eq!(
        after2.result["items"][1]["errorCode"],
        "operation_interrupted"
    );

    // Case 2: 1-step forward crashed in `received` after sealing an `accepted` receipt.
    // Recovery marks it `needs_review` with `profileProjection: "pending"`; local repair
    // finishes projection and promotes it to `succeeded` with `code` cleared.
    let plan1 = ForwardPlan {
        steps: vec![plan2.steps[0].clone()],
        ..plan2
    };
    let receipts1 = ForwardReceipts {
        items: vec![ForwardStepReceipt {
            state: "accepted".into(),
            server_id: Some("99001".into()),
            local_message_id: None,
            error_code: None,
            projected_externally: true,
            media_job_id: Some(job_id.into()),
            projection_terminal: false,
        }],
    };
    let mut op1 = Operation {
        id: "fwd-received-crash".into(),
        account_id: "one".into(),
        kind: "message_forward".into(),
        state: "queued".into(),
        result: serde_json::json!({
            "destination": "wxid_dest",
            "mode": "separate",
            "messageIds": ["m0"],
            "partial": false,
            "remoteOutcome": "unknown",
            "profileProjection": "not_applicable",
            "items": [{ "index": 0, "kind": "message", "sourceMessageIds": ["m0"], "state": "submitting", "clientId": "c0" }]
        }),
        created_at: now(),
        updated_at: now(),
    };
    let req1 = core
        .vault
        .seal(
            "one",
            &purpose("fwd-received-crash", "request"),
            &serde_json::to_vec(&plan1).unwrap(),
        )
        .unwrap();
    let rec1 = core
        .vault
        .seal(
            "one",
            &purpose("fwd-received-crash", "receipts"),
            &serde_json::to_vec(&receipts1).unwrap(),
        )
        .unwrap();
    store
        .create_message_forward(&op1, "k-received-crash", &"e".repeat(64), &req1, &rec1)
        .unwrap();
    op1.state = "needs_review".into();
    op1.result["profileProjection"] = serde_json::json!("pending");
    op1.result["code"] = serde_json::json!("operation_interrupted");
    op1.result["items"][0]["state"] = serde_json::json!("needs_review");
    store
        .advance_message_forward(&op1, "needs_review", 0)
        .unwrap();

    assert_eq!(core.repair_message_forwards("one").unwrap(), 1);
    let after1 = store.operation("one", "fwd-received-crash").unwrap();
    assert_eq!(after1.state, "succeeded");
    assert_eq!(after1.result["profileProjection"], "complete");
    assert_eq!(after1.result["remoteOutcome"], "accepted");
    assert!(after1.result.get("code").is_none());
    assert_eq!(after1.result["items"][0]["state"], "accepted");
    assert_eq!(after1.result["items"][0]["localMessageId"], "msg_out_step0");
}

#[test]
#[expect(clippy::too_many_lines)]
fn hold_forward_preserves_submitting_uncertainty_and_cancel_allows_queued_later_step() {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(crate::Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store.clone(), None).unwrap();

    // Setup account runtime fences so `begin_forward_step` succeeds.
    store
        .put_runtime("one", "account-state", b"state-v1")
        .unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .put_runtime(
            "one",
            "validated-generation",
            core.ownership_generation.as_bytes(),
        )
        .unwrap();
    let state_gen = format!("{:x}", Sha256::digest(b"state-v1"));
    store
        .put_runtime(
            "one",
            "saved-login-accepted-state-generation",
            state_gen.as_bytes(),
        )
        .unwrap();

    let make_plan = |steps: Vec<ForwardStepPlan>| ForwardPlan {
        request: MessageForwardRequest {
            destination: "wxid_dest".into(),
            message_ids: steps
                .iter()
                .flat_map(|s| s.source_message_ids.clone())
                .collect(),
            source_thread_id: Some("wxid_src".into()),
            mode: MessageForwardMode::Separate,
            title: None,
            note: None,
        },
        resolved_source_thread: Some("wxid_src".into()),
        own: "wxid_me".into(),
        uin: 1,
        authorization: [0; 32],
        owner: core.ownership_generation.clone(),
        epoch: None,
        steps,
    };

    // 1. After `begin_forward_step` moves phase to `submitting` (while sealed receipt is
    // still `queued`), `hold_forward` must mark the in-flight item `needs_review` with
    // `remoteOutcome: "unknown"`, NEVER `cancelled` / `not_attempted`.
    let plan_sub = make_plan(vec![
        ForwardStepPlan {
            index: 0,
            kind: "message".into(),
            source_message_ids: vec!["m0".into()],
            client_id: "c0".into(),
            payload: ForwardStepPayload::Text {
                text: "hello".into(),
                created_at: 1,
                client_id_num: 1,
            },
        },
        ForwardStepPlan {
            index: 1,
            kind: "message".into(),
            source_message_ids: vec!["m1".into()],
            client_id: "c1".into(),
            payload: ForwardStepPayload::Text {
                text: "world".into(),
                created_at: 2,
                client_id_num: 2,
            },
        },
    ]);
    let receipts_sub = ForwardReceipts {
        items: vec![
            ForwardStepReceipt {
                state: "queued".into(),
                ..Default::default()
            },
            ForwardStepReceipt {
                state: "queued".into(),
                ..Default::default()
            },
        ],
    };
    let op_sub = Operation {
        id: "fwd-sub-hold".into(),
        account_id: "one".into(),
        kind: "message_forward".into(),
        state: "queued".into(),
        result: serde_json::to_value(build_result(&plan_sub, &receipts_sub, None, None)).unwrap(),
        created_at: now(),
        updated_at: now(),
    };
    let req_sub = core
        .vault
        .seal(
            "one",
            &purpose("fwd-sub-hold", "request"),
            &serde_json::to_vec(&plan_sub).unwrap(),
        )
        .unwrap();
    let rec_sub = core
        .vault
        .seal(
            "one",
            &purpose("fwd-sub-hold", "receipts"),
            &serde_json::to_vec(&receipts_sub).unwrap(),
        )
        .unwrap();
    store
        .create_message_forward(&op_sub, "k-sub-hold", &"1".repeat(64), &req_sub, &rec_sub)
        .unwrap();
    assert!(store
        .begin_forward_step(
            "one",
            "fwd-sub-hold",
            0,
            b"state-v1",
            None,
            &core.ownership_generation
        )
        .unwrap());

    let held = core
        .hold_forward("one", "fwd-sub-hold", Some("forward_operation_interrupted"))
        .unwrap();
    assert_eq!(held.state, "needs_review");
    assert_eq!(held.result["remoteOutcome"], "unknown");
    assert_eq!(held.result["items"][0]["state"], "needs_review");
    assert_eq!(held.result["items"][1]["state"], "cancelled");

    // 2. In a 2-step batch at `phase = "queued", step = 1` (step 0 accepted, step 1 not yet
    // submitted), `cancel_message_forward` must signal the cancel flag instead of failing
    // with `operation_cannot_cancel`.
    let mut op_q = Operation {
        id: "fwd-cancel-step1".into(),
        account_id: "one".into(),
        kind: "message_forward".into(),
        state: "queued".into(),
        result: serde_json::to_value(build_result(&plan_sub, &receipts_sub, None, None)).unwrap(),
        created_at: now(),
        updated_at: now(),
    };
    let req_q = core
        .vault
        .seal(
            "one",
            &purpose("fwd-cancel-step1", "request"),
            &serde_json::to_vec(&plan_sub).unwrap(),
        )
        .unwrap();
    let rec_q = core
        .vault
        .seal(
            "one",
            &purpose("fwd-cancel-step1", "receipts"),
            &serde_json::to_vec(&receipts_sub).unwrap(),
        )
        .unwrap();
    store
        .create_message_forward(&op_q, "k-cancel-step1", &"2".repeat(64), &req_q, &rec_q)
        .unwrap();
    op_q.state = "running".into();
    store.advance_message_forward(&op_q, "queued", 1).unwrap();
    let cancel_flag = Arc::new(AtomicBool::new(false));
    core.cancels
        .lock()
        .unwrap()
        .insert("fwd-cancel-step1".into(), cancel_flag.clone());
    core.cancel_message_forward("one", "fwd-cancel-step1")
        .unwrap();
    assert!(cancel_flag.load(Ordering::SeqCst));

    // 3. `repair_message_forwards` locally reconciles a `needs_review` media step once its
    // child `media_jobs` row finishes (`accepted` -> `succeeded`, `failed` -> `failed`)
    // without starting any network I/O.
    let plan_media = make_plan(vec![ForwardStepPlan {
        index: 0,
        kind: "message".into(),
        source_message_ids: vec!["m_vid".into()],
        client_id: "c_vid".into(),
        payload: ForwardStepPayload::Media {
            source_message_id: "m_vid".into(),
            kind: MediaKind::Video,
            filename: Some("clip.mp4".into()),
        },
    }]);
    for (op_id, key, hash_ch, job_id, job_state, expected_state) in [
        (
            "fwd-media-ok",
            "k-media-ok",
            "3",
            "job-media-ok",
            "accepted",
            "succeeded",
        ),
        (
            "fwd-media-fail",
            "k-media-fail",
            "4",
            "job-media-fail",
            "failed",
            "failed",
        ),
    ] {
        let (mut job_row, _) = store
            .create_media_job(
                "one",
                job_id,
                &format!("send:__fwd:{op_id}:0"),
                &hash_ch.repeat(64),
                "send",
                &serde_json::json!({
                    "threadId": "wxid_dest",
                    "serverMessageId": "77701",
                    "result": if job_state == "accepted" {
                        serde_json::json!({
                            "profileProjection": "complete",
                            "messageIds": ["msg_vid_out"]
                        })
                    } else {
                        serde_json::json!({})
                    }
                }),
                b"sealed",
            )
            .unwrap();
        job_row.state = job_state.into();
        job_row.phase = "completed".into();
        if job_state == "failed" {
            job_row.error_code = Some("upload_failed".into());
        }
        store.save_media_job("one", &job_row).unwrap();

        let receipts_m = ForwardReceipts {
            items: vec![ForwardStepReceipt {
                state: "needs_review".into(),
                server_id: None,
                local_message_id: None,
                error_code: Some("submission_outcome_unknown".into()),
                projected_externally: true,
                media_job_id: Some(job_id.into()),
                projection_terminal: false,
            }],
        };
        let mut op_m = Operation {
            id: op_id.into(),
            account_id: "one".into(),
            kind: "message_forward".into(),
            state: "queued".into(),
            result: serde_json::to_value(build_result(
                &plan_media,
                &receipts_m,
                Some("submission_outcome_unknown".into()),
                None,
            ))
            .unwrap(),
            created_at: now(),
            updated_at: now(),
        };
        let req_m = core
            .vault
            .seal(
                "one",
                &purpose(op_id, "request"),
                &serde_json::to_vec(&plan_media).unwrap(),
            )
            .unwrap();
        let rec_m = core
            .vault
            .seal(
                "one",
                &purpose(op_id, "receipts"),
                &serde_json::to_vec(&receipts_m).unwrap(),
            )
            .unwrap();
        store
            .create_message_forward(&op_m, key, &hash_ch.repeat(64), &req_m, &rec_m)
            .unwrap();
        op_m.state = "needs_review".into();
        store
            .advance_message_forward(&op_m, "needs_review", 0)
            .unwrap();

        assert_eq!(core.repair_message_forwards("one").unwrap(), 1);
        let done = store.operation("one", op_id).unwrap();
        assert_eq!(done.state, expected_state);
        if expected_state == "succeeded" {
            assert_eq!(done.result["items"][0]["state"], "accepted");
            assert_eq!(done.result["items"][0]["localMessageId"], "msg_vid_out");
            assert!(done.result.get("code").is_none());
        } else {
            assert_eq!(done.result["items"][0]["state"], "failed");
            assert_eq!(done.result["code"], "upload_failed");
        }
        // Second pass does not re-select the settled operation.
        assert_eq!(core.repair_message_forwards("one").unwrap(), 0);
    }
}

#[tokio::test]
async fn execute_forward_distinguishes_daemon_shutdown_from_user_cancel() {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(crate::Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store.clone(), None).unwrap();

    let plan = ForwardPlan {
        request: MessageForwardRequest {
            destination: "wxid_dest".into(),
            message_ids: vec!["m0".into(), "m1".into()],
            source_thread_id: Some("wxid_src".into()),
            mode: MessageForwardMode::Separate,
            title: None,
            note: None,
        },
        resolved_source_thread: Some("wxid_src".into()),
        own: "wxid_me".into(),
        uin: 1,
        authorization: [0; 32],
        owner: core.ownership_generation.clone(),
        epoch: None,
        steps: vec![
            ForwardStepPlan {
                index: 0,
                kind: "message".into(),
                source_message_ids: vec!["m0".into()],
                client_id: "c0".into(),
                payload: ForwardStepPayload::Text {
                    text: "first".into(),
                    created_at: 1,
                    client_id_num: 1,
                },
            },
            ForwardStepPlan {
                index: 1,
                kind: "message".into(),
                source_message_ids: vec!["m1".into()],
                client_id: "c1".into(),
                payload: ForwardStepPayload::Text {
                    text: "second".into(),
                    created_at: 2,
                    client_id_num: 2,
                },
            },
        ],
    };

    let seed = |op_id: &str, key: &str, ch: &str, receipts: &ForwardReceipts| {
        let op = Operation {
            id: op_id.into(),
            account_id: "one".into(),
            kind: "message_forward".into(),
            state: "queued".into(),
            result: serde_json::to_value(build_result(&plan, receipts, None, None)).unwrap(),
            created_at: now(),
            updated_at: now(),
        };
        let req = core
            .vault
            .seal(
                "one",
                &purpose(op_id, "request"),
                &serde_json::to_vec(&plan).unwrap(),
            )
            .unwrap();
        let rec = core
            .vault
            .seal(
                "one",
                &purpose(op_id, "receipts"),
                &serde_json::to_vec(receipts).unwrap(),
            )
            .unwrap();
        store
            .create_message_forward(&op, key, &ch.repeat(64), &req, &rec)
            .unwrap();
        op
    };

    // 1. User cancel before step 0 settles as `cancelled` with code `cancelled`.
    let queued_all = ForwardReceipts {
        items: vec![
            ForwardStepReceipt {
                state: "queued".into(),
                ..Default::default()
            },
            ForwardStepReceipt {
                state: "queued".into(),
                ..Default::default()
            },
        ],
    };
    seed("fwd-user-cancel", "k-user-cancel", "a", &queued_all);
    core.execute_forward("one", "fwd-user-cancel", Arc::new(AtomicBool::new(true)))
        .await
        .unwrap();
    let op_cancel = store.operation("one", "fwd-user-cancel").unwrap();
    assert_eq!(op_cancel.state, "cancelled");
    assert_eq!(op_cancel.result["code"], "cancelled");
    assert_eq!(op_cancel.result["items"][0]["state"], "cancelled");

    // 2. Daemon shutdown (`stopping`) before step 0 bails with `forward_operation_interrupted`
    // and `hold_forward` settles as `failed` (distinct from user `cancelled`).
    core.stopping.store(true, Ordering::Release);
    seed("fwd-stop-step0", "k-stop-step0", "b", &queued_all);
    let err0 = core
        .execute_forward("one", "fwd-stop-step0", Arc::new(AtomicBool::new(false)))
        .await
        .unwrap_err();
    assert_eq!(err0.to_string(), "forward_operation_interrupted");
    let op0 = core
        .hold_forward("one", "fwd-stop-step0", Some(&err0.to_string()))
        .unwrap();
    assert_eq!(op0.state, "failed");
    assert_eq!(op0.result["code"], "forward_operation_interrupted");
    assert_eq!(op0.result["items"][0]["state"], "failed");

    // 3. Daemon shutdown (`stopping`) after step 0 accepted bails with
    // `forward_operation_interrupted` and `hold_forward` settles as `needs_review` with
    // step 0 `accepted` and remaining step 1 `cancelled`.
    let step0_accepted = ForwardReceipts {
        items: vec![
            ForwardStepReceipt {
                state: "accepted".into(),
                server_id: Some("91001".into()),
                local_message_id: Some("msg_out_0".into()),
                error_code: None,
                projected_externally: false,
                media_job_id: None,
                projection_terminal: true,
            },
            ForwardStepReceipt {
                state: "queued".into(),
                ..Default::default()
            },
        ],
    };
    let mut op1 = seed("fwd-stop-step1", "k-stop-step1", "c", &step0_accepted);
    op1.state = "running".into();
    store.advance_message_forward(&op1, "queued", 1).unwrap();
    let err1 = core
        .execute_forward("one", "fwd-stop-step1", Arc::new(AtomicBool::new(false)))
        .await
        .unwrap_err();
    assert_eq!(err1.to_string(), "forward_operation_interrupted");
    let held1 = core
        .hold_forward("one", "fwd-stop-step1", Some(&err1.to_string()))
        .unwrap();
    assert_eq!(held1.state, "needs_review");
    assert_eq!(held1.result["code"], "forward_operation_interrupted");
    assert_eq!(held1.result["items"][0]["state"], "accepted");
    assert_eq!(held1.result["items"][1]["state"], "cancelled");
}
