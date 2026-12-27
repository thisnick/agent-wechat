//! Deterministic, count-based tests for automatic continuation of interrupted
//! large-file uploads across graceful stops and crashes.
pub(super) use super::super::send::tests::png;
use super::super::storage::release_finished_uploads_with;
use super::super::tests::{accepted_media_state, reservation};
use super::*;
use crate::upstream::{media::MediaTransport, Upstream, UpstreamKind};
use std::io::Read;
use std::path::Path;
use std::sync::{
    atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicUsize, Ordering},
    mpsc, Condvar, Mutex,
};
use wechat_protocol::media::{
    DownloadReceipt, DownloadedMedia, PreparedAsyncUpload, PreparedUpload,
};
use wechat_protocol::media_send::{MediaQuote, MediaSendResult, SendStatus};
use wechat_store::Operation;

pub(super) const TEST_WAIT: Duration = Duration::from_secs(30);
pub(super) const LARGE_FILE_BYTES: usize = MAX_ORDINARY_SOURCE_BYTES + 1;
pub(super) const BASE_TIME: i64 = 1_760_000_000;

pub(super) struct LargeFileTestUpstream {
    fill_byte: u8,
    hold_upload: Mutex<Option<mpsc::Sender<()>>>,
    released: (Mutex<bool>, Condvar),
    fail_uploads: AtomicBool,
    pub(super) reject_submit_code: AtomicI32,
    pub(super) on_submit: Mutex<Option<Box<dyn Fn() + Send>>>,
    pub(super) upload_calls: AtomicUsize,
    pub(super) submit_calls: AtomicUsize,
    in_flight: AtomicUsize,
    max_concurrent: AtomicUsize,
    pub(super) submitted_reservations: Mutex<Vec<Option<(u64, String)>>>,
}

impl LargeFileTestUpstream {
    fn new(fill_byte: u8) -> Arc<Self> {
        Arc::new(Self {
            fill_byte,
            hold_upload: Mutex::new(None),
            released: (Mutex::new(false), Condvar::new()),
            fail_uploads: AtomicBool::new(false),
            reject_submit_code: AtomicI32::new(0),
            on_submit: Mutex::new(None),
            upload_calls: AtomicUsize::new(0),
            submit_calls: AtomicUsize::new(0),
            in_flight: AtomicUsize::new(0),
            max_concurrent: AtomicUsize::new(0),
            submitted_reservations: Mutex::new(vec![]),
        })
    }

    pub(super) fn arm_hold(&self) -> mpsc::Receiver<()> {
        let (tx, rx) = mpsc::channel();
        *self.released.0.lock().unwrap() = false;
        *self.hold_upload.lock().unwrap() = Some(tx);
        rx
    }

    pub(super) fn release(&self) {
        *self.released.0.lock().unwrap() = true;
        self.released.1.notify_all();
    }

    fn maybe_hold(&self) -> Result<()> {
        let Some(tx) = self.hold_upload.lock().unwrap().take() else {
            return Ok(());
        };
        tx.send(())?;
        let (lock, cvar) = &self.released;
        let (released, _) = cvar
            .wait_timeout_while(lock.lock().unwrap(), TEST_WAIT, |done| !*done)
            .unwrap();
        ensure!(*released, "synthetic upload hold timed out");
        Ok(())
    }

    fn record_enter(&self) -> InFlightGuard<'_> {
        let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        let mut prev = self.max_concurrent.load(Ordering::SeqCst);
        while now > prev {
            match self.max_concurrent.compare_exchange(
                prev,
                now,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => break,
                Err(actual) => prev = actual,
            }
        }
        InFlightGuard(&self.in_flight)
    }
}

struct InFlightGuard<'a>(&'a AtomicUsize);
impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

struct LargeFileTestTransport(Arc<LargeFileTestUpstream>);

