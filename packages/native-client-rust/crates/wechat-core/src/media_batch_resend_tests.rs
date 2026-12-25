//! Controllable-time tests for automatic batch-item retries with exponential backoff.
use super::super::super::send::tests::{connected, png, HeldCdn, Hold};
use super::*;

fn image(core: &Core, name: &str) -> MediaBatchItem {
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

fn batch(items: Vec<MediaBatchItem>, as_set: bool) -> MediaBatchSendRequest {
    MediaBatchSendRequest {
        kind: MediaBatchSendKind::MediaBatch,
        thread_id: "filehelper".into(),
        as_set: Some(as_set),
        quote: None,
        items,
    }
}

fn result(job: &MediaJob) -> MediaBatchResult {
    serde_json::from_value(job.result.clone()).unwrap()
}

fn child(core: &Core, batch_id: &str, index: usize) -> MediaJobRecord {
    core.store
        .media_job_by_key("one", &format!("send:__batch:{batch_id}:{index}"))
        .unwrap()
}

fn client_id(core: &Core, job: &MediaJobRecord) -> String {
    let plan: SendPlan = serde_json::from_slice(
        &core
            .vault
            .open_record("one", &format!("media-job:{}", job.id), &job.payload)
            .unwrap(),
    )
    .unwrap();
    plan.client_id
}

fn sent_client_ids(cdn: &HeldCdn) -> Vec<String> {
    cdn.sent
        .lock()
        .unwrap()
        .iter()
        .map(|(id, _)| id.clone())
        .collect()
}

fn same_set_groups(cdn: &HeldCdn, count: usize) -> bool {
    let groups: Vec<_> = cdn
        .sent
        .lock()
        .unwrap()
        .iter()
        .map(|(_, group)| *group)
        .collect();
    groups.len() == count
        && groups
            .iter()
            .all(|set| set.is_some() && set.map(|g| g.id()) == groups[0].map(|g| g.id()))
}

async fn wait_batch_idle(core: &Arc<Core>, batch_id: &str) {
    tokio::time::timeout(
        Duration::from_secs(20),
        core.media_projection_hooks.wait_workers_idle(batch_id),
    )
    .await
    .expect("batch worker did not become idle");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exponential_backoff_waits_2s_then_8s_and_preserves_set_order() {
    let (_dir, core, cdn, _) = connected(None, png(2));
    let mut clock = core.media_projection_hooks.batch_resend.install_clock();
    cdn.unreachable.store(2, Ordering::SeqCst);
    let items = (0..3).map(|n| image(&core, &format!("{n}.png"))).collect();
    let job = core
        .send_media_batch("one", "exp-backoff", batch(items, true))
        .await
        .unwrap();

    // First drop enters 2 s wait; advancing 1 s does not retry yet.
    assert_eq!(clock.next_wait().await, Duration::from_secs(2));
    clock.advance_and_settle(Duration::from_secs(1)).await;
    assert_eq!(child(&core, &job.id, 0).attempts, 1);
    assert_eq!(child(&core, &job.id, 0).automatic_retries(), 0);
    assert!(cdn.sent.lock().unwrap().is_empty());

    // Completing 2 s triggers automatic retry #1, which drops and enters the 8 s wait.
    clock.advance(Duration::from_secs(1));
    assert_eq!(clock.next_wait().await, Duration::from_secs(8));
    clock.advance_and_settle(Duration::from_secs(7)).await;
    assert_eq!(child(&core, &job.id, 0).attempts, 1);
    assert_eq!(child(&core, &job.id, 0).automatic_retries(), 1);
    assert!(cdn.sent.lock().unwrap().is_empty());

    // Completing 8 s triggers automatic retry #2, which succeeds and sends items 1 and 2 in order.
    clock.advance(Duration::from_secs(1));
    wait_batch_idle(&core, &job.id).await;
    let done = core.media_job("one", &job.id).unwrap();
    assert_eq!(done.state, "accepted");
    let item0 = child(&core, &job.id, 0);
    assert_eq!(item0.attempts, 1);
    assert_eq!(item0.automatic_retries(), 2);
    assert_eq!(item0.run_automatic_retries(), 2);
    let expected: Vec<_> = (0..3)
        .map(|i| client_id(&core, &child(&core, &job.id, i)))
        .collect();
    assert_eq!(sent_client_ids(&cdn), expected);
    assert!(same_set_groups(&cdn, 3));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_during_backoff_wait_stops_promptly_and_cancels_batch() {
    let (_dir, core, cdn, _) = connected(None, png(2));
    let mut clock = core.media_projection_hooks.batch_resend.install_clock();
    cdn.unreachable.store(5, Ordering::SeqCst);
    let items = (0..3).map(|n| image(&core, &format!("{n}.png"))).collect();
    let job = core
        .send_media_batch("one", "cancel-wait", batch(items, true))
        .await
        .unwrap();

    assert_eq!(clock.next_wait().await, Duration::from_secs(2));
    core.cancel_media_job("one", &job.id).unwrap();
    // Advancing one poll step (100 ms << 2 s) ends the wait without starting a retry.
    clock.advance(WAIT_STEP);
    wait_batch_idle(&core, &job.id).await;

    let done = core.media_job("one", &job.id).unwrap();
    assert_eq!(done.state, "cancelled");
    assert_eq!(done.reason.as_deref(), Some("media_cancelled"));
    assert!(done.retryable);
    use MediaBatchItemState::{Cancelled, Failed};
    let outcome = result(&done);
    let states: Vec<_> = outcome.items.iter().map(|item| item.state).collect();
    assert_eq!(states, vec![Failed, Cancelled, Cancelled]);
    assert!(outcome.items.iter().all(|item| item.retryable));
    let item0 = child(&core, &job.id, 0);
    assert_eq!(item0.attempts, 1);
    assert_eq!(item0.automatic_retries(), 0);
    assert!(cdn.sent.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_during_last_item_backoff_wait_ends_cancelled() {
    let (_dir, core, cdn, starts) = connected(Some(Hold::Upload), png(2));
    let mut clock = core.media_projection_hooks.batch_resend.install_clock();
    let items = (0..2).map(|n| image(&core, &format!("{n}.png"))).collect();
    let job = core
        .send_media_batch("one", "cancel-last-wait", batch(items, false))
        .await
        .unwrap();

    // Hold item 0 after its route lookup so item 0 succeeds while item 1 hits a transport drop.
    assert_eq!(
        starts.recv_timeout(Duration::from_secs(10)).unwrap(),
        Hold::Upload
    );
    cdn.unreachable.store(5, Ordering::SeqCst);
    cdn.release();

    assert_eq!(clock.next_wait().await, Duration::from_secs(2));
    core.cancel_media_job("one", &job.id).unwrap();
    clock.advance(WAIT_STEP);
    wait_batch_idle(&core, &job.id).await;

    let done = core.media_job("one", &job.id).unwrap();
    assert_eq!(done.state, "cancelled");
    assert_eq!(done.reason.as_deref(), Some("media_cancelled"));
    assert!(done.retryable);
    let item1 = child(&core, &job.id, 1);
    assert_eq!(item1.attempts, 1);
    assert_eq!(item1.automatic_retries(), 0);
    assert_eq!(cdn.sent.lock().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_during_backoff_wait_pauses_without_starting_work_and_resumes() {
    let (_dir, core, cdn, _) = connected(None, png(2));
    let mut clock = core.media_projection_hooks.batch_resend.install_clock();
    cdn.unreachable.store(1, Ordering::SeqCst);
    let items = (0..3).map(|n| image(&core, &format!("{n}.png"))).collect();
    let job = core
        .send_media_batch("one", "shutdown-wait", batch(items, true))
        .await
        .unwrap();

    assert_eq!(clock.next_wait().await, Duration::from_secs(2));
    core.stopping.store(true, Ordering::SeqCst);
    clock.advance(WAIT_STEP);
    wait_batch_idle(&core, &job.id).await;

    // Shutdown paused the batch without starting a second attempt on item 0.
    let paused = core.media_job("one", &job.id).unwrap();
    assert_eq!(paused.state, "queued");
    assert_eq!(result(&paused).items[0].state, MediaBatchItemState::Sending);
    let item0 = child(&core, &job.id, 0);
    assert_eq!(item0.state, "failed");
    assert_eq!(item0.attempts, 1);
    assert_eq!(item0.automatic_retries(), 0);
    assert!(cdn.sent.lock().unwrap().is_empty());

    // Restarting recovers and resumes the batch from item 0 in set order.
    core.stopping.store(false, Ordering::SeqCst);
    core.store.recover_media_jobs("one").unwrap();
    assert_eq!(core.resume_media_jobs().unwrap(), 1);
    wait_batch_idle(&core, &job.id).await;

    let done = core.media_job("one", &job.id).unwrap();
    assert_eq!(done.state, "accepted");
    let item0 = child(&core, &job.id, 0);
    assert_eq!(item0.attempts, 1);
    assert_eq!(item0.automatic_retries(), 1);
    let expected: Vec<_> = (0..3)
        .map(|i| client_id(&core, &child(&core, &job.id, i)))
        .collect();
    assert_eq!(sent_client_ids(&cdn), expected);
    assert!(same_set_groups(&cdn, 3));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disconnect_and_suspension_during_wait_pause_and_reconnect_succeeds_in_order() {
    for mode in ["disconnect", "auto_connect_disabled"] {
        let (_dir, core, cdn, _) = connected(None, png(2));
        let mut clock = core.media_projection_hooks.batch_resend.install_clock();
        cdn.unreachable.store(1, Ordering::SeqCst);
        let items = (0..3).map(|n| image(&core, &format!("{n}.png"))).collect();
        let job = core
            .send_media_batch("one", mode, batch(items, true))
            .await
            .unwrap();

        assert_eq!(clock.next_wait().await, Duration::from_secs(2));
        if mode == "disconnect" {
            core.disconnect("one").unwrap();
        } else {
            core.store.put_runtime("one", "auto-connect", b"0").unwrap();
            core.store
                .put_runtime("one", "validated-generation", b"stale")
                .unwrap();
        }
        assert!(core.media_network_suspended("one").unwrap());
        clock.advance(WAIT_STEP);
        wait_batch_idle(&core, &job.id).await;

        let paused = core.media_job("one", &job.id).unwrap();
        assert_eq!(paused.state, "queued", "{mode}");
        assert_eq!(
            result(&paused).items[0].state,
            MediaBatchItemState::Sending,
            "{mode}"
        );
        let item0 = child(&core, &job.id, 0);
        assert_eq!(item0.attempts, 1, "{mode}");
        assert_eq!(item0.automatic_retries(), 0, "{mode}");
        assert!(cdn.sent.lock().unwrap().is_empty(), "{mode}");

        // Reconnect / lift suspension and resume: the set completes in order without burning a manual attempt.
        if mode == "disconnect" {
            core.store
                .put_runtime("one", "desired", b"connected")
                .unwrap();
        } else {
            core.store
                .mark_validated_if_active("one", &core.ownership_generation)
                .unwrap();
        }
        assert!(!core.media_network_suspended("one").unwrap());
        assert_eq!(core.resume_media_jobs().unwrap(), 1, "{mode}");
        wait_batch_idle(&core, &job.id).await;

        let done = core.media_job("one", &job.id).unwrap();
        assert_eq!(done.state, "accepted", "{mode}");
        let item0 = child(&core, &job.id, 0);
        assert_eq!(item0.attempts, 1, "{mode}");
        assert_eq!(item0.automatic_retries(), 1, "{mode}");
        let expected: Vec<_> = (0..3)
            .map(|i| client_id(&core, &child(&core, &job.id, i)))
            .collect();
        assert_eq!(sent_client_ids(&cdn), expected, "{mode}");
        assert!(same_set_groups(&cdn, 3), "{mode}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exhausted_automatic_retries_leave_manual_retries_available() {
    let (_dir, core, cdn, _) = connected(None, png(2));
    let mut clock = core.media_projection_hooks.batch_resend.install_clock();
    // Initial try + 2 automatic retries fail on item 0, while items 1 and 2 succeed.
    cdn.unreachable.store(3, Ordering::SeqCst);
    let items = (0..3).map(|n| image(&core, &format!("{n}.png"))).collect();
    let job = core
        .send_media_batch("one", "exhaust-and-manual", batch(items, true))
        .await
        .unwrap();

    // First run: 2 s then 8 s automatic backoff, then batch ends partial with manual retry available.
    assert_eq!(clock.next_wait().await, Duration::from_secs(2));
    clock.advance(Duration::from_secs(2));
    assert_eq!(clock.next_wait().await, Duration::from_secs(8));
    clock.advance(Duration::from_secs(8));
    wait_batch_idle(&core, &job.id).await;

    let partial = core.media_job("one", &job.id).unwrap();
    assert_eq!(partial.state, "partial");
    assert_eq!(partial.reason.as_deref(), Some("transport_unavailable"));
    assert!(partial.retryable);
    use MediaBatchItemState::{Accepted, Failed};
    let states: Vec<_> = result(&partial).items.iter().map(|i| i.state).collect();
    assert_eq!(states, vec![Failed, Accepted, Accepted]);
    let item0 = child(&core, &job.id, 0);
    assert_eq!(item0.attempts, 1);
    assert_eq!(item0.automatic_retries(), 2);
    assert!(item0.retryable);
    assert_eq!(cdn.sent.lock().unwrap().len(), 2);

    // Manual retry #1 still runs and gets its own bounded automatic retries without exhausting attempt 3.
    cdn.unreachable.store(3, Ordering::SeqCst);
    core.retry_media_job("one", &job.id).unwrap();
    assert_eq!(clock.next_wait().await, Duration::from_secs(2));
    clock.advance(Duration::from_secs(2));
    assert_eq!(clock.next_wait().await, Duration::from_secs(8));
    clock.advance(Duration::from_secs(8));
    wait_batch_idle(&core, &job.id).await;

    let partial2 = core.media_job("one", &job.id).unwrap();
    assert_eq!(partial2.state, "partial");
    assert!(partial2.retryable);
    let item0 = child(&core, &job.id, 0);
    assert_eq!(item0.attempts, 2);
    assert_eq!(item0.automatic_retries(), 4);
    assert!(item0.retryable);

    // Manual retry #2 succeeds (items 1 and 2 are never resent; set group stays identical).
    core.retry_media_job("one", &job.id).unwrap();
    wait_batch_idle(&core, &job.id).await;

    let done = core.media_job("one", &job.id).unwrap();
    assert_eq!(done.state, "accepted");
    let item0 = child(&core, &job.id, 0);
    assert_eq!(item0.attempts, 3);
    assert_eq!(item0.automatic_retries(), 4);
    assert_eq!(cdn.sent.lock().unwrap().len(), 3);
    assert!(same_set_groups(&cdn, 3));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn post_upload_readback_drop_retries_without_reuploading_and_submits_once() {
    let (_dir, core, cdn, _) = connected(None, png(2));
    let mut clock = core.media_projection_hooks.batch_resend.install_clock();
    cdn.failing_downloads.store(2, Ordering::SeqCst);
    let items = (0..3).map(|n| image(&core, &format!("{n}.png"))).collect();
    let job = core
        .send_media_batch("one", "readback-drop", batch(items, true))
        .await
        .unwrap();

    // First readback failure happens after upload, before submission.
    assert_eq!(clock.next_wait().await, Duration::from_secs(2));
    let item0 = child(&core, &job.id, 0);
    assert_eq!(item0.state, "failed");
    assert_eq!(item0.phase, "readback");
    assert!(item0.retryable);
    assert_eq!(cdn.uploads.load(Ordering::SeqCst), 1);
    assert_eq!(cdn.submit_calls.load(Ordering::SeqCst), 0);

    // Retry #1 reuses the saved CDN upload (still 1 upload) and drops readback a second time.
    clock.advance(Duration::from_secs(2));
    assert_eq!(clock.next_wait().await, Duration::from_secs(8));
    assert_eq!(cdn.uploads.load(Ordering::SeqCst), 1);
    assert_eq!(cdn.submit_calls.load(Ordering::SeqCst), 0);

    // Retry #2 completes readback, submits item 0 once, and finishes items 1 and 2 in order.
    clock.advance(Duration::from_secs(8));
    wait_batch_idle(&core, &job.id).await;

    let done = core.media_job("one", &job.id).unwrap();
    assert_eq!(done.state, "accepted");
    assert_eq!(cdn.uploads.load(Ordering::SeqCst), 3);
    assert_eq!(cdn.submit_calls.load(Ordering::SeqCst), 3);
    let item0 = child(&core, &job.id, 0);
    assert_eq!(item0.attempts, 1);
    assert_eq!(item0.automatic_retries(), 2);
    let expected: Vec<_> = (0..3)
        .map(|i| client_id(&core, &child(&core, &job.id, i)))
        .collect();
    assert_eq!(sent_client_ids(&cdn), expected);
    assert!(same_set_groups(&cdn, 3));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn uncertain_upload_or_submit_drop_stops_as_needs_review_without_retrying() {
    for stage in ["uploading", "submitting"] {
        let (_dir, core, cdn, _) = connected(None, png(2));
        let mut clock = core.media_projection_hooks.batch_resend.install_clock();
        if stage == "uploading" {
            cdn.failing_uploads.store(1, Ordering::SeqCst);
        } else {
            cdn.failing_submits.store(1, Ordering::SeqCst);
        }
        let items = (0..3).map(|n| image(&core, &format!("{n}.png"))).collect();
        let job = core
            .send_media_batch("one", stage, batch(items, true))
            .await
            .unwrap();
        wait_batch_idle(&core, &job.id).await;

        assert_eq!(clock.try_next_wait(), None, "{stage}");
        let done = core.media_job("one", &job.id).unwrap();
        assert_eq!(done.state, "needs_review", "{stage}");
        assert!(!done.retryable, "{stage}");
        let outcome = result(&done);
        assert_eq!(
            outcome.items[0].state,
            MediaBatchItemState::NeedsReview,
            "{stage}"
        );
        assert!(!outcome.items[0].retryable, "{stage}");
        let item0 = child(&core, &job.id, 0);
        assert_eq!(item0.state, "needs_review", "{stage}");
        assert_eq!(item0.attempts, 1, "{stage}");
        assert_eq!(item0.automatic_retries(), 0, "{stage}");
        if stage == "submitting" {
            // Item 0 called submit_media once (failed) and items 1, 2 called it once each: never double-sent.
            assert_eq!(cdn.submit_calls.load(Ordering::SeqCst), 3);
        }
        let err = core.retry_media_job("one", &job.id).unwrap_err();
        assert!(codes::MEDIA_JOB_NOT_RETRYABLE.is(&err), "{stage}: {err:#}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn direct_child_retry_or_cancel_during_wait_reflects_live_child_state() {
    // 1. Direct child retry during backoff wait: batch reads the live accepted child instead of
    // overwriting it with the stale pre-wait failed snapshot.
    let (_dir, core, cdn, _) = connected(None, png(2));
    let mut clock = core.media_projection_hooks.batch_resend.install_clock();
    cdn.unreachable.store(1, Ordering::SeqCst);
    let items = (0..3).map(|n| image(&core, &format!("{n}.png"))).collect();
    let job = core
        .send_media_batch("one", "direct-child-retry", batch(items, true))
        .await
        .unwrap();

    assert_eq!(clock.next_wait().await, Duration::from_secs(2));
    let item0_id = child(&core, &job.id, 0).id;
    core.retry_media_job("one", &item0_id).unwrap();
    // Wait until the direct child retry settles as accepted before advancing the backoff clock.
    tokio::time::timeout(
        Duration::from_secs(10),
        core.media_projection_hooks.wait_workers_idle(&item0_id),
    )
    .await
    .expect("direct child retry worker did not finish");
    assert_eq!(core.media_job("one", &item0_id).unwrap().state, "accepted");

    clock.advance(Duration::from_secs(2));
    wait_batch_idle(&core, &job.id).await;
    let done = core.media_job("one", &job.id).unwrap();
    assert_eq!(done.state, "accepted");
    assert_eq!(cdn.sent.lock().unwrap().len(), 3);
    assert!(same_set_groups(&cdn, 3));

    // 2. Direct child cancel during backoff wait: stops auto-retry for item 0 only; later items
    // still send normally instead of being misrouted as a batch-wide cancellation.
    let (_dir, core, cdn, _) = connected(None, png(2));
    let mut clock = core.media_projection_hooks.batch_resend.install_clock();
    cdn.unreachable.store(1, Ordering::SeqCst);
    let items = (0..3).map(|n| image(&core, &format!("{n}.png"))).collect();
    let job = core
        .send_media_batch("one", "direct-child-cancel", batch(items, true))
        .await
        .unwrap();

    assert_eq!(clock.next_wait().await, Duration::from_secs(2));
    let item0_id = child(&core, &job.id, 0).id;
    core.cancel_media_job("one", &item0_id).unwrap();
    clock.advance(Duration::from_secs(2));
    wait_batch_idle(&core, &job.id).await;

    let done = core.media_job("one", &job.id).unwrap();
    assert_eq!(done.state, "partial");
    use MediaBatchItemState::{Accepted, Failed};
    let states: Vec<_> = result(&done).items.iter().map(|i| i.state).collect();
    assert_eq!(states, vec![Failed, Accepted, Accepted]);
    assert_eq!(cdn.sent.lock().unwrap().len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn logout_during_backoff_wait_fences_batch_including_last_item() {
    let logout_op = |id: &str| {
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
    };
    for last_item in [false, true] {
        let hold = last_item.then_some(Hold::Upload);
        let (_dir, core, cdn, starts) = connected(hold, png(2));
        let mut clock = core.media_projection_hooks.batch_resend.install_clock();
        if !last_item {
            cdn.unreachable.store(5, Ordering::SeqCst);
        }
        let items = (0..2).map(|n| image(&core, &format!("{n}.png"))).collect();
        let job = core
            .send_media_batch(
                "one",
                &format!("logout-wait-{last_item}"),
                batch(items, false),
            )
            .await
            .unwrap();
        if last_item {
            assert_eq!(
                starts.recv_timeout(Duration::from_secs(10)).unwrap(),
                Hold::Upload
            );
            cdn.unreachable.store(5, Ordering::SeqCst);
            cdn.release();
        }
        assert_eq!(clock.next_wait().await, Duration::from_secs(2));
        core.store
            .begin_logout(&logout_op("logout-backoff"), b"epoch-logout-wait")
            .unwrap();
        clock.advance(WAIT_STEP);
        wait_batch_idle(&core, &job.id).await;

        let done = core.media_job("one", &job.id).unwrap();
        assert_eq!(done.state, "cancelled", "last_item={last_item}");
        assert_eq!(
            done.reason.as_deref(),
            Some("logout_before_submission"),
            "last_item={last_item}"
        );
        assert!(!done.retryable, "last_item={last_item}");
        assert!(
            result(&done).items.iter().all(|item| !item.retryable),
            "last_item={last_item}"
        );
        // Relogin must not resume or allow retrying the fenced batch.
        core.store.clear_runtime("one", "logged-out").unwrap();
        core.store
            .put_runtime("one", "desired", b"connected")
            .unwrap();
        core.store
            .mark_validated_if_active("one", &core.ownership_generation)
            .unwrap();
        assert_eq!(core.resume_media_jobs().unwrap(), 0);
        let err = core.retry_media_job("one", &job.id).unwrap_err();
        assert!(codes::MEDIA_JOB_NOT_RETRYABLE.is(&err));
        assert_eq!(
            cdn.sent.lock().unwrap().len(),
            usize::from(last_item),
            "last_item={last_item}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn direct_child_retry_then_batch_cancel_during_wait_keeps_live_child_state() {
    // 1. Direct child retry settles as accepted before batch cancel: item 0 must stay accepted
    // (never reported as failed/retryable), and a later batch retry sends only items 1 and 2.
    let (_dir, core, cdn, _) = connected(None, png(2));
    let mut clock = core.media_projection_hooks.batch_resend.install_clock();
    cdn.unreachable.store(1, Ordering::SeqCst);
    let items = (0..3).map(|n| image(&core, &format!("{n}.png"))).collect();
    let job = core
        .send_media_batch("one", "direct-retry-then-cancel", batch(items, true))
        .await
        .unwrap();

    assert_eq!(clock.next_wait().await, Duration::from_secs(2));
    let item0_id = child(&core, &job.id, 0).id;
    core.retry_media_job("one", &item0_id).unwrap();
    tokio::time::timeout(
        Duration::from_secs(10),
        core.media_projection_hooks.wait_workers_idle(&item0_id),
    )
    .await
    .expect("direct child retry did not finish");
    assert_eq!(core.media_job("one", &item0_id).unwrap().state, "accepted");

    core.cancel_media_job("one", &job.id).unwrap();
    clock.advance(WAIT_STEP);
    wait_batch_idle(&core, &job.id).await;

    let cancelled = core.media_job("one", &job.id).unwrap();
    assert_eq!(cancelled.state, "cancelled");
    assert!(cancelled.retryable);
    use MediaBatchItemState::{Accepted, Cancelled, NeedsReview};
    let outcome = result(&cancelled);
    assert_eq!(
        outcome.items.iter().map(|i| i.state).collect::<Vec<_>>(),
        vec![Accepted, Cancelled, Cancelled]
    );
    assert!(!outcome.items[0].retryable);
    assert!(outcome.items[0].server_message_id.is_some());
    assert_eq!(cdn.sent.lock().unwrap().len(), 1);

    // Retrying the cancelled batch sends only items 1 and 2; item 0 is never sent twice.
    core.retry_media_job("one", &job.id).unwrap();
    wait_batch_idle(&core, &job.id).await;
    let done = core.media_job("one", &job.id).unwrap();
    assert_eq!(done.state, "accepted");
    assert_eq!(cdn.sent.lock().unwrap().len(), 3);
    assert!(same_set_groups(&cdn, 3));

    // 2. Direct child retry is still running (in upload) when batch cancel arrives: batch waits
    // for the active child to settle instead of overwriting it with the stale failed snapshot.
    let (_dir, core, cdn, starts) = connected(Some(Hold::Upload), png(2));
    let mut clock = core.media_projection_hooks.batch_resend.install_clock();
    cdn.unreachable.store(1, Ordering::SeqCst);
    let items = (0..3).map(|n| image(&core, &format!("{n}.png"))).collect();
    let job = core
        .send_media_batch("one", "direct-running-then-cancel", batch(items, true))
        .await
        .unwrap();

    assert_eq!(clock.next_wait().await, Duration::from_secs(2));
    let item0_id = child(&core, &job.id, 0).id;
    core.retry_media_job("one", &item0_id).unwrap();
    assert_eq!(
        starts.recv_timeout(Duration::from_secs(10)).unwrap(),
        Hold::Upload
    );
    assert_eq!(core.media_job("one", &item0_id).unwrap().state, "running");

    core.cancel_media_job("one", &job.id).unwrap();
    clock.advance(WAIT_STEP);
    cdn.release();
    wait_batch_idle(&core, &job.id).await;

    let done = core.media_job("one", &job.id).unwrap();
    assert_eq!(done.state, "needs_review");
    let outcome = result(&done);
    assert_eq!(
        outcome.items.iter().map(|i| i.state).collect::<Vec<_>>(),
        vec![NeedsReview, Cancelled, Cancelled]
    );
    assert!(!outcome.items[0].retryable);
    assert!(outcome.items[1].retryable && outcome.items[2].retryable);
    assert!(done.retryable);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn outage_skips_auto_retries_for_later_items_until_an_item_succeeds() {
    let (_dir, core, cdn, starts) = connected(Some(Hold::Upload), png(2));
    let mut clock = core.media_projection_hooks.batch_resend.install_clock();
    // Item 0 uses 3 failing attempts (initial + 2 auto-retries); item 1 fails its 1st attempt
    // and gets 0 auto-retries; item 2 reaches Upload and succeeds, re-enabling auto-retries.
    cdn.unreachable.store(4, Ordering::SeqCst);
    let items = (0..5).map(|n| image(&core, &format!("{n}.png"))).collect();
    let job = core
        .send_media_batch("one", "outage-circuit-breaker", batch(items, true))
        .await
        .unwrap();

    assert_eq!(clock.next_wait().await, Duration::from_secs(2));
    clock.advance(Duration::from_secs(2));
    assert_eq!(clock.next_wait().await, Duration::from_secs(8));
    clock.advance(Duration::from_secs(8));

    // Item 1 skipped auto-retries and item 2 is now uploading; inject one drop for item 3.
    assert_eq!(
        starts.recv_timeout(Duration::from_secs(10)).unwrap(),
        Hold::Upload
    );
    assert_eq!(clock.try_next_wait(), None);
    cdn.unreachable.store(1, Ordering::SeqCst);
    cdn.release();

    // After item 2 succeeds, item 3 gets automatic retries again.
    assert_eq!(clock.next_wait().await, Duration::from_secs(2));
    clock.advance(Duration::from_secs(2));
    wait_batch_idle(&core, &job.id).await;

    let done = core.media_job("one", &job.id).unwrap();
    assert_eq!(done.state, "partial");
    use MediaBatchItemState::{Accepted, Failed};
    let states: Vec<_> = result(&done).items.iter().map(|i| i.state).collect();
    assert_eq!(states, vec![Failed, Failed, Accepted, Accepted, Accepted]);
    assert_eq!(
        (0..5)
            .map(|i| {
                let row = child(&core, &job.id, i);
                (row.attempts, row.automatic_retries())
            })
            .collect::<Vec<_>>(),
        vec![(1, 2), (1, 0), (1, 0), (1, 1), (1, 0)]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn outage_suppression_survives_pause_and_resume_and_resets_on_manual_retry() {
    let (_dir, core, cdn, starts) = connected(Some(Hold::Readback), png(2));
    let mut clock = core.media_projection_hooks.batch_resend.install_clock();
    // Item 0 fails 3 route lookups (exhausting auto-retries); item 1 reaches readback, where we
    // trigger a disconnect and a readback drop so item 1 fails without auto-retries and item 2
    // pauses the batch while suppression is persisted.
    cdn.unreachable.store(3, Ordering::SeqCst);
    cdn.failing_downloads.store(1, Ordering::SeqCst);
    let items = (0..4).map(|n| image(&core, &format!("{n}.png"))).collect();
    let job = core
        .send_media_batch("one", "outage-pause-resume", batch(items, true))
        .await
        .unwrap();

    assert_eq!(clock.next_wait().await, Duration::from_secs(2));
    clock.advance(Duration::from_secs(2));
    assert_eq!(clock.next_wait().await, Duration::from_secs(8));
    clock.advance(Duration::from_secs(8));

    assert_eq!(
        starts.recv_timeout(Duration::from_secs(10)).unwrap(),
        Hold::Readback
    );
    core.disconnect("one").unwrap();
    cdn.unreachable.store(10, Ordering::SeqCst);
    cdn.release();
    wait_batch_idle(&core, &job.id).await;

    let paused = core.media_job("one", &job.id).unwrap();
    assert_eq!(paused.state, "queued");
    use MediaBatchItemState::{Failed, Pending};
    assert_eq!(
        result(&paused)
            .items
            .iter()
            .map(|i| i.state)
            .collect::<Vec<_>>(),
        vec![Failed, Failed, Pending, Pending]
    );
    assert_eq!(clock.try_next_wait(), None);

    // Resuming while the outage continues must keep automatic retries suppressed for items 2 and 3.
    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    assert_eq!(core.resume_media_jobs().unwrap(), 1);
    wait_batch_idle(&core, &job.id).await;

    let failed = core.media_job("one", &job.id).unwrap();
    assert_eq!(failed.state, "failed");
    assert!(failed.retryable);
    assert_eq!(clock.try_next_wait(), None);
    assert_eq!(
        (0..4)
            .map(|i| {
                let row = child(&core, &job.id, i);
                (row.attempts, row.automatic_retries())
            })
            .collect::<Vec<_>>(),
        vec![(1, 2), (1, 0), (1, 0), (1, 0)]
    );

    // A manual batch retry clears suppression so item 0 gets automatic retries again.
    cdn.unreachable.store(1, Ordering::SeqCst);
    cdn.failing_downloads.store(0, Ordering::SeqCst);
    core.retry_media_job("one", &job.id).unwrap();
    assert_eq!(clock.next_wait().await, Duration::from_secs(2));
    clock.advance(Duration::from_secs(2));
    wait_batch_idle(&core, &job.id).await;

    let done = core.media_job("one", &job.id).unwrap();
    assert_eq!(done.state, "accepted");
    assert_eq!(child(&core, &job.id, 0).attempts, 2);
    assert_eq!(child(&core, &job.id, 0).automatic_retries(), 3);
    assert_eq!(cdn.sent.lock().unwrap().len(), 4);
}
