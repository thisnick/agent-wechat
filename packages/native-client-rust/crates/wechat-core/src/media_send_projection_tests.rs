//! Deterministic tests for media send projection concurrency, stale-write
//! rejection, retry clearing and writeback repair rechecks.
use super::*;
use crate::{
    media::send::tests::{connected, png, HeldCdn},
    upstream::{media::MediaTransport, Upstream, UpstreamKind},
};
use md5::Md5;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
};
use wechat_protocol::{
    media::{DownloadReceipt, DownloadedMedia, PreparedUpload, PreparedVariant},
    media_send::{MediaGroup, MediaSendResult, SendStatus},
    protobuf as p,
};

const TEST_WAIT: Duration = Duration::from_secs(15);

#[derive(Deserialize)]
struct BatchGroupOnly {
    media_group: Option<MediaGroup>,
}

fn image_item(core: &Core, name: &str) -> MediaBatchItem {
    let source = core
        .upload_source("one", name, "image/png", &png(64))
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
}

fn image_send_request(core: &Core, name: &str) -> MediaSendRequest {
    let source = core
        .upload_source("one", name, "image/png", &png(64))
        .unwrap();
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
    }
}

fn batch_request(items: Vec<MediaBatchItem>, as_set: bool) -> MediaBatchSendRequest {
    MediaBatchSendRequest {
        kind: MediaBatchSendKind::MediaBatch,
        thread_id: "filehelper".into(),
        as_set: Some(as_set),
        quote: None,
        items,
    }
}

fn batch_result(job: &MediaJob) -> MediaBatchResult {
    serde_json::from_value(job.result.clone()).unwrap()
}

fn batch_child(core: &Core, batch_id: &str, index: usize) -> MediaJobRecord {
    core.store
        .media_job_by_key("one", &format!("send:__batch:{batch_id}:{index}"))
        .unwrap()
}

fn submissions(cdn: &HeldCdn) -> usize {
    cdn.submitted.lock().unwrap().len()
}

fn logout_operation(id: &str) -> wechat_store::Operation {
    let stamp = chrono::Utc::now().to_rfc3339();
    wechat_store::Operation {
        id: id.into(),
        account_id: "one".into(),
        kind: "logout".into(),
        state: "queued".into(),
        result: json!({}),
        created_at: stamp.clone(),
        updated_at: stamp,
    }
}

/// Prepare a cancelled 3-item batch whose item 0 has an existing cancelled,
/// retryable child send job (`attempts == 1`, `profileProjection` unset), and
/// wait for any setup workers spawned while disconnected to exit.
async fn cancelled_batch_with_child(core: &Arc<Core>, key: &str) -> (MediaJob, MediaJob) {
    core.store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();
    let items: Vec<_> = (0..3)
        .map(|n| image_item(core, &format!("{key}-{n}.png")))
        .collect();
    let job = core
        .send_media_batch("one", key, batch_request(items.clone(), true))
        .await
        .unwrap();
    tokio::time::timeout(
        TEST_WAIT,
        core.media_projection_hooks.wait_workers_idle(&job.id),
    )
    .await
    .expect("setup batch worker did not exit");
    let mut row = core.store.media_job("one", &job.id).unwrap();
    let group: BatchGroupOnly = serde_json::from_slice(
        &core
            .vault
            .open_record("one", &format!("media-job:{}", job.id), &row.payload)
            .unwrap(),
    )
    .unwrap();
    assert!(core.store.claim_media_job("one", &job.id).unwrap());
    let first_child = core
        .send_media_in_group(
            "one",
            &format!("__batch:{}:0", job.id),
            items[0].send_request("filehelper"),
            group.media_group,
            None,
        )
        .unwrap();
    tokio::time::timeout(
        TEST_WAIT,
        core.media_projection_hooks
            .wait_workers_idle(&first_child.id),
    )
    .await
    .expect("setup child worker did not exit");
    assert!(core.store.claim_media_job("one", &first_child.id).unwrap());
    let mut outcome = batch_result(&job);
    outcome.items[0].job_id = Some(first_child.id.clone());
    outcome.items[0].state = MediaBatchItemState::Sending;
    row = core.store.media_job("one", &job.id).unwrap();
    row.data["result"] = serde_json::to_value(&outcome).unwrap();
    core.store.save_media_job("one", &row).unwrap();
    core.store.recover_media_jobs("one").unwrap();
    let cancelled = core.cancel_media_job("one", &job.id).unwrap();
    assert_eq!(cancelled.state, "cancelled");
    let child = core.media_job("one", &first_child.id).unwrap();
    assert_eq!(child.state, "cancelled");
    assert_eq!(child.attempts, 1);
    assert!(child.retryable);
    assert!(child.result.get("profileProjection").is_none());
    (cancelled, child)
}

