//! Tests for either-ID quote reference resolution (`messageId`, `serverId`, or both) across text,
//! media, batch and sticker paths, plus daemon idempotency hash stability.
use super::*;
use wechat_error::codes;

const OTHER_PEER: &str = "other_peer";

fn open_message_db(core: &Core, source: &wechat_profile::SourceMessageId) -> rusqlite::Connection {
    let (location, _) = core.profile_location_keys("one").unwrap();
    let db = rusqlite::Connection::open(location.root().join("db_storage").join(&source.database))
        .unwrap();
    let key = [42u8; 32];
    assert_eq!(
        unsafe { rusqlite::ffi::sqlite3_key(db.handle(), key.as_ptr().cast(), 32) },
        0
    );
    db.execute_batch("PRAGMA cipher_compatibility=4;").unwrap();
    db
}

fn set_row_server_id(core: &Core, message_id: &str, new_server_id: i64) {
    let source = source_message_id(message_id).unwrap();
    let db = open_message_db(core, &source);
    db.execute(
        &format!("UPDATE {} SET server_id=?1 WHERE local_id=?2", source.table),
        rusqlite::params![new_server_id, source.local_id],
    )
    .unwrap();
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LegacyQuoteSendReference {
    message_id: String,
    server_id: String,
}

#[test]
fn quote_target_resolution_accepts_both_or_message_id_only_and_enforces_checks() {
    let (_dir, core, _upstream) = managed_reply_core();
    let target = seed_message(
        &core,
        PEER,
        1,
        "original text",
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-either-target",
    );
    let target_msg_id = target.message_id.clone().unwrap();
    let target_srv_id = target.server_id.clone().unwrap();
    let other_chat = seed_message(
        &core,
        OTHER_PEER,
        1,
        "message in other chat",
        QUOTED_CREATE_TIME,
        "9000000000000000201",
        "seed-other-chat",
    );
    let unsent = seed_message(
        &core,
        PEER,
        1,
        "unsent local",
        QUOTED_CREATE_TIME + 1,
        "9000000000000000202",
        "seed-unsent",
    );
    let unsent_msg_id = unsent.message_id.clone().unwrap();

    let dup_a = seed_message(
        &core,
        PEER,
        1,
        "duplicate a",
        QUOTED_CREATE_TIME + 2,
        "9000000000000000203",
        "seed-dup-a",
    );
    let dup_b = seed_message(
        &core,
        PEER,
        1,
        "duplicate b",
        QUOTED_CREATE_TIME + 3,
        "9000000000000000204",
        "seed-dup-b",
    );
    let dup_srv_id = dup_a.server_id.clone().unwrap();

    let recalled = seed_message(
        &core,
        PEER,
        1,
        "recalled text",
        QUOTED_CREATE_TIME + 4,
        "9000000000000000205",
        "seed-recalled",
    );
    recall_message(&core, PEER, recalled.server_id.as_deref().unwrap());
    set_row_server_id(&core, &unsent_msg_id, 0);
    set_row_server_id(
        &core,
        dup_b.message_id.as_deref().unwrap(),
        dup_srv_id.parse::<u64>().unwrap() as i64,
    );

    // Both fields matching.
    let resolved_both = core.quote_target("one", PEER, &target).unwrap();
    assert_eq!(
        resolved_both.server_message_id.as_deref(),
        Some(target_srv_id.as_str())
    );

    // Both fields mismatched (wrong serverId and wrong chat).
    let mismatch_srv = core
        .quote_target(
            "one",
            PEER,
            &QuoteSendReference {
                message_id: Some(target_msg_id.clone()),
                server_id: Some("9999999999999999999".into()),
                partial: None,
            },
        )
        .unwrap_err();
    assert!(
        codes::QUOTE_TARGET_MISMATCH.is(&mismatch_srv),
        "{mismatch_srv:#}"
    );
    let mismatch_chat = core.quote_target("one", PEER, &other_chat).unwrap_err();
    assert!(
        codes::QUOTE_TARGET_MISMATCH.is(&mismatch_chat),
        "{mismatch_chat:#}"
    );

    // Message ID only: matching, other chat, unsent (no server ID), ambiguous, recalled.
    let msg_only = QuoteSendReference {
        message_id: Some(target_msg_id),
        server_id: None,
        partial: None,
    };
    let resolved_msg = core.quote_target("one", PEER, &msg_only).unwrap();
    assert_eq!(resolved_msg.id, resolved_both.id);
    assert_eq!(
        resolved_msg.server_message_id,
        resolved_both.server_message_id
    );

    for (reference, expected) in [
        (
            QuoteSendReference {
                message_id: other_chat.message_id.clone(),
                server_id: None,
                partial: None,
            },
            codes::QUOTE_TARGET_MISMATCH,
        ),
        (
            QuoteSendReference {
                message_id: Some(unsent_msg_id),
                server_id: None,
                partial: None,
            },
            codes::QUOTE_TARGET_UNAVAILABLE,
        ),
        (
            QuoteSendReference {
                message_id: dup_a.message_id.clone(),
                server_id: None,
                partial: None,
            },
            codes::QUOTE_TARGET_AMBIGUOUS,
        ),
        (
            QuoteSendReference {
                message_id: recalled.message_id.clone(),
                server_id: None,
                partial: None,
            },
            codes::MESSAGE_RECALLED,
        ),
    ] {
        let err = core.quote_target("one", PEER, &reference).unwrap_err();
        assert!(
            expected.is(&err),
            "expected {expected} for {reference:?}, got {err:#}"
        );
    }
}

#[test]
fn quote_target_resolution_accepts_server_id_only_and_rejects_empty_ambiguous_missing_and_recalled()
{
    let (_dir, core, _upstream) = managed_reply_core();
    let target = seed_message(
        &core,
        PEER,
        1,
        "original text",
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-srv-only-target",
    );
    let target_msg_id = target.message_id.clone().unwrap();
    let target_srv_id = target.server_id.clone().unwrap();
    let other_chat = seed_message(
        &core,
        OTHER_PEER,
        1,
        "message in other chat",
        QUOTED_CREATE_TIME,
        "9000000000000000211",
        "seed-srv-other-chat",
    );
    let dup_a = seed_message(
        &core,
        PEER,
        1,
        "duplicate a",
        QUOTED_CREATE_TIME + 1,
        "9000000000000000212",
        "seed-srv-dup-a",
    );
    let dup_b = seed_message(
        &core,
        PEER,
        1,
        "duplicate b",
        QUOTED_CREATE_TIME + 2,
        "9000000000000000213",
        "seed-srv-dup-b",
    );
    let dup_srv_id = dup_a.server_id.clone().unwrap();
    let recalled = seed_message(
        &core,
        PEER,
        1,
        "recalled text",
        QUOTED_CREATE_TIME + 3,
        "9000000000000000214",
        "seed-srv-recalled",
    );
    let recalled_srv_id = recalled.server_id.clone().unwrap();
    recall_message(&core, PEER, &recalled_srv_id);
    set_row_server_id(
        &core,
        dup_b.message_id.as_deref().unwrap(),
        dup_srv_id.parse::<u64>().unwrap() as i64,
    );

    // Server ID only: resolves to the exact saved row.
    let resolved_both = core.quote_target("one", PEER, &target).unwrap();
    let resolved_srv = core
        .quote_target(
            "one",
            PEER,
            &QuoteSendReference {
                message_id: None,
                server_id: Some(target_srv_id.clone()),
                partial: None,
            },
        )
        .unwrap();
    assert_eq!(resolved_srv.id, resolved_both.id);
    assert_eq!(
        resolved_srv.server_message_id,
        resolved_both.server_message_id
    );

    // Server ID only: ambiguous, not found, in another chat, recalled.
    for (server_id, expected) in [
        (dup_srv_id, codes::QUOTE_TARGET_AMBIGUOUS),
        (
            "9000000000000099999".into(),
            codes::QUOTE_TARGET_UNAVAILABLE,
        ),
        (
            other_chat.server_id.unwrap(),
            codes::QUOTE_TARGET_UNAVAILABLE,
        ),
        (recalled_srv_id, codes::MESSAGE_RECALLED),
    ] {
        let reference = QuoteSendReference {
            message_id: None,
            server_id: Some(server_id),
            partial: None,
        };
        let err = core.quote_target("one", PEER, &reference).unwrap_err();
        assert!(
            expected.is(&err),
            "expected {expected} for {reference:?}, got {err:#}"
        );
    }

    // Neither field or empty strings -> invalid_quote_reference.
    for invalid in [
        QuoteSendReference {
            message_id: None,
            server_id: None,
            partial: None,
        },
        QuoteSendReference {
            message_id: Some(String::new()),
            server_id: None,
            partial: None,
        },
        QuoteSendReference {
            message_id: None,
            server_id: Some(String::new()),
            partial: None,
        },
        QuoteSendReference {
            message_id: Some(String::new()),
            server_id: Some(target_srv_id),
            partial: None,
        },
        QuoteSendReference {
            message_id: Some(target_msg_id),
            server_id: Some(String::new()),
            partial: None,
        },
    ] {
        let err = core.quote_target("one", PEER, &invalid).unwrap_err();
        assert!(
            codes::INVALID_QUOTE_REFERENCE.is(&err),
            "{invalid:?}: {err:#}"
        );
    }
}

#[tokio::test]
async fn text_and_image_replies_work_with_either_quote_id_and_match_both_ids_wire_output() {
    let (_dir, core, upstream) = managed_reply_core();
    let target = seed_message(
        &core,
        PEER,
        1,
        "Hello & world",
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-either-paths",
    );
    let msg_only = QuoteSendReference {
        message_id: target.message_id.clone(),
        server_id: None,
        partial: None,
    };
    let srv_only = QuoteSendReference {
        message_id: None,
        server_id: target.server_id.clone(),
        partial: None,
    };

    // Text path: all three shapes produce identical quote XML and accept queued sends.
    let xml_both = core
        .resolve_quote("one", PEER, "Reply", &target, "synthetic_self")
        .unwrap()
        .xml;
    assert_eq!(
        core.resolve_quote("one", PEER, "Reply", &msg_only, "synthetic_self")
            .unwrap()
            .xml,
        xml_both
    );
    assert_eq!(
        core.resolve_quote("one", PEER, "Reply", &srv_only, "synthetic_self")
            .unwrap()
            .xml,
        xml_both
    );

    core.stopping.store(true, Ordering::SeqCst);
    let sent_msg = core
        .send_quoted_text("one", "txt-msg-only", PEER, "Reply", msg_only.clone())
        .await
        .unwrap();
    // Replaying with identical single-ID reference returns the original intent; adding the other
    // field on the same key is rejected as an idempotency conflict.
    assert_eq!(
        core.send_quoted_text("one", "txt-msg-only", PEER, "Reply", msg_only.clone())
            .await
            .unwrap()
            .id,
        sent_msg.id
    );
    let conflict = core
        .send_quoted_text("one", "txt-msg-only", PEER, "Reply", target.clone())
        .await
        .unwrap_err();
    assert!(codes::IDEMPOTENCY_CONFLICT.is(&conflict), "{conflict:#}");

    let sent_srv = core
        .send_quoted_text("one", "txt-srv-only", PEER, "Reply", srv_only.clone())
        .await
        .unwrap();
    assert_eq!(
        core.send_quoted_text("one", "txt-srv-only", PEER, "Reply", srv_only.clone())
            .await
            .unwrap()
            .id,
        sent_srv.id
    );

    let empty_err = core
        .send_quoted_text(
            "one",
            "txt-neither",
            PEER,
            "Reply",
            QuoteSendReference {
                message_id: None,
                server_id: None,
                partial: None,
            },
        )
        .await
        .unwrap_err();
    assert!(
        codes::INVALID_QUOTE_REFERENCE.is(&empty_err),
        "{empty_err:#}"
    );

    // Image media path: both messageId-only and serverId-only submit the exact same MediaQuote.
    core.stopping.store(false, Ordering::SeqCst);
    let expected_quote =
        MediaQuote::new(QUOTED_SERVER_ID.parse().unwrap(), QUOTED_CREATE_TIME as u32).unwrap();
    let photo_src = core
        .upload_source("one", "photo.png", "image/png", &png(48))
        .unwrap();
    for (key, quote) in [("img-msg-only", msg_only), ("img-srv-only", srv_only)] {
        let request = MediaSendRequest {
            thread_id: PEER.into(),
            kind: MediaKind::Image,
            source_id: photo_src.id.clone(),
            standard_source_id: None,
            thumbnail_source_id: None,
            play_seconds: None,
            duration_ms: None,
            video_quality: None,
            image_quality: None,
            quote: Some(quote),
        };
        let job = core.send_media("one", key, request.clone()).await.unwrap();
        assert_quote_only_in_plan(&core, &job.id);
        // The same single-ID request replays the job; the other shape on its key conflicts.
        assert_eq!(
            core.send_media("one", key, request.clone())
                .await
                .unwrap()
                .id,
            job.id
        );
        let both = MediaSendRequest {
            quote: Some(target.clone()),
            ..request
        };
        let conflict = core.send_media("one", key, both).await.unwrap_err();
        assert!(
            codes::IDEMPOTENCY_CONFLICT.is_in(&conflict),
            "{key}: {conflict:#}"
        );
        let done = wait_job_done(&core, &job.id).await;
        assert_eq!(done.state, "accepted", "{key}: {done:?}");
    }
    let submissions = upstream.submissions.lock().unwrap().clone();
    assert_eq!(submissions.len(), 2);
    assert!(submissions
        .iter()
        .all(|s| s.kind == "image" && s.quote.as_ref() == Some(&expected_quote)));
}

#[test]
fn media_batch_and_sticker_hashes_pin_legacy_both_fields_digests_and_omit_absent_fields() {
    let both = QuoteSendReference {
        message_id: Some("msg_1".into()),
        server_id: Some("101".into()),
        partial: None,
    };
    let msg_only = QuoteSendReference {
        message_id: Some("msg_1".into()),
        server_id: None,
        partial: None,
    };
    let srv_only = QuoteSendReference {
        message_id: None,
        server_id: Some("101".into()),
        partial: None,
    };
    let legacy = LegacyQuoteSendReference {
        message_id: "msg_1".into(),
        server_id: "101".into(),
    };

    // Media send request hash (`media_request_hash`).
    let media_req = |quote: Option<QuoteSendReference>| MediaSendRequest {
        thread_id: "peer".into(),
        kind: MediaKind::Image,
        source_id: "src_1".into(),
        standard_source_id: None,
        thumbnail_source_id: None,
        play_seconds: None,
        duration_ms: None,
        video_quality: None,
        image_quality: None,
        quote,
    };
    let expected_media = digest(
        &serde_json::to_vec(&json!({
            "threadId": "peer",
            "kind": "image",
            "playSeconds": null,
            "durationMs": null,
            "filename": null,
            "sourceHashes": {"primary": "aaa", "standard": null, "thumbnail": null},
            "quote": legacy,
        }))
        .unwrap(),
    );
    assert_eq!(
        expected_media,
        "f9156f487c2e99d797c81cd2f11ed169b6a3b5d2d416b84fedffb6f556b4674d"
    );
    assert_eq!(
        media_request_hash(&media_req(Some(both.clone())), "aaa", None, None, None).unwrap(),
        expected_media
    );
    let media_msg_hash =
        media_request_hash(&media_req(Some(msg_only.clone())), "aaa", None, None, None).unwrap();
    let media_srv_hash =
        media_request_hash(&media_req(Some(srv_only.clone())), "aaa", None, None, None).unwrap();
    assert_ne!(media_msg_hash, expected_media);
    assert_ne!(media_srv_hash, expected_media);
    assert_ne!(media_msg_hash, media_srv_hash);

    // Media batch normalized hash.
    let batch_pinned = digest(
        &serde_json::to_vec(&json!({
            "kind": SEND_BATCH_KIND,
            "asSet": false,
            "items": ["h1", "h2"],
            "quote": both,
        }))
        .unwrap(),
    );
    assert_eq!(
        batch_pinned,
        "2d9ac455fc1b01148ea9dafba103e96a108b326c5d6b29880053efc6cea75a19"
    );

    // Sticker request serialization & digest (`StickerSendRequest`).
    let sticker_req = |quote: Option<QuoteSendReference>| StickerSendRequest {
        kind: StickerSendKind::Sticker,
        thread_id: "peer".into(),
        source: StickerSendSource::Saved {
            sticker_id: "0123456789abcdef0123456789abcdef".into(),
        },
        quote,
    };
    let sticker_both = digest(&serde_json::to_vec(&sticker_req(Some(both))).unwrap());
    assert_eq!(
        sticker_both,
        "1c092603a111e8485a2ef0c34df510f2570d901336f0531b57a58711d4c9ad71"
    );
    let sticker_msg_json = serde_json::to_value(sticker_req(Some(msg_only))).unwrap();
    assert_eq!(sticker_msg_json["quote"], json!({"messageId": "msg_1"}));
    let sticker_srv_json = serde_json::to_value(sticker_req(Some(srv_only))).unwrap();
    assert_eq!(sticker_srv_json["quote"], json!({"serverId": "101"}));
}

#[tokio::test]
async fn daemon_store_records_legacy_both_fields_hash_for_text_media_and_batch() {
    let (_dir, core, _upstream) = managed_reply_core();
    core.stopping.store(true, Ordering::SeqCst);
    let target = seed_message(
        &core,
        PEER,
        1,
        "hash stability target",
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-hash-target",
    );
    let legacy_target = LegacyQuoteSendReference {
        message_id: target.message_id.clone().unwrap(),
        server_id: target.server_id.clone().unwrap(),
    };

    // 1. Text send stored hash matches legacy digest.
    let text_intent = core
        .send_quoted_text("one", "legacy-text-key", PEER, "Reply", target.clone())
        .await
        .unwrap();
    let expected_text = digest(
        &serde_json::to_vec(&json!({
            "threadId": PEER,
            "text": "Reply",
            "quote": legacy_target,
        }))
        .unwrap(),
    );
    let (found, created) = core
        .store
        .create_send("one", "legacy-text-key", PEER, &expected_text, &[], "1")
        .unwrap();
    assert!(!created);
    assert_eq!(found.id, text_intent.id);

    // 2. Single media send stored hash matches legacy digest.
    let src_a = core
        .upload_source("one", "a.png", "image/png", &png(32))
        .unwrap();
    let src_b = core
        .upload_source("one", "b.png", "image/png", &png(40))
        .unwrap();
    let media_job = core
        .send_media(
            "one",
            "legacy-media-key",
            MediaSendRequest {
                thread_id: PEER.into(),
                kind: MediaKind::Image,
                source_id: src_a.id.clone(),
                standard_source_id: None,
                thumbnail_source_id: None,
                play_seconds: None,
                duration_ms: None,
                video_quality: None,
                image_quality: None,
                quote: Some(target.clone()),
            },
        )
        .await
        .unwrap();
    let expected_media = digest(
        &serde_json::to_vec(&json!({
            "threadId": PEER,
            "kind": "image",
            "playSeconds": null,
            "durationMs": null,
            "filename": null,
            "sourceHashes": {"primary": src_a.sha256, "standard": null, "thumbnail": null},
            "quote": legacy_target,
        }))
        .unwrap(),
    );
    let stored_media = core
        .store
        .find_media_job("one", "send:legacy-media-key", &expected_media)
        .unwrap()
        .unwrap();
    assert_eq!(stored_media.id, media_job.id);

    // 3. Media batch stored hash matches legacy digest.
    let batch_job = core
        .send_media_batch(
            "one",
            "legacy-batch-key",
            MediaBatchSendRequest {
                kind: MediaBatchSendKind::MediaBatch,
                thread_id: PEER.into(),
                as_set: Some(false),
                quote: Some(target.clone()),
                items: vec![
                    MediaBatchItem {
                        kind: MediaKind::Image,
                        source_id: src_a.id.clone(),
                        standard_source_id: None,
                        thumbnail_source_id: None,
                        play_seconds: None,
                        video_quality: None,
                        image_quality: None,
                    },
                    MediaBatchItem {
                        kind: MediaKind::Image,
                        source_id: src_b.id.clone(),
                        standard_source_id: None,
                        thumbnail_source_id: None,
                        play_seconds: None,
                        video_quality: None,
                        image_quality: None,
                    },
                ],
            },
        )
        .await
        .unwrap();
    let item_hash = |sha: &str| {
        digest(
            &serde_json::to_vec(&json!({
                "threadId": PEER,
                "kind": "image",
                "playSeconds": null,
                "durationMs": null,
                "filename": null,
                "sourceHashes": {"primary": sha, "standard": null, "thumbnail": null},
            }))
            .unwrap(),
        )
    };
    let expected_batch = digest(
        &serde_json::to_vec(&json!({
            "kind": SEND_BATCH_KIND,
            "asSet": false,
            "items": [item_hash(&src_a.sha256), item_hash(&src_b.sha256)],
            "quote": legacy_target,
        }))
        .unwrap(),
    );
    let stored_batch = core
        .store
        .find_media_job("one", "send:legacy-batch-key", &expected_batch)
        .unwrap()
        .unwrap();
    assert_eq!(stored_batch.id, batch_job.id);
}

#[tokio::test]
async fn daemon_store_records_legacy_hash_for_sticker_reply_and_accepts_single_id_sticker_quote() {
    let (_dir, core, _upstream) = managed_reply_core();
    core.stopping.store(true, Ordering::SeqCst);
    let target = seed_message(
        &core,
        PEER,
        1,
        "sticker hash target",
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-sticker-hash-target",
    );
    let sticker_id = format!("{:x}", Md5::digest(GIF));
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let identity = core.profile_identity("one").unwrap();
    let opts = core.write_options("one", "seed-hash-sticker").unwrap();
    wechat_profile::apply_saved_sticker_cache(
        &location,
        identity.uin,
        &identity.username,
        &sticker_id,
        GIF,
        &opts,
    )
    .unwrap();
    wechat_profile::apply_saved_stickers(
        &location,
        &keys,
        &wechat_profile::SavedStickerProjection {
            order: vec![sticker_id.clone()],
            removed_metadata: vec![],
            records: vec![wechat_profile::SavedStickerRecord {
                id: sticker_id.clone(),
                ..Default::default()
            }],
        },
        &opts,
    )
    .unwrap();
    let sticker_job = core
        .send_sticker(
            "one",
            "legacy-sticker-key",
            StickerSendRequest {
                kind: StickerSendKind::Sticker,
                thread_id: PEER.into(),
                source: StickerSendSource::Saved {
                    sticker_id: sticker_id.clone(),
                },
                quote: Some(target.clone()),
            },
        )
        .unwrap();
    let legacy_sticker_bytes = format!(
        r#"{{"kind":"sticker","threadId":"{PEER}","source":{{"kind":"saved","stickerId":"{sticker_id}"}},"quote":{{"messageId":"{}","serverId":"{}"}}}}"#,
        target.message_id.as_deref().unwrap(),
        target.server_id.as_deref().unwrap()
    );
    let stored_sticker = core
        .store
        .find_media_job(
            "one",
            "send:legacy-sticker-key",
            &digest(legacy_sticker_bytes.as_bytes()),
        )
        .unwrap()
        .unwrap();
    assert_eq!(stored_sticker.id, sticker_job.id);

    let srv_sticker = core
        .send_sticker(
            "one",
            "srv-only-sticker-key",
            StickerSendRequest {
                kind: StickerSendKind::Sticker,
                thread_id: PEER.into(),
                source: StickerSendSource::Saved { sticker_id },
                quote: Some(QuoteSendReference {
                    message_id: None,
                    server_id: target.server_id,
                    partial: None,
                }),
            },
        )
        .unwrap();
    assert_quote_only_in_plan(&core, &srv_sticker.id);
}

#[tokio::test]
async fn queued_message_id_only_text_reply_fails_if_rows_server_id_changes_before_submit() {
    let (_dir, core, _upstream) = managed_reply_core();
    core.stopping.store(true, Ordering::SeqCst);
    let target = seed_message(
        &core,
        PEER,
        1,
        "original text",
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-pre-submit-server-change",
    );
    let msg_id = target.message_id.clone().unwrap();
    let queued = core
        .send_quoted_text(
            "one",
            "msg-only-mutated-before-submit",
            PEER,
            "Reply",
            QuoteSendReference {
                message_id: Some(msg_id.clone()),
                server_id: None,
                partial: None,
            },
        )
        .await
        .unwrap();

    // Mutate the row's server_id before `perform_send` runs; pre-submission validation must
    // still cross-check the server_id frozen into `quote.xml` and refuse submission.
    set_row_server_id(&core, &msg_id, 9_000_000_000_000_000_999u64 as i64);
    core.stopping.store(false, Ordering::SeqCst);
    core.perform_send("one", &queued.id).await.unwrap();
    core.stopping.store(true, Ordering::SeqCst);

    let failed = core.store.send("one", &queued.id).unwrap();
    assert_eq!(failed.state, "failed");
    assert_eq!(
        failed.error_code.as_deref(),
        Some(codes::QUOTE_TARGET_UNAVAILABLE.as_str())
    );
}

#[tokio::test]
async fn quote_target_proves_the_chat_by_its_table_when_the_label_is_gone() {
    // A chat in neither the contact list nor the shard's Name2Id, such as an unsaved group.
    const UNLISTED: &str = "unlisted_peer";
    let (_dir, core, _upstream) = managed_reply_core();
    core.stopping.store(true, Ordering::SeqCst);
    let target = seed_message(
        &core,
        UNLISTED,
        1,
        "original text",
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-unlisted-chat",
    );
    let source = source_message_id(target.message_id.as_deref().unwrap()).unwrap();
    open_message_db(&core, &source)
        .execute("DELETE FROM Name2Id WHERE user_name=?1", [UNLISTED])
        .unwrap();
    let own = core.profile_username("one").unwrap();
    let row = core
        .profile_reader("one")
        .unwrap()
        .message(&source, own.as_deref())
        .unwrap();
    assert_eq!(row.peer, None, "the row alone no longer names its chat");

    let shapes = [
        target.clone(),
        QuoteSendReference {
            message_id: target.message_id.clone(),
            server_id: None,
            partial: None,
        },
        QuoteSendReference {
            message_id: None,
            server_id: target.server_id.clone(),
            partial: None,
        },
    ];
    for reference in &shapes {
        let original = core.quote_target("one", UNLISTED, reference).unwrap();
        assert!(original.id == source, "{reference:?}");
        assert_eq!(original.peer.as_deref(), Some(UNLISTED), "{reference:?}");
        // `perform_send` checks the stored target, which carries both resolved IDs, before
        // submitting; it must accept what admission accepted.
        let resolved = core
            .resolve_quote("one", UNLISTED, "Reply", reference, "synthetic_self")
            .unwrap();
        core.quote_target("one", UNLISTED, &resolved.target)
            .unwrap();
    }
    // The table proves only its own chat.
    let err = core.quote_target("one", OTHER_PEER, &target).unwrap_err();
    assert!(codes::QUOTE_TARGET_MISMATCH.is_in(&err), "{err:#}");
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LegacyRequiredQuoteRef {
    message_id: String,
    server_id: String,
}

#[derive(Deserialize)]
struct LegacyResolvedQuote {
    target: LegacyRequiredQuoteRef,
    xml: String,
}

#[derive(Deserialize)]
struct LegacySendPayload {
    thread_id: String,
    text: String,
    quote: Option<LegacyResolvedQuote>,
}

#[tokio::test]
async fn sealed_text_quote_payloads_decode_with_legacy_two_required_field_structs() {
    let (_dir, core, _upstream) = managed_reply_core();
    core.stopping.store(true, Ordering::SeqCst);
    let target = seed_message(
        &core,
        PEER,
        1,
        "downgrade compat target",
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-downgrade-target",
    );
    let msg_id = target.message_id.clone().unwrap();
    let srv_id = target.server_id.clone().unwrap();
    let msg_only = QuoteSendReference {
        message_id: Some(msg_id.clone()),
        server_id: None,
        partial: None,
    };
    let srv_only = QuoteSendReference {
        message_id: None,
        server_id: Some(srv_id.clone()),
        partial: None,
    };

    let both_intent = core
        .send_quoted_text("one", "compat-both", PEER, "Reply", target.clone())
        .await
        .unwrap();
    let msg_intent = core
        .send_quoted_text("one", "compat-msg", PEER, "Reply", msg_only.clone())
        .await
        .unwrap();
    let srv_intent = core
        .send_quoted_text("one", "compat-srv", PEER, "Reply", srv_only.clone())
        .await
        .unwrap();

    let open_payload = |id: &str| {
        let sealed = core.store.send_payload("one", id).unwrap();
        core.vault
            .open_record("one", "send-payload", &sealed)
            .unwrap()
    };

    // Both-fields sealed payload omits `requested`, keeping its stored shape byte-identical.
    let both_plain = open_payload(&both_intent.id);
    let both_json: serde_json::Value = serde_json::from_slice(&both_plain).unwrap();
    assert!(both_json["quote"].get("requested").is_none(), "{both_json}");

    // All three sealed payloads (both, messageId-only, serverId-only) decode cleanly with the
    // previous struct where both `messageId` and `serverId` are required and unknown fields on
    // `QuoteSendReference` are denied.
    let mut xmls = Vec::new();
    for id in [&both_intent.id, &msg_intent.id, &srv_intent.id] {
        let plain = open_payload(id);
        let legacy: LegacySendPayload = serde_json::from_slice(&plain).unwrap();
        assert_eq!(legacy.thread_id, PEER);
        assert_eq!(legacy.text, "Reply");
        let quote = legacy.quote.unwrap();
        assert_eq!(quote.target.message_id, msg_id);
        assert_eq!(quote.target.server_id, srv_id);
        xmls.push(quote.xml);
    }
    assert_eq!(xmls[1], xmls[0]);
    assert_eq!(xmls[2], xmls[0]);

    // Delete the original row, then confirm single-ID replays still match their exact request
    // and reject mismatched shapes on the same idempotency key.
    let source = source_message_id(&msg_id).unwrap();
    let db = open_message_db(&core, &source);
    db.execute(
        &format!("DELETE FROM {} WHERE local_id=?1", source.table),
        [&source.local_id],
    )
    .unwrap();
    drop(db);

    assert_eq!(
        core.send_quoted_text("one", "compat-msg", PEER, "Reply", msg_only.clone())
            .await
            .unwrap()
            .id,
        msg_intent.id
    );
    assert_eq!(
        core.send_quoted_text("one", "compat-srv", PEER, "Reply", srv_only.clone())
            .await
            .unwrap()
            .id,
        srv_intent.id
    );
    for (key, wrong_ref) in [
        ("compat-msg", target.clone()),
        ("compat-msg", srv_only.clone()),
        ("compat-srv", target.clone()),
        ("compat-srv", msg_only),
    ] {
        let err = core
            .send_quoted_text("one", key, PEER, "Reply", wrong_ref)
            .await
            .unwrap_err();
        assert!(codes::IDEMPOTENCY_CONFLICT.is(&err), "{key}: {err:#}");
    }
}

#[tokio::test]
async fn single_id_media_batch_plan_strips_quote_and_keeps_media_quote() {
    let (_dir, core, _upstream) = managed_reply_core();
    core.stopping.store(true, Ordering::SeqCst);
    let target = seed_message(
        &core,
        PEER,
        1,
        "batch single-id target",
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-batch-single-id",
    );
    let src_a = core
        .upload_source("one", "a.png", "image/png", &png(32))
        .unwrap();
    let src_b = core
        .upload_source("one", "b.png", "image/png", &png(40))
        .unwrap();
    let batch_job = core
        .send_media_batch(
            "one",
            "batch-srv-only-plan-check",
            MediaBatchSendRequest {
                kind: MediaBatchSendKind::MediaBatch,
                thread_id: PEER.into(),
                as_set: Some(false),
                quote: Some(QuoteSendReference {
                    message_id: None,
                    server_id: target.server_id,
                    partial: None,
                }),
                items: vec![
                    MediaBatchItem {
                        kind: MediaKind::Image,
                        source_id: src_a.id,
                        standard_source_id: None,
                        thumbnail_source_id: None,
                        play_seconds: None,
                        video_quality: None,
                        image_quality: None,
                    },
                    MediaBatchItem {
                        kind: MediaKind::Image,
                        source_id: src_b.id,
                        standard_source_id: None,
                        thumbnail_source_id: None,
                        play_seconds: None,
                        video_quality: None,
                        image_quality: None,
                    },
                ],
            },
        )
        .await
        .unwrap();
    assert_quote_only_in_plan(&core, &batch_job.id);
}
