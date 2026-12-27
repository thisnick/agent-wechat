use super::encrypted_roundtrip::{add, state};
use super::*;
fn fixture() -> (tempfile::TempDir, Arc<Store>, Arc<Core>) {
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store.clone(), None).unwrap();
    core.test_managed_profile("one", &state()).unwrap();
    (temporary, store, core)
}
fn voice(server: u64) -> SyncCommand {
    add(
        34,
        "peer",
        "synthetic_self",
        b"<msg><voicemsg length='32' voicelength='1000'/></msg>",
        server,
        100,
    )
}
#[test]
fn received_media_uses_each_advertised_variant_size_and_keeps_thumbnails_automatic() {
    let (_temporary, store, core) = fixture();
    store
        .set_account_settings(
            "one",
            &wechat_store::AccountSettings {
                auto_download_max_bytes: 100,
            },
        )
        .unwrap();
    for (server, kind, content, expected) in [
            (300, 3, "<msg><img aeskey='09090909090909090909090909090909' cdnmidimgurl='synthetic-standard' length='100' cdnbigimgurl='synthetic-original' hdlength='101' cdnthumburl='synthetic-thumb' cdnthumbaeskey='09090909090909090909090909090909'/></msg>", vec!["standard", "thumbnail"]),
            (301, 43, "<msg><videomsg aeskey='09090909090909090909090909090909' cdnvideourl='synthetic-video' length='100' cdnrawvideourl='synthetic-original-video' cdnrawvideoaeskey='09090909090909090909090909090909' rawlength='101' cdnthumburl='synthetic-video-thumb' cdnthumbaeskey='09090909090909090909090909090909'/></msg>", vec!["normal", "thumbnail"]),
            (302, 49, "<msg><appmsg><title>small.txt</title><type>6</type><appattach><totallen>80</totallen><cdnattachurl>synthetic-file</cdnattachurl><aeskey>09090909090909090909090909090909</aeskey></appattach></appmsg></msg>", vec!["original"]),
            (303, 3, "<msg><img aeskey='09090909090909090909090909090909' cdnmidimgurl='unknown-standard' cdnbigimgurl='unknown-original' cdnthumburl='unknown-thumb' cdnthumbaeskey='09090909090909090909090909090909'/></msg>", vec!["thumbnail"]),
            (304, 49, "<msg><appmsg><title>unknown.txt</title><type>6</type><appattach><cdnattachurl>unknown-file</cdnattachurl><aeskey>09090909090909090909090909090909</aeskey></appattach></appmsg></msg>", vec![]),
            (305, 3, "<msg><img aeskey='09090909090909090909090909090909' cdnbigimgurl='small-original' hdlength='100'/></msg>", vec!["original"]),
            (306, 43, "<msg><videomsg cdnrawvideourl='small-original-video' cdnrawvideoaeskey='09090909090909090909090909090909' rawlength='100'/></msg>", vec!["original"]),
        ] {
            core.apply_received_sync_command("one", &add(kind, "peer", "synthetic_self", content.as_bytes(), server, 100), &format!("media-{server}"), "live").unwrap();
            let mut qualities = store.runtime_prefix("one", "received-media:", 100).unwrap().iter().filter_map(|(_, bytes)| {
                let pending: Value = serde_json::from_slice(bytes).unwrap();
                let id = pending["request"]["assetId"].as_str().unwrap();
                let asset = core.media_asset("one", id).unwrap();
                let message = core.message("one", asset.message_id.as_deref().unwrap()).unwrap();
                (message["serverId"].as_str().and_then(|id| id.parse::<u64>().ok()) == Some(server)).then(|| pending["request"]["quality"].as_str().unwrap().to_owned())
            }).collect::<Vec<_>>();
            qualities.sort();
            let mut expected = expected;
            expected.sort();
            assert_eq!(qualities, expected, "server {server}");
        }
    assert!(store.queued_media_jobs("one").unwrap().is_empty());
}
#[test]
fn lowering_the_limit_before_admission_prevents_a_pending_automatic_transfer() {
    let (_temporary, store, core) = fixture();
    core.apply_received_sync_command("one", &add(3, "peer", "synthetic_self", b"<msg><img aeskey='09090909090909090909090909090909' cdnmidimgurl='synthetic-standard' length='100'/></msg>", 300, 100), "lower-limit", "live").unwrap();
    assert_eq!(
        store
            .runtime_prefix("one", "received-media:", 100)
            .unwrap()
            .len(),
        1
    );
    store
        .set_account_settings(
            "one",
            &wechat_store::AccountSettings {
                auto_download_max_bytes: 0,
            },
        )
        .unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .put_runtime(
            "one",
            "validated-generation",
            core.ownership_generation.as_bytes(),
        )
        .unwrap();
    assert_eq!(core.admit_received_media("one").unwrap(), 0);
    assert!(store
        .runtime_prefix("one", "received-media:", 100)
        .unwrap()
        .is_empty());
    assert!(store.queued_media_jobs("one").unwrap().is_empty());
}
#[test]
fn received_voice_queues_one_bound_playback_download_without_a_client() {
    let (_temporary, store, core) = fixture();
    core.apply_received_sync_command("one", &voice(200), "voice-first", "live")
        .unwrap();
    core.apply_received_sync_command("one", &voice(200), "voice-replay", "catchup")
        .unwrap();
    let queued = store.runtime_prefix("one", "received-voice:", 100).unwrap();
    assert_eq!(queued.len(), 1);
    let value: Value = serde_json::from_slice(&queued[0].1).unwrap();
    assert_eq!(value["request"]["quality"], "normal");
    let id = value["request"]["assetId"].as_str().unwrap();
    let asset = core.media_asset("one", id).unwrap();
    assert_eq!(asset.kind, crate::MediaKind::Voice);
    assert_eq!(asset.variant, crate::MediaVariant::Normal);
    assert!(store.queued_media_jobs("one").unwrap().is_empty());
}
#[test]
fn local_repair_profile_import_and_non_voice_messages_do_not_queue_network_work() {
    let (_temporary, store, core) = fixture();
    core.apply_sync_command("one", &voice(200), "voice-repair", "live")
        .unwrap();
    core.apply_received_sync_command("one", &voice(201), "voice-import", "profile_import")
        .unwrap();
    core.apply_received_sync_command(
        "one",
        &add(1, "peer", "synthetic_self", b"Text", 202, 100),
        "text",
        "live",
    )
    .unwrap();
    assert!(store
        .runtime_prefix("one", "received-voice:", 100)
        .unwrap()
        .is_empty());
}
#[test]
fn automatic_voice_queue_survives_restart_and_cancelled_jobs_are_not_restarted() {
    let (temporary, store, core) = fixture();
    core.apply_received_sync_command("one", &voice(200), "voice-first", "live")
        .unwrap();
    let queued = store.runtime_prefix("one", "received-voice:", 100).unwrap();
    let value: Value = serde_json::from_slice(&queued[0].1).unwrap();
    let asset = value["request"]["assetId"].as_str().unwrap().to_owned();
    let key = format!("download:{asset}");
    let (mut row, _) = store
        .create_media_job(
            "one",
            "cancelled-voice",
            &key,
            &format!("{:x}", Sha256::digest(asset.as_bytes())),
            "download",
            &json!({"assetId":asset}),
            b"",
        )
        .unwrap();
    row.state = "cancelled".into();
    row.cancel_requested = true;
    store.save_media_job("one", &row).unwrap();
    drop(core);
    drop(store);
    let reopened = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    let core = Core::new(reopened.clone(), None).unwrap();
    assert_eq!(
        reopened
            .runtime_prefix("one", "received-voice:", 100)
            .unwrap()
            .len(),
        1
    );
    reopened
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    reopened
        .put_runtime(
            "one",
            "validated-generation",
            core.ownership_generation.as_bytes(),
        )
        .unwrap();
    assert_eq!(core.admit_received_media("one").unwrap(), 1);
    assert_eq!(
        core.sync_counts()
            .get(&crate::SyncWork::AutoDownloadAdmitted)
            .copied(),
        Some(1)
    );
    assert!(reopened.queued_media_jobs("one").unwrap().is_empty());
    assert_eq!(
        reopened.media_job("one", "cancelled-voice").unwrap().state,
        "cancelled"
    );
    assert!(reopened
        .runtime_prefix("one", "received-voice:", 100)
        .unwrap()
        .is_empty());
}
#[tokio::test]
async fn automatic_voice_waits_for_queue_capacity_and_keeps_the_pending_receipt() {
    let (_temporary, store, core) = fixture();
    core.apply_received_sync_command("one", &voice(200), "voice-first", "live")
        .unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .put_runtime(
            "one",
            "validated-generation",
            core.ownership_generation.as_bytes(),
        )
        .unwrap();
    for index in 0..100 {
        store
            .create_media_job(
                "one",
                &format!("full-{index}"),
                &format!("full-{index}"),
                &"0".repeat(64),
                "download",
                &Value::Null,
                b"",
            )
            .unwrap();
    }
    assert_eq!(core.admit_received_media("one").unwrap(), 0);
    assert_eq!(
        store
            .runtime_prefix("one", "received-voice:", 100)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(store.queued_media_jobs("one").unwrap().len(), 100);
}
#[tokio::test]
async fn automatic_downloads_leave_half_the_queue_to_others() {
    let (_temporary, store, core) = fixture();
    core.apply_received_sync_command("one", &voice(200), "voice-first", "live")
        .unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    let generation = core.ownership_generation.as_bytes();
    store
        .put_runtime("one", "validated-generation", generation)
        .unwrap();
    let queue = |index: usize| {
        let (id, hash) = (format!("waiting-{index}"), "0".repeat(64));
        let created = store.create_media_job("one", &id, &id, &hash, "download", &Value::Null, b"");
        created.unwrap().0
    };
    let mut waiting: Vec<_> = (0..50).map(queue).collect();
    assert_eq!(core.admit_received_media("one").unwrap(), 0);
    let pending = store.runtime_prefix("one", "received-voice:", 100).unwrap();
    assert_eq!(pending.len(), 1);
    // A request still joins, and the voice follows once fewer wait.
    waiting.push(queue(50));
    assert_eq!(core.admit_received_media("one").unwrap(), 0);
    for mut done in waiting.drain(..2) {
        done.state = "available".into();
        store.save_media_job("one", &done).unwrap();
    }
    assert_eq!(core.admit_received_media("one").unwrap(), 1);
    let pending = store.runtime_prefix("one", "received-voice:", 100).unwrap();
    assert!(pending.is_empty());
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_received_media_worker_takes_the_account_lock_only_when_media_is_queued() {
    let (_temporary, store, core) = fixture();
    let before = core.account_lock_acquisitions();
    for _ in 0..3 {
        core.received_media_pass("one").await;
    }
    let idle = core.account_lock_acquisitions_since(&before);
    let described = wechat_store::describe_counts(&idle);
    assert!(
        idle.is_empty(),
        "idle passes took the account lock: {described}"
    );
    core.apply_received_sync_command("one", &voice(200), "voice-first", "live")
        .unwrap();
    // Disconnected: the voice stays queued and passes take no lock.
    store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();
    let before = core.account_lock_acquisitions();
    core.received_media_pass("one").await;
    let waiting = core.account_lock_acquisitions_since(&before);
    let described = wechat_store::describe_counts(&waiting);
    assert!(
        waiting.is_empty(),
        "a disconnected pass took the lock: {described}"
    );
    let pending = store.runtime_prefix("one", "received-voice:", 100).unwrap();
    assert_eq!(pending.len(), 1);
    // Connected and validated: one pass takes the lock once and admits it.
    store.put_runtime("one", "desired", b"connected").unwrap();
    let generation = core.ownership_generation.as_bytes();
    store
        .put_runtime("one", "validated-generation", generation)
        .unwrap();
    let before = core.account_lock_acquisitions();
    core.received_media_pass("one").await;
    let admitted = core.account_lock_acquisitions_since(&before);
    let described = wechat_store::describe_counts(&admitted);
    // The transfer it starts runs on its own task and may take the lock too.
    let by_worker: u64 = admitted
        .iter()
        .filter(|(caller, _)| caller.file().ends_with("media_auto.rs"))
        .map(|(_, count)| count)
        .sum();
    assert_eq!(by_worker, 1, "{described}");
    let pending = store.runtime_prefix("one", "received-voice:", 100).unwrap();
    assert!(pending.is_empty());
}
#[test]
fn recalled_voice_and_disconnected_accounts_never_start_automatic_transfers() {
    let (_temporary, store, core) = fixture();
    core.apply_received_sync_command("one", &voice(200), "voice-first", "live")
        .unwrap();
    store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();
    assert_eq!(core.admit_received_media("one").unwrap(), 0);
    assert_eq!(
        store
            .runtime_prefix("one", "received-voice:", 100)
            .unwrap()
            .len(),
        1
    );
    core.apply_sync_command("one", &add(10002, "peer", "synthetic_self", b"<sysmsg type='revokemsg'><revokemsg><session>peer</session><msgid>12</msgid><newmsgid>200</newmsgid><replacemsg>Recalled</replacemsg><revoketime>0</revoketime></revokemsg></sysmsg>", 999, 110), "voice-recall", "live").unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .put_runtime(
            "one",
            "validated-generation",
            core.ownership_generation.as_bytes(),
        )
        .unwrap();
    for _ in 0..3 {
        assert_eq!(core.admit_received_media("one").unwrap(), 0);
    }
    assert!(store.queued_media_jobs("one").unwrap().is_empty());
    assert!(store
        .runtime_prefix("one", "received-voice:", 100)
        .unwrap()
        .is_empty());
}
#[test]
fn malformed_voice_metadata_does_not_block_projection_or_create_network_work() {
    let (_temporary, store, core) = fixture();
    core.apply_received_sync_command(
        "one",
        &add(
            34,
            "peer",
            "synthetic_self",
            b"<msg><voicemsg length='0'/></msg>",
            200,
            100,
        ),
        "bad-voice",
        "live",
    )
    .unwrap();
    assert!(store
        .runtime_prefix("one", "received-voice:", 100)
        .unwrap()
        .is_empty());
    assert!(store.runtime("one", "bad-voice").unwrap().is_some());
    assert_eq!(
        core.sync_counts()
            .get(&crate::SyncWork::AutoDownloadUnavailable)
            .copied(),
        Some(1)
    );
}
#[test]
fn streaming_voice_updates_in_place_from_endflag_zero_to_one_and_queues_on_completion() {
    let (_temporary, store, core) = fixture();
    // `add(34, ...)` includes inline SILK bytes; endflag=0 must not cache them into VoiceInfo.
    let partial = add(
        34,
        "peer",
        "synthetic_self",
        b"<msg><voicemsg voiceformat='4' length='6000' voicelength='1200' endflag='0'/></msg>",
        250,
        100,
    );
    core.apply_received_sync_command("one", &partial, "voice-stream-0", "live")
        .unwrap();
    // Streaming endflag=0 defers `message.committed`, queues no auto-download,
    // and exposes no downloadable assets yet.
    assert!(store
        .runtime_prefix("one", "received-voice:", 100)
        .unwrap()
        .is_empty());
    assert!(!store
        .events("one", 0, 200)
        .unwrap()
        .iter()
        .any(|e| e.kind == "message.committed"));
    let partial_msg_id = core.messages("one", "peer", Some(10), None).unwrap()["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["serverId"].as_str() == Some("250"))
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(core
        .media_assets("one", &partial_msg_id)
        .unwrap()
        .is_empty());

    let finalized = add(
            34,
            "peer",
            "synthetic_self",
            b"<msg><voicemsg voiceformat='4' length='18432' voicelength='3400' endflag='1' voiceurl='cdn-id' aeskey='0102030405060708090a0b0c0d0e0f10'/></msg>",
            250,
            102,
        );
    core.apply_received_sync_command("one", &finalized, "voice-stream-1", "live")
        .unwrap();
    let queued = store.runtime_prefix("one", "received-voice:", 100).unwrap();
    assert_eq!(queued.len(), 1);
    let value: Value = serde_json::from_slice(&queued[0].1).unwrap();
    let asset = core
        .media_asset("one", value["request"]["assetId"].as_str().unwrap())
        .unwrap();
    assert_eq!(asset.advertised_byte_length, Some(18432));
    let events = store.events("one", 0, 200).unwrap();
    assert!(events.iter().any(|e| e.kind == "message.committed"));
    assert!(events
        .iter()
        .any(|e| e.kind == "message.updated" && e.data["change"] == "voice_note_finished"));

    // Crash-recovery replay of the finalized receipt after message_0.db was updated
    // (with receipt missing but voice-updated marker present) must still succeed
    // without skipping as `message_already_in_profile`.
    store.clear_runtime("one", "voice-stream-1").unwrap();
    core.apply_received_sync_command("one", &finalized, "voice-stream-1", "live")
        .unwrap();
    assert!(store.runtime("one", "voice-stream-1").unwrap().is_some());
    assert!(store
        .runtime_prefix("one", "skipped-control:", 100)
        .unwrap()
        .is_empty());

    // Out-of-order replay of endflag=0 (even with origin="live") after endflag=1
    // must be a no-op and must not create a new deferral marker or hide finalized assets.
    core.apply_received_sync_command("one", &partial, "voice-stream-replay-0", "live")
        .unwrap();
    assert!(store
        .runtime_prefix("one", STREAMING_VOICE_PREFIX, 100)
        .unwrap()
        .is_empty());
    assert_eq!(
        core.media_assets("one", asset.message_id.as_deref().unwrap())
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        store
            .runtime_prefix("one", "received-voice:", 100)
            .unwrap()
            .len(),
        1
    );
    let source = crate::source_message_id(asset.message_id.as_deref().unwrap()).unwrap();
    let stored = core
        .profile_reader("one")
        .unwrap()
        .message(&source, Some("synthetic_self"))
        .unwrap();
    assert!(stored
        .content
        .text
        .as_deref()
        .unwrap()
        .contains("length='18432'"));
}

#[test]
fn stale_streaming_voice_settles_after_bounded_delay_and_old_catchup_commits_immediately() {
    let (_temporary, store, core) = fixture();
    // Live streaming voice whose final endflag="1" never arrives.
    let stalled = add(
        34,
        "peer",
        "synthetic_self",
        b"<msg><voicemsg voiceformat='4' length='4096' voicelength='1500' endflag='0'/></msg>",
        260,
        100,
    );
    core.apply_received_sync_command("one", &stalled, "voice-stalled-0", "live")
        .unwrap();
    let now = chrono::Utc::now().timestamp();
    assert_eq!(core.settle_stale_streaming_voices("one", now).unwrap(), 0);
    assert!(!store
        .events("one", 0, 200)
        .unwrap()
        .iter()
        .any(|e| e.kind == "message.committed"));

    // If the profile is temporarily unreadable when the settle window expires,
    // the marker must be retained and retried once readable again.
    let profile_root = store.account("one").unwrap().profile_path;
    let hidden = profile_root.with_extension("away");
    std::fs::rename(&profile_root, &hidden).unwrap();
    core.profile_readers.lock().unwrap().remove("one");
    assert_eq!(
        core.settle_stale_streaming_voices("one", now + STREAMING_VOICE_SETTLE_SECS + 1)
            .unwrap(),
        0
    );
    assert_eq!(
        store
            .runtime_prefix("one", STREAMING_VOICE_PREFIX, 100)
            .unwrap()
            .len(),
        1
    );
    assert!(!store
        .events("one", 0, 200)
        .unwrap()
        .iter()
        .any(|e| e.kind == "message.committed"));
    std::fs::rename(&hidden, &profile_root).unwrap();
    core.profile_readers.lock().unwrap().remove("one");

    // Once the profile is readable and the bounded 90-second window passes,
    // settlement emits `message.committed`, queues auto-download, exposes
    // pending assets, and removes the marker.
    assert_eq!(
        core.settle_stale_streaming_voices("one", now + STREAMING_VOICE_SETTLE_SECS + 1)
            .unwrap(),
        1
    );
    assert!(store
        .events("one", 0, 200)
        .unwrap()
        .iter()
        .any(|e| e.kind == "message.committed"));
    let queued = store.runtime_prefix("one", "received-voice:", 100).unwrap();
    assert_eq!(queued.len(), 1);
    let msg_id = core.messages("one", "peer", Some(10), None).unwrap()["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["serverId"].as_str() == Some("260"))
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let assets = core.media_assets("one", &msg_id).unwrap();
    assert_eq!(assets.len(), 2);
    assert!(assets.iter().all(|a| a.state == "pending"));
    assert!(store
        .runtime_prefix("one", STREAMING_VOICE_PREFIX, 100)
        .unwrap()
        .is_empty());

    // A zero-length stalled streaming voice settles cleanly with message.committed and no assets.
    let zero_stalled = add(
        34,
        "peer",
        "synthetic_self",
        b"<msg><voicemsg voiceformat='4' length='0' voicelength='0' endflag='0'/></msg>",
        261,
        101,
    );
    core.apply_received_sync_command("one", &zero_stalled, "voice-stalled-zero", "live")
        .unwrap();
    assert_eq!(
        core.settle_stale_streaming_voices("one", now + STREAMING_VOICE_SETTLE_SECS + 1)
            .unwrap(),
        1
    );
    let zero_msg_id = core.messages("one", "peer", Some(10), None).unwrap()["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["serverId"].as_str() == Some("261"))
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(core.media_assets("one", &zero_msg_id).unwrap().is_empty());

    // An already-old endflag="0" message arriving on catchup commits immediately without waiting.
    let old_catchup = add(
        34,
        "peer",
        "synthetic_self",
        b"<msg><voicemsg voiceformat='4' length='2048' voicelength='900' endflag='0'/></msg>",
        262,
        102,
    );
    core.apply_received_sync_command("one", &old_catchup, "voice-old-catchup", "catchup")
        .unwrap();
    assert!(store
        .runtime_prefix("one", STREAMING_VOICE_PREFIX, 100)
        .unwrap()
        .is_empty());
    let catchup_msg_id = core.messages("one", "peer", Some(10), None).unwrap()["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["serverId"].as_str() == Some("262"))
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(store
        .events("one", 0, 200)
        .unwrap()
        .iter()
        .any(|e| e.kind == "message.committed"
            && e.data["messageId"].as_str() == Some(catchup_msg_id.as_str())));
    assert_eq!(core.media_assets("one", &catchup_msg_id).unwrap().len(), 2);
}

#[test]
fn incoming_contact_cards_project_across_types_and_reconcile_server_rewritten_echoes() {
    let (_dir, store, core) = fixture();
    // Direct type 42 personal card
    let dm_card = add(
            42,
            "peer",
            "synthetic_self",
            b"<msg username=\"v3_tok@stranger\" nickname=\"Lin Mei\" city=\"San Francisco\" province=\"California\" antispamticket=\"v4_ticket@stranger\" scene=\"17\" />",
            301,
            1000,
        );
    core.apply_received_sync_command("one", &dm_card, "card-dm-42", "live")
        .unwrap();

    // Group type 42 Official Account card with sender:\n envelope
    let group_card = add(
            42,
            "room@chatroom",
            "synthetic_self",
            b"peer:\n<msg username=\"gh_example\" nickname=\"Example News\" certflag=\"24\" certinfo=\"Official updates\" />",
            302,
            1001,
        );
    core.apply_received_sync_command("one", &group_card, "card-group-42", "live")
        .unwrap();

    // Direct type 66 (WeCom) and type 67 (Customer Support) cards
    let wecom_card = add(
        66,
        "peer",
        "synthetic_self",
        b"<msg username=\"worker@openim\" nickname=\"Chen Wei\" openimdesc=\"Acme Corp\" />",
        303,
        1002,
    );
    core.apply_received_sync_command("one", &wecom_card, "card-dm-66", "live")
        .unwrap();
    let cs_card = add(
            67,
            "peer",
            "synthetic_self",
            b"<msg username=\"support@kefu.openim\" nickname=\"Support Desk\" openimdesc=\"Acme Support\" />",
            304,
            1003,
        );
    core.apply_received_sync_command("one", &cs_card, "card-dm-67", "live")
        .unwrap();

    let dm_items = core.messages("one", "peer", Some(20), None).unwrap()["items"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(dm_items.len(), 3);
    assert!(dm_items
        .iter()
        .any(|m| m["serverId"] == "301" && m["summary"]["cardKind"] == "personal"));
    assert!(dm_items
        .iter()
        .any(|m| m["serverId"] == "303" && m["summary"]["cardKind"] == "wecom"));
    assert!(dm_items
        .iter()
        .any(|m| m["serverId"] == "304" && m["summary"]["cardKind"] == "customer_support"));

    let group_items = core
        .messages("one", "room@chatroom", Some(20), None)
        .unwrap()["items"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(group_items.len(), 1);
    assert_eq!(group_items[0]["summary"]["cardKind"], "official_account");
    assert_eq!(group_items[0]["summary"]["nickname"], "Example News");

    // Send-then-sync-echo reconciliation: locally projected outgoing card XML followed by
    // a server-rewritten NewSync echo (dropping <?xml ...?> and rewriting username/ticket)
    // must reconcile cleanly instead of stalling sync with message_identity_conflict.
    let local_xml = "<?xml version=\"1.0\"?>\n<msg username=\"wxid_friend\" nickname=\"Alice\" antispamticket=\"\" scene=\"17\" />";
    core.project_accepted_media(
        "one",
        "peer",
        42,
        local_xml,
        "[Contact card] Alice",
        1010,
        "305",
        "send-card-305",
    )
    .unwrap();
    let echoed_card = add(
            42,
            "synthetic_self",
            "peer",
            b"<msg username=\"v3_echoed@stranger\" nickname=\"Alice\" antispamticket=\"v4_echoed@stranger\" scene=\"17\" />",
            305,
            1010,
        );
    core.apply_received_sync_command("one", &echoed_card, "card-echo-305", "live")
        .unwrap();
    assert!(store.pending_sync("one").unwrap().is_empty());

    // Mismatched cards with the same identity tuple must still fail with
    // message_identity_conflict (different nickname or different non-stranger username).
    let wrong_nick = add(
            42,
            "synthetic_self",
            "peer",
            b"<msg username=\"v3_other@stranger\" nickname=\"Bob\" antispamticket=\"v4_other@stranger\" scene=\"17\" />",
            305,
            1010,
        );
    let err = core
        .apply_received_sync_command("one", &wrong_nick, "card-echo-305-bad-nick", "live")
        .unwrap_err();
    assert!(
        err.to_string().contains("message_identity_conflict"),
        "unexpected error: {err:#}"
    );

    let wrong_user = add(
        42,
        "synthetic_self",
        "peer",
        b"<msg username=\"wxid_other\" nickname=\"Alice\" antispamticket=\"\" scene=\"17\" />",
        305,
        1010,
    );
    let err = core
        .apply_received_sync_command("one", &wrong_user, "card-echo-305-bad-user", "live")
        .unwrap_err();
    assert!(
        err.to_string().contains("message_identity_conflict"),
        "unexpected error: {err:#}"
    );
}