/// Prepare a single send job that was cancelled before submission with
/// `attempts == 1`, `retryable == true`, and `profileProjection` unset, and
/// wait for any setup worker spawned while disconnected to exit.
async fn cancelled_single_send(core: &Arc<Core>, key: &str) -> MediaJob {
    core.store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();
    let job = core
        .send_media("one", key, image_send_request(core, &format!("{key}.png")))
        .await
        .unwrap();
    tokio::time::timeout(
        TEST_WAIT,
        core.media_projection_hooks.wait_workers_idle(&job.id),
    )
    .await
    .expect("setup send worker did not exit");
    assert!(core.store.claim_media_job("one", &job.id).unwrap());
    core.cancel_media_job("one", &job.id).unwrap();
    core.store.recover_media_jobs("one").unwrap();
    let cancelled = core.media_job("one", &job.id).unwrap();
    assert_eq!(cancelled.state, "cancelled");
    assert_eq!(cancelled.attempts, 1);
    assert!(cancelled.retryable);
    assert!(cancelled.result.get("profileProjection").is_none());
    cancelled
}

struct ManagedProjectionUpstream {
    objects: Mutex<HashMap<(String, u32), Vec<u8>>>,
    submissions: Mutex<Vec<String>>,
    next_server_id: AtomicU64,
}

impl ManagedProjectionUpstream {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            objects: Mutex::new(HashMap::new()),
            submissions: Mutex::new(vec![]),
            next_server_id: AtomicU64::new(9_000_000_000_000_000_500),
        })
    }

    fn store_object(
        &self,
        prepared: &PreparedUpload,
        quality: MediaQuality,
        variant: Option<&PreparedVariant>,
        dimensions: Option<(u32, u32)>,
    ) -> Result<UploadedMedia> {
        let (encrypted, size, md5, sha256) = match variant {
            Some(v) => (&v.encrypted, v.plaintext_bytes, &v.md5, &v.sha256),
            None => (
                &prepared.encrypted,
                prepared.plaintext_bytes,
                &prepared.md5,
                &prepared.sha256,
            ),
        };
        let plain = wechat_protocol::media::decrypt_cdn(encrypted, &prepared.aes_key)?;
        let file_id = format!("proj-test-{}-{}", prepared.file_key, quality.filetype());
        self.objects
            .lock()
            .unwrap()
            .insert((file_id.clone(), quality.filetype()), plain);
        Ok(UploadedMedia {
            descriptor: MediaDescriptor {
                file_id,
                aes_key: prepared.aes_key.clone(),
                quality,
                expected_bytes: Some(u64::from(size)),
                expected_md5: Some(md5.clone()),
                strict_size: true,
                expires_at: None,
            },
            plaintext_bytes: size,
            md5: md5.clone(),
            sha256: sha256.clone(),
            file_name: prepared.file_name.clone(),
            width: dimensions.map(|d| d.0),
            height: dimensions.map(|d| d.1),
        })
    }
}

struct ManagedProjectionTransport(Arc<ManagedProjectionUpstream>);

