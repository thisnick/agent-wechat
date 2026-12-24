//! Media and stickers queued while the account was disconnected, and sent after
//! it reconnected.
use super::*;

const QUEUED: u32 = 1_700_000_000;

/// Change the sealed plan of a queued job as if it was queued at `QUEUED`.
fn queue_long_ago(core: &Core, id: &str) {
    change_plan(core, id, |plan| {
        plan["created_at"] = QUEUED.into();
        if plan.get("cache_month").is_some() {
            plan["cache_month"] = "2023-11".into();
        }
    });
}

fn change_plan(core: &Core, id: &str, change: impl FnOnce(&mut serde_json::Value)) {
    let name = format!("media-job:{id}");
    let mut row = core.store.media_job("one", id).unwrap();
    let mut plan = sealed_plan(core, id);
    change(&mut plan);
    row.payload = core
        .vault
        .seal("one", &name, &serde_json::to_vec(&plan).unwrap())
        .unwrap();
    core.store.save_media_job("one", &row).unwrap();
}

fn sealed_plan(core: &Core, id: &str) -> serde_json::Value {
    let row = core.store.media_job("one", id).unwrap();
    let name = format!("media-job:{id}");
    let plan = core.vault.open_record("one", &name, &row.payload).unwrap();
    serde_json::from_slice(&plan).unwrap()
}

#[tokio::test]
async fn a_queued_photo_gets_the_time_it_is_sent() {
    let (_dir, core, _upstream) = managed_reply_core();
    let photo = core
        .upload_source("one", "photo.png", "image/png", &png(64))
        .unwrap();
    let request = MediaSendRequest {
        thread_id: PEER.into(),
        kind: MediaKind::Image,
        source_id: photo.id,
        standard_source_id: None,
        thumbnail_source_id: None,
        play_seconds: None,
        duration_ms: None,
        video_quality: None,
        image_quality: None,
        quote: None,
    };
    let guard = core.lock_account("one").await.unwrap();
    let job = core.send_media("one", "waited", request).await.unwrap();
    queue_long_ago(&core, &job.id);
    let started = i64::from(wechat_protocol::wire::unix_time().unwrap());
    drop(guard);

    let done = wait_job_done(&core, &job.id).await;
    assert_eq!(done.state, "accepted", "{done:?}");
    let id = done.result["messageIds"][0].as_str().unwrap();
    let source = source_message_id(id).unwrap();
    let row = core.profile_reader("one").unwrap().message(&source, None);
    let time = row.unwrap().create_time;
    assert!(time >= started, "{time}");
    assert_eq!(sealed_plan(&core, &job.id)["created_at"], time);
}

#[tokio::test]
async fn a_queued_sticker_gets_the_time_it_is_sent() {
    let upstream = Arc::new(ShortLinkFallbackUpstream {
        calls: Arc::new(AtomicUsize::new(0)),
    });
    let (_dir, core) = managed_reply_core_with(Arc::new(upstream));
    let sticker_id = save_sticker(&core);
    let request = StickerSendRequest {
        kind: StickerSendKind::Sticker,
        thread_id: PEER.into(),
        source: StickerSendSource::Saved { sticker_id },
        quote: None,
    };
    let guard = core.lock_account("one").await.unwrap();
    let job = core.send_sticker("one", "waited", request).unwrap();
    queue_long_ago(&core, &job.id);
    let started = wechat_protocol::wire::unix_time().unwrap();
    drop(guard);

    // The submission has no answer; the saved plan has the time it started.
    wait_job_done(&core, &job.id).await;
    let plan = sealed_plan(&core, &job.id);
    assert_eq!(plan["submitted"], true);
    assert!(plan["created_at"].as_u64().unwrap() >= u64::from(started));
    assert_ne!(plan["cache_month"], "2023-11");
}

#[tokio::test]
async fn a_sticker_that_is_partly_sent_keeps_its_time() {
    let upstream = Arc::new(ShortLinkFallbackUpstream {
        calls: Arc::new(AtomicUsize::new(0)),
    });
    let (_dir, core) = managed_reply_core_with(Arc::new(upstream));
    let sticker_id = save_sticker(&core);
    let request = StickerSendRequest {
        kind: StickerSendKind::Sticker,
        thread_id: PEER.into(),
        source: StickerSendSource::Saved { sticker_id },
        quote: None,
    };
    let guard = core.lock_account("one").await.unwrap();
    let job = core.send_sticker("one", "partly-sent", request).unwrap();
    queue_long_ago(&core, &job.id);
    change_plan(&core, &job.id, |plan| plan["offset"] = 1.into());
    drop(guard);

    wait_job_done(&core, &job.id).await;
    let plan = sealed_plan(&core, &job.id);
    assert_eq!(plan["submitted"], true);
    assert_eq!(plan["created_at"], QUEUED);
}

#[test]
fn only_a_send_that_has_not_started_takes_the_new_time() {
    const LARGE: usize = MAX_ORDINARY_SOURCE_BYTES + 1;
    let mut plan = tests::file_plan();
    assert!(plan.start_at(456, 1).unwrap());
    assert_eq!(plan.created_at, 456);
    assert_eq!(plan.client_id, "persisted-client-id");
    assert!(!plan.start_at(456, 1).unwrap());

    // The IDs of a large file contain the time.
    let mut plan = tests::file_plan();
    initialize_file_upload_ids(&mut plan, LARGE).unwrap();
    assert!(plan.start_at(456, LARGE).unwrap());
    let progress = plan.file_upload_progress_id.clone().unwrap();
    assert!(progress.starts_with("filehelper_456_"), "{progress}");
    assert_eq!(plan.client_id, format!("{progress}_xwechat_1"));

    // An item of a set expires 14 days after its message time.
    let set = wechat_protocol::media_send::MediaGroup::new(uuid::Uuid::new_v4(), 3).unwrap();
    let mut item = tests::file_plan();
    item.media_group = Some(set.with_media_expire_at(1));
    assert!(item.start_at(456, 1).unwrap());
    let expires = item.media_group.unwrap().media_expire_at();
    assert_eq!(expires, Some(456 + 14 * 86_400));

    // Keys and encoded notes don't contain the time; a submitted note does.
    let mut voice = tests::file_plan();
    voice.voice.push(VoicePart {
        client_id: "note".into(),
        encoded: vec![1],
        duration_ms: 1_000,
        status: "prepared".into(),
        server_id: None,
    });
    assert!(voice.start_at(456, 1).unwrap());
    for status in ["submitting", "accepted"] {
        voice.voice[0].status = status.into();
        assert!(!voice.start_at(789, 1).unwrap(), "{status}");
    }

    plan.reservation = Some(tests::reservation());
    let started = serde_json::to_value(&plan).unwrap();
    assert!(!plan.start_at(789, LARGE).unwrap());
    assert_eq!(serde_json::to_value(&plan).unwrap(), started);
}
