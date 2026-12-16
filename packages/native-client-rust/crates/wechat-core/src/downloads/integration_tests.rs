use super::*;
use crate::upstream::{media::MediaTransport, Upstream, UpstreamKind};
use anyhow::{bail, Result};
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    sync::{Arc, Condvar, Mutex},
    time::Duration,
};
use wechat_error::codes;
use wechat_protocol::{
    media::{
        DownloadedMedia, LargeCdnRoute, MediaDescriptor, MediaQuality, PreparedImageUpload,
        PreparedUpload, PreparedVideoUpload, UploadedImage, UploadedMedia, UploadedVideo,
    },
    protobuf as p, AccountState,
};
use wechat_store::Store;

fn png_bytes(rgb: [u8; 3]) -> Vec<u8> {
    let mut img = image::RgbImage::new(2, 2);
    for px in img.pixels_mut() {
        *px = image::Rgb(rgb);
    }
    let mut buf = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut buf, image::ImageFormat::Png)
        .unwrap();
    buf.into_inner()
}

fn hex_string(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

struct MockDownloadUpstream {
    fail_original: bool,
    renew_session_on_route: bool,
    original_bytes: Vec<u8>,
    standard_bytes: Vec<u8>,
    requested_qualities: Mutex<Vec<MediaQuality>>,
    gate: Option<Arc<(Mutex<bool>, Condvar)>>,
}

struct MockCdn(Arc<MockDownloadUpstream>);

impl Upstream for Arc<MockDownloadUpstream> {
    fn kind(&self) -> UpstreamKind {
        UpstreamKind::Native
    }

    fn media_transport_route(
        &self,
        state: &mut AccountState,
        _: Option<LargeCdnRoute>,
    ) -> Result<Box<dyn MediaTransport>> {
        if self.renew_session_on_route {
            state.session_key = vec![9; 16];
            state.request_key = vec![8; 24];
            state.response_key = vec![7; 24];
        }
        Ok(Box::new(MockCdn(self.clone())))
    }
}

impl MediaTransport for MockCdn {
    fn download(
        &self,
        descriptor: &MediaDescriptor,
        progress: crate::upstream::media::Progress<'_>,
    ) -> Result<DownloadedMedia> {
        self.0
            .requested_qualities
            .lock()
            .unwrap()
            .push(descriptor.quality);
        if let Some(gate) = &self.0.gate {
            let (lock, cvar) = &**gate;
            let mut open = lock.lock().unwrap();
            while !*open {
                open = cvar.wait(open).unwrap();
            }
        }
        if descriptor.quality == MediaQuality::Original && self.0.fail_original {
            bail!(codes::CDN_404_ORIGINAL_UNAVAILABLE);
        }
        let bytes = match descriptor.quality {
            MediaQuality::Original => self.0.original_bytes.clone(),
            _ => self.0.standard_bytes.clone(),
        };
        progress(bytes.len() as u64, Some(bytes.len() as u64))?;
        Ok(DownloadedMedia {
            md5: hex_string(&wechat_protocol::crypto::md5(&bytes)),
            sha256: sha256_hex(&bytes),
            bytes,
            requested_quality: descriptor.quality,
            substituted_filetype: None,
            picture_format: None,
            advertised_size_matches: Some(true),
        })
    }

    fn upload(
        &self,
        _: &PreparedUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedMedia> {
        bail!("unexpected upload")
    }

    fn upload_image(
        &self,
        _: &PreparedImageUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedImage> {
        bail!("unexpected upload_image")
    }
    fn upload_standard_image(
        &self,
        _: &wechat_protocol::media::PreparedStandardImageUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedImage> {
        bail!("unexpected upload_standard_image")
    }

    fn upload_video(
        &self,
        _: &PreparedVideoUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedVideo> {
        bail!("unexpected upload_video")
    }
}

fn test_core(
    fail_original: bool,
) -> (
    tempfile::TempDir,
    Arc<Core>,
    Arc<MockDownloadUpstream>,
    Vec<u8>,
    Vec<u8>,
) {
    test_core_with_opts(fail_original, false, None)
}

fn test_core_with_opts(
    fail_original: bool,
    renew_session_on_route: bool,
    gate: Option<Arc<(Mutex<bool>, Condvar)>>,
) -> (
    tempfile::TempDir,
    Arc<Core>,
    Arc<MockDownloadUpstream>,
    Vec<u8>,
    Vec<u8>,
) {
    let tmp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&tmp.path().join("data")).unwrap());
    let orig = png_bytes([220, 40, 40]);
    let std_img = png_bytes([40, 120, 220]);
    let upstream = Arc::new(MockDownloadUpstream {
        fail_original,
        renew_session_on_route,
        original_bytes: orig.clone(),
        standard_bytes: std_img.clone(),
        requested_qualities: Mutex::new(Vec::new()),
        gate,
    });
    let core = Core::with_upstream(store.clone(), None, Arc::new(upstream.clone())).unwrap();
    core.create_account("one").unwrap();
    let state = AccountState {
        schema: 1,
        device: wechat_protocol::DeviceProfile {
            device_id: [b"A".as_slice(), &[1u8; 15]].concat(),
            device_type: "UnifiedPCLinux x86_64".into(),
            client_version: -227271398,
        },
        uin: 1,
        own_username: "wxid_self".into(),
        cookie: vec![],
        session_key: vec![1; 16],
        request_key: vec![2; 24],
        response_key: vec![3; 24],
        auto_auth_key: p::message(&[
            p::bytes(1, &p::buffer(&[1; 16])),
            p::bytes(2, &p::buffer(&[2; 16])),
        ])
        .unwrap(),
        key_info: vec![8; 32],
        database_password: vec![7; 32],
        auth_snapshot: Default::default(),
        long_host: "long.weixin.qq.com".into(),
        short_host: "short.weixin.qq.com".into(),
    };
    core.test_managed_profile("one", &state).unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    (tmp, core, upstream, orig, std_img)
}

fn seed_image_message(
    core: &Core,
    peer: &str,
    orig_len: usize,
    std_len: usize,
    sid: &str,
) -> String {
    let aes = "00112233445566778899aabbccddeeff";
    let xml = format!(
        r#"<msg><img aeskey="{aes}" cdnbigimgurl="file_orig_{sid}" cdnmidimgurl="file_std_{sid}" hdlength="{orig_len}" length="{std_len}" /></msg>"#
    );
    let projected = core
        .project_accepted_media(
            "one",
            peer,
            3,
            &xml,
            "[Photo]",
            1_700_000_100,
            sid,
            &format!("dl-img-{sid}"),
        )
        .unwrap();
    crate::message_id(&projected).unwrap()
}

async fn wait_ready(core: &Core, id: &str) -> MessageDownload {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let dl = core.message_download_with_scope("one", id, true).unwrap();
        if dl.state != DownloadBundleState::Preparing {
            return dl;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "download bundle did not settle in time: {dl:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn preview_and_single_file_raw_text_and_image_download() {
    let (_tmp, core, _up, orig_bytes, std_bytes) = test_core(false);
    let text_id = crate::message_id(
        &core
            .project_accepted_text(
                "one",
                "peer_a",
                "Hello download world",
                1_700_000_010,
                "91001",
                "dl-text-1",
            )
            .unwrap(),
    )
    .unwrap();
    let img_id = seed_image_message(&core, "peer_a", orig_bytes.len(), std_bytes.len(), "91002");

    // Preview single image reports original upgrade delta and SingleFile packaging.
    let preview = core
        .preview_message_download_with_scope(
            "one",
            &MessageDownloadRequest {
                message_ids: vec![img_id.clone()],
                source_thread_id: Some("peer_a".into()),
                quality: None,
                cached_only: None,
            },
            true,
        )
        .unwrap();
    assert_eq!(preview.packaging, DownloadPackaging::SingleFile);
    assert_eq!(preview.quality, DownloadQuality::Original);
    assert!(!preview.includes_text_file);
    assert_eq!(preview.original_upgrade.upgradable_count, 1);

    // Single text download streams raw UTF-8 text (no ZIP wrapper).
    let text_dl = core
        .create_message_download_with_scope(
            "one",
            MessageDownloadRequest {
                message_ids: vec![text_id],
                source_thread_id: None,
                quality: None,
                cached_only: None,
            },
            false,
        )
        .await
        .unwrap();
    assert_eq!(text_dl.state, DownloadBundleState::Ready);
    assert_eq!(text_dl.packaging, DownloadPackaging::SingleFile);
    let mut text_content = core
        .open_message_download_content_with_scope("one", &text_dl.id, false)
        .unwrap();
    assert_eq!(text_content.content_type, "text/plain; charset=utf-8");
    let mut raw_text = String::new();
    text_content.body.read_to_string(&mut raw_text).unwrap();
    assert!(raw_text.contains("Hello download world"));

    // Single image download fetches original and streams raw PNG bytes (no ZIP wrapper).
    let img_dl = core
        .create_message_download_with_scope(
            "one",
            MessageDownloadRequest {
                message_ids: vec![img_id],
                source_thread_id: None,
                quality: Some(DownloadQuality::Original),
                cached_only: None,
            },
            true,
        )
        .await
        .unwrap();
    let ready = wait_ready(&core, &img_dl.id).await;
    assert_eq!(ready.state, DownloadBundleState::Ready);
    assert_eq!(ready.packaging, DownloadPackaging::SingleFile);
    assert_eq!(ready.suggested_filename, "photo.png");
    let mut img_content = core
        .open_message_download_content_with_scope("one", &ready.id, true)
        .unwrap();
    assert_eq!(img_content.content_type, "image/png");
    assert_eq!(img_content.filename, "photo.png");
    let mut raw_img = Vec::new();
    img_content.body.read_to_end(&mut raw_img).unwrap();
    assert_eq!(raw_img.len() as u64, img_content.byte_length);
    assert_eq!(raw_img, orig_bytes);
}

#[tokio::test]
async fn multi_item_zip_streams_messages_manifest_and_auto_fallbacks_on_original_failure() {
    let (_tmp, core, _up, orig_bytes, std_bytes) = test_core(true);
    let text_id = crate::message_id(
        &core
            .project_accepted_text(
                "one",
                "peer_b",
                "First note",
                1_700_000_010,
                "92001",
                "dl-zip-1",
            )
            .unwrap(),
    )
    .unwrap();
    let card_xml =
        r#"<msg username="v3_contact@stranger" nickname="Grace Hopper" city="New York" />"#;
    let card_id = crate::message_id(
        &core
            .project_accepted_media(
                "one",
                "peer_b",
                42,
                card_xml,
                "[Contact card] Grace Hopper",
                1_700_000_020,
                "92002",
                "dl-zip-2",
            )
            .unwrap(),
    )
    .unwrap();
    let img_id = seed_image_message(&core, "peer_b", orig_bytes.len(), std_bytes.len(), "92003");

    // Request out of chronological order; planner sorts chronologically.
    let created = core
        .create_message_download_with_scope(
            "one",
            MessageDownloadRequest {
                message_ids: vec![img_id.clone(), card_id.clone(), text_id.clone()],
                source_thread_id: Some("peer_b".into()),
                quality: Some(DownloadQuality::Original),
                cached_only: None,
            },
            true,
        )
        .await
        .unwrap();
    let ready = wait_ready(&core, &created.id).await;
    assert_eq!(ready.state, DownloadBundleState::Ready);
    assert_eq!(ready.packaging, DownloadPackaging::Zip);
    assert_eq!(ready.summary.included_items, 3);
    assert_eq!(ready.summary.fallback_items, 1);

    let img_item = ready.items.iter().find(|i| i.message_id == img_id).unwrap();
    assert_eq!(img_item.state, DownloadItemState::FallbackReady);
    assert_eq!(img_item.requested_variant, DownloadVariant::Original);
    assert_eq!(img_item.resolved_variant, Some(DownloadVariant::Standard));
    assert_eq!(
        img_item.fallback_reason,
        Some(DownloadFallbackReason::OriginalFailed)
    );
    let img_archive_path = img_item.archive_path.clone().unwrap();
    assert_eq!(img_archive_path, "01_photo.png");

    // Stream ZIP to a file and verify exact Content-Length + safe extraction.
    let mut stream = core
        .open_message_download_content_with_scope("one", &ready.id, true)
        .unwrap();
    assert_eq!(stream.content_type, "application/zip");
    let mut zip_bytes = Vec::new();
    stream.body.read_to_end(&mut zip_bytes).unwrap();
    assert_eq!(zip_bytes.len() as u64, stream.byte_length);
    assert_eq!(Some(stream.byte_length), ready.content_bytes);

    let extract_tmp = tempfile::tempdir().unwrap();
    let zip_path = extract_tmp.path().join("bundle.zip");
    std::fs::write(&zip_path, &zip_bytes).unwrap();
    let out_dir = extract_tmp.path().join("extracted");
    extract_zip_file_to_new_dir(&zip_path, &out_dir).unwrap();

    let messages_txt = std::fs::read_to_string(out_dir.join("messages.txt")).unwrap();
    assert!(messages_txt.contains("First note"));
    assert!(messages_txt.contains("Grace Hopper"));
    assert!(messages_txt.contains(&img_archive_path));
    assert!(messages_txt.contains("fallback: original_failed"));

    let manifest_raw = std::fs::read_to_string(out_dir.join("manifest.json")).unwrap();
    let manifest: serde_json::Value = serde_json::from_str(&manifest_raw).unwrap();
    assert_eq!(manifest["version"], 1);
    assert_eq!(manifest["summary"]["fallbackItems"], 1);
    assert_eq!(
        std::fs::read(out_dir.join(&img_archive_path)).unwrap(),
        std_bytes
    );
}

#[tokio::test]
async fn scope_validation_cancel_and_logout_invalidate_ephemeral_bundles() {
    let (_tmp, core, _up, orig_bytes, std_bytes) = test_core(false);
    let text_id = crate::message_id(
        &core
            .project_accepted_text(
                "one",
                "peer_c",
                "Text only",
                1_700_000_010,
                "93001",
                "dl-guard-1",
            )
            .unwrap(),
    )
    .unwrap();
    let img_id = seed_image_message(&core, "peer_c", orig_bytes.len(), std_bytes.len(), "93002");

    // Empty, duplicate, and source_thread mismatch validation.
    assert_eq!(
        core.preview_message_download_with_scope(
            "one",
            &MessageDownloadRequest {
                message_ids: vec![],
                source_thread_id: None,
                quality: None,
                cached_only: None,
            },
            true
        )
        .unwrap_err(),
        DownloadError::InvalidRequest
    );
    assert_eq!(
        core.preview_message_download_with_scope(
            "one",
            &MessageDownloadRequest {
                message_ids: vec![text_id.clone(), text_id.clone()],
                source_thread_id: None,
                quality: None,
                cached_only: None,
            },
            true
        )
        .unwrap_err(),
        DownloadError::InvalidRequest
    );
    assert_eq!(
        core.preview_message_download_with_scope(
            "one",
            &MessageDownloadRequest {
                message_ids: vec![text_id.clone()],
                source_thread_id: Some("wrong_peer".into()),
                quality: None,
                cached_only: None,
            },
            true
        )
        .unwrap_err(),
        DownloadError::SourceThreadMismatch
    );
    // Read-only scope blocks media selection.
    assert_eq!(
        core.preview_message_download_with_scope(
            "one",
            &MessageDownloadRequest {
                message_ids: vec![img_id],
                source_thread_id: None,
                quality: None,
                cached_only: None,
            },
            false
        )
        .unwrap_err(),
        DownloadError::MediaScopeRequired
    );

    // Cancel removes ephemeral bundle.
    let bundle = core
        .create_message_download_with_scope(
            "one",
            MessageDownloadRequest {
                message_ids: vec![text_id.clone()],
                source_thread_id: None,
                quality: None,
                cached_only: None,
            },
            false,
        )
        .await
        .unwrap();
    let cancelled = core
        .cancel_message_download_with_scope("one", &bundle.id, false)
        .unwrap();
    assert_eq!(cancelled.state, DownloadBundleState::Cancelled);
    assert_eq!(
        core.message_download_with_scope("one", &bundle.id, false)
            .unwrap_err(),
        DownloadError::NotFound
    );

    // Logout invalidates any live ephemeral bundles for the account.
    let bundle2 = core
        .create_message_download_with_scope(
            "one",
            MessageDownloadRequest {
                message_ids: vec![text_id],
                source_thread_id: None,
                quality: None,
                cached_only: None,
            },
            false,
        )
        .await
        .unwrap();
    core.logout_local("one").unwrap();
    assert_eq!(
        core.message_download_with_scope("one", &bundle2.id, false)
            .unwrap_err(),
        DownloadError::NotFound
    );
}

#[tokio::test]
async fn disconnected_account_skips_uncached_media_without_hanging() {
    let (_tmp, core, _up, orig_bytes, std_bytes) = test_core(false);
    let text_id = crate::message_id(
        &core
            .project_accepted_text(
                "one",
                "peer_d",
                "Offline note",
                1_700_000_010,
                "94001",
                "dl-disc-1",
            )
            .unwrap(),
    )
    .unwrap();
    let img_id = seed_image_message(&core, "peer_d", orig_bytes.len(), std_bytes.len(), "94002");

    core.store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();

    let bundle = core
        .create_message_download_with_scope(
            "one",
            MessageDownloadRequest {
                message_ids: vec![text_id, img_id.clone()],
                source_thread_id: Some("peer_d".into()),
                quality: Some(DownloadQuality::Original),
                cached_only: None,
            },
            true,
        )
        .await
        .unwrap();
    assert_eq!(bundle.state, DownloadBundleState::Ready);
    assert_eq!(bundle.summary.included_items, 1);
    assert_eq!(bundle.summary.skipped_items, 1);
    let skipped = bundle
        .items
        .iter()
        .find(|i| i.message_id == img_id)
        .unwrap();
    assert_eq!(skipped.state, DownloadItemState::Skipped);
    assert_eq!(skipped.reason, Some(DownloadItemReason::MediaDisconnected));
}

#[tokio::test]
async fn pre_existing_shared_job_survives_bundle_cancel() {
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let (_tmp, core, _up, orig_bytes, std_bytes) =
        test_core_with_opts(false, false, Some(gate.clone()));
    let img_id = seed_image_message(&core, "peer_e", orig_bytes.len(), std_bytes.len(), "95001");

    // Pre-existing transfer owned by another consumer (e.g. forward / auto-download / API).
    let shared_job = core
        .start_media_transfer(
            "one",
            crate::MediaTransferRequest {
                message_id: img_id.clone(),
                asset_id: None,
                quality: crate::MediaVariant::Original,
            },
        )
        .unwrap();

    let bundle = core
        .create_message_download_with_scope(
            "one",
            MessageDownloadRequest {
                message_ids: vec![img_id],
                source_thread_id: Some("peer_e".into()),
                quality: Some(DownloadQuality::Original),
                cached_only: None,
            },
            true,
        )
        .await
        .unwrap();

    // Wait until the bundle worker observes and attaches to the shared job.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let state = core
            .message_download_with_scope("one", &bundle.id, true)
            .unwrap();
        if state.items[0].job_id.as_deref() == Some(shared_job.id.as_str()) {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Cancelling the download bundle must NOT cancel the shared job.
    let cancelled = core
        .cancel_message_download_with_scope("one", &bundle.id, true)
        .unwrap();
    assert_eq!(cancelled.state, DownloadBundleState::Cancelled);
    tokio::time::sleep(Duration::from_millis(160)).await;
    let job_after = core.media_job("one", &shared_job.id).unwrap();
    assert!(
        !job_after.cancel_requested && job_after.state != "cancelled",
        "shared job should survive bundle cancel: {job_after:?}"
    );

    // Release gate and confirm the shared job completes cleanly.
    {
        let (lock, cvar) = &*gate;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
    let finish_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let done = core.media_job("one", &shared_job.id).unwrap();
        if done.state == "available" {
            break;
        }
        assert!(
            tokio::time::Instant::now() < finish_deadline,
            "shared job did not complete: {done:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn queue_full_keeps_item_queued_and_recovers_original_when_slot_opens() {
    let (_tmp, core, _up, orig_bytes, std_bytes) = test_core(false);
    let img_id = seed_image_message(&core, "peer_f", orig_bytes.len(), std_bytes.len(), "96001");

    // Fill the account's 100-job queue with unrelated queued jobs.
    let dummy_hash = "0".repeat(64);
    for i in 0..100 {
        let id = format!("dummy_job_{i}");
        let key = format!("download:dummy_asset_{i}");
        let _ = core
            .store
            .create_media_job(
                "one",
                &id,
                &key,
                &dummy_hash,
                "download",
                &serde_json::json!({"assetId": format!("dummy_asset_{i}"), "completedBytes": 0}),
                b"",
            )
            .unwrap();
    }

    let bundle = core
        .create_message_download_with_scope(
            "one",
            MessageDownloadRequest {
                message_ids: vec![img_id],
                source_thread_id: Some("peer_f".into()),
                quality: Some(DownloadQuality::Original),
                cached_only: None,
            },
            true,
        )
        .await
        .unwrap();

    // Wait across multiple worker poll ticks and assert the item stays Queued (no premature fallback).
    tokio::time::sleep(Duration::from_millis(320)).await;
    let mid = core
        .message_download_with_scope("one", &bundle.id, true)
        .unwrap();
    assert_eq!(mid.state, DownloadBundleState::Preparing);
    assert_eq!(mid.items[0].state, DownloadItemState::Queued);
    assert_eq!(mid.items[0].fallback_reason, None);

    // Free a queue slot; the bundle should immediately acquire the original copy.
    core.store.cancel_media_job("one", "dummy_job_0").unwrap();
    let ready = wait_ready(&core, &bundle.id).await;
    assert_eq!(ready.state, DownloadBundleState::Ready);
    assert_eq!(ready.items[0].state, DownloadItemState::Ready);
    assert_eq!(
        ready.items[0].resolved_variant,
        Some(DownloadVariant::Original)
    );
    assert_eq!(ready.items[0].fallback_reason, None);
}

#[tokio::test]
async fn session_renewal_mid_download_does_not_cancel_bundle() {
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let (_tmp, core, _up, orig_bytes, std_bytes) =
        test_core_with_opts(false, true, Some(gate.clone()));
    let img_id = seed_image_message(&core, "peer_g", orig_bytes.len(), std_bytes.len(), "97001");

    assert_eq!(core.account_state("one").unwrap().session_key, vec![1; 16]);
    let bundle = core
        .create_message_download_with_scope(
            "one",
            MessageDownloadRequest {
                message_ids: vec![img_id],
                source_thread_id: Some("peer_g".into()),
                quality: Some(DownloadQuality::Original),
                cached_only: None,
            },
            true,
        )
        .await
        .unwrap();

    // Wait until `media_transport_route` has renewed and persisted the session keys mid-transfer.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if core.account_state("one").unwrap().session_key == vec![9; 16] {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Wait across multiple worker poll ticks; the bundle must remain Preparing (not Cancelled).
    tokio::time::sleep(Duration::from_millis(280)).await;
    let mid = core
        .message_download_with_scope("one", &bundle.id, true)
        .unwrap();
    assert_eq!(mid.state, DownloadBundleState::Preparing);

    // Release the CDN transfer and verify the bundle finishes Ready with the Original bytes.
    {
        let (lock, cvar) = &*gate;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
    let ready = wait_ready(&core, &bundle.id).await;
    assert_eq!(ready.state, DownloadBundleState::Ready);
    assert_eq!(
        ready.items[0].resolved_variant,
        Some(DownloadVariant::Original)
    );

    // A further key renewal after the bundle is Ready must not drop it either.
    let mut renewed_again = core.account_state("one").unwrap();
    renewed_again.session_key = vec![5; 16];
    let sealed = core
        .vault
        .seal(
            "one",
            "account-state",
            &serde_json::to_vec(&renewed_again).unwrap(),
        )
        .unwrap();
    core.store
        .save_active_authorization("one", &sealed)
        .unwrap();

    let mut content = core
        .open_message_download_content_with_scope("one", &ready.id, true)
        .unwrap();
    let mut bytes = Vec::new();
    content.body.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, orig_bytes);

    // A bundle created with a stale validated-generation (e.g. after daemon restart before
    // the first sync/heartbeat) must remain valid after heartbeat writes the current generation.
    core.store
        .put_runtime("one", "validated-generation", b"previous-process-gen")
        .unwrap();
    let stale_bundle = core
        .create_message_download_with_scope(
            "one",
            MessageDownloadRequest {
                message_ids: vec![seed_image_message(
                    &core,
                    "peer_g",
                    orig_bytes.len(),
                    std_bytes.len(),
                    "97002",
                )],
                source_thread_id: Some("peer_g".into()),
                quality: Some(DownloadQuality::Original),
                cached_only: None,
            },
            true,
        )
        .await
        .unwrap();
    core.store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    let stale_ready = wait_ready(&core, &stale_bundle.id).await;
    assert_eq!(stale_ready.state, DownloadBundleState::Ready);

    // Explicit disconnect clears previously created bundles.
    core.disconnect("one").unwrap();
    assert_eq!(
        core.message_download_with_scope("one", &ready.id, true)
            .unwrap_err(),
        DownloadError::NotFound
    );
    assert_eq!(
        core.message_download_with_scope("one", &stale_ready.id, true)
            .unwrap_err(),
        DownloadError::NotFound
    );
}
