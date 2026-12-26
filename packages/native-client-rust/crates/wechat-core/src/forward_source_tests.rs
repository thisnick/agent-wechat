use super::super::*;
use super::{pick_forward_cached_asset, pick_forward_download_candidates};
use crate::ImageSendQuality;
use std::collections::HashMap;
use std::sync::Mutex as StdMutex;
use wechat_protocol::media::{
    decrypt_cdn, DownloadedMedia, MediaDescriptor, MediaQuality, PreparedImageUpload,
    PreparedStandardImageUpload, PreparedUpload, PreparedVideoUpload, UploadedImage, UploadedMedia,
    UploadedVideo,
};
use wechat_protocol::media_send::{MediaSendResult, SendStatus};
use wechat_protocol::protobuf as p;

#[derive(Clone, Debug)]
struct CapturedImageUpload {
    with_original: bool,
    original_bytes: Option<Vec<u8>>,
    standard_bytes: Vec<u8>,
}

type DownloadGate = Arc<(StdMutex<bool>, std::sync::Condvar)>;

#[derive(Default)]
struct ForwardMediaUpstream {
    stored: StdMutex<HashMap<(String, u32), Vec<u8>>>,
    blocked_downloads: StdMutex<HashMap<(String, u32), DownloadGate>>,
    image_uploads: StdMutex<Vec<CapturedImageUpload>>,
    next_id: StdMutex<u64>,
}

impl ForwardMediaUpstream {
    fn store_object(&self, file_id: &str, quality: MediaQuality, bytes: Vec<u8>) {
        self.stored
            .lock()
            .unwrap()
            .insert((file_id.to_owned(), quality.filetype()), bytes);
    }

    fn block_download(&self, file_id: &str, quality: MediaQuality) -> DownloadGate {
        let gate = Arc::new((StdMutex::new(false), std::sync::Condvar::new()));
        self.blocked_downloads
            .lock()
            .unwrap()
            .insert((file_id.to_owned(), quality.filetype()), gate.clone());
        gate
    }

    fn next_file_id(&self) -> String {
        let mut guard = self.next_id.lock().unwrap();
        *guard += 1;
        format!("3057020100044b{:04x}", *guard)
    }

    fn make_uploaded(
        &self,
        file_id: &str,
        aes_key: &[u8],
        quality: MediaQuality,
        plaintext: Vec<u8>,
        file_name: &str,
        dimensions: Option<(u32, u32)>,
    ) -> UploadedMedia {
        let md5 = format!("{:x}", md5::Md5::digest(&plaintext));
        let sha256 = digest(&plaintext);
        let len = plaintext.len() as u32;
        self.store_object(file_id, quality, plaintext);
        UploadedMedia {
            descriptor: MediaDescriptor {
                file_id: file_id.to_owned(),
                aes_key: aes_key.to_vec(),
                quality,
                expected_bytes: Some(u64::from(len)),
                expected_md5: Some(md5.clone()),
                strict_size: true,
                expires_at: None,
            },
            plaintext_bytes: len,
            md5,
            sha256,
            file_name: file_name.to_owned(),
            width: dimensions.map(|(w, _)| w),
            height: dimensions.map(|(_, h)| h),
        }
    }
}

struct ForwardMediaTransport(Arc<ForwardMediaUpstream>);

