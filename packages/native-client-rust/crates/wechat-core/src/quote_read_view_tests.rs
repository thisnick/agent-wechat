//! Count-based tests for owned-reader and read-view quote resolution across text, sticker,
//! photo, video, voice, and media batch replies: no profile copies on owned profiles, no
//! `profile_busy` during concurrent writes, no waiting behind uploads, replay-first when
//! targets disappear, and single-open unowned fallback.
use super::*;
use crate::downloads::MSG_TYPE_TEXT;
use std::sync::mpsc;

const SYNTHETIC_VIDEO: &[u8] = b"\0\0\0\x18ftypisomsynthetic-video";

fn synthetic_wav() -> Vec<u8> {
    let samples = 1600usize;
    let data_bytes = (samples * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&16_000u32.to_le_bytes());
    wav.extend_from_slice(&32_000u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    wav.resize(44 + data_bytes as usize, 0);
    wav
}

fn snapshot_opens(core: &Core) -> usize {
    core.profile_snapshot_opens.load(Ordering::Relaxed)
}

fn seed_saved_sticker(core: &Core) -> String {
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let identity = core.profile_identity("one").unwrap();
    let options = core.write_options("one", "seed-read-view-sticker").unwrap();
    let sticker_id = format!("{:x}", Md5::digest(GIF));
    wechat_profile::apply_saved_sticker_cache(
        &location,
        identity.uin,
        &identity.username,
        &sticker_id,
        GIF,
        &options,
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
        &options,
    )
    .unwrap();
    sticker_id
}

fn video_request(
    source_id: String,
    thumb_id: String,
    quote: QuoteSendReference,
) -> MediaSendRequest {
    MediaSendRequest {
        thread_id: PEER.into(),
        kind: MediaKind::Video,
        source_id,
        standard_source_id: None,
        thumbnail_source_id: Some(thumb_id),
        play_seconds: Some(3),
        duration_ms: None,
        video_quality: None,
        image_quality: None,
        quote: Some(quote),
    }
}

fn voice_request(source_id: String, quote: QuoteSendReference) -> MediaSendRequest {
    MediaSendRequest {
        thread_id: PEER.into(),
        kind: MediaKind::Voice,
        source_id,
        standard_source_id: None,
        thumbnail_source_id: None,
        play_seconds: None,
        duration_ms: Some(1000),
        video_quality: None,
        image_quality: None,
        quote: Some(quote),
    }
}

fn batch_request(
    first_source: String,
    second_source: String,
    quote: Option<QuoteSendReference>,
) -> MediaBatchSendRequest {
    MediaBatchSendRequest {
        kind: MediaBatchSendKind::MediaBatch,
        thread_id: PEER.into(),
        as_set: Some(false),
        quote,
        items: vec![
            MediaBatchItem {
                kind: MediaKind::Image,
                source_id: first_source,
                standard_source_id: None,
                thumbnail_source_id: None,
                play_seconds: None,
                video_quality: None,
                image_quality: None,
            },
            MediaBatchItem {
                kind: MediaKind::Image,
                source_id: second_source,
                standard_source_id: None,
                thumbnail_source_id: None,
                play_seconds: None,
                video_quality: None,
                image_quality: None,
            },
        ],
    }
}

fn delete_message_row(core: &Core, dir: &tempfile::TempDir, message_id: &str) {
    use base64::Engine;
    let source = source_message_id(message_id).unwrap();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let exported = dir.path().join("data").join("delete-row-keys.json");
    if !exported.exists() {
        keys.write_new(&exported).unwrap();
    }
    let value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&exported).unwrap()).unwrap();
    let encoded = value["databases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["relativePath"] == source.database)
        .unwrap()["rawPageKeyBase64"]
        .as_str()
        .unwrap();
    let raw = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .unwrap();
    let hex: String = raw.iter().map(|byte| format!("{byte:02x}")).collect();
    let db = rusqlite::Connection::open(location.root().join("db_storage").join(&source.database))
        .unwrap();
    db.execute_batch(&format!(
        "PRAGMA key=\"x'{hex}'\";PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;"
    ))
    .unwrap();
    let deleted = db
        .execute(
            &format!("DELETE FROM {} WHERE local_id=?1", source.table),
            [source.local_id.parse::<i64>().unwrap()],
        )
        .unwrap();
    assert_eq!(deleted, 1);
}