impl MediaTransport for LargeFileTestTransport {
    fn download(
        &self,
        descriptor: &MediaDescriptor,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<DownloadedMedia> {
        let bytes = if matches!(
            descriptor.quality,
            MediaQuality::Thumbnail | MediaQuality::Standard | MediaQuality::Original
        ) {
            png(8)
        } else {
            vec![self.0.fill_byte; 64]
        };
        Ok(DownloadedMedia {
            md5: "0".repeat(32),
            sha256: digest(&bytes),
            bytes,
            requested_quality: descriptor.quality,
            substituted_filetype: None,
            picture_format: None,
            advertised_size_matches: Some(true),
        })
    }

    fn download_to(
        &self,
        descriptor: &MediaDescriptor,
        progress: crate::upstream::media::Progress<'_>,
        sink: &mut (dyn std::io::Write + Send),
    ) -> Result<DownloadReceipt> {
        let (bytes, receipt) = self.download(descriptor, progress)?.into_parts();
        std::io::Write::write_all(sink, &bytes)?;
        Ok(receipt)
    }

    fn download_first_range(
        &self,
        _: &MediaDescriptor,
        progress: crate::upstream::media::Progress<'_>,
    ) -> Result<Vec<u8>> {
        progress(64, Some(64))?;
        Ok(vec![self.0.fill_byte; 64])
    }

    fn upload(
        &self,
        prepared: &PreparedUpload,
        progress: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedMedia> {
        let _guard = self.0.record_enter();
        self.0.upload_calls.fetch_add(1, Ordering::SeqCst);
        progress(1, Some(prepared.plaintext_bytes as u64))?;
        self.0.maybe_hold()?;
        progress(
            prepared.plaintext_bytes as u64,
            Some(prepared.plaintext_bytes as u64),
        )?;
        ensure!(
            !self.0.fail_uploads.load(Ordering::SeqCst),
            codes::TRANSPORT_UNAVAILABLE
        );
        Ok(UploadedMedia {
            descriptor: MediaDescriptor {
                file_id: format!("file-{}", prepared.file_name),
                aes_key: prepared.aes_key.clone(),
                quality: prepared.kind,
                expected_bytes: Some(prepared.plaintext_bytes as u64),
                expected_md5: Some(prepared.md5.clone()),
                strict_size: true,
                expires_at: None,
            },
            plaintext_bytes: prepared.plaintext_bytes,
            md5: prepared.md5.clone(),
            sha256: prepared.sha256.clone(),
            file_name: prepared.file_name.clone(),
            width: None,
            height: None,
        })
    }

    fn upload_large_file(
        &self,
        prepared: &PreparedAsyncUpload,
        _: u64,
        progress: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedMedia> {
        let _guard = self.0.record_enter();
        self.0.upload_calls.fetch_add(1, Ordering::SeqCst);
        let total = prepared.plaintext_bytes as u64;
        progress(1024, Some(total))?;
        self.0.maybe_hold()?;
        progress(total, Some(total))?;
        ensure!(
            !self.0.fail_uploads.load(Ordering::SeqCst),
            codes::TRANSPORT_UNAVAILABLE
        );
        Ok(UploadedMedia {
            descriptor: MediaDescriptor {
                file_id: format!("large-{}", prepared.file_name),
                aes_key: prepared.aes_key.clone(),
                quality: MediaQuality::LargeFile,
                expected_bytes: Some(total),
                expected_md5: Some(prepared.md5.clone()),
                strict_size: true,
                expires_at: None,
            },
            plaintext_bytes: prepared.plaintext_bytes,
            md5: prepared.md5.clone(),
            sha256: prepared.sha256.clone(),
            file_name: prepared.file_name.clone(),
            width: None,
            height: None,
        })
    }

    fn upload_image(
        &self,
        _: &PreparedImageUpload,
        progress: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedImage> {
        let _guard = self.0.record_enter();
        self.0.upload_calls.fetch_add(1, Ordering::SeqCst);
        progress(1, Some(10))?;
        self.0.maybe_hold()?;
        bail!(codes::UNSUPPORTED_SIMULATOR_OPERATION)
    }

    fn upload_standard_image(
        &self,
        _: &wechat_protocol::media::PreparedStandardImageUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedImage> {
        bail!(codes::UNSUPPORTED_SIMULATOR_OPERATION)
    }

    fn upload_video(
        &self,
        _: &PreparedVideoUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedVideo> {
        bail!(codes::UNSUPPORTED_SIMULATOR_OPERATION)
    }
}

impl Upstream for Arc<LargeFileTestUpstream> {
    fn kind(&self) -> UpstreamKind {
        UpstreamKind::Native
    }

    fn media_transport_route(
        &self,
        _: &mut wechat_protocol::AccountState,
        _: Option<LargeCdnRoute>,
    ) -> Result<Box<dyn MediaTransport>> {
        Ok(Box::new(LargeFileTestTransport(self.clone())))
    }

    fn submit_media(
        &self,
        _: &mut wechat_protocol::AccountState,
        submission: MediaSubmission<'_>,
    ) -> Result<MediaSendResult> {
        if let Some(hook) = self.on_submit.lock().unwrap().take() {
            hook();
        }
        let seq = self.submit_calls.fetch_add(1, Ordering::SeqCst) + 1;
        let saved = match submission.body {
            MediaBody::File { reservation, .. } => {
                reservation.map(|r| (r.overwrite_newmsgid, r.file_upload_token.clone()))
            }
            _ => None,
        };
        self.submitted_reservations.lock().unwrap().push(saved);
        let reject = self.reject_submit_code.load(Ordering::SeqCst);
        if reject != 0 {
            return Ok(MediaSendResult {
                status: SendStatus::Rejected,
                service_code: reject,
                server_message_id: None,
                client_id_matches: Some(true),
            });
        }
        Ok(MediaSendResult {
            status: SendStatus::ServerAccepted,
            service_code: 0,
            server_message_id: Some((990_000 + seq).to_string()),
            client_id_matches: Some(true),
        })
    }
}

pub(super) fn open_core(
    data_dir: &Path,
    upstream: Arc<LargeFileTestUpstream>,
    clock: Arc<AtomicI64>,
    create: bool,
) -> Arc<Core> {
    let store = Arc::new(wechat_store::Store::open(data_dir).unwrap());
    if create {
        store.create_account("one").unwrap();
    }
    let clock_fn = {
        let clock = clock.clone();
        Arc::new(move || clock.load(Ordering::SeqCst))
    };
    let core = Core::with_upstream_and_clock(store, None, Arc::new(upstream), clock_fn).unwrap();
    if create {
        core.save_state("one", &accepted_media_state()).unwrap();
        core.store
            .put_runtime("one", "desired", b"connected")
            .unwrap();
    }
    core.store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    core
}

pub(super) fn setup(
    fill_byte: u8,
) -> (
    tempfile::TempDir,
    Arc<Core>,
    Arc<LargeFileTestUpstream>,
    Arc<AtomicI64>,
) {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicI64::new(BASE_TIME));
    let upstream = LargeFileTestUpstream::new(fill_byte);
    let core = open_core(
        &dir.path().join("data"),
        upstream.clone(),
        clock.clone(),
        true,
    );
    (dir, core, upstream, clock)
}

pub(super) async fn drop_core_and_release_store(core: Arc<Core>) {
    core.leases.lock().unwrap().clear();
    let store = Arc::downgrade(&core.store);
    drop(core);
    let deadline = tokio::time::Instant::now() + TEST_WAIT;
    while store.strong_count() > 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "previous Store still held by a finishing worker task"
        );
        tokio::task::yield_now().await;
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

pub(super) async fn restart_gracefully(
    dir: &Path,
    core: Arc<Core>,
    upstream: Arc<LargeFileTestUpstream>,
    clock: Arc<AtomicI64>,
) -> Arc<Core> {
    core.shutdown_gracefully().await;
    drop_core_and_release_store(core).await;
    open_core(&dir.join("data"), upstream, clock, false)
}

pub(super) fn upload_large_source(core: &Core, name: &str, fill: u8) -> OwnedMediaSource {
    let mut reader = std::io::repeat(fill).take(LARGE_FILE_BYTES as u64);
    core.upload_source_stream("one", name, "application/octet-stream", &mut reader)
        .unwrap()
}

pub(super) fn seed_reserved_file_job(
    core: &Core,
    id: &str,
    source: &OwnedMediaSource,
    created_at: u32,
    state: &str,
    phase: &str,
    attempts: u32,
) -> SendPlan {
    let request = MediaSendRequest {
        thread_id: "filehelper".into(),
        kind: MediaKind::File,
        source_id: source.id.clone(),
        standard_source_id: None,
        thumbnail_source_id: None,
        play_seconds: None,
        duration_ms: None,
        video_quality: None,
        image_quality: None,
        quote: None,
    };
    let hash =
        media_request_hash(&request, &source.sha256, None, None, Some(&source.name)).unwrap();
    let mut plan = SendPlan {
        request: request.sealed(),
        client_id: format!("client-{id}"),
        created_at,
        material: Some(UploadMaterial {
            key: vec![0x42; 16],
            file_key: format!("{:032x}", 12345u128),
            task_id: 99,
        }),
        reservation: None,
        file_upload_progress_id: None,
        uploaded_file: None,
        uploaded_image: None,
        image_variant_sizing: ImageVariantSizing::default(),
        uploaded_video: None,
        prepared_video_thumbnail_source_id: None,
        prepared_video_source_id: None,
        original_video_material: None,
        voice: vec![],
        reuse_completed_upload: None,
        media_group: None,
        media_quote: None,
    };
    initialize_file_upload_ids(&mut plan, LARGE_FILE_BYTES).unwrap();
    plan.reservation = Some(reservation());
    let payload = core
        .vault
        .seal(
            "one",
            &format!("media-job:{id}"),
            &serde_json::to_vec(&plan).unwrap(),
        )
        .unwrap();
    core.store
        .create_media_job(
            "one",
            id,
            &format!("send:{id}"),
            &hash,
            "send",
            &json!({"threadId":"filehelper","sourceId":source.id,"completedBytes":0}),
            &payload,
        )
        .unwrap();
    let conn = control_conn(core);
    conn.execute(
        "UPDATE media_jobs SET state=?2,phase=?3,attempts=?4 WHERE id=?1",
        rusqlite::params![id, state, phase, attempts],
    )
    .unwrap();
    plan
}

pub(super) fn control_conn(core: &Core) -> rusqlite::Connection {
    rusqlite::Connection::open(core.store.root.join("accounts/one/agent/control.sqlite")).unwrap()
}

fn copy_dir_recursive(src: &Path, dst: &Path) {
    wechat_platform::private_dir(dst).unwrap();
    for entry in std::fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let target = dst.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir_recursive(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = entry.metadata().unwrap().permissions().mode() & 0o777;
                std::fs::set_permissions(&target, std::fs::Permissions::from_mode(mode)).unwrap();
            }
        }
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
async fn graceful_stop_mid_upload_continues_same_reservation_once() {
    let (dir, core, upstream, clock) = setup(0x3a);
    let source = upload_large_source(&core, "large.bin", 0x3a);
    let expected = reservation();
    seed_reserved_file_job(
        &core,
        "graceful-1",
        &source,
        BASE_TIME as u32,
        "queued",
        "preparing",
        0,
    );

    let entered = upstream.arm_hold();
    assert_eq!(core.resume_media_jobs().unwrap(), 1);
    entered.recv_timeout(TEST_WAIT).unwrap();

    let mid = core.store.media_job("one", "graceful-1").unwrap();
    assert_eq!(mid.state, "running");
    assert_eq!(mid.phase, "uploading");
    assert_eq!(mid.attempts, 1);

    core.stopping.store(true, Ordering::SeqCst);
    upstream.release();
    wait_idle(&core, "graceful-1").await;

    let paused = core.store.media_job("one", "graceful-1").unwrap();
    assert_eq!(paused.state, "queued");
    assert_eq!(paused.phase, "uploading");
    assert_eq!(paused.attempts, 1);
    assert_eq!(
        paused.error_code.as_deref(),
        Some(wechat_store::WORKER_INTERRUPTED_ERROR_CODE)
    );
    assert!(!paused.retryable);
    assert_eq!(upstream.submit_calls.load(Ordering::SeqCst), 0);

    clock.store(BASE_TIME + 120, Ordering::SeqCst);
    let restarted = restart_gracefully(dir.path(), core, upstream.clone(), clock).await;
    assert_eq!(restarted.resume_media_jobs().unwrap(), 1);
    wait_idle(&restarted, "graceful-1").await;

    let done = restarted.store.media_job("one", "graceful-1").unwrap();
    assert_eq!(done.state, "accepted");
    assert_eq!(done.phase, "completed");
    assert_eq!(done.attempts, 2);
    assert_eq!(done.error_code, None);
    assert_eq!(upstream.upload_calls.load(Ordering::SeqCst), 2);
    assert_eq!(upstream.submit_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        *upstream.submitted_reservations.lock().unwrap(),
        vec![Some((
            expected.overwrite_newmsgid,
            expected.file_upload_token.clone()
        ))]
    );

    // Defensive check: `reserve_media_file_upload` refuses to reserve from `uploading`.
    let mut unreserved = super::super::tests::file_plan();
    initialize_file_upload_ids(&mut unreserved, LARGE_FILE_BYTES).unwrap();
    let payload = restarted
        .vault
        .seal(
            "one",
            "media-job:no-reserve",
            &serde_json::to_vec(&unreserved).unwrap(),
        )
        .unwrap();
    restarted
        .store
        .create_media_job(
            "one",
            "no-reserve",
            "send:no-reserve",
            &"1".repeat(64),
            "send",
            &json!({}),
            &payload,
        )
        .unwrap();
    control_conn(&restarted)
        .execute(
            "UPDATE media_jobs SET state='running',phase='uploading' WHERE id='no-reserve'",
            [],
        )
        .unwrap();
    let mut reserve_called = false;
    let err = restarted
        .reserve_media_file_upload(
            "one",
            "no-reserve",
            &mut unreserved,
            LARGE_FILE_BYTES,
            || {
                reserve_called = true;
                Ok(reservation())
            },
        )
        .unwrap_err();
    assert!(codes::FILE_RESERVATION_NEEDS_REVIEW.is(&err));
    assert!(!reserve_called);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn crash_recovery_continues_uploading_and_proves_submitting_boundary() {
    let (dir, core, upstream, clock) = setup(0x55);
    let source = upload_large_source(&core, "crash.bin", 0x55);
    let expected = reservation();
    seed_reserved_file_job(
        &core,
        "crash-upload",
        &source,
        BASE_TIME as u32,
        "running",
        "uploading",
        1,
    );
    // Crashed in reserving (both with and without saved receipt) must never continue.
    seed_reserved_file_job(
        &core,
        "crash-reserving",
        &source,
        BASE_TIME as u32,
        "running",
        "reserving",
        1,
    );

    // 2. Capture exact on-disk DB state at the `submitting` boundary inside `submit_media`.
    let boundary_dir = tempfile::tempdir().unwrap();
    let data_src = dir.path().join("data");
    let data_dst = boundary_dir.path().join("data");
    let saw_submitting = Arc::new(AtomicBool::new(false));
    {
        let saw_submitting = saw_submitting.clone();
        let data_src = data_src.clone();
        let data_dst = data_dst.clone();
        *upstream.on_submit.lock().unwrap() = Some(Box::new(move || {
            let db = rusqlite::Connection::open(data_src.join("accounts/one/agent/control.sqlite"))
                .unwrap();
            let (state, phase): (String, String) = db
                .query_row(
                    "SELECT state,phase FROM media_jobs WHERE id='crash-upload'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            assert_eq!((state.as_str(), phase.as_str()), ("running", "submitting"));
            saw_submitting.store(true, Ordering::SeqCst);
            copy_dir_recursive(&data_src, &data_dst);
        }));
    }

    // Reopen fresh Store+Core to trigger startup crash recovery (no graceful stop).
    drop_core_and_release_store(core).await;
    clock.store(BASE_TIME + 60, Ordering::SeqCst);
    let recovered = open_core(&data_src, upstream.clone(), clock.clone(), false);

    let reserving = recovered.store.media_job("one", "crash-reserving").unwrap();
    assert_eq!(reserving.state, "needs_review");
    assert_eq!(
        reserving.error_code.as_deref(),
        Some("restart_during_reservation")
    );
    assert!(!reserving.retryable);

    let queued = recovered.store.media_job("one", "crash-upload").unwrap();
    assert_eq!(queued.state, "queued");
    assert_eq!(queued.phase, "uploading");
    assert_eq!(queued.error_code.as_deref(), Some("worker_interrupted"));

    assert_eq!(recovered.resume_media_jobs().unwrap(), 1);
    wait_idle(&recovered, "crash-upload").await;
    assert!(saw_submitting.load(Ordering::SeqCst));

    let done = recovered.store.media_job("one", "crash-upload").unwrap();
    assert_eq!(done.state, "accepted");
    assert_eq!(done.error_code, None);
    assert_eq!(upstream.submit_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        *upstream.submitted_reservations.lock().unwrap(),
        vec![Some((
            expected.overwrite_newmsgid,
            expected.file_upload_token.clone()
        ))]
    );

    // 3. Restart from the exact disk snapshot taken inside `submit_media` (kill at boundary).
    drop_core_and_release_store(recovered).await;
    let boundary_upstream = LargeFileTestUpstream::new(0x55);
    let boundary_core = open_core(&data_dst, boundary_upstream.clone(), clock, false);
    let settled = boundary_core
        .store
        .media_job("one", "crash-upload")
        .unwrap();
    assert_eq!(settled.state, "needs_review");
    assert_eq!(settled.phase, "submitting");
    assert_eq!(
        settled.error_code.as_deref(),
        Some("restart_after_submission")
    );
    assert!(!settled.retryable);
    assert_eq!(boundary_core.resume_media_jobs().unwrap(), 0);
    assert_eq!(boundary_upstream.submit_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn attempt_limit_counts_across_restarts_graceful_and_crash() {
    let (dir, mut core, upstream, clock) = setup(0x71);
    let source = upload_large_source(&core, "attempts.bin", 0x71);
    seed_reserved_file_job(
        &core,
        "attempts-graceful",
        &source,
        BASE_TIME as u32,
        "queued",
        "preparing",
        0,
    );

    for expected_attempt in 1..=3 {
        let entered = upstream.arm_hold();
        assert_eq!(core.resume_media_jobs().unwrap(), 1);
        entered.recv_timeout(TEST_WAIT).unwrap();
        core.stopping.store(true, Ordering::SeqCst);
        upstream.release();
        wait_idle(&core, "attempts-graceful").await;

        let row = core.store.media_job("one", "attempts-graceful").unwrap();
        assert_eq!(row.attempts, expected_attempt);
        if expected_attempt < 3 {
            assert_eq!(row.state, "queued");
            assert_eq!(row.phase, "uploading");
        } else {
            assert_eq!(row.state, "needs_review");
            assert_eq!(row.error_code.as_deref(), Some("media_worker_stopping"));
            assert!(!row.retryable);
        }
        core = restart_gracefully(dir.path(), core, upstream.clone(), clock.clone()).await;
    }

    assert_eq!(upstream.upload_calls.load(Ordering::SeqCst), 3);
    assert_eq!(upstream.submit_calls.load(Ordering::SeqCst), 0);
    assert_eq!(core.resume_media_jobs().unwrap(), 0);
    let job_rows: i64 = control_conn(&core)
        .query_row("SELECT count(*) FROM media_jobs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        job_rows, 1,
        "restarts must not create extra media_jobs rows"
    );

    // Crash recovery at attempts == 3 settles immediately without a 4th upload.
    seed_reserved_file_job(
        &core,
        "attempts-crash",
        &source,
        BASE_TIME as u32,
        "running",
        "uploading",
        3,
    );
    drop_core_and_release_store(core).await;
    let recovered = open_core(&dir.path().join("data"), upstream.clone(), clock, false);
    let crashed = recovered.store.media_job("one", "attempts-crash").unwrap();
    assert_eq!(crashed.state, "needs_review");
    assert_eq!(
        crashed.error_code.as_deref(),
        Some("restart_after_submission")
    );
    assert!(!crashed.retryable);
    assert_eq!(recovered.resume_media_jobs().unwrap(), 0);
    assert_eq!(upstream.upload_calls.load(Ordering::SeqCst), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn age_limit_and_rejected_reservation_settle_to_needs_review() {
    let (dir, core, upstream, clock) = setup(0x22);
    let source = upload_large_source(&core, "window.bin", 0x22);

    // 1. Just before 3h (10,799 s): auto-continued job continues and finishes.
    seed_reserved_file_job(
        &core,
        "fresh-edge",
        &source,
        BASE_TIME as u32,
        "queued",
        "uploading",
        1,
    );
    control_conn(&core)
        .execute(
            "UPDATE media_jobs SET error_code=?1 WHERE id='fresh-edge'",
            [wechat_store::WORKER_INTERRUPTED_ERROR_CODE],
        )
        .unwrap();
    clock.store(
        BASE_TIME + FILE_UPLOAD_CONTINUE_WINDOW_SECONDS - 1,
        Ordering::SeqCst,
    );
    assert_eq!(core.resume_media_jobs().unwrap(), 1);
    wait_idle(&core, "fresh-edge").await;
    assert_eq!(
        core.store.media_job("one", "fresh-edge").unwrap().state,
        "accepted"
    );

    // 2. Paused fresh by stop/crash (`worker_interrupted`), then past 3h before
    // worker claims: preflight rejects without upload.
    seed_reserved_file_job(
        &core,
        "expired-preflight",
        &source,
        BASE_TIME as u32,
        "queued",
        "uploading",
        1,
    );
    control_conn(&core)
        .execute(
            "UPDATE media_jobs SET error_code=?1 WHERE id='expired-preflight'",
            [wechat_store::WORKER_INTERRUPTED_ERROR_CODE],
        )
        .unwrap();
    clock.store(
        BASE_TIME + FILE_UPLOAD_CONTINUE_WINDOW_SECONDS,
        Ordering::SeqCst,
    );
    let uploads_before = upstream.upload_calls.load(Ordering::SeqCst);
    assert_eq!(core.resume_media_jobs().unwrap(), 1);
    wait_idle(&core, "expired-preflight").await;
    let expired = core.store.media_job("one", "expired-preflight").unwrap();
    assert_eq!(expired.state, "needs_review");
    assert_eq!(
        expired.error_code.as_deref(),
        Some("file_upload_continue_expired")
    );
    assert!(!expired.retryable);
    assert_eq!(upstream.upload_calls.load(Ordering::SeqCst), uploads_before);

    // 3. Crash recovery past 3h and backward clock jump (> 10s) both settle immediately.
    seed_reserved_file_job(
        &core,
        "expired-crash",
        &source,
        BASE_TIME as u32,
        "running",
        "uploading",
        1,
    );
    seed_reserved_file_job(
        &core,
        "backward-clock",
        &source,
        (BASE_TIME + FILE_UPLOAD_CONTINUE_WINDOW_SECONDS + 100) as u32,
        "running",
        "uploading",
        1,
    );
    drop_core_and_release_store(core).await;
    let recovered = open_core(
        &dir.path().join("data"),
        upstream.clone(),
        clock.clone(),
        false,
    );
    for id in ["expired-crash", "backward-clock"] {
        let row = recovered.store.media_job("one", id).unwrap();
        assert_eq!(row.state, "needs_review", "{id}");
        assert_eq!(
            row.error_code.as_deref(),
            Some("file_upload_continue_expired"),
            "{id}"
        );
        assert!(!row.retryable, "{id}");
    }
    assert_eq!(recovered.resume_media_jobs().unwrap(), 0);

    // 4. Saved reservation rejected by WeChat stays `failed` (`retryable: false`)
    // with `file_upload_reservation_rejected` and `serviceCode` preserved.
    clock.store(BASE_TIME + 60, Ordering::SeqCst);
    seed_reserved_file_job(
        &recovered,
        "rejected-token",
        &source,
        BASE_TIME as u32,
        "queued",
        "uploading",
        1,
    );
    upstream.reject_submit_code.store(-24, Ordering::SeqCst);
    assert_eq!(recovered.resume_media_jobs().unwrap(), 1);
    wait_idle(&recovered, "rejected-token").await;
    let rejected = recovered.store.media_job("one", "rejected-token").unwrap();
    assert_eq!(rejected.state, "failed");
    assert_eq!(rejected.phase, "completed");
    assert_eq!(
        rejected.error_code.as_deref(),
        Some("file_upload_reservation_rejected")
    );
    assert_eq!(rejected.data["result"]["serviceCode"], json!(-24));
    assert!(!rejected.retryable);
    assert!(recovered.retry_media_job("one", "rejected-token").is_err());
    assert_eq!(recovered.resume_media_jobs().unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prepared_source_checks_block_missing_corrupted_or_changed_files() {
    let (dir, core, upstream, clock) = setup(0x44);

    // 1. Deleted DB row -> media_source_missing on recovery.
    let s_missing_row = upload_large_source(&core, "missing-row.bin", 0x44);
    seed_reserved_file_job(
        &core,
        "missing-row",
        &s_missing_row,
        BASE_TIME as u32,
        "running",
        "uploading",
        1,
    );
    assert!(core
        .store
        .delete_media_source("one", &s_missing_row.id)
        .unwrap());

    // 2. Deleted disk file -> media_source_missing on recovery.
    let s_missing_disk = upload_large_source(&core, "missing-disk.bin", 0x44);
    seed_reserved_file_job(
        &core,
        "missing-disk",
        &s_missing_disk,
        BASE_TIME as u32,
        "running",
        "uploading",
        1,
    );
    let payload_file: String = control_conn(&core)
        .query_row(
            "SELECT payload_file FROM media_sources WHERE id=?1",
            [&s_missing_disk.id],
            |r| r.get(0),
        )
        .unwrap();
    std::fs::remove_file(
        core.store
            .root
            .join("accounts/one/agent/media")
            .join(payload_file),
    )
    .unwrap();

    // 3. Swapped source metadata (request_hash mismatch) -> media_source_changed.
    let s_swapped = upload_large_source(&core, "swapped.bin", 0x44);
    seed_reserved_file_job(
        &core,
        "swapped",
        &s_swapped,
        BASE_TIME as u32,
        "running",
        "uploading",
        1,
    );
    control_conn(&core)
        .execute(
            "UPDATE media_sources SET name='other.bin' WHERE id=?1",
            [&s_swapped.id],
        )
        .unwrap();

    // 4. Missing source in `readback` for reserved file -> needs_review.
    let s_readback = upload_large_source(&core, "readback.bin", 0x44);
    seed_reserved_file_job(
        &core,
        "missing-readback",
        &s_readback,
        BASE_TIME as u32,
        "running",
        "readback",
        1,
    );
    assert!(core
        .store
        .delete_media_source("one", &s_readback.id)
        .unwrap());

    drop_core_and_release_store(core).await;
    let recovered = open_core(&dir.path().join("data"), upstream.clone(), clock, false);
    for (id, expected_code) in [
        ("missing-row", "media_source_missing"),
        ("missing-disk", "media_source_missing"),
        ("swapped", "media_source_changed"),
        ("missing-readback", "media_source_missing"),
    ] {
        let row = recovered.store.media_job("one", id).unwrap();
        assert_eq!(row.state, "needs_review", "{id}");
        assert_eq!(row.error_code.as_deref(), Some(expected_code), "{id}");
        assert!(!row.retryable, "{id}");
    }
    assert_eq!(recovered.resume_media_jobs().unwrap(), 0);
    assert_eq!(upstream.upload_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn corrupted_source_rejected_and_quoted_reserved_file_continues() {
    let (dir, core, upstream, clock) = setup(0x45);
    let s_corrupt = upload_large_source(&core, "corrupt.bin", 0x45);
    seed_reserved_file_job(
        &core,
        "corrupt",
        &s_corrupt,
        BASE_TIME as u32,
        "queued",
        "uploading",
        1,
    );
    let corrupt_file: String = control_conn(&core)
        .query_row(
            "SELECT payload_file FROM media_sources WHERE id=?1",
            [&s_corrupt.id],
            |r| r.get(0),
        )
        .unwrap();
    std::fs::write(
        core.store
            .root
            .join("accounts/one/agent/media")
            .join(corrupt_file),
        b"truncated-ciphertext",
    )
    .unwrap();

    // Quoted reserved file (`media_quote = Some`, `request.quote = None` after `.sealed()`).
    let s_quoted = upload_large_source(&core, "quoted.bin", 0x45);
    let mut quoted_plan = seed_reserved_file_job(
        &core,
        "quoted-ok",
        &s_quoted,
        BASE_TIME as u32,
        "running",
        "uploading",
        1,
    );
    quoted_plan.media_quote = Some(MediaQuote::new(123_456, BASE_TIME as u32).unwrap());
    core.save_send_plan("one", "quoted-ok", &quoted_plan)
        .unwrap();
    control_conn(&core)
        .execute(
            "UPDATE media_jobs SET request_hash=?1 WHERE id='quoted-ok'",
            ["f".repeat(64)],
        )
        .unwrap();

    drop_core_and_release_store(core).await;
    let recovered = open_core(&dir.path().join("data"), upstream.clone(), clock, false);
    assert_eq!(recovered.resume_media_jobs().unwrap(), 2);
    wait_idle(&recovered, "corrupt").await;
    wait_idle(&recovered, "quoted-ok").await;

    let corrupt = recovered.store.media_job("one", "corrupt").unwrap();
    assert_eq!(corrupt.state, "needs_review");
    assert_eq!(
        corrupt.error_code.as_deref(),
        Some("source_integrity_failed")
    );
    assert!(!corrupt.retryable);
    assert_eq!(
        recovered.store.media_job("one", "quoted-ok").unwrap().state,
        "accepted"
    );
    assert_eq!(upstream.upload_calls.load(Ordering::SeqCst), 1);
    assert_eq!(upstream.submit_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disallowed_jobs_never_auto_continue() {
    let (dir, core, upstream, clock) = setup(0x66);
    let large = upload_large_source(&core, "large.bin", 0x66);
    let small = core
        .upload_source("one", "small.bin", "application/octet-stream", b"small")
        .unwrap();
    let img = core
        .upload_source("one", "img.png", "image/png", &png(8))
        .unwrap();

    // Unreserved small file and image crashed in `uploading` -> needs_review.
    for (id, kind, src) in [
        ("small-file", MediaKind::File, &small),
        ("image-send", MediaKind::Image, &img),
    ] {
        let mut plan = super::super::tests::file_plan();
        plan.request.kind = kind;
        plan.request.source_id = src.id.clone();
        let payload = core
            .vault
            .seal(
                "one",
                &format!("media-job:{id}"),
                &serde_json::to_vec(&plan).unwrap(),
            )
            .unwrap();
        core.store
            .create_media_job(
                "one",
                id,
                &format!("send:{id}"),
                &"a".repeat(64),
                "send",
                &json!({}),
                &payload,
            )
            .unwrap();
        control_conn(&core)
            .execute(
                "UPDATE media_jobs SET state='running',phase='uploading',attempts=1 WHERE id=?1",
                [id],
            )
            .unwrap();
    }

    // Cancelled reserved file crashed in `uploading` -> needs_review (media_cancelled).
    seed_reserved_file_job(
        &core,
        "cancelled-crash",
        &large,
        BASE_TIME as u32,
        "running",
        "uploading",
        1,
    );
    core.store
        .cancel_media_job("one", "cancelled-crash")
        .unwrap();

    // Paused reserved file cancelled before restart -> cancelled, not retryable.
    seed_reserved_file_job(
        &core,
        "cancelled-paused",
        &large,
        BASE_TIME as u32,
        "queued",
        "uploading",
        1,
    );
    core.store
        .cancel_media_job("one", "cancelled-paused")
        .unwrap();

    // Non-stop CDN error during `uploading` -> needs_review, never auto-continues.
    seed_reserved_file_job(
        &core,
        "cdn-error",
        &large,
        BASE_TIME as u32,
        "queued",
        "uploading",
        1,
    );
    upstream.fail_uploads.store(true, Ordering::SeqCst);
    assert_eq!(core.resume_media_jobs().unwrap(), 1);
    wait_idle(&core, "cdn-error").await;
    upstream.fail_uploads.store(false, Ordering::SeqCst);
    let failed = core.store.media_job("one", "cdn-error").unwrap();
    assert_eq!(failed.state, "needs_review");
    assert_eq!(failed.error_code.as_deref(), Some("transport_unavailable"));
    assert!(!failed.retryable);

    // Recover non-logout cases first so `cancelled-crash` settles with `media_cancelled`.
    core.shutdown_gracefully().await;
    drop_core_and_release_store(core).await;
    let recovered = open_core(
        &dir.path().join("data"),
        upstream.clone(),
        clock.clone(),
        false,
    );
    assert_eq!(recovered.resume_media_jobs().unwrap(), 0);
    for (id, state, code) in [
        (
            "small-file",
            "needs_review",
            Some("restart_after_submission"),
        ),
        (
            "image-send",
            "needs_review",
            Some("restart_after_submission"),
        ),
        ("cancelled-crash", "needs_review", Some("media_cancelled")),
        ("cancelled-paused", "cancelled", None),
    ] {
        let row = recovered.store.media_job("one", id).unwrap();
        assert_eq!(row.state, state, "{id}");
        assert_eq!(row.error_code.as_deref(), code, "{id}");
        assert!(!row.retryable, "{id}");
    }
    assert_eq!(upstream.submit_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn signed_out_account_never_auto_continues_reserved_file() {
    let (dir, core, upstream, clock) = setup(0x67);
    let large = upload_large_source(&core, "logout.bin", 0x67);
    seed_reserved_file_job(
        &core,
        "logout-crash",
        &large,
        BASE_TIME as u32,
        "running",
        "uploading",
        1,
    );
    seed_reserved_file_job(
        &core,
        "logout-paused",
        &large,
        BASE_TIME as u32,
        "queued",
        "uploading",
        1,
    );
    core.store
        .begin_logout(
            &Operation {
                id: "op_logout".into(),
                account_id: "one".into(),
                kind: "logout".into(),
                state: "running".into(),
                result: json!({}),
                created_at: chrono::Utc::now().to_rfc3339(),
                updated_at: chrono::Utc::now().to_rfc3339(),
            },
            b"epoch-1",
        )
        .unwrap();
    drop_core_and_release_store(core).await;

    let signed_out = open_core(&dir.path().join("data"), upstream.clone(), clock, false);
    assert_eq!(signed_out.resume_media_jobs().unwrap(), 0);
    for (id, state, code) in [
        ("logout-crash", "needs_review", Some("auth_required")),
        (
            "logout-paused",
            "cancelled",
            Some("logout_before_submission"),
        ),
    ] {
        let row = signed_out.store.media_job("one", id).unwrap();
        assert_eq!(row.state, state, "{id}");
        assert_eq!(row.error_code.as_deref(), code, "{id}");
        assert!(!row.retryable, "{id}");
    }
    assert_eq!(upstream.submit_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn startup_concurrency_bounded_to_one_and_never_blocks_account_lock() {
    let (dir, core, upstream, clock) = setup(0x88);
    let source = upload_large_source(&core, "batch.bin", 0x88);
    for idx in 1..=3 {
        seed_reserved_file_job(
            &core,
            &format!("startup-{idx}"),
            &source,
            BASE_TIME as u32,
            "running",
            "uploading",
            1,
        );
    }
    drop_core_and_release_store(core).await;

    let recovered = open_core(&dir.path().join("data"), upstream.clone(), clock, false);
    let entered = upstream.arm_hold();
    assert_eq!(recovered.resume_media_jobs().unwrap(), 3);
    entered.recv_timeout(TEST_WAIT).unwrap();

    // Account lock remains available while CDN upload runs (connect/sync unblocked).
    let account_guard = tokio::time::timeout(TEST_WAIT, recovered.lock_account("one"))
        .await
        .expect("account lock must not block behind resumed large-file upload")
        .unwrap();
    drop(account_guard);
    assert_eq!(upstream.in_flight.load(Ordering::SeqCst), 1);

    upstream.release();
    for idx in 1..=3 {
        wait_idle(&recovered, &format!("startup-{idx}")).await;
        assert_eq!(
            recovered
                .store
                .media_job("one", &format!("startup-{idx}"))
                .unwrap()
                .state,
            "accepted"
        );
    }
    assert_eq!(upstream.max_concurrent.load(Ordering::SeqCst), 1);
    assert_eq!(upstream.submit_calls.load(Ordering::SeqCst), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prepared_source_cleanup_and_record_bounds_across_outcomes() {
    let (dir, core, upstream, clock) = setup(0x99);
    let old_ts = (chrono::Utc::now() - chrono::Duration::days(10)).to_rfc3339();
    let future_now = chrono::Utc::now().timestamp() + 8 * 86_400;

    // 1. Paused continuable job keeps its prepared source.
    let s_paused = upload_large_source(&core, "paused.bin", 0x99);
    seed_reserved_file_job(
        &core,
        "keep-paused",
        &s_paused,
        BASE_TIME as u32,
        "queued",
        "uploading",
        1,
    );
    control_conn(&core)
        .execute(
            "UPDATE media_jobs SET updated_at=?1 WHERE id='keep-paused'",
            [&old_ts],
        )
        .unwrap();
    assert_eq!(
        release_finished_uploads_with(&core.store, &core.vault, "one").unwrap(),
        0
    );
    assert!(core
        .store
        .media_source_metadata("one", &s_paused.id)
        .is_ok());

    // 2. Completed job releases its source once projection/writeback finish and grace passes.
    let s_done = upload_large_source(&core, "done.bin", 0x99);
    seed_reserved_file_job(
        &core,
        "done-job",
        &s_done,
        BASE_TIME as u32,
        "queued",
        "uploading",
        1,
    );
    assert_eq!(core.resume_media_jobs().unwrap(), 2);
    wait_idle(&core, "done-job").await;
    wait_idle(&core, "keep-paused").await;
    control_conn(&core)
        .execute(
            "UPDATE media_jobs SET \
               data_json=json_set(data_json,'$.result.profileProjection','complete',\
                                            '$.result.officialMediaWriteback','complete'),\
               updated_at=?1 \
             WHERE id IN ('done-job','keep-paused')",
            [&old_ts],
        )
        .unwrap();
    assert_eq!(
        release_finished_uploads_with(&core.store, &core.vault, "one").unwrap(),
        2
    );
    assert!(core.store.media_source_metadata("one", &s_done.id).is_err());

    // 3. Cancelled job releases its source after grace.
    let s_cancel = upload_large_source(&core, "cancel.bin", 0x99);
    seed_reserved_file_job(
        &core,
        "cancel-job",
        &s_cancel,
        BASE_TIME as u32,
        "queued",
        "uploading",
        1,
    );
    core.store.cancel_media_job("one", "cancel-job").unwrap();
    control_conn(&core)
        .execute(
            "UPDATE media_jobs SET updated_at=?1 WHERE id='cancel-job'",
            [&old_ts],
        )
        .unwrap();
    assert_eq!(
        release_finished_uploads_with(&core.store, &core.vault, "one").unwrap(),
        1
    );
    assert!(core
        .store
        .media_source_metadata("one", &s_cancel.id)
        .is_err());

    // 4. Sign-out cancels paused job and existing cleanup removes its source after grace.
    let s_logout = upload_large_source(&core, "logout.bin", 0x99);
    seed_reserved_file_job(
        &core,
        "logout-job",
        &s_logout,
        BASE_TIME as u32,
        "queued",
        "uploading",
        1,
    );
    core.store
        .begin_logout(
            &Operation {
                id: "op_logout_cleanup".into(),
                account_id: "one".into(),
                kind: "logout".into(),
                state: "running".into(),
                result: json!({}),
                created_at: chrono::Utc::now().to_rfc3339(),
                updated_at: chrono::Utc::now().to_rfc3339(),
            },
            b"epoch-cleanup",
        )
        .unwrap();
    control_conn(&core)
        .execute(
            "UPDATE media_jobs SET updated_at=?1 WHERE id='logout-job'",
            [&old_ts],
        )
        .unwrap();
    assert_eq!(
        release_finished_uploads_with(&core.store, &core.vault, "one").unwrap(),
        1
    );
    assert!(core
        .store
        .media_source_metadata("one", &s_logout.id)
        .is_err());
    let _ = (dir, upstream, clock, future_now);
}

#[test]
fn needs_review_prepared_sources_release_after_review_expiry_and_grace() {
    let (dir, core, upstream, clock) = setup(0xaa);
    let old_ts = (chrono::Utc::now() - chrono::Duration::days(10)).to_rfc3339();
    let future_now = chrono::Utc::now().timestamp() + 8 * 86_400;
    let s_expired = upload_large_source(&core, "expired.bin", 0xaa);
    let s_exhausted = upload_large_source(&core, "exhausted.bin", 0xaa);
    seed_reserved_file_job(
        &core,
        "expired-job",
        &s_expired,
        BASE_TIME as u32,
        "running",
        "uploading",
        1,
    );
    seed_reserved_file_job(
        &core,
        "exhausted-job",
        &s_exhausted,
        BASE_TIME as u32,
        "running",
        "uploading",
        3,
    );
    clock.store(
        BASE_TIME + FILE_UPLOAD_CONTINUE_WINDOW_SECONDS,
        Ordering::SeqCst,
    );
    core.leases.lock().unwrap().clear();
    drop(core);

    let recovered = open_core(&dir.path().join("data"), upstream, clock, false);
    control_conn(&recovered)
        .execute(
            "UPDATE media_jobs SET updated_at=?1 WHERE id IN ('expired-job','exhausted-job')",
            [&old_ts],
        )
        .unwrap();
    let _ = recovered
        .store
        .retention_step("one", future_now, 0)
        .unwrap();
    for id in ["expired-job", "exhausted-job"] {
        assert_eq!(
            recovered
                .store
                .media_job("one", id)
                .unwrap()
                .error_code
                .as_deref(),
            Some("review_expired"),
            "{id}"
        );
    }
    control_conn(&recovered)
        .execute(
            "UPDATE media_jobs SET updated_at=?1 WHERE id IN ('expired-job','exhausted-job')",
            [&old_ts],
        )
        .unwrap();
    assert_eq!(
        release_finished_uploads_with(&recovered.store, &recovered.vault, "one").unwrap(),
        2
    );
    assert!(recovered
        .store
        .media_source_metadata("one", &s_expired.id)
        .is_err());
    assert!(recovered
        .store
        .media_source_metadata("one", &s_exhausted.id)
        .is_err());
}
