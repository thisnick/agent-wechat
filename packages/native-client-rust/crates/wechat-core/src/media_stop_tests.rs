//! Deterministic tests for media workers interrupted by daemon shutdown.
//!
//! Work that certainly sent nothing yet (`queued`, `preparing`, `readback`, or
//! an incoming `download`) must pause cleanly back to `queued` and resume on
//! restart instead of failing with `media_worker_stopping`. Work already in an
//! uncertain server-mutating phase (`uploading`, `reserving`, `submitting`)
//! must end `needs_review` and never resend.
use super::concurrency_tests::queue_download_plan;
use super::send::tests::png;
use super::tests::accepted_media_state;
use super::*;
use crate::upstream::{media::MediaTransport, Upstream, UpstreamKind};
use std::sync::{atomic::AtomicUsize, mpsc, Condvar, Mutex, Weak};
use wechat_protocol::media::{DownloadReceipt, DownloadedMedia, PreparedUpload};
use wechat_protocol::media_send::{MediaSendResult, SendStatus};

const TEST_WAIT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StopHold {
    Upload,
    Download,
}

pub(super) struct StopTestUpstream {
    /// Core to mark `stopping = true` on the first `media_transport_route` call.
    stop_on_route: Mutex<Option<Weak<Core>>>,
    hold: Mutex<Option<(StopHold, mpsc::Sender<StopHold>)>>,
    released: (Mutex<bool>, Condvar),
    stored: Vec<u8>,
    pub(super) uploads: AtomicUsize,
    pub(super) downloads: AtomicUsize,
    pub(super) submit_calls: AtomicUsize,
    sent_groups: Mutex<Vec<Option<wechat_protocol::media_send::MediaGroup>>>,
}

impl StopTestUpstream {
    pub(super) fn new(stored: Vec<u8>) -> Arc<Self> {
        Arc::new(Self {
            stop_on_route: Mutex::new(None),
            hold: Mutex::new(None),
            released: (Mutex::new(false), Condvar::new()),
            stored,
            uploads: AtomicUsize::new(0),
            downloads: AtomicUsize::new(0),
            submit_calls: AtomicUsize::new(0),
            sent_groups: Mutex::new(vec![]),
        })
    }

    fn arm_stop_on_next_route(&self, core: &Arc<Core>) {
        *self.stop_on_route.lock().unwrap() = Some(Arc::downgrade(core));
    }

    fn arm_hold(&self, phase: StopHold) -> mpsc::Receiver<StopHold> {
        let (tx, rx) = mpsc::channel();
        *self.released.0.lock().unwrap() = false;
        *self.hold.lock().unwrap() = Some((phase, tx));
        rx
    }

    fn release(&self) {
        *self.released.0.lock().unwrap() = true;
        self.released.1.notify_all();
    }

    fn maybe_hold(&self, phase: StopHold) -> Result<()> {
        let tx = {
            let mut slot = self.hold.lock().unwrap();
            if slot.as_ref().is_some_and(|(target, _)| *target == phase) {
                slot.take().map(|(_, tx)| tx)
            } else {
                None
            }
        };
        let Some(tx) = tx else {
            return Ok(());
        };
        tx.send(phase)?;
        let (lock, cvar) = &self.released;
        let (released, _) = cvar
            .wait_timeout_while(lock.lock().unwrap(), TEST_WAIT, |done| !*done)
            .unwrap();
        ensure!(*released, "synthetic transfer hold timed out");
        Ok(())
    }

    fn downloaded(&self, descriptor: &MediaDescriptor) -> DownloadedMedia {
        DownloadedMedia {
            md5: "0".repeat(32),
            sha256: digest(&self.stored),
            bytes: self.stored.clone(),
            requested_quality: descriptor.quality,
            substituted_filetype: None,
            picture_format: None,
            advertised_size_matches: Some(true),
        }
    }