struct FixtureSources {
    photo_a: String,
    photo_b: String,
    video: String,
    thumb: String,
    voice: String,
}

fn upload_fixture_sources(core: &Core) -> FixtureSources {
    FixtureSources {
        photo_a: core
            .upload_source("one", "a.png", "image/png", &png(32))
            .unwrap()
            .id,
        photo_b: core
            .upload_source("one", "b.png", "image/png", &png(32))
            .unwrap()
            .id,
        video: core
            .upload_source("one", "clip.mp4", "video/mp4", SYNTHETIC_VIDEO)
            .unwrap()
            .id,
        thumb: core
            .upload_source("one", "thumb.jpg", "image/jpeg", &jpeg(32))
            .unwrap()
            .id,
        voice: core
            .upload_source("one", "note.wav", "audio/wav", &synthetic_wav())
            .unwrap()
            .id,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quoted_sends_on_owned_profile_never_copy_the_profile() {
    let (_dir, core, _upstream) = managed_reply_core();
    assert!(core.owns_profile("one").unwrap());
    core.store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();

    let target = seed_message(
        &core,
        PEER,
        MSG_TYPE_TEXT as u32,
        "owned profile target",
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-no-copy-target",
    );
    let sticker_id = seed_saved_sticker(&core);
    let src = upload_fixture_sources(&core);
    let before = snapshot_opens(&core);

    core.send_quoted_text("one", "no-copy-text", PEER, "text reply", target.clone())
        .await
        .unwrap();
    assert_eq!(
        snapshot_opens(&core),
        before,
        "quoted text copied the profile"
    );

    core.stickers("one")
        .unwrap()
        .send(
            "no-copy-sticker",
            StickerSendRequest {
                kind: StickerSendKind::Sticker,
                thread_id: PEER.into(),
                source: StickerSendSource::Saved { sticker_id },
                quote: Some(target.clone()),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        snapshot_opens(&core),
        before,
        "quoted sticker copied the profile"
    );

    core.send_media(
        "one",
        "no-copy-photo",
        quoted_request(MediaKind::Image, src.photo_a.clone(), target.clone()),
    )
    .await
    .unwrap();
    assert_eq!(
        snapshot_opens(&core),
        before,
        "quoted photo copied the profile"
    );

    core.send_media(
        "one",
        "no-copy-video",
        video_request(src.video, src.thumb, target.clone()),
    )
    .await
    .unwrap();
    assert_eq!(
        snapshot_opens(&core),
        before,
        "quoted video copied the profile"
    );

    core.send_media(
        "one",
        "no-copy-voice",
        voice_request(src.voice, target.clone()),
    )
    .await
    .unwrap();
    assert_eq!(
        snapshot_opens(&core),
        before,
        "quoted voice copied the profile"
    );

    core.send_media_batch(
        "one",
        "no-copy-batch",
        batch_request(src.photo_a, src.photo_b, Some(target)),
    )
    .await
    .unwrap();
    assert_eq!(
        snapshot_opens(&core),
        before,
        "quoted batch copied the profile"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quoted_media_and_batch_replay_first_even_when_target_is_gone() {
    let (dir, core, _upstream) = managed_reply_core();
    core.store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();

    let recalled_target = seed_message(
        &core,
        PEER,
        MSG_TYPE_TEXT as u32,
        "soon recalled",
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-replay-recalled",
    );
    let deleted_target = seed_message(
        &core,
        PEER,
        MSG_TYPE_TEXT as u32,
        "soon deleted",
        QUOTED_CREATE_TIME + 5,
        "9000000000000000188",
        "seed-replay-deleted",
    );
    let src = upload_fixture_sources(&core);

    let photo_req = quoted_request(
        MediaKind::Image,
        src.photo_a.clone(),
        deleted_target.clone(),
    );
    let video_req = video_request(src.video, src.thumb, recalled_target.clone());
    let voice_req = voice_request(src.voice, deleted_target.clone());
    let batch_req = batch_request(src.photo_a, src.photo_b, Some(deleted_target.clone()));

    let photo_job = core
        .send_media("one", "replay-gone-photo", photo_req.clone())
        .await
        .unwrap();
    let video_job = core
        .send_media("one", "replay-gone-video", video_req.clone())
        .await
        .unwrap();
    let voice_job = core
        .send_media("one", "replay-gone-voice", voice_req.clone())
        .await
        .unwrap();
    let batch_job = core
        .send_media_batch("one", "replay-gone-batch", batch_req.clone())
        .await
        .unwrap();

    // Recall one target and physically delete the other from the official message database.
    recall_message(&core, PEER, QUOTED_SERVER_ID);
    delete_message_row(&core, &dir, deleted_target.message_id.as_deref().unwrap());

    let locks_before = core.account_lock_acquisitions();
    let copies_before = snapshot_opens(&core);

    for (key, req, expected_id) in [
        ("replay-gone-photo", photo_req.clone(), photo_job.id),
        ("replay-gone-video", video_req.clone(), video_job.id),
        ("replay-gone-voice", voice_req.clone(), voice_job.id),
    ] {
        assert_eq!(
            core.send_media("one", key, req).await.unwrap().id,
            expected_id
        );
    }
    assert_eq!(
        core.send_media_batch("one", "replay-gone-batch", batch_req.clone())
            .await
            .unwrap()
            .id,
        batch_job.id
    );
    assert!(
        core.account_lock_acquisitions_since(&locks_before)
            .is_empty(),
        "replaying an existing media/batch key must return before opening a read view"
    );
    assert_eq!(snapshot_opens(&core), copies_before);

    // A changed payload on the same key conflicts before reading the profile.
    let mut unquoted_photo = photo_req.clone();
    unquoted_photo.quote = None;
    let err = core
        .send_media("one", "replay-gone-photo", unquoted_photo)
        .await
        .unwrap_err();
    assert!(codes::IDEMPOTENCY_CONFLICT.is_in(&err), "{err:#}");

    let mut unquoted_batch = batch_req.clone();
    unquoted_batch.quote = None;
    let err = core
        .send_media_batch("one", "replay-gone-batch", unquoted_batch)
        .await
        .unwrap_err();
    assert!(codes::IDEMPOTENCY_CONFLICT.is_in(&err), "{err:#}");
    assert!(core
        .account_lock_acquisitions_since(&locks_before)
        .is_empty());

    // A fresh idempotency key still rejects the missing or recalled targets.
    let err = core
        .send_media("one", "fresh-gone-photo", photo_req)
        .await
        .unwrap_err();
    assert!(codes::QUOTE_TARGET_UNAVAILABLE.is_in(&err), "{err:#}");
    let err = core
        .send_media("one", "fresh-recalled-video", video_req)
        .await
        .unwrap_err();
    assert!(codes::MESSAGE_RECALLED.is_in(&err), "{err:#}");
    let err = core
        .send_media_batch("one", "fresh-gone-batch", batch_req)
        .await
        .unwrap_err();
    assert!(codes::QUOTE_TARGET_UNAVAILABLE.is_in(&err), "{err:#}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quoted_media_and_batch_wait_for_active_profile_write_without_profile_busy() {
    let (_dir, core, _upstream) = managed_reply_core();
    core.store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();

    let target = seed_message(
        &core,
        PEER,
        MSG_TYPE_TEXT as u32,
        "held-lock target",
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-held-lock-target",
    );
    let src = upload_fixture_sources(&core);
    let before = snapshot_opens(&core);

    // A writer holds the account lock and commits 40 profile rows while quoted media and
    // batch sends arrive. Without `core.read`, snapshot copying races the writes and fails
    // with `profile_busy`.
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let writes = Arc::new(AtomicUsize::new(0));
    let writer_core = core.clone();
    let writer_count = writes.clone();
    let writer = tokio::spawn(async move {
        let guard = writer_core.lock_account("one").await.unwrap();
        started_tx.send(()).unwrap();
        for n in 0..40u64 {
            let core_for_write = writer_core.clone();
            tokio::task::spawn_blocking(move || {
                seed_message(
                    &core_for_write,
                    PEER,
                    MSG_TYPE_TEXT as u32,
                    &format!("held-write-{n}"),
                    QUOTED_CREATE_TIME + 100 + n,
                    &(900_000_000_000_001_000u64 + n).to_string(),
                    &format!("held-write-receipt-{n}"),
                );
            })
            .await
            .unwrap();
            writer_count.fetch_add(1, Ordering::Release);
        }
        drop(guard);
    });

    started_rx.await.unwrap();
    tokio::try_join!(
        core.send_media(
            "one",
            "busy-held-photo",
            quoted_request(MediaKind::Image, src.photo_a.clone(), target.clone()),
        ),
        core.send_media_batch(
            "one",
            "busy-held-batch",
            batch_request(src.photo_a, src.photo_b, Some(target)),
        ),
    )
    .unwrap();
    writer.await.unwrap();
    assert_eq!(writes.load(Ordering::Acquire), 40);
    assert_eq!(snapshot_opens(&core), before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quoted_media_and_batch_never_return_profile_busy_during_interleaved_writes() {
    let (_dir, core, _upstream) = managed_reply_core();
    core.store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();

    let target = seed_message(
        &core,
        PEER,
        MSG_TYPE_TEXT as u32,
        "interleaved target",
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-interleaved-target",
    );
    let src = upload_fixture_sources(&core);
    let before = snapshot_opens(&core);

    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let done = Arc::new(AtomicBool::new(false));
    let writes = Arc::new(AtomicUsize::new(0));
    let writer_core = core.clone();
    let writer_done = done.clone();
    let writer_count = writes.clone();
    let writer = tokio::spawn(async move {
        let mut ready = Some(ready_tx);
        let mut seq = 0u64;
        while !writer_done.load(Ordering::Acquire) {
            let guard = writer_core.lock_account("one").await.unwrap();
            let core_for_write = writer_core.clone();
            tokio::task::spawn_blocking(move || {
                seed_message(
                    &core_for_write,
                    PEER,
                    MSG_TYPE_TEXT as u32,
                    &format!("interleaved-write-{seq}"),
                    QUOTED_CREATE_TIME + 500 + seq,
                    &(900_000_000_000_002_000u64 + seq).to_string(),
                    &format!("interleaved-write-receipt-{seq}"),
                );
            })
            .await
            .unwrap();
            drop(guard);
            writer_count.fetch_add(1, Ordering::Release);
            seq += 1;
            if let Some(tx) = ready.take() {
                tx.send(()).unwrap();
            }
            tokio::task::yield_now().await;
        }
    });

    ready_rx.await.unwrap();
    for index in 0..6 {
        core.send_media(
            "one",
            &format!("busy-photo-{index}"),
            quoted_request(MediaKind::Image, src.photo_a.clone(), target.clone()),
        )
        .await
        .unwrap();
        core.send_media(
            "one",
            &format!("busy-video-{index}"),
            video_request(src.video.clone(), src.thumb.clone(), target.clone()),
        )
        .await
        .unwrap();
        core.send_media(
            "one",
            &format!("busy-voice-{index}"),
            voice_request(src.voice.clone(), target.clone()),
        )
        .await
        .unwrap();
        core.send_media_batch(
            "one",
            &format!("busy-batch-{index}"),
            batch_request(
                src.photo_a.clone(),
                src.photo_b.clone(),
                Some(target.clone()),
            ),
        )
        .await
        .unwrap();
    }
    done.store(true, Ordering::Release);
    writer.await.unwrap();

    assert!(writes.load(Ordering::Acquire) >= 1);
    assert_eq!(snapshot_opens(&core), before);
}

struct HeldFirstUploadUpstream {
    inner: Arc<ReplyTestUpstream>,
    hold_next: AtomicBool,
    started: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    release: Mutex<Option<mpsc::Receiver<()>>>,
}

struct HeldFirstUploadTransport(Arc<HeldFirstUploadUpstream>);

impl HeldFirstUploadUpstream {
    fn wait_if_held(&self) {
        if self.hold_next.swap(false, Ordering::SeqCst) {
            if let Some(tx) = self.started.lock().unwrap().take() {
                let _ = tx.send(());
            }
            if let Some(rx) = self.release.lock().unwrap().take() {
                let _ = rx.recv();
            }
        }
    }
}

impl MediaTransport for HeldFirstUploadTransport {
    fn download(
        &self,
        descriptor: &MediaDescriptor,
        progress: crate::upstream::media::Progress<'_>,
    ) -> Result<DownloadedMedia> {
        ReplyTestTransport(self.0.inner.clone()).download(descriptor, progress)
    }

    fn download_to(
        &self,
        descriptor: &MediaDescriptor,
        progress: crate::upstream::media::Progress<'_>,
        sink: &mut (dyn std::io::Write + Send),
    ) -> Result<DownloadReceipt> {
        ReplyTestTransport(self.0.inner.clone()).download_to(descriptor, progress, sink)
    }

    fn upload(
        &self,
        prepared: &PreparedUpload,
        progress: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedMedia> {
        self.0.wait_if_held();
        ReplyTestTransport(self.0.inner.clone()).upload(prepared, progress)
    }

    fn upload_image(
        &self,
        prepared: &PreparedImageUpload,
        progress: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedImage> {
        self.0.wait_if_held();
        ReplyTestTransport(self.0.inner.clone()).upload_image(prepared, progress)
    }

    fn upload_standard_image(
        &self,
        prepared: &wechat_protocol::media::PreparedStandardImageUpload,
        progress: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedImage> {
        self.0.wait_if_held();
        ReplyTestTransport(self.0.inner.clone()).upload_standard_image(prepared, progress)
    }

    fn upload_video(
        &self,
        prepared: &PreparedVideoUpload,
        progress: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedVideo> {
        self.0.wait_if_held();
        ReplyTestTransport(self.0.inner.clone()).upload_video(prepared, progress)
    }
}

impl Upstream for Arc<HeldFirstUploadUpstream> {
    fn kind(&self) -> UpstreamKind {
        UpstreamKind::Native
    }

    fn media_transport_route(
        &self,
        state: &mut wechat_protocol::AccountState,
        route: Option<LargeCdnRoute>,
    ) -> Result<Box<dyn MediaTransport>> {
        let _ = (state, route);
        Ok(Box::new(HeldFirstUploadTransport(self.clone())))
    }

    fn submit_media(
        &self,
        state: &mut wechat_protocol::AccountState,
        submission: MediaSubmission<'_>,
    ) -> Result<MediaSendResult> {
        self.inner.submit_media(state, submission)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quoted_media_and_batch_do_not_wait_behind_an_in_flight_upload() {
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let held = Arc::new(HeldFirstUploadUpstream {
        inner: ReplyTestUpstream::new(),
        hold_next: AtomicBool::new(true),
        started: Mutex::new(Some(started_tx)),
        release: Mutex::new(Some(release_rx)),
    });
    let (_dir, core) = managed_reply_core_with(Arc::new(held));

    let target = seed_message(
        &core,
        PEER,
        MSG_TYPE_TEXT as u32,
        "target during upload",
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-upload-target",
    );
    let photo_a = core
        .upload_source("one", "a.png", "image/png", &png(48))
        .unwrap();
    let photo_b = core
        .upload_source("one", "b.png", "image/png", &png(48))
        .unwrap();
    let voice_src = core
        .upload_source("one", "note.wav", "audio/wav", &synthetic_wav())
        .unwrap();

    // Start an unquoted upload and wait until its CDN transfer is actively in flight.
    let mut plain_photo = quoted_request(MediaKind::Image, photo_a.id.clone(), target.clone());
    plain_photo.quote = None;
    let inflight = core
        .send_media("one", "inflight-photo", plain_photo)
        .await
        .unwrap();
    started_rx.await.unwrap();

    // Keep subsequent queued sends from running workers while proving their admission finishes
    // without waiting for the in-flight upload to release.
    core.store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();
    let before = snapshot_opens(&core);
    let quoted_photo = core
        .send_media(
            "one",
            "during-upload-photo",
            quoted_request(MediaKind::Image, photo_a.id.clone(), target.clone()),
        )
        .await
        .unwrap();
    let quoted_voice = core
        .send_media(
            "one",
            "during-upload-voice",
            voice_request(voice_src.id, target.clone()),
        )
        .await
        .unwrap();
    let quoted_batch = core
        .send_media_batch(
            "one",
            "during-upload-batch",
            batch_request(photo_a.id, photo_b.id, Some(target)),
        )
        .await
        .unwrap();

    assert_eq!(quoted_photo.state, "queued");
    assert_eq!(quoted_voice.state, "queued");
    assert_eq!(quoted_batch.state, "queued");
    assert_eq!(snapshot_opens(&core), before);
    assert_eq!(
        core.media_job("one", &inflight.id).unwrap().state,
        "running"
    );

    // Release the held upload and wait for its worker to exit before tearing down the tempdir.
    core.stopping.store(true, Ordering::SeqCst);
    release_tx.send(()).unwrap();
    let _ = core.lock_media_job("one").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unowned_profile_quote_lookup_opens_once_and_admits_media_and_batch() {
    let (_dir, core, _upstream) = managed_reply_core();
    core.store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();
    let target = seed_message(
        &core,
        PEER,
        MSG_TYPE_TEXT as u32,
        "unowned target",
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-unowned-target",
    );
    let own_state = core.account_state("one").unwrap();

    // Release daemon ownership of the profile so `owns_profile` is false, exercising the
    // serialized snapshot fallback in `Core::read` and `Core::profile_reader_owned`.
    core.leases.lock().unwrap().remove("one");
    assert!(!core.owns_profile("one").unwrap());

    let before = snapshot_opens(&core);
    core.resolve_quote("one", PEER, "reply", &target, &own_state.own_username)
        .unwrap();
    assert_eq!(
        snapshot_opens(&core),
        before + 1,
        "resolve_quote should open the unowned profile snapshot once, not twice"
    );

    let photo_a = core
        .upload_source("one", "a.png", "image/png", &png(32))
        .unwrap();
    let photo_b = core
        .upload_source("one", "b.png", "image/png", &png(32))
        .unwrap();
    let before = snapshot_opens(&core);
    core.send_media(
        "one",
        "unowned-photo",
        quoted_request(MediaKind::Image, photo_a.id.clone(), target.clone()),
    )
    .await
    .unwrap();
    assert_eq!(snapshot_opens(&core), before + 1);

    core.send_media_batch(
        "one",
        "unowned-batch",
        batch_request(photo_a.id, photo_b.id, Some(target)),
    )
    .await
    .unwrap();
    assert_eq!(snapshot_opens(&core), before + 2);
}
