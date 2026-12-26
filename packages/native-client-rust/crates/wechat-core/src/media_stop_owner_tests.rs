//! Deterministic media-stop tests whose upstream uses the live account owner
//! (`uses_account_owner() == true`), exercising `Core::native_account`,
//! `BoundUpstream`, and `NativeClient`.
//!
//! Covers every media job class (send, readback, voice send/CDN/CGI, CDN &
//! Channels download, Favorites download, and sticker jobs) for both real stop
//! surfaces (`codes::ACCOUNT_RUNTIME_STOPPED` and `AccountInterrupted::Stopped`)
//! as well as the opposite risk: disconnect or sign-out without daemon shutdown.
use super::concurrency_tests::queue_download_plan;
use super::send::tests::png;
use super::stop_tests::{wait_idle, StopTestUpstream};
use super::*;
use crate::upstream::{Upstream, UpstreamKind};
use crate::{StickerSendKind, StickerSendRequest, StickerSendSource};
use md5::Md5;
use std::sync::atomic::AtomicUsize;
use wechat_profile::{FavoriteDetail, FavoriteItemChange};
use wechat_protocol::media::VoiceCdnDescriptor;
use wechat_protocol::protobuf as p;
use wechat_protocol::transport::{
    AsyncByteStream, Clock, HttpRequest, HttpResponse, HttpTransport, ProtocolTransport,
    StreamTransport, TransportError, TransportFuture,
};
use wechat_protocol::AccountInterrupted;

const GIF: &[u8] = include_bytes!("../../wechat-simulator/fixtures/sticker.gif");
const FAV_KEY: &str = "00112233445566778899aabbccddeeff";

#[derive(Clone, Copy, Debug)]
enum OwnerStopPoint {
    /// Action runs right before `Core::native_account` -> returns
    /// `codes::ACCOUNT_RUNTIME_STOPPED`.
    BeforeNativeAccount,
    /// Action runs right after `Core::native_account` returns `NativeClient` ->
    /// `NativeClient::request` returns `AccountInterrupted::Stopped`.
    AfterNativeAccount,
}

struct RejectingStreams(Arc<AtomicUsize>);
impl StreamTransport for RejectingStreams {
    fn connect<'a>(
        &'a self,
        _: &'a str,
        _: u16,
        _: Duration,
    ) -> TransportFuture<'a, Result<Box<dyn AsyncByteStream>>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Err(anyhow::Error::new(TransportError::Disconnected)) })
    }
}

struct RejectingHttp(Arc<AtomicUsize>);
impl HttpTransport for RejectingHttp {
    fn send<'a>(&'a self, _: HttpRequest) -> TransportFuture<'a, Result<HttpResponse>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Err(anyhow::Error::new(TransportError::Disconnected)) })
    }
}

struct FixedClock;
impl Clock for FixedClock {
    fn monotonic_ms(&self) -> u64 {
        100
    }
    fn unix_time_ms(&self) -> Result<u64> {
        Ok(1_765_785_600_000)
    }
}

struct AccountOwnerStopUpstream {
    transport_calls: Arc<AtomicUsize>,
    network_calls: Arc<AtomicUsize>,
}

impl AccountOwnerStopUpstream {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            transport_calls: Arc::new(AtomicUsize::new(0)),
            network_calls: Arc::new(AtomicUsize::new(0)),
        })
    }
}

impl Upstream for Arc<AccountOwnerStopUpstream> {
    fn kind(&self) -> UpstreamKind {
        UpstreamKind::Native
    }

    fn uses_account_owner(&self) -> bool {
        true
    }

    fn protocol_transport(&self) -> Option<ProtocolTransport> {
        self.transport_calls.fetch_add(1, Ordering::SeqCst);
        Some(ProtocolTransport::new(
            Arc::new(RejectingStreams(self.network_calls.clone())),
            Arc::new(RejectingHttp(self.network_calls.clone())),
            Arc::new(FixedClock),
        ))
    }

    fn public_media_http(&self) -> Option<Arc<dyn HttpTransport>> {
        Some(Arc::new(RejectingHttp(self.network_calls.clone())))
    }
}

fn accepted_owner_state() -> wechat_protocol::AccountState {
    let mut state = tests::accepted_media_state();
    state.device.device_id = vec![b'A'; 16];
    state.uin = 7;
    state.cookie = vec![1; 15];
    state.auto_auth_key = p::message(&[
        p::bytes(1, &p::buffer(b"synthetic-a")),
        p::bytes(2, &p::buffer(b"synthetic-b")),
    ])
    .unwrap();
    state.key_info = vec![4; 180];
    state.database_password = vec![42; 32];
    state
}