impl crate::upstream::media::MediaTransport for ForwardMediaTransport {
    fn download(
        &self,
        descriptor: &MediaDescriptor,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<DownloadedMedia> {
        let gate = self
            .0
            .blocked_downloads
            .lock()
            .unwrap()
            .get(&(descriptor.file_id.clone(), descriptor.quality.filetype()))
            .cloned();
        if let Some(gate) = gate {
            let (lock, cvar) = &*gate;
            let released = lock.lock().unwrap();
            let _ = cvar.wait_timeout_while(released, Duration::from_secs(10), |done| !*done);
        }
        let bytes = self
            .0
            .stored
            .lock()
            .unwrap()
            .get(&(descriptor.file_id.clone(), descriptor.quality.filetype()))
            .cloned()
            .context("synthetic_cdn_object_missing")?;
        let md5 = format!("{:x}", md5::Md5::digest(&bytes));
        Ok(DownloadedMedia {
            sha256: digest(&bytes),
            md5,
            bytes,
            requested_quality: descriptor.quality,
            substituted_filetype: None,
            picture_format: None,
            advertised_size_matches: Some(true),
        })
    }

    fn upload(
        &self,
        prepared: &PreparedUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedMedia> {
        let raw = decrypt_cdn(&prepared.encrypted, &prepared.aes_key)?;
        let file_id = self.0.next_file_id();
        Ok(self.0.make_uploaded(
            &file_id,
            &prepared.aes_key,
            prepared.kind,
            raw,
            &prepared.file_name,
            None,
        ))
    }

    fn upload_image(
        &self,
        prepared: &PreparedImageUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedImage> {
        let key = &prepared.original.aes_key;
        let orig = decrypt_cdn(&prepared.original.encrypted, key)?;
        let std = decrypt_cdn(&prepared.standard.encrypted, key)?;
        let thumb = decrypt_cdn(&prepared.thumbnail.encrypted, key)?;
        self.0
            .image_uploads
            .lock()
            .unwrap()
            .push(CapturedImageUpload {
                with_original: true,
                original_bytes: Some(orig.clone()),
                standard_bytes: std.clone(),
            });
        let file_id = self.0.next_file_id();
        Ok(UploadedImage {
            original: Some(self.0.make_uploaded(
                &file_id,
                key,
                MediaQuality::Original,
                orig,
                &prepared.original.file_name,
                Some((prepared.width, prepared.height)),
            )),
            standard: self.0.make_uploaded(
                &file_id,
                key,
                MediaQuality::Standard,
                std,
                &prepared.original.file_name,
                Some((prepared.standard.width, prepared.standard.height)),
            ),
            thumbnail: self.0.make_uploaded(
                &file_id,
                key,
                MediaQuality::Thumbnail,
                thumb,
                &prepared.original.file_name,
                Some((prepared.thumbnail.width, prepared.thumbnail.height)),
            ),
        })
    }

    fn upload_standard_image(
        &self,
        prepared: &PreparedStandardImageUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedImage> {
        let key = &prepared.standard.aes_key;
        let std = decrypt_cdn(&prepared.standard.encrypted, key)?;
        let thumb = decrypt_cdn(&prepared.thumbnail.encrypted, key)?;
        self.0
            .image_uploads
            .lock()
            .unwrap()
            .push(CapturedImageUpload {
                with_original: false,
                original_bytes: None,
                standard_bytes: std.clone(),
            });
        let file_id = self.0.next_file_id();
        Ok(UploadedImage {
            original: None,
            standard: self.0.make_uploaded(
                &file_id,
                key,
                MediaQuality::Standard,
                std,
                &prepared.standard.file_name,
                Some((prepared.width, prepared.height)),
            ),
            thumbnail: self.0.make_uploaded(
                &file_id,
                key,
                MediaQuality::Thumbnail,
                thumb,
                &prepared.standard.file_name,
                Some((prepared.thumbnail.width, prepared.thumbnail.height)),
            ),
        })
    }

    fn upload_video(
        &self,
        _: &PreparedVideoUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedVideo> {
        unreachable!("video upload not used in this test")
    }
}

impl crate::upstream::Upstream for Arc<ForwardMediaUpstream> {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }

    fn media_transport_route(
        &self,
        _: &mut AccountState,
        _: Option<wechat_protocol::media::LargeCdnRoute>,
    ) -> Result<Box<dyn crate::upstream::media::MediaTransport>> {
        Ok(Box::new(ForwardMediaTransport(self.clone())))
    }

    fn submit_media(
        &self,
        _: &mut AccountState,
        _: crate::upstream::media::MediaSubmission<'_>,
    ) -> Result<MediaSendResult> {
        let mut guard = self.next_id.lock().unwrap();
        *guard += 1;
        Ok(MediaSendResult {
            status: SendStatus::ServerAccepted,
            service_code: 0,
            server_message_id: Some((700_000 + *guard).to_string()),
            client_id_matches: Some(true),
        })
    }
}

fn fixture(upstream: Arc<ForwardMediaUpstream>) -> (tempfile::TempDir, Arc<Core>) {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(crate::Store::open(&temp.path().join("data")).unwrap());
    let core = Core::with_upstream(store.clone(), None, Arc::new(upstream)).unwrap();
    core.create_account("one").unwrap();
    let mut state = crate::runtime::tests::state();
    state.database_password = vec![7; 32];
    state.key_info = vec![8; 32];
    state.auto_auth_key = p::message(&[
        p::bytes(1, &p::buffer(&[1; 16])),
        p::bytes(2, &p::buffer(&[2; 16])),
    ])
    .unwrap();
    core.test_managed_profile("one", &state).unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    (temp, core)
}

fn seed_image_message_uncached(
    core: &Core,
    server_id: &str,
    include_original: bool,
    orig_bytes: &[u8],
    std_bytes: &[u8],
) -> String {
    let md5 = format!("{:x}", md5::Md5::digest(orig_bytes));
    let orig_len = orig_bytes.len();
    let std_len = std_bytes.len();
    let key = "00112233445566778899aabbccddeeff";
    let xml = if include_original {
        format!(
            "<msg><img aeskey=\"{key}\" encryver=\"1\" \
             cdnbigimgurl=\"src-big-{server_id}\" hdlength=\"{orig_len}\" md5=\"{md5}\" \
             cdnmidimgurl=\"src-mid-{server_id}\" length=\"{std_len}\" \
             cdnthumburl=\"src-thumb-{server_id}\" cdnthumbaeskey=\"{key}\" cdnthumblength=\"128\"/></msg>"
        )
    } else {
        format!(
            "<msg><img aeskey=\"{key}\" encryver=\"1\" \
             cdnmidimgurl=\"src-mid-{server_id}\" length=\"{std_len}\" \
             cdnthumburl=\"src-thumb-{server_id}\" cdnthumbaeskey=\"{key}\" cdnthumblength=\"128\"/></msg>"
        )
    };
    let row = core
        .project_accepted_media(
            "one",
            "source",
            3,
            &xml,
            "",
            1_700_000_000,
            server_id,
            &format!("seed-{server_id}"),
        )
        .unwrap();
    crate::message_id(&row).unwrap()
}

fn seed_image_message(
    core: &Core,
    server_id: &str,
    include_original: bool,
    bytes: &[u8],
    mime: &str,
    cached_variant: MediaVariant,
    actual_variant: Option<MediaVariant>,
) -> String {
    let msg_id = seed_image_message_uncached(core, server_id, include_original, bytes, bytes);
    let assets = core.media_assets("one", &msg_id).unwrap();
    let asset = assets
        .into_iter()
        .find(|a| a.variant == cached_variant)
        .unwrap();
    core.cache_asset("one", &asset.id, bytes, mime, actual_variant, None)
        .unwrap();
    msg_id
}

fn sample_jpeg_with_comment(comment: &[u8]) -> Vec<u8> {
    let img = image::RgbImage::from_fn(240, 160, |x, y| {
        image::Rgb([(x % 251) as u8, (y % 251) as u8, ((x + y) % 251) as u8])
    });
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 92)
        .encode_image(&img)
        .unwrap();
    let mut segment = vec![0xff, 0xfe];
    segment.extend(((comment.len() + 2) as u16).to_be_bytes());
    segment.extend_from_slice(comment);
    [&jpeg[..2], &segment, &jpeg[2..]].concat()
}

async fn wait_forward(core: &Core, id: &str) -> Operation {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let op = core.store.operation("one", id).unwrap();
            if !matches!(op.state.as_str(), "queued" | "running") {
                break op;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn separate_forward_preserves_original_image_when_resolved_variant_is_original() {
    let upstream = Arc::new(ForwardMediaUpstream::default());
    let (_temp, core) = fixture(upstream.clone());
    let png = include_bytes!("../tests/fixtures/send-images/palette-banner.png");
    let orig_msg = seed_image_message(
        &core,
        "81001",
        true,
        png,
        "image/png",
        MediaVariant::Original,
        Some(MediaVariant::Original),
    );
    let std_only_msg = seed_image_message(
        &core,
        "81002",
        false,
        png,
        "image/png",
        MediaVariant::Standard,
        Some(MediaVariant::Standard),
    );

    // 1. Source with cached verified Original -> forwarded as Original, preserving exact PNG bytes.
    let fwd_orig = core
        .forward_messages(
            "one",
            "fwd-orig-png",
            MessageForwardRequest {
                destination: "peer".into(),
                message_ids: vec![orig_msg],
                source_thread_id: Some("source".into()),
                mode: MessageForwardMode::Separate,
                title: None,
                note: None,
            },
        )
        .await
        .unwrap();
    let done_orig = wait_forward(&core, &fwd_orig.id).await;
    assert_eq!(done_orig.state, "succeeded", "{done_orig:?}");
    let uploads = upstream.image_uploads.lock().unwrap().clone();
    assert_eq!(uploads.len(), 1);
    assert!(
        uploads[0].with_original,
        "separate forward of a verified original image must upload an original variant"
    );
    assert_eq!(uploads[0].original_bytes.as_deref(), Some(png.as_slice()));
    assert_eq!(
        image::guess_format(&uploads[0].standard_bytes).unwrap(),
        image::ImageFormat::Png,
        "small palette PNG standard copy must remain PNG"
    );
    assert!(uploads[0].standard_bytes.len() <= png.len());

    let out_msg_id = done_orig.result["items"][0]["localMessageId"]
        .as_str()
        .unwrap();
    let out_assets = core.media_assets("one", out_msg_id).unwrap();
    let out_orig = out_assets
        .iter()
        .find(|a| a.variant == MediaVariant::Original)
        .expect("forwarded message must advertise an original variant");
    assert_eq!(out_orig.sha256.as_deref(), Some(digest(png).as_str()));

    // 2. Source with ONLY Standard -> forwarded as Standard (no original uploaded or advertised).
    let fwd_std = core
        .forward_messages(
            "one",
            "fwd-std-only",
            MessageForwardRequest {
                destination: "peer".into(),
                message_ids: vec![std_only_msg],
                source_thread_id: Some("source".into()),
                mode: MessageForwardMode::Separate,
                title: None,
                note: None,
            },
        )
        .await
        .unwrap();
    let done_std = wait_forward(&core, &fwd_std.id).await;
    assert_eq!(done_std.state, "succeeded", "{done_std:?}");
    let uploads = upstream.image_uploads.lock().unwrap().clone();
    assert_eq!(uploads.len(), 2);
    assert!(
        !uploads[1].with_original,
        "separate forward of a standard-only image must not label it original"
    );
    assert_eq!(
        image::guess_format(&uploads[1].standard_bytes).unwrap(),
        image::ImageFormat::Png
    );
    assert!(uploads[1].standard_bytes.len() <= png.len());
    let out_std_msg_id = done_std.result["items"][0]["localMessageId"]
        .as_str()
        .unwrap();
    let out_std_assets = core.media_assets("one", out_std_msg_id).unwrap();
    assert!(
        !out_std_assets
            .iter()
            .any(|a| a.variant == MediaVariant::Original),
        "standard-only forward must not advertise an original variant"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn separate_forward_downloads_uncached_original_jpeg_and_keeps_original_bytes() {
    let upstream = Arc::new(ForwardMediaUpstream::default());
    let (_temp, core) = fixture(upstream.clone());
    let jpeg = sample_jpeg_with_comment(b"camera-meta");
    upstream.store_object("src-big-81003", MediaQuality::Original, jpeg.clone());
    upstream.store_object("src-mid-81003", MediaQuality::Standard, jpeg.clone());
    let msg_id = seed_image_message_uncached(&core, "81003", true, &jpeg, &jpeg);

    let fwd = core
        .forward_messages(
            "one",
            "fwd-download-orig-jpeg",
            MessageForwardRequest {
                destination: "peer".into(),
                message_ids: vec![msg_id],
                source_thread_id: Some("source".into()),
                mode: MessageForwardMode::Separate,
                title: None,
                note: None,
            },
        )
        .await
        .unwrap();
    let done = wait_forward(&core, &fwd.id).await;
    assert_eq!(done.state, "succeeded", "{done:?}");

    let uploads = upstream.image_uploads.lock().unwrap().clone();
    assert_eq!(uploads.len(), 1);
    assert!(uploads[0].with_original);
    assert_eq!(uploads[0].original_bytes.as_deref(), Some(jpeg.as_slice()));
    assert_eq!(
        image::guess_format(&uploads[0].standard_bytes).unwrap(),
        image::ImageFormat::Jpeg
    );
    assert!(
        !uploads[0]
            .standard_bytes
            .windows(b"camera-meta".len())
            .any(|w| w == b"camera-meta"),
        "standard JPEG copy must strip source JPEG metadata"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn separate_forward_never_labels_downgraded_or_unverified_cached_copy_as_original() {
    let upstream = Arc::new(ForwardMediaUpstream::default());
    let (_temp, core) = fixture(upstream.clone());
    let png = include_bytes!("../tests/fixtures/send-images/palette-banner.png");
    let downgraded = seed_image_message(
        &core,
        "81004",
        true,
        png,
        "image/png",
        MediaVariant::Original,
        Some(MediaVariant::Standard),
    );
    let unverified = seed_image_message(
        &core,
        "81005",
        true,
        png,
        "image/png",
        MediaVariant::Original,
        None,
    );

    for (key, msg_id) in [
        ("fwd-downgraded", downgraded),
        ("fwd-unverified", unverified),
    ] {
        let fwd = core
            .forward_messages(
                "one",
                key,
                MessageForwardRequest {
                    destination: "peer".into(),
                    message_ids: vec![msg_id],
                    source_thread_id: Some("source".into()),
                    mode: MessageForwardMode::Separate,
                    title: None,
                    note: None,
                },
            )
            .await
            .unwrap();
        let done = wait_forward(&core, &fwd.id).await;
        assert_eq!(done.state, "succeeded", "{key}: {done:?}");
    }

    let uploads = upstream.image_uploads.lock().unwrap().clone();
    assert_eq!(uploads.len(), 2);
    assert!(
        !uploads[0].with_original,
        "Original slot whose actual_variant is Standard must not be forwarded as original"
    );
    assert!(
        !uploads[1].with_original,
        "Original slot whose actual_variant is None (unverified) must not be forwarded as original"
    );
}

#[test]
fn forward_variant_selection_and_quality_guards_thumbnails_unverified_and_video() {
    let mk = |id: &str,
              variant: MediaVariant,
              actual_variant: Option<MediaVariant>,
              state: &str| crate::MediaAsset {
        id: id.into(),
        account_id: "one".into(),
        message_id: Some("m1".into()),
        favorite_id: None,
        item_id: None,
        kind: MediaKind::Image,
        variant,
        actual_variant,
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

    // Original slot holding thumbnail bytes is rejected from both cache and download candidates.
    let thumb_in_orig = vec![
        mk(
            "orig-thumb",
            MediaVariant::Original,
            Some(MediaVariant::Thumbnail),
            "available",
        ),
        mk("std-pending", MediaVariant::Standard, None, "pending"),
    ];
    assert!(pick_forward_cached_asset(&thumb_in_orig).is_none());
    let dl = pick_forward_download_candidates(&thumb_in_orig);
    assert_eq!(dl.len(), 1);
    assert_eq!(dl[0].id, "std-pending");

    // Verified Standard beats an unverified or downgraded Original slot.
    let mixed = vec![
        mk("orig-unverified", MediaVariant::Original, None, "available"),
        mk(
            "std-verified",
            MediaVariant::Standard,
            Some(MediaVariant::Standard),
            "available",
        ),
    ];
    assert_eq!(
        pick_forward_cached_asset(&mixed).unwrap().id,
        "std-verified"
    );

    // Only verified Original images get ImageSendQuality::Original; videos and other kinds stay None.
    assert_eq!(
        forward_image_quality(MediaKind::Image, Some(MediaVariant::Original)),
        Some(ImageSendQuality::Original)
    );
    assert_eq!(
        forward_image_quality(MediaKind::Image, Some(MediaVariant::Standard)),
        None
    );
    assert_eq!(forward_image_quality(MediaKind::Image, None), None);
    assert_eq!(
        forward_image_quality(MediaKind::Video, Some(MediaVariant::Original)),
        None
    );
    assert_eq!(
        forward_image_quality(MediaKind::File, Some(MediaVariant::Original)),
        None
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn separate_forward_executes_legacy_queued_plan_as_original() {
    let upstream = Arc::new(ForwardMediaUpstream::default());
    let (_temp, core) = fixture(upstream.clone());
    let png = include_bytes!("../tests/fixtures/send-images/palette-banner.png");
    let orig_msg = seed_image_message(
        &core,
        "81006",
        true,
        png,
        "image/png",
        MediaVariant::Original,
        Some(MediaVariant::Original),
    );

    // A ForwardPlan JSON persisted by an older version (no extra fields on Media payload)
    // deserializes and executes cleanly, resolving and forwarding the verified original image.
    let state = core.account_state("one").unwrap();
    let legacy_op_id = "fwd-legacy-plan";
    let legacy_plan_json = serde_json::json!({
        "request": {
            "destination": "peer",
            "messageIds": [orig_msg],
            "sourceThreadId": "source",
            "mode": "separate"
        },
        "resolved_source_thread": "source",
        "own": state.own_username,
        "uin": state.uin,
        "authorization": authorization(&state).unwrap(),
        "owner": core.ownership_generation,
        "epoch": core.store.runtime("one", "logout-epoch").unwrap(),
        "steps": [{
            "index": 0,
            "kind": "message",
            "source_message_ids": [orig_msg],
            "client_id": "fwd_legacy_0",
            "payload": {
                "Media": {
                    "source_message_id": orig_msg,
                    "kind": "image",
                    "filename": null
                }
            }
        }]
    });
    let receipts = ForwardReceipts {
        items: vec![ForwardStepReceipt {
            state: "queued".into(),
            ..Default::default()
        }],
    };
    let legacy_op = Operation {
        id: legacy_op_id.into(),
        account_id: "one".into(),
        kind: "message_forward".into(),
        state: "queued".into(),
        result: serde_json::json!({
            "destination": "peer",
            "sourceThreadId": "source",
            "mode": "separate",
            "messageIds": [orig_msg],
            "partial": false,
            "remoteOutcome": "not_attempted",
            "profileProjection": "pending",
            "items": [{
                "index": 0,
                "kind": "message",
                "sourceMessageIds": [orig_msg],
                "state": "queued",
                "clientId": "fwd_legacy_0",
                "serverId": null,
                "localMessageId": null,
                "errorCode": null
            }]
        }),
        created_at: now(),
        updated_at: now(),
    };
    let sealed_req = core
        .vault
        .seal(
            "one",
            &purpose(legacy_op_id, "request"),
            &serde_json::to_vec(&legacy_plan_json).unwrap(),
        )
        .unwrap();
    let sealed_rec = core
        .vault
        .seal(
            "one",
            &purpose(legacy_op_id, "receipts"),
            &serde_json::to_vec(&receipts).unwrap(),
        )
        .unwrap();
    core.store
        .create_message_forward(
            &legacy_op,
            "legacy-key",
            &"a".repeat(64),
            &sealed_req,
            &sealed_rec,
        )
        .unwrap();
    core.execute_forward("one", legacy_op_id, Arc::new(AtomicBool::new(false)))
        .await
        .unwrap();
    let legacy_done = core.store.operation("one", legacy_op_id).unwrap();
    assert_eq!(legacy_done.state, "succeeded", "{legacy_done:?}");
    let uploads = upstream.image_uploads.lock().unwrap().clone();
    assert_eq!(uploads.len(), 1);
    assert!(uploads[0].with_original);
    assert_eq!(uploads[0].original_bytes.as_deref(), Some(png.as_slice()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn separate_forward_preserves_original_image_across_restart() {
    let upstream = Arc::new(ForwardMediaUpstream::default());
    let (_temp, core) = fixture(upstream.clone());
    let png = include_bytes!("../tests/fixtures/send-images/palette-banner.png");
    let orig_msg = seed_image_message(
        &core,
        "81007",
        true,
        png,
        "image/png",
        MediaVariant::Original,
        Some(MediaVariant::Original),
    );

    // Restart mid-forward after the child media_jobs row (`send:__fwd:<id>:0`) is queued:
    // the restarted Core recovers the parent forward to `needs_review`, resumes the child media
    // job with its persisted `ImageSendQuality::Original`, and repairs the parent to `succeeded`.
    let (restart_op, created) = core
        .admit_forward(
            "one",
            "fwd-restart-key",
            MessageForwardRequest {
                destination: "peer".into(),
                message_ids: vec![orig_msg.clone()],
                source_thread_id: Some("source".into()),
                mode: MessageForwardMode::Separate,
                title: None,
                note: None,
            },
            true,
        )
        .unwrap();
    assert!(created);
    let cancel = AtomicBool::new(false);
    let asset = core
        .resolve_source_media_asset("one", &orig_msg, &cancel, None)
        .await
        .unwrap();
    let PreparedForwardSource::Media {
        source_id,
        actual_variant,
    } = core
        .stage_forward_media_source("one", &asset, MediaKind::Image, None)
        .await
        .unwrap()
    else {
        panic!("expected media prepared source");
    };
    assert_eq!(actual_variant, Some(MediaVariant::Original));
    let expected_cipher = core.store.runtime("one", "account-state").unwrap().unwrap();
    let epoch = core.store.runtime("one", "logout-epoch").unwrap();
    assert!(core
        .store
        .begin_forward_step(
            "one",
            &restart_op.id,
            0,
            &expected_cipher,
            epoch.as_deref(),
            &core.ownership_generation,
        )
        .unwrap());
    // Pause network dispatch so the child media job is committed in `queued` state before restart.
    core.store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();
    let child_job = core
        .send_media_unquoted(
            "one",
            &format!("__fwd:{}:0", restart_op.id),
            MediaSendRequest {
                thread_id: "peer".into(),
                kind: MediaKind::Image,
                source_id,
                standard_source_id: None,
                thumbnail_source_id: None,
                play_seconds: None,
                duration_ms: None,
                video_quality: None,
                image_quality: forward_image_quality(MediaKind::Image, actual_variant),
                quote: None,
            },
        )
        .unwrap();
    assert_eq!(child_job.state, "queued");

    // Simulate daemon restart on the same store with a fresh Core (new ownership generation)
    // and a fresh Upstream, confirming no upload happened before restart.
    assert!(upstream.image_uploads.lock().unwrap().is_empty());
    core.shutdown_gracefully().await;
    tokio::time::timeout(
        Duration::from_secs(10),
        core.media_projection_hooks.wait_workers_idle(&child_job.id),
    )
    .await
    .expect("pre-restart child media worker did not exit");
    core.leases.lock().unwrap().clear();
    let store2 = core.store.clone();
    drop(core);
    let upstream2 = Arc::new(ForwardMediaUpstream::default());
    let core2 = Core::with_upstream(store2.clone(), None, Arc::new(upstream2.clone())).unwrap();
    store2.recover_message_forwards("one").unwrap();
    store2.recover_media_jobs("one").unwrap();
    store2.put_runtime("one", "desired", b"connected").unwrap();
    store2
        .mark_validated_if_active("one", &core2.ownership_generation)
        .unwrap();
    assert_eq!(
        store2.operation("one", &restart_op.id).unwrap().state,
        "needs_review"
    );

    assert_eq!(core2.resume_media_jobs().unwrap(), 1);
    let settled_child = core2
        .wait_media_job("one", &child_job.id, &AtomicBool::new(false))
        .await
        .unwrap();
    assert_eq!(settled_child.state, "accepted", "{settled_child:?}");

    let repaired = core2.repair_message_forwards("one").unwrap();
    assert_eq!(repaired, 1);
    let finished = store2.operation("one", &restart_op.id).unwrap();
    assert_eq!(finished.state, "succeeded", "{finished:?}");

    let resumed_uploads = upstream2.image_uploads.lock().unwrap().clone();
    assert_eq!(resumed_uploads.len(), 1);
    assert!(
        resumed_uploads[0].with_original,
        "resumed child media job must keep ImageSendQuality::Original"
    );
    assert_eq!(
        resumed_uploads[0].original_bytes.as_deref(),
        Some(png.as_slice())
    );
    assert_eq!(
        image::guess_format(&resumed_uploads[0].standard_bytes).unwrap(),
        image::ImageFormat::Png
    );
    let resumed_msg_id = finished.result["items"][0]["localMessageId"]
        .as_str()
        .unwrap();
    let resumed_assets = core2.media_assets("one", resumed_msg_id).unwrap();
    assert!(resumed_assets
        .iter()
        .any(|a| a.variant == MediaVariant::Original
            && a.sha256.as_deref() == Some(digest(png).as_str())));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn separate_forward_upgrades_cached_standard_when_pending_original_downloads() {
    let upstream = Arc::new(ForwardMediaUpstream::default());
    let (_temp, core) = fixture(upstream.clone());
    let orig_png = include_bytes!("../tests/fixtures/send-images/palette-banner.png");
    let std_jpeg = sample_jpeg_with_comment(b"std-only-cache");
    upstream.store_object("src-big-81008", MediaQuality::Original, orig_png.to_vec());
    let msg_id = seed_image_message_uncached(&core, "81008", true, orig_png, &std_jpeg);
    // Cache ONLY the Standard copy; leave Original pending.
    let assets = core.media_assets("one", &msg_id).unwrap();
    let std_asset = assets
        .iter()
        .find(|a| a.variant == MediaVariant::Standard)
        .unwrap();
    core.cache_asset(
        "one",
        &std_asset.id,
        &std_jpeg,
        "image/jpeg",
        Some(MediaVariant::Standard),
        None,
    )
    .unwrap();

    // Shared resolver default (used by Favorites and combined records) keeps using the cached
    // Standard copy without starting an Original download.
    let shared_pick = core
        .resolve_source_media_asset("one", &msg_id, &AtomicBool::new(false), None)
        .await
        .unwrap();
    assert_eq!(shared_pick.variant, MediaVariant::Standard);
    assert_eq!(shared_pick.actual_variant, Some(MediaVariant::Standard));

    // Separate-mode image forward tries the pending Original first and upgrades to Original.
    let fwd = core
        .forward_messages(
            "one",
            "fwd-upgrade-cached-std",
            MessageForwardRequest {
                destination: "peer".into(),
                message_ids: vec![msg_id],
                source_thread_id: Some("source".into()),
                mode: MessageForwardMode::Separate,
                title: None,
                note: None,
            },
        )
        .await
        .unwrap();
    let done = wait_forward(&core, &fwd.id).await;
    assert_eq!(done.state, "succeeded", "{done:?}");

    let uploads = upstream.image_uploads.lock().unwrap().clone();
    assert_eq!(uploads.len(), 1);
    assert!(
        uploads[0].with_original,
        "separate forward must download pending Original even when Standard is cached"
    );
    assert_eq!(
        uploads[0].original_bytes.as_deref(),
        Some(orig_png.as_slice())
    );
    assert_eq!(
        image::guess_format(&uploads[0].standard_bytes).unwrap(),
        image::ImageFormat::Png
    );
    let out_msg_id = done.result["items"][0]["localMessageId"].as_str().unwrap();
    let out_assets = core.media_assets("one", out_msg_id).unwrap();
    assert!(out_assets
        .iter()
        .any(|a| a.variant == MediaVariant::Original
            && a.sha256.as_deref() == Some(digest(orig_png).as_str())));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn separate_forward_falls_back_to_cached_standard_when_original_fails_or_expires() {
    let upstream = Arc::new(ForwardMediaUpstream::default());
    let (_temp, core) = fixture(upstream.clone());
    let orig_png = include_bytes!("../tests/fixtures/send-images/palette-banner.png");
    let std_jpeg = sample_jpeg_with_comment(b"std-fallback");

    // 1. Cached Standard + pending Original whose CDN download fails -> falls back to Standard.
    let fail_msg = seed_image_message_uncached(&core, "81009", true, orig_png, &std_jpeg);
    let fail_std = core
        .media_assets("one", &fail_msg)
        .unwrap()
        .into_iter()
        .find(|a| a.variant == MediaVariant::Standard)
        .unwrap();
    core.cache_asset(
        "one",
        &fail_std.id,
        &std_jpeg,
        "image/jpeg",
        Some(MediaVariant::Standard),
        None,
    )
    .unwrap();

    let fwd_fail = core
        .forward_messages(
            "one",
            "fwd-orig-fails-fallback",
            MessageForwardRequest {
                destination: "peer".into(),
                message_ids: vec![fail_msg],
                source_thread_id: Some("source".into()),
                mode: MessageForwardMode::Separate,
                title: None,
                note: None,
            },
        )
        .await
        .unwrap();
    let done_fail = wait_forward(&core, &fwd_fail.id).await;
    assert_eq!(done_fail.state, "succeeded", "{done_fail:?}");

    // 2. Cached Standard + expired Original -> skips Original download and forwards Standard.
    let exp_msg = seed_image_message_uncached(&core, "81010", true, orig_png, &std_jpeg);
    let exp_assets = core.media_assets("one", &exp_msg).unwrap();
    let mut exp_orig = exp_assets
        .iter()
        .find(|a| a.variant == MediaVariant::Original)
        .unwrap()
        .clone();
    exp_orig.state = "expired".into();
    exp_orig.reason = Some("media_expired".into());
    core.store
        .save_media_asset(
            "one",
            &exp_orig.id,
            &serde_json::to_value(&exp_orig).unwrap(),
            None,
        )
        .unwrap();
    let exp_std = exp_assets
        .iter()
        .find(|a| a.variant == MediaVariant::Standard)
        .unwrap();
    core.cache_asset(
        "one",
        &exp_std.id,
        &std_jpeg,
        "image/jpeg",
        Some(MediaVariant::Standard),
        None,
    )
    .unwrap();

    let fwd_exp = core
        .forward_messages(
            "one",
            "fwd-orig-expired-fallback",
            MessageForwardRequest {
                destination: "peer".into(),
                message_ids: vec![exp_msg],
                source_thread_id: Some("source".into()),
                mode: MessageForwardMode::Separate,
                title: None,
                note: None,
            },
        )
        .await
        .unwrap();
    let done_exp = wait_forward(&core, &fwd_exp.id).await;
    assert_eq!(done_exp.state, "succeeded", "{done_exp:?}");

    let uploads = upstream.image_uploads.lock().unwrap().clone();
    assert_eq!(uploads.len(), 2);
    assert!(!uploads[0].with_original);
    assert!(!uploads[1].with_original);
    for done in [&done_fail, &done_exp] {
        let out_id = done.result["items"][0]["localMessageId"].as_str().unwrap();
        let out_assets = core.media_assets("one", out_id).unwrap();
        assert!(!out_assets
            .iter()
            .any(|a| a.variant == MediaVariant::Original));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn separate_forward_falls_back_to_cached_standard_when_original_times_out() {
    let upstream = Arc::new(ForwardMediaUpstream::default());
    let (_temp, core) = fixture(upstream.clone());
    let orig_png = include_bytes!("../tests/fixtures/send-images/palette-banner.png");
    let std_jpeg = sample_jpeg_with_comment(b"std-timeout-fallback");
    upstream.store_object("src-big-81011", MediaQuality::Original, orig_png.to_vec());
    let gate = upstream.block_download("src-big-81011", MediaQuality::Original);

    let msg_id = seed_image_message_uncached(&core, "81011", true, orig_png, &std_jpeg);
    let std_asset = core
        .media_assets("one", &msg_id)
        .unwrap()
        .into_iter()
        .find(|a| a.variant == MediaVariant::Standard)
        .unwrap();
    core.cache_asset(
        "one",
        &std_asset.id,
        &std_jpeg,
        "image/jpeg",
        Some(MediaVariant::Standard),
        None,
    )
    .unwrap();

    let cancel = AtomicBool::new(false);
    let mut budget = Duration::from_millis(150);
    let started = Instant::now();
    let resolved = core
        .resolve_separate_image_asset("one", &msg_id, &cancel, &mut budget)
        .await
        .unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "timed-out original wait must fall back promptly"
    );
    assert_eq!(resolved.asset.variant, MediaVariant::Standard);
    assert_eq!(resolved.asset.actual_variant, Some(MediaVariant::Standard));
    assert!(resolved.fallback.is_none());
    assert!(
        budget.is_zero(),
        "timed-out attempt must exhaust the remaining upgrade budget"
    );

    let PreparedForwardSource::Media {
        source_id,
        actual_variant,
    } = core
        .stage_forward_media_source("one", &resolved.asset, MediaKind::Image, None)
        .await
        .unwrap()
    else {
        panic!("expected media prepared source");
    };
    assert_eq!(
        forward_image_quality(MediaKind::Image, actual_variant),
        None
    );
    let _ = core.store.delete_media_source("one", &source_id);

    // Release blocked download so background worker finishes cleanly before exit.
    let (lock, cvar) = &*gate;
    *lock.lock().unwrap() = true;
    cvar.notify_all();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn separate_forward_upgraded_from_cached_standard_preserves_original_across_restart() {
    let upstream = Arc::new(ForwardMediaUpstream::default());
    let (_temp, core) = fixture(upstream.clone());
    let orig_png = include_bytes!("../tests/fixtures/send-images/palette-banner.png");
    let std_jpeg = sample_jpeg_with_comment(b"std-upgrade-restart");
    upstream.store_object("src-big-81012", MediaQuality::Original, orig_png.to_vec());
    let msg_id = seed_image_message_uncached(&core, "81012", true, orig_png, &std_jpeg);
    let std_asset = core
        .media_assets("one", &msg_id)
        .unwrap()
        .into_iter()
        .find(|a| a.variant == MediaVariant::Standard)
        .unwrap();
    core.cache_asset(
        "one",
        &std_asset.id,
        &std_jpeg,
        "image/jpeg",
        Some(MediaVariant::Standard),
        None,
    )
    .unwrap();

    let (op, created) = core
        .admit_forward(
            "one",
            "fwd-upgrade-restart-key",
            MessageForwardRequest {
                destination: "peer".into(),
                message_ids: vec![msg_id.clone()],
                source_thread_id: Some("source".into()),
                mode: MessageForwardMode::Separate,
                title: None,
                note: None,
            },
            true,
        )
        .unwrap();
    assert!(created);
    let cancel = AtomicBool::new(false);
    let mut budget = ORIGINAL_UPGRADE_WAIT_LIMIT;
    let resolved = core
        .resolve_separate_image_asset("one", &msg_id, &cancel, &mut budget)
        .await
        .unwrap();
    assert_eq!(resolved.asset.actual_variant, Some(MediaVariant::Original));
    assert!(resolved.fallback.is_some());
    let PreparedForwardSource::Media {
        source_id,
        actual_variant,
    } = core
        .stage_forward_media_source("one", &resolved.asset, MediaKind::Image, None)
        .await
        .unwrap()
    else {
        panic!("expected media prepared source");
    };
    let expected_cipher = core.store.runtime("one", "account-state").unwrap().unwrap();
    let epoch = core.store.runtime("one", "logout-epoch").unwrap();
    assert!(core
        .store
        .begin_forward_step(
            "one",
            &op.id,
            0,
            &expected_cipher,
            epoch.as_deref(),
            &core.ownership_generation,
        )
        .unwrap());
    core.store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();
    let child_job = core
        .send_media_unquoted(
            "one",
            &format!("__fwd:{}:0", op.id),
            MediaSendRequest {
                thread_id: "peer".into(),
                kind: MediaKind::Image,
                source_id,
                standard_source_id: None,
                thumbnail_source_id: None,
                play_seconds: None,
                duration_ms: None,
                video_quality: None,
                image_quality: forward_image_quality(MediaKind::Image, actual_variant),
                quote: None,
            },
        )
        .unwrap();
    assert!(upstream.image_uploads.lock().unwrap().is_empty());

    core.shutdown_gracefully().await;
    tokio::time::timeout(
        Duration::from_secs(10),
        core.media_projection_hooks.wait_workers_idle(&child_job.id),
    )
    .await
    .expect("pre-restart child media worker did not exit");
    core.leases.lock().unwrap().clear();
    let store2 = core.store.clone();
    drop(core);
    let upstream2 = Arc::new(ForwardMediaUpstream::default());
    let core2 = Core::with_upstream(store2.clone(), None, Arc::new(upstream2.clone())).unwrap();
    store2.recover_message_forwards("one").unwrap();
    store2.recover_media_jobs("one").unwrap();
    store2.put_runtime("one", "desired", b"connected").unwrap();
    store2
        .mark_validated_if_active("one", &core2.ownership_generation)
        .unwrap();

    assert_eq!(core2.resume_media_jobs().unwrap(), 1);
    let settled = core2
        .wait_media_job("one", &child_job.id, &AtomicBool::new(false))
        .await
        .unwrap();
    assert_eq!(settled.state, "accepted", "{settled:?}");
    assert_eq!(core2.repair_message_forwards("one").unwrap(), 1);
    let finished = store2.operation("one", &op.id).unwrap();
    assert_eq!(finished.state, "succeeded", "{finished:?}");

    let resumed = upstream2.image_uploads.lock().unwrap().clone();
    assert_eq!(resumed.len(), 1);
    assert!(resumed[0].with_original);
    assert_eq!(
        resumed[0].original_bytes.as_deref(),
        Some(orig_png.as_slice())
    );
}

async fn forward_separate_one(core: &Arc<Core>, key: &str, msg_id: String) -> Operation {
    let op = core
        .forward_messages(
            "one",
            key,
            MessageForwardRequest {
                destination: "peer".into(),
                message_ids: vec![msg_id],
                source_thread_id: Some("source".into()),
                mode: MessageForwardMode::Separate,
                title: None,
                note: None,
            },
        )
        .await
        .unwrap();
    wait_forward(core, &op.id).await
}

fn cache_standard_jpeg(core: &Core, msg_id: &str, std_jpeg: &[u8]) {
    let std_asset = core
        .media_assets("one", msg_id)
        .unwrap()
        .into_iter()
        .find(|a| a.variant == MediaVariant::Standard)
        .unwrap();
    core.cache_asset(
        "one",
        &std_asset.id,
        std_jpeg,
        "image/jpeg",
        Some(MediaVariant::Standard),
        None,
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn separate_forward_wxgf_original_falls_back_to_cached_standard() {
    let upstream = Arc::new(ForwardMediaUpstream::default());
    let (_temp, core) = fixture(upstream.clone());
    let decodable_wxgf = include_bytes!("../../wechat-media/tests/fixtures/static.wxgf");
    let mut undecodable_wxgf = decodable_wxgf[..decodable_wxgf[4] as usize].to_vec();
    undecodable_wxgf.extend_from_slice(&[0xff, 0xff, 0xff, 0xff]);
    assert_eq!(
        wechat_media::inspect_image(&undecodable_wxgf)
            .unwrap()
            .content_type,
        "image/x-wxgf"
    );
    assert!(wechat_media::wxgf_preview(&undecodable_wxgf).is_err());

    let std_jpeg = sample_jpeg_with_comment(b"std-wxgf-fallback");
    // 1) Cached Standard + pending decodable WXGF Original -> falls back to cached Standard.
    upstream.store_object(
        "src-big-81020",
        MediaQuality::Original,
        decodable_wxgf.to_vec(),
    );
    let dec_msg = seed_image_message_uncached(&core, "81020", true, decodable_wxgf, &std_jpeg);
    cache_standard_jpeg(&core, &dec_msg, &std_jpeg);
    let done_dec = forward_separate_one(&core, "fwd-wxgf-decodable-fallback", dec_msg).await;
    assert_eq!(done_dec.state, "succeeded", "{done_dec:?}");

    // 2) Cached Standard + pending undecodable WXGF Original -> falls back to cached Standard.
    upstream.store_object(
        "src-big-81021",
        MediaQuality::Original,
        undecodable_wxgf.clone(),
    );
    let bad_msg = seed_image_message_uncached(&core, "81021", true, &undecodable_wxgf, &std_jpeg);
    cache_standard_jpeg(&core, &bad_msg, &std_jpeg);
    let done_bad = forward_separate_one(&core, "fwd-wxgf-undecodable-fallback", bad_msg).await;
    assert_eq!(done_bad.state, "succeeded", "{done_bad:?}");

    // 3) Cached Standard + already-cached undecodable WXGF Original -> falls back to Standard.
    let cached_bad_msg =
        seed_image_message_uncached(&core, "81022", true, &undecodable_wxgf, &std_jpeg);
    let cached_bad_orig = core
        .media_assets("one", &cached_bad_msg)
        .unwrap()
        .into_iter()
        .find(|a| a.variant == MediaVariant::Original)
        .unwrap();
    core.cache_asset(
        "one",
        &cached_bad_orig.id,
        &undecodable_wxgf,
        "image/x-wxgf",
        Some(MediaVariant::Original),
        None,
    )
    .unwrap();
    cache_standard_jpeg(&core, &cached_bad_msg, &std_jpeg);
    let done_cached_bad =
        forward_separate_one(&core, "fwd-cached-wxgf-fallback", cached_bad_msg).await;
    assert_eq!(done_cached_bad.state, "succeeded", "{done_cached_bad:?}");

    let uploads = upstream.image_uploads.lock().unwrap().clone();
    assert_eq!(uploads.len(), 3);
    assert!(uploads.iter().all(|u| !u.with_original));
    assert_eq!(uploads[0].standard_bytes, uploads[1].standard_bytes);
    assert_eq!(uploads[1].standard_bytes, uploads[2].standard_bytes);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn separate_forward_decoded_wxgf_and_staging_failure_never_label_original() {
    let upstream = Arc::new(ForwardMediaUpstream::default());
    let (_temp, core) = fixture(upstream.clone());
    let decodable_wxgf = include_bytes!("../../wechat-media/tests/fixtures/static.wxgf");
    let std_jpeg = sample_jpeg_with_comment(b"std-stage-fallback");

    // 1) A decoded WXGF still (when no Standard copy exists) is never labelled as Original.
    if wechat_media::wxgf_preview(decodable_wxgf).is_ok() {
        let wxgf_only_msg =
            seed_image_message_uncached(&core, "81023", true, decodable_wxgf, &std_jpeg);
        let wxgf_orig = core
            .media_assets("one", &wxgf_only_msg)
            .unwrap()
            .into_iter()
            .find(|a| a.variant == MediaVariant::Original)
            .unwrap();
        let cached = core
            .cache_asset(
                "one",
                &wxgf_orig.id,
                decodable_wxgf,
                "image/x-wxgf",
                Some(MediaVariant::Original),
                None,
            )
            .unwrap();
        let PreparedForwardSource::Media {
            source_id,
            actual_variant,
        } = core
            .stage_forward_media_source("one", &cached, MediaKind::Image, None)
            .await
            .unwrap()
        else {
            panic!("expected media prepared source");
        };
        assert_eq!(actual_variant, None);
        assert_eq!(
            forward_image_quality(MediaKind::Image, actual_variant),
            None
        );
        let _ = core.store.delete_media_source("one", &source_id);
    }

    // 2) Any downloaded Original that fails to stage falls back to the cached Standard copy.
    let orig_png = include_bytes!("../tests/fixtures/send-images/palette-banner.png");
    upstream.store_object("src-big-81024", MediaQuality::Original, orig_png.to_vec());
    let stage_fail_msg = seed_image_message_uncached(&core, "81024", true, orig_png, &std_jpeg);
    cache_standard_jpeg(&core, &stage_fail_msg, &std_jpeg);
    let cancel = AtomicBool::new(false);
    let mut budget = ORIGINAL_UPGRADE_WAIT_LIMIT;
    let mut resolved = core
        .resolve_separate_image_asset("one", &stage_fail_msg, &cancel, &mut budget)
        .await
        .unwrap();
    assert_eq!(resolved.asset.actual_variant, Some(MediaVariant::Original));
    assert!(resolved.fallback.is_some());
    resolved.asset.id = "asset_missing_for_staging_fallback".into();
    let PreparedForwardSource::Media {
        source_id,
        actual_variant,
    } = core
        .stage_separate_image_with_fallback("one", resolved, None, &cancel)
        .await
        .unwrap()
    else {
        panic!("expected media prepared source");
    };
    assert_eq!(actual_variant, Some(MediaVariant::Standard));
    assert_eq!(
        forward_image_quality(MediaKind::Image, actual_variant),
        None
    );
    let _ = core.store.delete_media_source("one", &source_id);
}