impl MediaTransport for ManagedProjectionTransport {
    fn download(
        &self,
        descriptor: &MediaDescriptor,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<DownloadedMedia> {
        let bytes = self
            .0
            .objects
            .lock()
            .unwrap()
            .get(&(descriptor.file_id.clone(), descriptor.quality.filetype()))
            .cloned()
            .context("missing_test_object")?;
        let md5 = format!("{:x}", Md5::digest(&bytes));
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

    fn download_to(
        &self,
        descriptor: &MediaDescriptor,
        progress: crate::upstream::media::Progress<'_>,
        sink: &mut (dyn std::io::Write + Send),
    ) -> Result<DownloadReceipt> {
        let (bytes, receipt) = self.download(descriptor, progress)?.into_parts();
        sink.write_all(&bytes)?;
        Ok(receipt)
    }

    fn upload(
        &self,
        prepared: &PreparedUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedMedia> {
        self.0.store_object(prepared, prepared.kind, None, None)
    }

    fn upload_image(
        &self,
        prepared: &PreparedImageUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedImage> {
        Ok(UploadedImage {
            original: Some(self.0.store_object(
                &prepared.original,
                MediaQuality::Original,
                None,
                Some((prepared.width, prepared.height)),
            )?),
            standard: self.0.store_object(
                &prepared.original,
                MediaQuality::Standard,
                Some(&prepared.standard),
                Some((prepared.standard.width, prepared.standard.height)),
            )?,
            thumbnail: self.0.store_object(
                &prepared.original,
                MediaQuality::Thumbnail,
                Some(&prepared.thumbnail),
                Some((prepared.thumbnail.width, prepared.thumbnail.height)),
            )?,
        })
    }

    fn upload_standard_image(
        &self,
        prepared: &wechat_protocol::media::PreparedStandardImageUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedImage> {
        Ok(UploadedImage {
            original: None,
            standard: self.0.store_object(
                &prepared.standard,
                MediaQuality::Standard,
                None,
                Some((prepared.width, prepared.height)),
            )?,
            thumbnail: self.0.store_object(
                &prepared.standard,
                MediaQuality::Thumbnail,
                Some(&prepared.thumbnail),
                Some((prepared.thumbnail.width, prepared.thumbnail.height)),
            )?,
        })
    }

    fn upload_video(
        &self,
        prepared: &PreparedVideoUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedVideo> {
        Ok(UploadedVideo {
            video: self
                .0
                .store_object(&prepared.video, MediaQuality::Video, None, None)?,
            thumbnail: self.0.store_object(
                &prepared.video,
                MediaQuality::Thumbnail,
                Some(&prepared.thumbnail),
                Some((prepared.thumbnail.width, prepared.thumbnail.height)),
            )?,
            original: None,
        })
    }
}

impl Upstream for Arc<ManagedProjectionUpstream> {
    fn kind(&self) -> UpstreamKind {
        UpstreamKind::Native
    }

    fn media_transport_route(
        &self,
        _: &mut wechat_protocol::AccountState,
        _: Option<LargeCdnRoute>,
    ) -> Result<Box<dyn MediaTransport>> {
        Ok(Box::new(ManagedProjectionTransport(self.clone())))
    }

    fn submit_media(
        &self,
        _: &mut wechat_protocol::AccountState,
        submission: MediaSubmission<'_>,
    ) -> Result<MediaSendResult> {
        self.submissions
            .lock()
            .unwrap()
            .push(submission.client_id.to_owned());
        let server_id = self.next_server_id.fetch_add(1, Ordering::SeqCst);
        Ok(MediaSendResult {
            status: SendStatus::ServerAccepted,
            service_code: 0,
            server_message_id: Some(server_id.to_string()),
            client_id_matches: Some(true),
        })
    }
}

fn managed_projection_core() -> (tempfile::TempDir, Arc<Core>, Arc<ManagedProjectionUpstream>) {
    let upstream = ManagedProjectionUpstream::new();
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(wechat_store::Store::open(&dir.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::with_upstream(store, None, Arc::new(upstream.clone())).unwrap();
    let mut state = crate::media::tests::accepted_media_state();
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
    core.test_managed_profile("one", &state).unwrap();
    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    core.store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    (dir, core, upstream)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn batch_retry_is_not_clobbered_by_paused_background_projection() {
    let (_dir, core, cdn, _) = connected(None, png(2));
    let (batch, first_child) = cancelled_batch_with_child(&core, "forced-batch-race").await;
    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();

    let (proj_reached, proj_release) = core
        .media_projection_hooks
        .pause_before_save(&first_child.id);
    let resume_done = core
        .media_projection_hooks
        .watch_resume_projection_done(&first_child.id);
    assert_eq!(core.resume_media_jobs().unwrap(), 0);
    tokio::time::timeout(TEST_WAIT, proj_reached)
        .await
        .expect("projection did not reach save point")
        .unwrap();

    let item0_started = core
        .media_projection_hooks
        .watch_batch_item_started(&batch.id, 0);
    assert_eq!(
        core.retry_media_job("one", &batch.id).unwrap().state,
        "queued"
    );
    tokio::time::timeout(TEST_WAIT, item0_started)
        .await
        .expect("batch did not retry item 0")
        .unwrap();

    // Release the paused background projection after item 0 was already requeued.
    proj_release.send(()).unwrap();
    tokio::time::timeout(TEST_WAIT, resume_done)
        .await
        .expect("resume projection task did not finish")
        .unwrap();
    tokio::time::timeout(
        TEST_WAIT,
        core.media_projection_hooks.wait_workers_idle(&batch.id),
    )
    .await
    .expect("batch worker did not finish");

    let done = core.media_job("one", &batch.id).unwrap();
    assert_eq!(done.state, "accepted");
    assert_eq!(submissions(&cdn), 3);
    let child0 = batch_child(&core, &batch.id, 0);
    assert_eq!(child0.id, first_child.id);
    assert_eq!(child0.state, "accepted");
    assert_eq!(child0.attempts, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn single_send_retry_is_not_clobbered_by_paused_background_projection() {
    let (_dir, core, cdn, _) = connected(None, png(2));
    let job = cancelled_single_send(&core, "forced-single-race").await;
    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();

    let (proj_reached, proj_release) = core.media_projection_hooks.pause_before_save(&job.id);
    let resume_done = core
        .media_projection_hooks
        .watch_resume_projection_done(&job.id);
    assert_eq!(core.resume_media_jobs().unwrap(), 0);
    tokio::time::timeout(TEST_WAIT, proj_reached)
        .await
        .expect("projection did not reach save point")
        .unwrap();

    assert_eq!(
        core.retry_media_job("one", &job.id).unwrap().state,
        "queued"
    );

    proj_release.send(()).unwrap();
    tokio::time::timeout(TEST_WAIT, resume_done)
        .await
        .expect("resume projection task did not finish")
        .unwrap();
    tokio::time::timeout(
        TEST_WAIT,
        core.media_projection_hooks.wait_workers_idle(&job.id),
    )
    .await
    .expect("send worker did not finish");

    let done = core.media_job("one", &job.id).unwrap();
    assert_eq!(done.state, "accepted");
    assert_eq!(done.attempts, 2);
    assert_eq!(submissions(&cdn), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_after_retry_is_not_reverted_to_stuck_queued_by_background_projection() {
    let (_dir, core, cdn, _) = connected(None, png(2));
    let job = cancelled_single_send(&core, "forced-retry-cancel-race").await;

    // Hold the account lock while resume_media_jobs queues its projection task,
    // then retry the job into `queued` before releasing the lock.
    let guard = core.lock_account("one").await.unwrap();
    let (mut proj_reached, proj_release) = core.media_projection_hooks.pause_before_save(&job.id);
    let mut resume_done = core
        .media_projection_hooks
        .watch_resume_projection_done(&job.id);
    assert_eq!(core.resume_media_jobs().unwrap(), 0);
    assert_eq!(
        core.store.retry_media_job("one", &job.id).unwrap().state,
        "queued"
    );
    drop(guard);

    let mut reached_save = false;
    tokio::time::timeout(TEST_WAIT, async {
        tokio::select! {
            reached = &mut proj_reached => {
                reached.unwrap();
                reached_save = true;
                let cancelled = core.cancel_media_job("one", &job.id).unwrap();
                assert_eq!(cancelled.state, "cancelled");
                let _ = proj_release.send(());
                resume_done.await.unwrap();
            }
            done = &mut resume_done => {
                done.unwrap();
                let cancelled = core.cancel_media_job("one", &job.id).unwrap();
                assert_eq!(cancelled.state, "cancelled");
            }
        }
    })
    .await
    .expect("resume projection did not settle");

    assert!(
        !reached_save,
        "resume_media_jobs must skip a retried queued job after taking the account lock"
    );
    let final_row = core.store.media_job("one", &job.id).unwrap();
    assert_eq!(final_row.state, "cancelled");
    assert!(final_row.cancel_requested);
    assert!(final_row.data["result"].get("profileProjection").is_none());
    assert!(core.store.queued_media_jobs("one").unwrap().is_empty());
    assert_eq!(submissions(&cdn), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_job_marked_not_applicable_projects_to_official_profile_after_retry() {
    let (_dir, core, upstream) = managed_projection_core();

    // Part 1: cancelled -> projected as `not_applicable` -> retried -> accepted.
    // The accepted message must be written into the official profile.
    let job = cancelled_single_send(&core, "retry-after-not-applicable").await;
    core.project_media_send_receipts("one", &job.id).unwrap();
    let marked = core.media_job("one", &job.id).unwrap();
    assert_eq!(marked.result["profileProjection"], "not_applicable");

    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    let retried = core.retry_media_job("one", &job.id).unwrap();
    assert_eq!(retried.state, "queued");
    assert!(
        retried.result.get("profileProjection").is_none(),
        "retry must clear stale profileProjection from the prior cancelled attempt"
    );
    assert!(
        retried.result.get("officialMediaWriteback").is_none(),
        "retry must clear stale officialMediaWriteback from the prior cancelled attempt"
    );

    tokio::time::timeout(
        TEST_WAIT,
        core.media_projection_hooks.wait_workers_idle(&job.id),
    )
    .await
    .expect("retried send worker did not finish");
    let done = core.media_job("one", &job.id).unwrap();
    assert_eq!(done.state, "accepted");
    assert_eq!(done.result["profileProjection"], "complete");
    assert_eq!(done.result["officialMediaWriteback"], "complete");
    let server_id = done
        .server_message_id
        .as_deref()
        .expect("accepted send serverMessageId");
    let message_ids = done.result["messageIds"].as_array().unwrap();
    assert_eq!(message_ids.len(), 1);
    let messages = core.messages("one", "filehelper", None, None).unwrap();
    assert!(
        messages["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|msg| msg["serverId"].as_str() == Some(server_id)),
        "accepted message {server_id} must exist in the official profile"
    );
    assert_eq!(upstream.submissions.lock().unwrap().len(), 1);

    // Part 2: cancelled -> `not_applicable` -> retried -> interrupted during
    // `submitting` (`needs_review`). Clearing stale `not_applicable` on retry
    // ensures `pending_media_projections` does not skip the recovered job.
    let interrupted = cancelled_single_send(&core, "retry-then-needs-review").await;
    core.project_media_send_receipts("one", &interrupted.id)
        .unwrap();
    assert_eq!(
        core.media_job("one", &interrupted.id).unwrap().result["profileProjection"],
        "not_applicable"
    );
    core.store.retry_media_job("one", &interrupted.id).unwrap();
    assert!(core.store.claim_media_job("one", &interrupted.id).unwrap());
    let mut submitting = core.store.media_job("one", &interrupted.id).unwrap();
    submitting.phase = "submitting".into();
    core.store.save_media_job("one", &submitting).unwrap();
    core.store.recover_media_jobs("one").unwrap();
    assert_eq!(
        core.media_job("one", &interrupted.id).unwrap().state,
        "needs_review"
    );
    assert!(
        core.store
            .pending_media_projections("one")
            .unwrap()
            .contains(&interrupted.id),
        "recovered retried job must remain pending projection"
    );
    core.project_media_send_receipts("one", &interrupted.id)
        .unwrap();
    assert_eq!(
        core.media_job("one", &interrupted.id).unwrap().result["profileProjection"],
        "unknown"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stale_projection_is_discarded_after_cancel_retry_cancel() {
    let (_dir, core, cdn, _) = connected(None, png(2));

    // Part 1: exact field-for-field ABA (`cancel -> retry -> cancel`) where
    // state, phase, attempts, cancel_requested, retryable and error_code all
    // match the snapshot read before projection.
    let (batch, first_child) = cancelled_batch_with_child(&core, "aba-batch-cancel").await;
    let before_aba = core.store.media_job("one", &first_child.id).unwrap();

    let (proj_reached, proj_release) = core
        .media_projection_hooks
        .pause_before_save(&first_child.id);
    let resume_done = core
        .media_projection_hooks
        .watch_resume_projection_done(&first_child.id);
    assert_eq!(core.resume_media_jobs().unwrap(), 0);
    tokio::time::timeout(TEST_WAIT, proj_reached)
        .await
        .expect("projection did not reach save point")
        .unwrap();

    // Perform retry -> cancel while desired is disconnected (no worker runs).
    core.store.retry_media_job("one", &first_child.id).unwrap();
    let batch_row = core.store.media_job("one", &batch.id).unwrap();
    core.store
        .requeue_media_batch("one", &batch.id, &batch_row.data, None)
        .unwrap();
    core.cancel_media_job("one", &batch.id).unwrap();
    let after_aba = core.store.media_job("one", &first_child.id).unwrap();
    assert_eq!(after_aba.state, before_aba.state);
    assert_eq!(after_aba.phase, before_aba.phase);
    assert_eq!(after_aba.attempts, before_aba.attempts);
    assert_eq!(after_aba.cancel_requested, before_aba.cancel_requested);
    assert_eq!(after_aba.retryable, before_aba.retryable);
    assert_eq!(after_aba.error_code, before_aba.error_code);

    proj_release.send(()).unwrap();
    tokio::time::timeout(TEST_WAIT, resume_done)
        .await
        .expect("resume projection did not finish")
        .unwrap();

    let after_proj = core.store.media_job("one", &first_child.id).unwrap();
    assert_eq!(after_proj.updated_at, after_aba.updated_at);
    assert!(
        after_proj.data["result"].get("profileProjection").is_none(),
        "late projection from before cancel->retry->cancel must be discarded"
    );

    // Part 2: `cancel -> retry -> logout` where state (`cancelled`) and
    // attempts (`1`) match again, while logout cleared `retryable` and set
    // `error_code = logout_before_submission`.
    let logout_job = cancelled_single_send(&core, "aba-logout-cancel").await;
    let (logout_reached, logout_release) = core
        .media_projection_hooks
        .pause_before_save(&logout_job.id);
    let logout_done = core
        .media_projection_hooks
        .watch_resume_projection_done(&logout_job.id);
    assert_eq!(core.resume_media_jobs().unwrap(), 0);
    tokio::time::timeout(TEST_WAIT, logout_reached)
        .await
        .expect("logout ABA projection did not reach save point")
        .unwrap();

    core.store.retry_media_job("one", &logout_job.id).unwrap();
    core.store
        .begin_logout(&logout_operation("logout-aba"), b"epoch-aba")
        .unwrap();
    let after_logout_aba = core.store.media_job("one", &logout_job.id).unwrap();
    assert_eq!(after_logout_aba.state, "cancelled");
    assert_eq!(after_logout_aba.attempts, 1);
    assert!(!after_logout_aba.retryable);
    assert_eq!(
        after_logout_aba.error_code.as_deref(),
        Some("logout_before_submission")
    );

    logout_release.send(()).unwrap();
    tokio::time::timeout(TEST_WAIT, logout_done)
        .await
        .expect("logout ABA resume projection did not finish")
        .unwrap();

    let after_logout_proj = core.store.media_job("one", &logout_job.id).unwrap();
    assert_eq!(after_logout_proj.state, "cancelled");
    assert_eq!(after_logout_proj.attempts, 1);
    assert!(!after_logout_proj.retryable);
    assert_eq!(
        after_logout_proj.error_code.as_deref(),
        Some("logout_before_submission")
    );
    assert!(after_logout_proj.data["result"]
        .get("profileProjection")
        .is_none());
    assert_eq!(submissions(&cdn), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repair_media_writeback_skips_retried_send_job() {
    let (_dir, core, _upstream) = managed_projection_core();
    core.store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();
    let job = core
        .send_media(
            "one",
            "repair-queued-send",
            image_send_request(&core, "repair.png"),
        )
        .await
        .unwrap();
    tokio::time::timeout(
        TEST_WAIT,
        core.media_projection_hooks.wait_workers_idle(&job.id),
    )
    .await
    .expect("setup repair send worker did not exit");
    // Simulate a send job whose metadata matches `media_writeback_candidates`
    // while currently `queued` (for instance, after a retry of a partially
    // accepted multi-chunk send).
    let mut row = core.store.media_job("one", &job.id).unwrap();
    row.data["result"] = json!({"chunks": [{"state": "accepted"}]});
    core.store.save_media_job("one", &row).unwrap();
    assert!(core
        .store
        .media_writeback_candidates("one", 10)
        .unwrap()
        .contains(&("job".to_owned(), job.id.clone())));

    let report = core.repair_media_writeback("one", 10).unwrap();
    assert_eq!(report["scanned"], 1);
    assert_eq!(report["repaired"], 0);
    assert_eq!(report["blocked"], 1);

    let after = core.store.media_job("one", &job.id).unwrap();
    assert_eq!(after.state, "queued");
    assert!(
        after.data["result"].get("profileProjection").is_none(),
        "repair_media_writeback must not project a queued send job"
    );
    assert!(
        after.data["result"].get("officialMediaWriteback").is_none(),
        "repair_media_writeback must not write officialMediaWriteback on a queued send job"
    );
}