    fn uploaded(&self, quality: MediaQuality, name: &str) -> UploadedMedia {
        UploadedMedia {
            descriptor: MediaDescriptor {
                file_id: format!("stop-test-{name}"),
                aes_key: vec![1; 16],
                quality,
                expected_bytes: Some(self.stored.len() as u64),
                expected_md5: None,
                strict_size: true,
                expires_at: None,
            },
            plaintext_bytes: self.stored.len() as u32,
            md5: "0".repeat(32),
            sha256: digest(&self.stored),
            file_name: name.into(),
            width: Some(2),
            height: Some(2),
        }
    }
}

struct StopTestTransport(Arc<StopTestUpstream>);

impl MediaTransport for StopTestTransport {
    fn download(
        &self,
        descriptor: &MediaDescriptor,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<DownloadedMedia> {
        self.0.downloads.fetch_add(1, Ordering::SeqCst);
        self.0.maybe_hold(StopHold::Download)?;
        Ok(self.0.downloaded(descriptor))
    }

    fn download_to(
        &self,
        descriptor: &MediaDescriptor,
        _: crate::upstream::media::Progress<'_>,
        sink: &mut (dyn std::io::Write + Send),
    ) -> Result<DownloadReceipt> {
        self.0.downloads.fetch_add(1, Ordering::SeqCst);
        self.0.maybe_hold(StopHold::Download)?;
        let (bytes, receipt) = self.0.downloaded(descriptor).into_parts();
        std::io::Write::write_all(sink, &bytes)?;
        Ok(receipt)
    }

    fn upload(
        &self,
        _: &PreparedUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedMedia> {
        self.0.uploads.fetch_add(1, Ordering::SeqCst);
        self.0.maybe_hold(StopHold::Upload)?;
        Ok(self.0.uploaded(MediaQuality::File, "file.bin"))
    }

    fn upload_image(
        &self,
        _: &PreparedImageUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedImage> {
        self.0.uploads.fetch_add(1, Ordering::SeqCst);
        self.0.maybe_hold(StopHold::Upload)?;
        Ok(UploadedImage {
            original: Some(self.0.uploaded(MediaQuality::Original, "original.png")),
            standard: self.0.uploaded(MediaQuality::Standard, "standard.png"),
            thumbnail: self.0.uploaded(MediaQuality::Thumbnail, "thumb.png"),
        })
    }

    fn upload_standard_image(
        &self,
        _: &wechat_protocol::media::PreparedStandardImageUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedImage> {
        self.0.uploads.fetch_add(1, Ordering::SeqCst);
        self.0.maybe_hold(StopHold::Upload)?;
        Ok(UploadedImage {
            original: None,
            standard: self.0.uploaded(MediaQuality::Standard, "standard.png"),
            thumbnail: self.0.uploaded(MediaQuality::Thumbnail, "thumb.png"),
        })
    }

    fn upload_video(
        &self,
        _: &PreparedVideoUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedVideo> {
        self.0.uploads.fetch_add(1, Ordering::SeqCst);
        self.0.maybe_hold(StopHold::Upload)?;
        Ok(UploadedVideo {
            video: self.0.uploaded(MediaQuality::Video, "clip.mp4"),
            thumbnail: self.0.uploaded(MediaQuality::Thumbnail, "thumb.jpg"),
            original: None,
        })
    }
}

impl Upstream for Arc<StopTestUpstream> {
    fn kind(&self) -> UpstreamKind {
        UpstreamKind::Native
    }

    fn media_transport_route(
        &self,
        _: &mut wechat_protocol::AccountState,
        _: Option<LargeCdnRoute>,
    ) -> Result<Box<dyn MediaTransport>> {
        if let Some(core) = self
            .stop_on_route
            .lock()
            .unwrap()
            .take()
            .and_then(|weak| weak.upgrade())
        {
            core.stopping.store(true, Ordering::SeqCst);
        }
        Ok(Box::new(StopTestTransport(self.clone())))
    }

    fn submit_media(
        &self,
        _: &mut wechat_protocol::AccountState,
        submission: MediaSubmission<'_>,
    ) -> Result<MediaSendResult> {
        let seq = self.submit_calls.fetch_add(1, Ordering::SeqCst) + 1;
        self.sent_groups.lock().unwrap().push(submission.group);
        Ok(MediaSendResult {
            status: SendStatus::ServerAccepted,
            service_code: 0,
            server_message_id: Some((880_000 + seq).to_string()),
            client_id_matches: Some(true),
        })
    }
}

fn setup_core(stored: Vec<u8>) -> (tempfile::TempDir, Arc<Core>, Arc<StopTestUpstream>) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(wechat_store::Store::open(&dir.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let upstream = StopTestUpstream::new(stored);
    let core = Core::with_upstream(store, None, Arc::new(upstream.clone())).unwrap();
    core.save_state("one", &accepted_media_state()).unwrap();
    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    core.store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    (dir, core, upstream)
}

async fn restart_core(core: Arc<Core>, upstream: Arc<StopTestUpstream>) -> Arc<Core> {
    core.shutdown_gracefully().await;
    core.leases.lock().unwrap().clear();
    let store = core.store.clone();
    drop(core);
    let restarted = Core::with_upstream(store.clone(), None, Arc::new(upstream)).unwrap();
    store
        .mark_validated_if_active("one", &restarted.ownership_generation)
        .unwrap();
    restarted
}

fn send_request(core: &Core, kind: MediaKind) -> MediaSendRequest {
    match kind {
        MediaKind::Image => {
            let source = core
                .upload_source("one", "photo.png", "image/png", &png(64))
                .unwrap();
            MediaSendRequest {
                thread_id: "filehelper".into(),
                kind,
                source_id: source.id,
                standard_source_id: None,
                thumbnail_source_id: None,
                play_seconds: None,
                duration_ms: None,
                video_quality: None,
                image_quality: None,
                quote: None,
            }
        }
        MediaKind::File => {
            let source = core
                .upload_source("one", "doc.bin", "application/octet-stream", b"file-body")
                .unwrap();
            MediaSendRequest {
                thread_id: "filehelper".into(),
                kind,
                source_id: source.id,
                standard_source_id: None,
                thumbnail_source_id: None,
                play_seconds: None,
                duration_ms: None,
                video_quality: None,
                image_quality: None,
                quote: None,
            }
        }
        MediaKind::Video => {
            let source = core
                .upload_source(
                    "one",
                    "clip.mp4",
                    "video/mp4",
                    b"\0\0\0\x18ftypisomsynthetic",
                )
                .unwrap();
            let mut thumb = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgb8(image::RgbImage::new(16, 16))
                .write_to(&mut thumb, image::ImageFormat::Jpeg)
                .unwrap();
            let thumb = core
                .upload_source("one", "thumb.jpg", "image/jpeg", &thumb.into_inner())
                .unwrap();
            MediaSendRequest {
                thread_id: "filehelper".into(),
                kind,
                source_id: source.id,
                standard_source_id: None,
                thumbnail_source_id: Some(thumb.id),
                play_seconds: Some(1),
                duration_ms: None,
                video_quality: None,
                image_quality: None,
                quote: None,
            }
        }
        _ => unreachable!("unexpected send kind in stop test"),
    }
}

pub(super) async fn wait_idle(core: &Arc<Core>, job_id: &str) {
    tokio::time::timeout(
        TEST_WAIT,
        core.media_projection_hooks.wait_workers_idle(job_id),
    )
    .await
    .expect("media worker did not exit");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queued_send_stays_queued_when_daemon_stops_before_worker_claims() {
    let (_dir, core, upstream) = setup_core(png(2));
    // Hold the account media slot so the newly spawned worker waits before claiming.
    let slot = core.lock_media_job("one").await.unwrap();
    let job = core
        .send_media(
            "one",
            "queued-on-stop",
            send_request(&core, MediaKind::Image),
        )
        .await
        .unwrap();
    assert_eq!(job.state, "queued");

    core.shutdown_gracefully().await;
    drop(slot);
    wait_idle(&core, &job.id).await;

    let before_restart = core.media_job("one", &job.id).unwrap();
    assert_eq!(before_restart.state, "queued", "{before_restart:?}");
    assert_eq!(before_restart.phase, "queued");
    assert_eq!(before_restart.attempts, 0);
    assert!(before_restart.reason.is_none());
    assert_eq!(upstream.uploads.load(Ordering::SeqCst), 0);
    assert_eq!(upstream.submit_calls.load(Ordering::SeqCst), 0);

    let core2 = restart_core(core, upstream.clone()).await;
    assert_eq!(core2.resume_media_jobs().unwrap(), 1);
    wait_idle(&core2, &job.id).await;

    let settled = core2.media_job("one", &job.id).unwrap();
    assert_eq!(settled.state, "accepted", "{settled:?}");
    assert_eq!(settled.attempts, 1);
    assert_eq!(upstream.uploads.load(Ordering::SeqCst), 1);
    assert_eq!(upstream.submit_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stale_stopped_core_worker_cannot_claim_or_fail_job_after_restart() {
    let (_dir, core1, upstream1) = setup_core(png(2));
    core1
        .store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();
    // Hold core1's account lock so its spawned worker stays delayed until after
    // restart sets `desired = connected`, reproducing the cross-Core race deterministically.
    let guard = core1.lock_account("one").await.unwrap();
    let job = core1
        .send_media(
            "one",
            "stale-core-race",
            send_request(&core1, MediaKind::Image),
        )
        .await
        .unwrap();
    assert_eq!(job.state, "queued");

    core1.shutdown_gracefully().await;
    core1.leases.lock().unwrap().clear();
    let store = core1.store.clone();
    let upstream2 = StopTestUpstream::new(png(2));
    let core2 = Core::with_upstream(store.clone(), None, Arc::new(upstream2.clone())).unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .mark_validated_if_active("one", &core2.ownership_generation)
        .unwrap();

    // Release core1's delayed worker now that `desired` is `connected`.
    drop(guard);
    wait_idle(&core1, &job.id).await;
    drop(core1);

    let after_stale = core2.media_job("one", &job.id).unwrap();
    assert_eq!(after_stale.state, "queued", "{after_stale:?}");
    assert_eq!(after_stale.phase, "queued");
    assert_eq!(after_stale.attempts, 0);
    assert!(after_stale.reason.is_none());
    assert_eq!(upstream1.uploads.load(Ordering::SeqCst), 0);

    assert_eq!(core2.resume_media_jobs().unwrap(), 1);
    wait_idle(&core2, &job.id).await;
    let settled = core2.media_job("one", &job.id).unwrap();
    assert_eq!(settled.state, "accepted", "{settled:?}");
    assert_eq!(settled.attempts, 1);
    assert_eq!(upstream2.uploads.load(Ordering::SeqCst), 1);
    assert_eq!(upstream2.submit_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn send_interrupted_during_preparing_resumes_after_restart() {
    for kind in [MediaKind::Image, MediaKind::File, MediaKind::Video] {
        let stored = match kind {
            MediaKind::File => b"file-body".to_vec(),
            _ => png(2),
        };
        let (_dir, core, upstream) = setup_core(stored);
        upstream.arm_stop_on_next_route(&core);
        let request = send_request(&core, kind);
        let source_id = request.source_id.clone();
        // Pre-populate `prepared_video_source_id` so the video case does not depend on ffmpeg.
        let slot = if kind == MediaKind::Video {
            Some(core.lock_media_job("one").await.unwrap())
        } else {
            None
        };
        let job = core
            .send_media("one", &format!("prep-stop-{kind:?}"), request)
            .await
            .unwrap();
        if kind == MediaKind::Video {
            let mut plan = tests::saved_plan(&core, &job.id);
            plan.prepared_video_source_id = Some(source_id);
            core.save_send_plan("one", &job.id, &plan).unwrap();
        }
        drop(slot);
        wait_idle(&core, &job.id).await;

        let paused = core.media_job("one", &job.id).unwrap();
        assert_eq!(paused.state, "queued", "{kind:?}: {paused:?}");
        assert_eq!(paused.phase, "preparing", "{kind:?}");
        assert_eq!(paused.attempts, 1, "{kind:?}");
        assert!(paused.reason.is_none(), "{kind:?}: {:?}", paused.reason);
        assert_eq!(upstream.uploads.load(Ordering::SeqCst), 0, "{kind:?}");
        assert_eq!(upstream.submit_calls.load(Ordering::SeqCst), 0, "{kind:?}");

        let core2 = restart_core(core, upstream.clone()).await;
        assert_eq!(core2.resume_media_jobs().unwrap(), 1, "{kind:?}");
        wait_idle(&core2, &job.id).await;

        let settled = core2.media_job("one", &job.id).unwrap();
        assert_eq!(settled.state, "accepted", "{kind:?}: {settled:?}");
        assert_eq!(settled.attempts, 2, "{kind:?}");
        assert_eq!(upstream.uploads.load(Ordering::SeqCst), 1, "{kind:?}");
        assert_eq!(upstream.submit_calls.load(Ordering::SeqCst), 1, "{kind:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn send_interrupted_during_readback_resumes_without_reuploading() {
    let (_dir, core, upstream) = setup_core(png(2));
    let held = upstream.arm_hold(StopHold::Download);
    let job = core
        .send_media(
            "one",
            "readback-stop",
            send_request(&core, MediaKind::Image),
        )
        .await
        .unwrap();
    assert_eq!(
        tokio::task::spawn_blocking(move || held.recv_timeout(TEST_WAIT).unwrap())
            .await
            .unwrap(),
        StopHold::Download
    );
    core.stopping.store(true, Ordering::SeqCst);
    upstream.release();
    wait_idle(&core, &job.id).await;

    let paused = core.media_job("one", &job.id).unwrap();
    assert_eq!(paused.state, "queued", "{paused:?}");
    assert_eq!(paused.phase, "readback");
    assert_eq!(paused.attempts, 1);
    assert!(paused.reason.is_none());
    assert_eq!(upstream.uploads.load(Ordering::SeqCst), 1);
    assert_eq!(upstream.submit_calls.load(Ordering::SeqCst), 0);

    let core2 = restart_core(core, upstream.clone()).await;
    assert_eq!(core2.resume_media_jobs().unwrap(), 1);
    wait_idle(&core2, &job.id).await;

    let settled = core2.media_job("one", &job.id).unwrap();
    assert_eq!(settled.state, "accepted", "{settled:?}");
    assert_eq!(settled.attempts, 2);
    // Saved upload receipts are reused; the CDN upload never runs a second time.
    assert_eq!(upstream.uploads.load(Ordering::SeqCst), 1);
    assert_eq!(upstream.submit_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn send_interrupted_during_uploading_ends_needs_review_and_never_resends() {
    let (_dir, core, upstream) = setup_core(png(2));
    let held = upstream.arm_hold(StopHold::Upload);
    let job = core
        .send_media("one", "upload-stop", send_request(&core, MediaKind::Image))
        .await
        .unwrap();
    assert_eq!(
        tokio::task::spawn_blocking(move || held.recv_timeout(TEST_WAIT).unwrap())
            .await
            .unwrap(),
        StopHold::Upload
    );
    core.stopping.store(true, Ordering::SeqCst);
    upstream.release();
    wait_idle(&core, &job.id).await;

    let uncertain = core.media_job("one", &job.id).unwrap();
    assert_eq!(uncertain.state, "needs_review", "{uncertain:?}");
    assert_eq!(uncertain.phase, "uploading");
    assert!(!uncertain.retryable);
    assert_eq!(
        uncertain.reason.as_deref(),
        Some(codes::MEDIA_WORKER_STOPPING.as_str())
    );
    assert_eq!(upstream.submit_calls.load(Ordering::SeqCst), 0);

    let core2 = restart_core(core, upstream.clone()).await;
    assert_eq!(core2.resume_media_jobs().unwrap(), 0);
    let after_restart = core2.media_job("one", &job.id).unwrap();
    assert_eq!(after_restart.state, "needs_review");
    assert!(!after_restart.retryable);
    assert_eq!(upstream.submit_calls.load(Ordering::SeqCst), 0);
    let err = core2.retry_media_job("one", &job.id).unwrap_err();
    assert!(codes::MEDIA_JOB_NOT_RETRYABLE.is(&err), "{err:#}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn download_interrupted_during_shutdown_stays_pending_and_resumes_after_restart() {
    let (_dir, core, upstream) = setup_core(png(2));
    let plan = DownloadPlan::Cdn {
        descriptor: MediaDescriptor {
            file_id: "stop-download".into(),
            aes_key: vec![1; 16],
            quality: MediaQuality::Standard,
            expected_bytes: None,
            expected_md5: None,
            strict_size: false,
            expires_at: None,
        },
    };
    let job_id = queue_download_plan(&core, 0, "image", "standard", plan);
    let held = upstream.arm_hold(StopHold::Download);
    core.spawn_media_worker("one", &job_id);
    assert_eq!(
        tokio::task::spawn_blocking(move || held.recv_timeout(TEST_WAIT).unwrap())
            .await
            .unwrap(),
        StopHold::Download
    );
    core.stopping.store(true, Ordering::SeqCst);
    upstream.release();
    wait_idle(&core, &job_id).await;

    let paused = core.media_job("one", &job_id).unwrap();
    assert_eq!(paused.state, "queued", "{paused:?}");
    assert!(paused.reason.is_none());
    let asset = core.media_asset("one", "image-0").unwrap();
    assert_eq!(asset.state, "pending", "{asset:?}");
    assert!(asset.reason.is_none());

    let core2 = restart_core(core, upstream.clone()).await;
    assert_eq!(core2.resume_media_jobs().unwrap(), 1);
    wait_idle(&core2, &job_id).await;

    let done = core2.media_job("one", &job_id).unwrap();
    assert_eq!(done.state, "available", "{done:?}");
    let asset = core2.media_asset("one", "image-0").unwrap();
    assert_eq!(asset.state, "available", "{asset:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn batch_with_child_interrupted_during_preparing_resumes_in_order_after_restart() {
    let (_dir, core, upstream) = setup_core(png(2));
    let items: Vec<_> = (0..3)
        .map(|n| {
            let source = core
                .upload_source("one", &format!("{n}.png"), "image/png", &png(64))
                .unwrap();
            MediaBatchItem {
                kind: MediaKind::Image,
                source_id: source.id,
                standard_source_id: None,
                thumbnail_source_id: None,
                play_seconds: None,
                video_quality: None,
                image_quality: None,
            }
        })
        .collect();
    upstream.arm_stop_on_next_route(&core);
    let batch = core
        .send_media_batch(
            "one",
            "batch-stop-prep",
            MediaBatchSendRequest {
                kind: MediaBatchSendKind::MediaBatch,
                thread_id: "filehelper".into(),
                as_set: Some(true),
                quote: None,
                items,
            },
        )
        .await
        .unwrap();
    wait_idle(&core, &batch.id).await;
    let child0 = core
        .store
        .media_job_by_key("one", &format!("send:__batch:{}:0", batch.id))
        .unwrap();
    wait_idle(&core, &child0.id).await;

    assert_eq!(core.media_job("one", &batch.id).unwrap().state, "queued");
    assert_eq!(core.media_job("one", &child0.id).unwrap().state, "queued");
    assert_eq!(upstream.uploads.load(Ordering::SeqCst), 0);
    assert_eq!(upstream.submit_calls.load(Ordering::SeqCst), 0);

    let core2 = restart_core(core, upstream.clone()).await;
    assert_eq!(core2.resume_media_jobs().unwrap(), 2);
    wait_idle(&core2, &batch.id).await;
    wait_idle(&core2, &child0.id).await;

    let done = core2.media_job("one", &batch.id).unwrap();
    assert_eq!(done.state, "accepted", "{done:?}");
    assert_eq!(upstream.uploads.load(Ordering::SeqCst), 3);
    assert_eq!(upstream.submit_calls.load(Ordering::SeqCst), 3);
    let groups = upstream.sent_groups.lock().unwrap().clone();
    assert_eq!(groups.len(), 3);
    let group_id = groups[0].map(|g| g.id());
    assert!(group_id.is_some());
    assert!(groups.iter().all(|g| g.map(|g| g.id()) == group_id));
}