fn setup_owner_core() -> (tempfile::TempDir, Arc<Core>, Arc<AccountOwnerStopUpstream>) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(wechat_store::Store::open(&dir.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let upstream = AccountOwnerStopUpstream::new();
    let core = Core::with_upstream(store.clone(), None, Arc::new(upstream.clone())).unwrap();
    let state = accepted_owner_state();
    core.test_managed_profile("one", &state).unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    // Pre-bind the live NativeClient owner so `after_native_account` hits the
    // real `BoundUpstream` / `mirror` -> `NativeClient::request` boundary.
    let _ = core
        .native_account("one", wechat_protocol::NativeOptions::default())
        .unwrap();
    upstream.transport_calls.store(0, Ordering::SeqCst);
    (dir, core, upstream)
}

fn arm_owner_action(
    core: &Arc<Core>,
    point: OwnerStopPoint,
    action: impl FnOnce(Arc<Core>) + Send + 'static,
) {
    let weak = Arc::downgrade(core);
    let hook = move || {
        if let Some(core) = weak.upgrade() {
            action(core);
        }
    };
    match point {
        OwnerStopPoint::BeforeNativeAccount => {
            core.media_projection_hooks
                .on_next_before_native_account(hook);
        }
        OwnerStopPoint::AfterNativeAccount => {
            core.media_projection_hooks
                .on_next_after_native_account(hook);
        }
    }
}

async fn restart_with_mock(core: Arc<Core>, stored: Vec<u8>) -> (Arc<Core>, Arc<StopTestUpstream>) {
    core.shutdown_gracefully().await;
    core.leases.lock().unwrap().clear();
    let store = core.store.clone();
    drop(core);
    let upstream = StopTestUpstream::new(stored);
    let restarted = Core::with_upstream(store.clone(), None, Arc::new(upstream.clone())).unwrap();
    store
        .mark_validated_if_active("one", &restarted.ownership_generation)
        .unwrap();
    (restarted, upstream)
}

async fn restart_with_owner(core: Arc<Core>) -> (Arc<Core>, Arc<AccountOwnerStopUpstream>) {
    core.shutdown_gracefully().await;
    core.leases.lock().unwrap().clear();
    let store = core.store.clone();
    drop(core);
    let upstream = AccountOwnerStopUpstream::new();
    let restarted = Core::with_upstream(store.clone(), None, Arc::new(upstream.clone())).unwrap();
    store
        .mark_validated_if_active("one", &restarted.ownership_generation)
        .unwrap();
    let _ = restarted
        .native_account("one", wechat_protocol::NativeOptions::default())
        .unwrap();
    upstream.transport_calls.store(0, Ordering::SeqCst);
    (restarted, upstream)
}

fn seed_favorite_image(core: &Core, id: u32, data_id: &str) {
    core.ensure_profile_database(
        "one",
        "init-favorites-owner-stop",
        wechat_profile::FAVORITE_DATABASE,
        wechat_profile::apply_initialize_favorites,
    )
    .unwrap();
    let xml = format!(
        "<favitem type=\"18\"><version>1</version><datalist>\
         <dataitem datatype=\"2\" dataid=\"{data_id}\" htmlid=\"WeNote_1\">\
           <datafmt>png</datafmt><cdn_dataurl>fav-owner-img</cdn_dataurl>\
           <cdn_datakey>{FAV_KEY}</cdn_datakey><fullsize>64</fullsize>\
         </dataitem>\
         </datalist></favitem>"
    );
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core
        .write_options("one", &format!("seed-owner-fav-{id}"))
        .unwrap();
    wechat_profile::apply_favorite_item_page(
        &location,
        &keys,
        &[FavoriteItemChange {
            id,
            item_type: 18,
            flag: 0,
            update_time: 1_700_000_000 + id,
            update_seq: id,
        }],
        &id.to_le_bytes(),
        &options,
    )
    .unwrap();
    wechat_profile::apply_favorite_details(
        &location,
        &keys,
        &[FavoriteDetail {
            id,
            flag: 0,
            update_time: 1_700_000_000 + id,
            update_seq: id,
            edit_count: 1,
            xml,
        }],
        &options,
    )
    .unwrap();
}

fn seed_cached_saved_sticker(core: &Core) -> String {
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let identity = core.profile_identity("one").unwrap();
    let options = core.write_options("one", "seed-owner-sticker").unwrap();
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

async fn queue_prepared_voice_send(core: &Arc<Core>, key: &str) -> MediaJob {
    let source = core
        .upload_source("one", "note.amr", "audio/amr", b"#!AMR\n\x04\x00")
        .unwrap();
    let slot = core.lock_media_job("one").await.unwrap();
    let job = core
        .send_media(
            "one",
            key,
            MediaSendRequest {
                thread_id: "filehelper".into(),
                kind: MediaKind::Voice,
                source_id: source.id,
                standard_source_id: None,
                thumbnail_source_id: None,
                play_seconds: None,
                duration_ms: Some(1_000),
                video_quality: None,
                image_quality: None,
                quote: None,
            },
        )
        .await
        .unwrap();
    let mut plan = tests::saved_plan(core, &job.id);
    plan.voice.push(VoicePart {
        client_id: format!("{}_0", plan.client_id),
        encoded: b"\x02#!SILK_V3synthetic".to_vec(),
        duration_ms: 1_000,
        status: "prepared".into(),
        server_id: None,
    });
    core.save_send_plan("one", &job.id, &plan).unwrap();
    drop(slot);
    job
}

#[test]
fn is_stop_interruption_matches_only_declared_stop_causes() {
    assert!(is_stop_interruption(&anyhow::anyhow!(
        codes::MEDIA_WORKER_STOPPING
    )));
    assert!(is_stop_interruption(&anyhow::anyhow!(
        codes::ACCOUNT_RUNTIME_STOPPED
    )));
    assert!(is_stop_interruption(
        &anyhow::anyhow!(codes::ACCOUNT_RUNTIME_STOPPED)
            .context(wechat_protocol::AccountPersistenceFailed)
    ));
    assert!(is_stop_interruption(
        &anyhow::Error::new(AccountInterrupted::Stopped).context("channels_page_failed")
    ));
    assert!(!is_stop_interruption(&anyhow::Error::new(
        AccountInterrupted::CredentialsSuperseded
    )));
    assert!(!is_stop_interruption(&anyhow::Error::new(
        AccountInterrupted::Transferred
    )));
    assert!(!is_stop_interruption(&anyhow::anyhow!(
        codes::MEDIA_DISCONNECTED
    )));
    assert!(!is_stop_interruption(&anyhow::anyhow!(
        codes::AUTH_REQUIRED
    )));
    assert!(!is_stop_interruption(&anyhow::anyhow!(
        codes::MEDIA_CANCELLED
    )));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owner_send_stop_pauses_in_preparing_and_resumes_after_restart() {
    for point in [
        OwnerStopPoint::BeforeNativeAccount,
        OwnerStopPoint::AfterNativeAccount,
    ] {
        let (_dir, core, upstream) = setup_owner_core();
        let source = core
            .upload_source("one", "photo.png", "image/png", &png(64))
            .unwrap();
        arm_owner_action(&core, point, |c| c.shutdown());
        let job = core
            .send_media(
                "one",
                &format!("owner-send-{point:?}"),
                MediaSendRequest {
                    thread_id: "filehelper".into(),
                    kind: MediaKind::Image,
                    source_id: source.id,
                    standard_source_id: None,
                    thumbnail_source_id: None,
                    play_seconds: None,
                    duration_ms: None,
                    video_quality: None,
                    image_quality: None,
                    quote: None,
                },
            )
            .await
            .unwrap();
        wait_idle(&core, &job.id).await;

        let paused = core.media_job("one", &job.id).unwrap();
        assert_eq!(paused.state, "queued", "{point:?}: {paused:?}");
        assert_eq!(paused.phase, "preparing", "{point:?}");
        assert_eq!(paused.attempts, 1, "{point:?}");
        assert!(paused.reason.is_none(), "{point:?}: {:?}", paused.reason);
        assert_eq!(upstream.network_calls.load(Ordering::SeqCst), 0);

        let (core2, mock) = restart_with_mock(core, png(2)).await;
        assert_eq!(core2.resume_media_jobs().unwrap(), 1);
        wait_idle(&core2, &job.id).await;
        let settled = core2.media_job("one", &job.id).unwrap();
        assert_eq!(settled.state, "accepted", "{point:?}: {settled:?}");
        assert_eq!(mock.uploads.load(Ordering::SeqCst), 1);
        assert_eq!(mock.submit_calls.load(Ordering::SeqCst), 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owner_readback_stop_pauses_and_resumes_without_reuploading() {
    for point in [
        OwnerStopPoint::BeforeNativeAccount,
        OwnerStopPoint::AfterNativeAccount,
    ] {
        let (_dir, core, upstream) = setup_owner_core();
        let body = b"\0\0\0\x18ftypisomsynthetic".to_vec();
        let source = core
            .upload_source("one", "clip.mp4", "video/mp4", &body)
            .unwrap();
        let mut thumb_bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(image::RgbImage::new(16, 16))
            .write_to(&mut thumb_bytes, image::ImageFormat::Jpeg)
            .unwrap();
        let thumb_bytes = thumb_bytes.into_inner();
        let thumb = core
            .upload_source("one", "thumb.jpg", "image/jpeg", &thumb_bytes)
            .unwrap();
        let slot = core.lock_media_job("one").await.unwrap();
        let job = core
            .send_media(
                "one",
                &format!("owner-readback-{point:?}"),
                MediaSendRequest {
                    thread_id: "filehelper".into(),
                    kind: MediaKind::Video,
                    source_id: source.id.clone(),
                    standard_source_id: None,
                    thumbnail_source_id: Some(thumb.id),
                    play_seconds: Some(1),
                    duration_ms: None,
                    video_quality: None,
                    image_quality: None,
                    quote: None,
                },
            )
            .await
            .unwrap();
        // Stage completed upload receipts and `phase = readback` as after an earlier
        // upload completed before shutdown.
        let mut plan = tests::saved_plan(&core, &job.id);
        plan.prepared_video_source_id = Some(source.id);
        let uploaded_part = |quality, name: &str| UploadedMedia {
            descriptor: MediaDescriptor {
                file_id: format!("owner-readback-{name}"),
                aes_key: vec![1; 16],
                quality,
                expected_bytes: Some(body.len() as u64),
                expected_md5: None,
                strict_size: true,
                expires_at: None,
            },
            plaintext_bytes: body.len() as u32,
            md5: "0".repeat(32),
            sha256: digest(&body),
            file_name: name.into(),
            width: Some(16),
            height: Some(16),
        };
        plan.uploaded_video = Some(UploadedVideo {
            video: uploaded_part(MediaQuality::Video, "clip.mp4"),
            thumbnail: uploaded_part(MediaQuality::Thumbnail, "thumb.jpg"),
            original: None,
        });
        core.save_send_plan("one", &job.id, &plan).unwrap();
        let mut row = core.store.media_job("one", &job.id).unwrap();
        row.phase = "readback".into();
        core.store.save_media_job("one", &row).unwrap();
        arm_owner_action(&core, point, |c| c.shutdown());
        drop(slot);
        wait_idle(&core, &job.id).await;

        let paused = core.media_job("one", &job.id).unwrap();
        assert_eq!(paused.state, "queued", "{point:?}: {paused:?}");
        assert_eq!(paused.phase, "readback", "{point:?}");
        assert_eq!(paused.attempts, 1, "{point:?}");
        assert!(paused.reason.is_none(), "{point:?}");
        assert_eq!(upstream.network_calls.load(Ordering::SeqCst), 0);

        let (core2, mock) = restart_with_mock(core, body).await;
        assert_eq!(core2.resume_media_jobs().unwrap(), 1);
        wait_idle(&core2, &job.id).await;
        let settled = core2.media_job("one", &job.id).unwrap();
        assert_eq!(settled.state, "accepted", "{point:?}: {settled:?}");
        assert_eq!(mock.uploads.load(Ordering::SeqCst), 0);
        assert!(mock.downloads.load(Ordering::SeqCst) >= 2);
        assert_eq!(mock.submit_calls.load(Ordering::SeqCst), 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owner_voice_send_and_downloads_handle_stop_safely() {
    for point in [
        OwnerStopPoint::BeforeNativeAccount,
        OwnerStopPoint::AfterNativeAccount,
    ] {
        // 1. Voice send in `submitting` -> uncertain, must settle `needs_review`.
        let (_dir, core, upstream) = setup_owner_core();
        arm_owner_action(&core, point, |c| c.shutdown());
        let send_job = queue_prepared_voice_send(&core, &format!("voice-send-{point:?}")).await;
        wait_idle(&core, &send_job.id).await;
        let uncertain = core.media_job("one", &send_job.id).unwrap();
        assert_eq!(uncertain.state, "needs_review", "{point:?}: {uncertain:?}");
        assert_eq!(uncertain.phase, "submitting", "{point:?}");
        assert!(!uncertain.retryable, "{point:?}");
        assert_eq!(
            uncertain.reason.as_deref(),
            Some(codes::MEDIA_WORKER_STOPPING.as_str())
        );
        assert_eq!(upstream.network_calls.load(Ordering::SeqCst), 0);
        assert!(codes::MEDIA_JOB_NOT_RETRYABLE
            .is(&core.retry_media_job("one", &send_job.id).unwrap_err()));

        // 2. Voice CDN download stopped at `media_transport_route` -> pauses cleanly
        // without attempting a CGI fallback.
        let (_dir, core, upstream) = setup_owner_core();
        let voice_cdn_job = queue_download_plan(
            &core,
            1,
            "voice",
            "encoded",
            DownloadPlan::Voice {
                server_id: 901,
                length: 64,
                inline: None,
                as_wav: false,
                voice_format: Some(4),
                cdn: Some(VoiceCdnDescriptor {
                    file_id: "voice-cdn-id".into(),
                    aes_key: vec![2; 16],
                    expected_bytes: Some(64),
                }),
            },
        );
        arm_owner_action(&core, point, |c| c.shutdown());
        core.spawn_media_worker("one", &voice_cdn_job);
        wait_idle(&core, &voice_cdn_job).await;
        let paused = core.media_job("one", &voice_cdn_job).unwrap();
        assert_eq!(paused.state, "queued", "{point:?}: {paused:?}");
        assert_eq!(paused.phase, "downloading", "{point:?}");
        assert!(paused.reason.is_none(), "{point:?}");
        assert_eq!(core.media_asset("one", "voice-1").unwrap().state, "pending");
        let expected_transports = match point {
            OwnerStopPoint::BeforeNativeAccount => 0,
            OwnerStopPoint::AfterNativeAccount => 1,
        };
        assert_eq!(
            upstream.transport_calls.load(Ordering::SeqCst),
            expected_transports,
            "{point:?}: voice CDN stop must not fall back to CGI"
        );

        // 3. Voice CGI download stopped during `download_voice` -> pauses cleanly
        // (and direct `perform_download` does not wrap it in `VoiceDownloadFailure`).
        let (_dir, core, _upstream) = setup_owner_core();
        let voice_cgi_job = queue_download_plan(
            &core,
            2,
            "voice",
            "encoded",
            DownloadPlan::Voice {
                server_id: 902,
                length: 64,
                inline: None,
                as_wav: false,
                voice_format: Some(4),
                cdn: None,
            },
        );
        arm_owner_action(&core, point, |c| c.shutdown());
        core.spawn_media_worker("one", &voice_cgi_job);
        wait_idle(&core, &voice_cgi_job).await;
        let paused = core.media_job("one", &voice_cgi_job).unwrap();
        assert_eq!(paused.state, "queued", "{point:?}: {paused:?}");
        assert_eq!(paused.phase, "downloading", "{point:?}");
        assert!(paused.reason.is_none(), "{point:?}");
        assert_eq!(core.media_asset("one", "voice-2").unwrap().state, "pending");

        let (_dir, core, _upstream) = setup_owner_core();
        let direct_job = queue_download_plan(
            &core,
            3,
            "voice",
            "encoded",
            DownloadPlan::Voice {
                server_id: 903,
                length: 64,
                inline: None,
                as_wav: false,
                voice_format: Some(4),
                cdn: None,
            },
        );
        arm_owner_action(&core, point, |c| c.shutdown());
        let err = core.perform_download("one", &direct_job).unwrap_err();
        assert!(is_stop_interruption(&err), "{point:?}: {err:#}");
        assert!(
            voice::voice_download_failure(&err).is_none(),
            "{point:?}: CGI stop must not wrap in VoiceDownloadFailure"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owner_cdn_and_channels_downloads_pause_cleanly_on_stop() {
    for point in [
        OwnerStopPoint::BeforeNativeAccount,
        OwnerStopPoint::AfterNativeAccount,
    ] {
        // 1. Standard CDN download stopped at `media_transport_route`.
        let (_dir, core, upstream) = setup_owner_core();
        let cdn_job = queue_download_plan(
            &core,
            10,
            "image",
            "standard",
            DownloadPlan::Cdn {
                descriptor: MediaDescriptor {
                    file_id: "owner-cdn-dl".into(),
                    aes_key: vec![1; 16],
                    quality: MediaQuality::Standard,
                    expected_bytes: None,
                    expected_md5: None,
                    strict_size: false,
                    expires_at: None,
                },
            },
        );
        arm_owner_action(&core, point, |c| c.shutdown());
        core.spawn_media_worker("one", &cdn_job);
        wait_idle(&core, &cdn_job).await;
        let paused = core.media_job("one", &cdn_job).unwrap();
        assert_eq!(paused.state, "queued", "{point:?}: {paused:?}");
        assert_eq!(paused.phase, "downloading", "{point:?}");
        assert!(paused.reason.is_none(), "{point:?}");
        assert_eq!(
            core.media_asset("one", "image-10").unwrap().state,
            "pending"
        );
        assert_eq!(upstream.network_calls.load(Ordering::SeqCst), 0);

        // 2. Channels download stopped inside `resolve_channels_media` (where
        // `channels_stage` wraps `AccountInterrupted::Stopped` in `channels_page_failed`).
        let (_dir, core, upstream) = setup_owner_core();
        let channels_job = queue_download_plan(
            &core,
            11,
            "video",
            "normal",
            DownloadPlan::Channels {
                object_id: 77,
                nonce: "channels-nonce".into(),
            },
        );
        arm_owner_action(&core, point, |c| c.shutdown());
        core.spawn_media_worker("one", &channels_job);
        wait_idle(&core, &channels_job).await;
        let paused = core.media_job("one", &channels_job).unwrap();
        assert_eq!(paused.state, "queued", "{point:?}: {paused:?}");
        assert_eq!(paused.phase, "downloading", "{point:?}");
        assert!(paused.reason.is_none(), "{point:?}");
        assert_eq!(
            core.media_asset("one", "video-11").unwrap().state,
            "pending"
        );
        assert_eq!(upstream.network_calls.load(Ordering::SeqCst), 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owner_favorites_download_pauses_on_stop_and_exhaustion_stays_renewable() {
    for point in [
        OwnerStopPoint::BeforeNativeAccount,
        OwnerStopPoint::AfterNativeAccount,
    ] {
        let (_dir, core, upstream) = setup_owner_core();
        seed_favorite_image(&core, 41, "d_fav_img");
        arm_owner_action(&core, point, |c| c.shutdown());
        let job = core
            .start_favorite_media_transfer(
                "one",
                41,
                "d_fav_img",
                FavoriteMediaTransferRequest {
                    quality: MediaVariant::Original,
                    asset_id: None,
                },
            )
            .unwrap();
        wait_idle(&core, &job.id).await;

        let paused = core.media_job("one", &job.id).unwrap();
        assert_eq!(paused.state, "queued", "{point:?}: {paused:?}");
        assert_eq!(paused.phase, "downloading", "{point:?}");
        assert_eq!(paused.attempts, 1, "{point:?}");
        assert!(paused.reason.is_none(), "{point:?}");
        assert_eq!(upstream.network_calls.load(Ordering::SeqCst), 0);

        let assets = core.favorite_item_assets("one", 41, "d_fav_img").unwrap();
        assert_eq!(assets[0].state, "pending", "{point:?}: {:?}", assets[0]);
        assert!(assets[0].reason.is_none(), "{point:?}");

        // Exhaust the 3-attempt pause budget across two more daemon stops:
        // attempt 2 pauses; attempt 3 settles `failed`/`media_worker_stopping`
        // with job `retryable: false`, while `favorite_failure_retryable` keeps
        // the asset explicitly renewable via a fresh job key.
        let (core2, _) = restart_with_owner(core).await;
        arm_owner_action(&core2, point, |c| c.shutdown());
        assert_eq!(core2.resume_media_jobs().unwrap(), 1);
        wait_idle(&core2, &job.id).await;
        assert_eq!(core2.media_job("one", &job.id).unwrap().state, "queued");
        assert_eq!(core2.media_job("one", &job.id).unwrap().attempts, 2);

        let (core3, _) = restart_with_owner(core2).await;
        arm_owner_action(&core3, point, |c| c.shutdown());
        assert_eq!(core3.resume_media_jobs().unwrap(), 1);
        wait_idle(&core3, &job.id).await;
        let settled = core3.media_job("one", &job.id).unwrap();
        assert_eq!(settled.state, "failed", "{point:?}: {settled:?}");
        assert_eq!(settled.attempts, 3, "{point:?}");
        assert!(!settled.retryable, "{point:?}");
        assert_eq!(
            settled.reason.as_deref(),
            Some(codes::MEDIA_WORKER_STOPPING.as_str())
        );

        let (core4, _) = restart_with_owner(core3).await;
        let assets = core4.favorite_item_assets("one", 41, "d_fav_img").unwrap();
        assert_eq!(assets[0].state, "failed", "{point:?}: {:?}", assets[0]);
        assert!(
            assets[0].retryable,
            "{point:?}: report_renewal must keep media_worker_stopping renewable for favorites"
        );
        let slot = core4.lock_media_job("one").await.unwrap();
        let renewed = core4
            .start_favorite_media_transfer(
                "one",
                41,
                "d_fav_img",
                FavoriteMediaTransferRequest {
                    quality: MediaVariant::Original,
                    asset_id: Some(assets[0].id.clone()),
                },
            )
            .unwrap();
        assert_ne!(renewed.id, job.id);
        assert_eq!(renewed.state, "queued");
        core4.shutdown();
        drop(slot);
        wait_idle(&core4, &renewed.id).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owner_sticker_jobs_pause_safe_phases_and_settle_submitting_needs_review() {
    for point in [
        OwnerStopPoint::BeforeNativeAccount,
        OwnerStopPoint::AfterNativeAccount,
    ] {
        // 1. `sticker_saved` in `preparing` (`custom_stickers_raw`) -> pauses.
        let (_dir, core, upstream) = setup_owner_core();
        arm_owner_action(&core, point, |c| c.shutdown());
        let saved = core
            .sync_stickers(
                "one",
                &format!("saved-stop-{point:?}"),
                crate::StickerSyncScope::Saved,
            )
            .unwrap();
        wait_idle(&core, &saved.id).await;
        let paused = core.media_job("one", &saved.id).unwrap();
        assert_eq!(paused.state, "queued", "{point:?}: {paused:?}");
        assert_eq!(paused.phase, "preparing", "{point:?}");
        assert!(paused.reason.is_none(), "{point:?}");
        assert_eq!(upstream.network_calls.load(Ordering::SeqCst), 0);

        // 2. `sticker_pack` in `preparing` (`sticker_pack_page_raw`) -> pauses.
        let (_dir, core, upstream) = setup_owner_core();
        arm_owner_action(&core, point, |c| c.shutdown());
        let pack = core
            .sync_stickers(
                "one",
                &format!("pack-stop-{point:?}"),
                crate::StickerSyncScope::Added,
            )
            .unwrap();
        wait_idle(&core, &pack.id).await;
        let paused = core.media_job("one", &pack.id).unwrap();
        assert_eq!(paused.state, "queued", "{point:?}: {paused:?}");
        assert_eq!(paused.phase, "preparing", "{point:?}");
        assert!(paused.reason.is_none(), "{point:?}");
        assert_eq!(upstream.network_calls.load(Ordering::SeqCst), 0);

        // 3. `sticker_acquire` in `preparing` (`sticker_pack_detail_raw`) -> pauses.
        let (_dir, core, upstream) = setup_owner_core();
        arm_owner_action(&core, point, |c| c.shutdown());
        let acquire = core
            .download_sticker_pack(
                "one",
                &format!("acquire-stop-{point:?}"),
                "com.example.pack",
                None,
            )
            .unwrap();
        wait_idle(&core, &acquire.id).await;
        let paused = core.media_job("one", &acquire.id).unwrap();
        assert_eq!(paused.state, "queued", "{point:?}: {paused:?}");
        assert_eq!(paused.phase, "preparing", "{point:?}");
        assert!(paused.reason.is_none(), "{point:?}");
        assert_eq!(upstream.network_calls.load(Ordering::SeqCst), 0);

        // 4. `sticker_send` in `submitting` (`send_sticker_chunk_with_quote_raw`)
        // -> uncertain, must settle `needs_review` and never resend.
        let (_dir, core, upstream) = setup_owner_core();
        let sticker_id = seed_cached_saved_sticker(&core);
        arm_owner_action(&core, point, |c| c.shutdown());
        let sent = core
            .send_sticker(
                "one",
                &format!("sticker-send-stop-{point:?}"),
                StickerSendRequest {
                    kind: StickerSendKind::Sticker,
                    thread_id: "filehelper".into(),
                    source: StickerSendSource::Saved { sticker_id },
                    quote: None,
                },
            )
            .unwrap();
        wait_idle(&core, &sent.id).await;
        let uncertain = core.media_job("one", &sent.id).unwrap();
        assert_eq!(uncertain.state, "needs_review", "{point:?}: {uncertain:?}");
        assert_eq!(uncertain.phase, "submitting", "{point:?}");
        assert!(!uncertain.retryable, "{point:?}");
        assert_eq!(
            uncertain.reason.as_deref(),
            Some(codes::MEDIA_WORKER_STOPPING.as_str())
        );
        assert_eq!(upstream.network_calls.load(Ordering::SeqCst), 0);
        assert!(
            codes::MEDIA_JOB_NOT_RETRYABLE.is(&core.retry_media_job("one", &sent.id).unwrap_err())
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disconnect_without_daemon_stop_settles_sends_and_stickers_as_before() {
    for point in [
        OwnerStopPoint::BeforeNativeAccount,
        OwnerStopPoint::AfterNativeAccount,
    ] {
        // 1. Outgoing send in `preparing`: settles `failed`, never pauses.
        let (_dir, core, _) = setup_owner_core();
        let source = core
            .upload_source("one", "photo.png", "image/png", &png(64))
            .unwrap();
        arm_owner_action(&core, point, |c| c.disconnect("one").unwrap());
        let job = core
            .send_media(
                "one",
                &format!("disc-send-{point:?}"),
                MediaSendRequest {
                    thread_id: "filehelper".into(),
                    kind: MediaKind::Image,
                    source_id: source.id,
                    standard_source_id: None,
                    thumbnail_source_id: None,
                    play_seconds: None,
                    duration_ms: None,
                    video_quality: None,
                    image_quality: None,
                    quote: None,
                },
            )
            .await
            .unwrap();
        wait_idle(&core, &job.id).await;
        let settled = core.media_job("one", &job.id).unwrap();
        assert_eq!(settled.state, "failed", "{point:?}: {settled:?}");
        assert!(!settled.retryable, "{point:?}");
        assert_eq!(settled.reason.as_deref(), Some("media_processing_failed"));

        // 2. Voice send in `submitting`: settles `needs_review`, never pauses.
        let (_dir, core, _) = setup_owner_core();
        arm_owner_action(&core, point, |c| c.disconnect("one").unwrap());
        let voice_send = queue_prepared_voice_send(&core, &format!("disc-voice-{point:?}")).await;
        wait_idle(&core, &voice_send.id).await;
        let settled = core.media_job("one", &voice_send.id).unwrap();
        assert_eq!(settled.state, "needs_review", "{point:?}: {settled:?}");
        assert!(!settled.retryable, "{point:?}");

        // 3. Sticker pack job: settles `failed`, never pauses.
        let (_dir, core, _) = setup_owner_core();
        arm_owner_action(&core, point, |c| c.disconnect("one").unwrap());
        let pack = core
            .sync_stickers(
                "one",
                &format!("disc-pack-{point:?}"),
                crate::StickerSyncScope::Added,
            )
            .unwrap();
        wait_idle(&core, &pack.id).await;
        let settled = core.media_job("one", &pack.id).unwrap();
        assert_eq!(settled.state, "failed", "{point:?}: {settled:?}");
        assert!(!settled.retryable, "{point:?}");
        assert_eq!(settled.reason.as_deref(), Some("media_processing_failed"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disconnect_without_daemon_stop_settles_downloads_as_before() {
    for point in [
        OwnerStopPoint::BeforeNativeAccount,
        OwnerStopPoint::AfterNativeAccount,
    ] {
        // 1. Regular CDN download: settles `failed`/`media_processing_failed`, never pauses.
        let (_dir, core, _) = setup_owner_core();
        let cdn_job = queue_download_plan(
            &core,
            20,
            "image",
            "standard",
            DownloadPlan::Cdn {
                descriptor: MediaDescriptor {
                    file_id: "disc-cdn".into(),
                    aes_key: vec![1; 16],
                    quality: MediaQuality::Standard,
                    expected_bytes: None,
                    expected_md5: None,
                    strict_size: false,
                    expires_at: None,
                },
            },
        );
        arm_owner_action(&core, point, |c| c.disconnect("one").unwrap());
        core.spawn_media_worker("one", &cdn_job);
        wait_idle(&core, &cdn_job).await;
        let settled = core.media_job("one", &cdn_job).unwrap();
        assert_eq!(settled.state, "failed", "{point:?}: {settled:?}");
        assert!(!settled.retryable, "{point:?}");
        assert_eq!(settled.reason.as_deref(), Some("media_processing_failed"));

        // 2. Voice CDN download: without daemon stopping, falls through to CGI's
        // `progress` check and reports `media_disconnected` as before.
        let (_dir, core, _) = setup_owner_core();
        let voice_cdn = queue_download_plan(
            &core,
            21,
            "voice",
            "encoded",
            DownloadPlan::Voice {
                server_id: 921,
                length: 64,
                inline: None,
                as_wav: false,
                voice_format: Some(4),
                cdn: Some(VoiceCdnDescriptor {
                    file_id: "disc-voice-cdn".into(),
                    aes_key: vec![2; 16],
                    expected_bytes: Some(64),
                }),
            },
        );
        arm_owner_action(&core, point, |c| c.disconnect("one").unwrap());
        core.spawn_media_worker("one", &voice_cdn);
        wait_idle(&core, &voice_cdn).await;
        let settled = core.media_job("one", &voice_cdn).unwrap();
        assert_eq!(settled.state, "failed", "{point:?}: {settled:?}");
        assert!(settled.retryable, "{point:?}");
        assert_eq!(
            settled.reason.as_deref(),
            Some(codes::MEDIA_DISCONNECTED.as_str())
        );

        // 3. Favorites download: settles `failed` with `retryable: true` via
        // `favorite_failure_retryable`, never pauses.
        let (_dir, core, _) = setup_owner_core();
        seed_favorite_image(&core, 42, "d_fav_disc");
        arm_owner_action(&core, point, |c| c.disconnect("one").unwrap());
        let fav = core
            .start_favorite_media_transfer(
                "one",
                42,
                "d_fav_disc",
                FavoriteMediaTransferRequest {
                    quality: MediaVariant::Original,
                    asset_id: None,
                },
            )
            .unwrap();
        wait_idle(&core, &fav.id).await;
        let settled = core.media_job("one", &fav.id).unwrap();
        assert_eq!(settled.state, "failed", "{point:?}: {settled:?}");
        assert!(settled.retryable, "{point:?}");
        assert_eq!(settled.reason.as_deref(), Some("media_processing_failed"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sign_out_without_daemon_stop_never_pauses_media_jobs() {
    for point in [
        OwnerStopPoint::BeforeNativeAccount,
        OwnerStopPoint::AfterNativeAccount,
    ] {
        // Local sign-out while daemon is not stopping.
        let (_dir, core, _) = setup_owner_core();
        let source = core
            .upload_source("one", "photo.png", "image/png", &png(64))
            .unwrap();
        arm_owner_action(&core, point, |c| c.logout_local("one").unwrap());
        let job = core
            .send_media(
                "one",
                &format!("logout-send-{point:?}"),
                MediaSendRequest {
                    thread_id: "filehelper".into(),
                    kind: MediaKind::Image,
                    source_id: source.id,
                    standard_source_id: None,
                    thumbnail_source_id: None,
                    play_seconds: None,
                    duration_ms: None,
                    video_quality: None,
                    image_quality: None,
                    quote: None,
                },
            )
            .await
            .unwrap();
        wait_idle(&core, &job.id).await;
        let settled = core.media_job("one", &job.id).unwrap();
        assert_eq!(settled.state, "failed", "{point:?}: {settled:?}");
        assert!(!settled.retryable, "{point:?}");
        assert_eq!(settled.reason.as_deref(), Some("media_processing_failed"));

        // Download job on local sign-out: settles `failed`, never pauses.
        let (_dir, core, _) = setup_owner_core();
        let dl = queue_download_plan(
            &core,
            30,
            "image",
            "standard",
            DownloadPlan::Cdn {
                descriptor: MediaDescriptor {
                    file_id: "logout-cdn".into(),
                    aes_key: vec![1; 16],
                    quality: MediaQuality::Standard,
                    expected_bytes: None,
                    expected_md5: None,
                    strict_size: false,
                    expires_at: None,
                },
            },
        );
        arm_owner_action(&core, point, |c| c.logout_local("one").unwrap());
        core.spawn_media_worker("one", &dl);
        wait_idle(&core, &dl).await;
        let settled = core.media_job("one", &dl).unwrap();
        assert_eq!(settled.state, "failed", "{point:?}: {settled:?}");
        assert!(!settled.retryable, "{point:?}");
        assert_eq!(settled.reason.as_deref(), Some("media_processing_failed"));
    }

    // Remote logout reservation (`NativeClient::prepare_logout`, as `Core::logout`
    // uses) surfaces `AccountInterrupted::Stopped` with `core.stopping == false`:
    // must settle `failed`, never pause to `queued`.
    let (_dir, core, _) = setup_owner_core();
    let client = core
        .native_account("one", wechat_protocol::NativeOptions::default())
        .unwrap();
    arm_owner_action(&core, OwnerStopPoint::AfterNativeAccount, move |_c| {
        let _terminal = client.prepare_logout().unwrap();
    });
    let pack = core
        .sync_stickers("one", "prepare-logout-pack", crate::StickerSyncScope::Added)
        .unwrap();
    wait_idle(&core, &pack.id).await;
    let settled = core.media_job("one", &pack.id).unwrap();
    assert_eq!(settled.state, "failed", "{settled:?}");
    assert!(!settled.retryable);
    assert_eq!(settled.reason.as_deref(), Some("media_processing_failed"));
}
