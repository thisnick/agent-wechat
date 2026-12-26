//! A batch sends its items one after another as their own send jobs, carries one set on every
//! item when asked, continues past a failed item and, on retry, sends again only the items that
//! can be retried.
use super::super::send::tests::{connected, png, HeldCdn, Hold};
use super::*;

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

fn simulate_relogin(core: &Core) {
    core.store.clear_runtime("one", "logged-out").unwrap();
    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    core.store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
}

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

/// Wait for a job to end. The timeout only guards against a hang.
async fn ended(core: &Arc<Core>, id: &str) -> MediaJob {
    for _ in 0..3000 {
        let job = core.media_job("one", id).unwrap();
        if !matches!(job.state.as_str(), "queued" | "running") {
            return job;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("batch {id} did not end");
}

fn result(job: &MediaJob) -> MediaBatchResult {
    serde_json::from_value(job.result.clone()).unwrap()
}

fn child(core: &Core, batch: &str, index: usize) -> MediaJobRecord {
    core.store
        .media_job_by_key("one", &format!("send:__batch:{batch}:{index}"))
        .unwrap()
}

fn submissions(cdn: &HeldCdn) -> usize {
    cdn.submitted.lock().unwrap().len()
}

/// The set of each submission, in the order they were sent.
fn groups(cdn: &HeldCdn) -> Vec<Option<MediaGroup>> {
    cdn.sent
        .lock()
        .unwrap()
        .iter()
        .map(|(_, group)| *group)
        .collect()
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

/// A ClawBot chat takes neither sets nor quotes. A batch holds both itself, not
/// its items, so it is refused whole.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_set_or_a_quoting_batch_to_a_clawbot_chat_sends_nothing() {
    let (_dir, core, cdn, _) = connected(None, png(2));
    let quote = crate::QuoteSendReference {
        message_id: None,
        server_id: Some("11".into()),
        partial: None,
    };
    for (key, as_set, quote) in [("set", true, None), ("quote", false, Some(quote))] {
        let items = (0..3).map(|n| image(&core, &format!("{n}.png"))).collect();
        let request = MediaBatchSendRequest {
            thread_id: "bot@weclaw".into(),
            quote,
            ..batch(items, as_set)
        };
        let error = core.send_media_batch("one", key, request).await;
        let error = error.err().unwrap();
        assert!(
            codes::CLAWBOT_SEND_UNSUPPORTED.is(&error),
            "{key}: {error:#}"
        );
        assert!(core
            .store
            .media_job_by_key("one", &format!("send:{key}"))
            .is_err());
    }
    assert_eq!(submissions(&cdn), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_set_sends_each_item_in_order_with_one_group() {
    let (_dir, core, cdn, _) = connected(None, png(2));
    let items = (0..3).map(|n| image(&core, &format!("{n}.png"))).collect();
    let before = wechat_protocol::wire::unix_time().unwrap();
    let job = core
        .send_media_batch("one", "set", batch(items, true))
        .await
        .unwrap();
    assert_eq!(job.kind, SEND_BATCH_KIND);
    let job = ended(&core, &job.id).await;
    let after = wechat_protocol::wire::unix_time().unwrap();
    assert_eq!(job.state, "accepted");
    assert_eq!(job.reason, None);
    assert!(!job.retryable);

    let groups = groups(&cdn);
    assert_eq!(groups.len(), 3);
    let group = groups[0].expect("every item of a set carries its group");
    assert_eq!(group.count(), 3);
    for each in &groups {
        let each = each.expect("every item of a set carries its group");
        assert_eq!((each.id(), each.count()), (group.id(), 3));
        // Each item expires 14 days after its own job was created.
        let expires = each.media_expire_at().unwrap();
        assert!((before + 14 * 86_400..=after + 14 * 86_400).contains(&expires));
    }

    let outcome = result(&job);
    assert_eq!(
        outcome.media_group,
        Some(MediaBatchGroup {
            id: group.id().to_string(),
            count: 3
        })
    );
    let jobs: Vec<_> = (0..3).map(|n| child(&core, &job.id, n)).collect();
    for (n, item) in outcome.items.iter().enumerate() {
        assert_eq!(item.index, n as u32);
        assert_eq!(item.state, MediaBatchItemState::Accepted);
        assert_eq!(item.job_id.as_deref(), Some(jobs[n].id.as_str()));
        assert_eq!(
            item.server_message_id.as_deref(),
            Some("4611686018427387905")
        );
    }
    // The items were sent in request order.
    let sent: Vec<_> = cdn
        .sent
        .lock()
        .unwrap()
        .iter()
        .map(|(id, _)| id.clone())
        .collect();
    let planned: Vec<_> = jobs.iter().map(|job| client_id(&core, job)).collect();
    assert_eq!(sent, planned);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_batch_not_sent_as_a_set_carries_no_group() {
    let (_dir, core, cdn, _) = connected(None, png(2));
    let items = (0..2).map(|n| image(&core, &format!("{n}.png"))).collect();
    let job = core
        .send_media_batch("one", "plain", batch(items, false))
        .await
        .unwrap();
    let job = ended(&core, &job.id).await;
    assert_eq!(job.state, "accepted");
    assert_eq!(groups(&cdn), vec![None, None]);
    assert_eq!(result(&job).media_group, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_item_does_not_stop_the_batch() {
    let (_dir, core, cdn, _) = connected(None, png(2));
    let broken = core
        .upload_source("one", "broken.png", "image/png", b"not an image")
        .unwrap();
    let mut items = vec![
        image(&core, "0.png"),
        image(&core, "1.png"),
        image(&core, "2.png"),
    ];
    items[1].source_id = broken.id;
    let job = core
        .send_media_batch("one", "gap", batch(items, true))
        .await
        .unwrap();
    let job = ended(&core, &job.id).await;
    assert_eq!(job.state, "partial");
    assert_eq!(submissions(&cdn), 2);
    let outcome = result(&job);
    let states: Vec<_> = outcome.items.iter().map(|item| item.state).collect();
    use MediaBatchItemState::{Accepted, Failed};
    assert_eq!(states, vec![Accepted, Failed, Accepted]);
    assert_eq!(job.reason, outcome.items[1].reason);
    assert!(job.reason.is_some());
    // The image cannot be decoded, so sending it again cannot help.
    assert!(!outcome.items[1].retryable);
    assert!(!job.retryable);
    let error = core.retry_media_job("one", &job.id).unwrap_err();
    assert!(codes::MEDIA_JOB_NOT_RETRYABLE.is(&error));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_item_dropped_before_its_upload_is_sent_again_in_its_place() {
    let (_dir, core, cdn, _) = connected(None, png(2));
    cdn.unreachable.store(1, Ordering::SeqCst);
    let items: Vec<_> = (0..3).map(|n| image(&core, &format!("{n}.png"))).collect();
    let job = core
        .send_media_batch("one", "blip", batch(items, true))
        .await
        .unwrap();
    let job = ended(&core, &job.id).await;
    assert_eq!(job.state, "accepted");
    let item0 = child(&core, &job.id, 0);
    assert_eq!(item0.attempts, 1);
    assert_eq!(item0.automatic_retries(), 1);
    // Each image arrives once, in order and in the same set.
    let sent: Vec<_> = cdn
        .sent
        .lock()
        .unwrap()
        .iter()
        .map(|(client, _)| client.clone())
        .collect();
    let expected: Vec<_> = (0..3)
        .map(|index| client_id(&core, &child(&core, &job.id, index)))
        .collect();
    assert_eq!(sent, expected);
    let sets = groups(&cdn);
    assert!(sets
        .iter()
        .all(|set| set.is_some() && set.map(|g| g.id()) == sets[0].map(|g| g.id())));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_item_still_unreachable_fails_and_can_be_retried_by_hand() {
    let (_dir, core, cdn, _) = connected(None, png(2));
    cdn.unreachable.store(3, Ordering::SeqCst);
    let items: Vec<_> = (0..3).map(|n| image(&core, &format!("{n}.png"))).collect();
    let job = core
        .send_media_batch("one", "gone", batch(items, true))
        .await
        .unwrap();
    let job = ended(&core, &job.id).await;
    assert_eq!(job.state, "partial");
    assert_eq!(job.reason.as_deref(), Some("transport_unavailable"));
    use MediaBatchItemState::{Accepted, Failed};
    let states: Vec<_> = result(&job).items.iter().map(|item| item.state).collect();
    assert_eq!(states, vec![Failed, Accepted, Accepted]);
    let item0 = child(&core, &job.id, 0);
    assert_eq!(item0.attempts, 1);
    assert_eq!(item0.automatic_retries(), 2);
    core.retry_media_job("one", &job.id).unwrap();
    let job = ended(&core, &job.id).await;
    assert_eq!(job.state, "accepted");
    assert_eq!(child(&core, &job.id, 0).attempts, 2);
    assert_eq!(submissions(&cdn), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retry_sends_the_cancelled_items_and_retries_a_failed_item_job() {
    let (_dir, core, cdn, _) = connected(None, png(2));
    // While the account is disconnected, the batch waits queued, as a single send does.
    core.store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();
    let items: Vec<_> = (0..3).map(|n| image(&core, &format!("{n}.png"))).collect();
    let job = core
        .send_media_batch("one", "again", batch(items.clone(), true))
        .await
        .unwrap();
    // Item 1's own job ended as it does when the transport drops before the upload.
    let row = core.store.media_job("one", &job.id).unwrap();
    let plan: BatchPlan = serde_json::from_slice(
        &core
            .vault
            .open_record("one", &format!("media-job:{}", job.id), &row.payload)
            .unwrap(),
    )
    .unwrap();
    let failed = core
        .send_media_in_group(
            "one",
            &format!("__batch:{}:1", job.id),
            items[1].send_request("filehelper"),
            plan.media_group,
            None,
        )
        .unwrap();
    assert!(core.store.claim_media_job("one", &failed.id).unwrap());
    core.fail_media_job("one", &failed.id, "transport_unavailable")
        .unwrap();
    assert!(core.media_job("one", &failed.id).unwrap().retryable);

    let job = core.cancel_media_job("one", &job.id).unwrap();
    assert_eq!(job.state, "cancelled");
    assert_eq!(submissions(&cdn), 0);
    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    assert_eq!(
        core.retry_media_job("one", &job.id).unwrap().state,
        "queued"
    );
    let job = ended(&core, &job.id).await;
    assert_eq!(job.state, "accepted");
    assert_eq!(submissions(&cdn), 3);
    let retried = child(&core, &job.id, 1);
    assert_eq!(
        retried.id, failed.id,
        "the failed item's own job is sent again"
    );
    assert_eq!(retried.attempts, 2);
    let set = plan.media_group.unwrap();
    assert!(groups(&cdn)
        .iter()
        .all(|group| group.is_some_and(|group| group.id() == set.id() && group.count() == 3)));
    // Nothing is left to send again.
    let error = core.retry_media_job("one", &job.id).unwrap_err();
    assert!(codes::MEDIA_JOB_NOT_RETRYABLE.is(&error));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_batch_is_checked_whole_before_it_is_queued() {
    let (_dir, core, _cdn, _) = connected(None, png(2));
    let one = image(&core, "0.png");
    let mut file = one.clone();
    file.kind = MediaKind::File;
    let mut quality = one.clone();
    quality.video_quality = Some(VideoSendQuality::Original);
    for (request, code) in [
        (batch(vec![one.clone()], false), codes::INVALID_MEDIA_BATCH),
        (
            batch(vec![one.clone(); 100], false),
            codes::INVALID_MEDIA_BATCH,
        ),
        (
            batch(vec![one.clone(), file], false),
            codes::INVALID_MEDIA_BATCH,
        ),
        (
            batch(vec![one.clone(); 2], true),
            codes::MEDIA_SET_TOO_SMALL,
        ),
        (
            batch(vec![one.clone(), quality], false),
            codes::INVALID_VIDEO_QUALITY,
        ),
    ] {
        let error = core
            .send_media_batch("one", "bad", request)
            .await
            .unwrap_err();
        assert!(code.is(&error), "{error:#}");
    }
    let mut missing = one.clone();
    missing.source_id = "missing".into();
    assert!(core
        .send_media_batch("one", "bad", batch(vec![one.clone(), missing], false))
        .await
        .is_err());
    assert!(core.store.media_job_by_key("one", "send:bad").is_err());

    // The same key and request return the first job; another request under it is refused.
    let first = core
        .send_media_batch("one", "same", batch(vec![one.clone(); 3], true))
        .await
        .unwrap();
    let again = core
        .send_media_batch("one", "same", batch(vec![one.clone(); 3], true))
        .await
        .unwrap();
    assert_eq!(again.id, first.id);
    let error = core
        .send_media_batch("one", "same", batch(vec![one; 3], false))
        .await
        .unwrap_err();
    assert!(codes::IDEMPOTENCY_CONFLICT.is(&error));
    ended(&core, &first.id).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_batch_always_resumes_after_a_restart() {
    let (_dir, core, _cdn, _) = connected(None, png(2));
    core.store
        .create_media_job(
            "one",
            "batch",
            "send:batch",
            &"0".repeat(64),
            SEND_BATCH_KIND,
            &json!({}),
            b"plan",
        )
        .unwrap();
    // A single send ends after its third interrupted attempt; a batch is queued again, because
    // it only waits on its items' own jobs.
    for _ in 0..4 {
        assert!(core.store.claim_media_job("one", "batch").unwrap());
        core.store.recover_media_jobs("one").unwrap();
        assert_eq!(
            core.store.media_job("one", "batch").unwrap().state,
            "queued"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_batch_cancelled_by_logout_is_not_sent_again() {
    let (_dir, core, cdn, _) = connected(None, png(2));
    core.store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();
    let items = (0..3).map(|n| image(&core, &format!("{n}.png"))).collect();
    let job = core
        .send_media_batch("one", "fenced", batch(items, true))
        .await
        .unwrap();
    core.store
        .begin_logout(&logout_operation("logout-test"), b"logout-epoch")
        .unwrap();
    let cancelled = core.media_job("one", &job.id).unwrap();
    assert_eq!(cancelled.state, "cancelled");
    assert!(!cancelled.retryable);
    // Cancelling a logout-cancelled batch again must not make it retryable.
    assert!(!core.cancel_media_job("one", &job.id).unwrap().retryable);
    let error = core.retry_media_job("one", &job.id).unwrap_err();
    assert!(codes::MEDIA_JOB_NOT_RETRYABLE.is(&error), "{error:#}");
    assert_eq!(submissions(&cdn), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_batch_stopped_by_logout_does_not_resume_after_login() {
    let (_dir, core, cdn, starts) = connected(Some(Hold::Upload), png(2));
    let items = (0..3).map(|n| image(&core, &format!("{n}.png"))).collect();
    let job = core
        .send_media_batch("one", "logout-running", batch(items, true))
        .await
        .unwrap();
    assert_eq!(
        starts.recv_timeout(Duration::from_secs(10)).unwrap(),
        Hold::Upload
    );
    assert_eq!(core.media_job("one", &job.id).unwrap().state, "running");
    core.store
        .begin_logout(&logout_operation("logout-running"), b"epoch-after-run")
        .unwrap();
    cdn.release();
    let done = ended(&core, &job.id).await;
    assert_eq!(done.state, "needs_review");
    assert!(!done.retryable);
    assert!(done.cancel_requested);
    let outcome = result(&done);
    assert_eq!(outcome.items[0].state, MediaBatchItemState::NeedsReview);
    for item in &outcome.items[1..] {
        assert_eq!(item.state, MediaBatchItemState::Cancelled);
        assert_eq!(item.reason.as_deref(), Some(LOGOUT_BEFORE_SUBMISSION));
        assert!(!item.retryable);
    }
    simulate_relogin(&core);
    assert_eq!(core.resume_media_jobs().unwrap(), 0);
    assert_eq!(submissions(&cdn), 0);
    let error = core.retry_media_job("one", &job.id).unwrap_err();
    assert!(codes::MEDIA_JOB_NOT_RETRYABLE.is(&error), "{error:#}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_batch_fenced_by_logout_epoch_ends_cancelled_after_restart_and_login() {
    let (_dir, core, cdn, _) = connected(None, png(2));
    core.store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();
    let items = (0..3).map(|n| image(&core, &format!("{n}.png"))).collect();
    let job = core
        .send_media_batch("one", "logout-restart", batch(items, true))
        .await
        .unwrap();
    // Simulate logout while the batch was running, followed by a crash before it could finish.
    assert!(core.store.claim_media_job("one", &job.id).unwrap());
    core.store
        .begin_logout(&logout_operation("logout-restart"), b"epoch-restarted")
        .unwrap();
    core.store.recover_media_jobs("one").unwrap();
    assert_eq!(core.media_job("one", &job.id).unwrap().state, "queued");
    // A subsequent login clears `logged-out`, leaving only the rotated `logout-epoch`.
    simulate_relogin(&core);
    assert_eq!(core.resume_media_jobs().unwrap(), 1);
    let done = ended(&core, &job.id).await;
    assert_eq!(done.state, "cancelled");
    assert_eq!(done.reason.as_deref(), Some(LOGOUT_BEFORE_SUBMISSION));
    assert!(!done.retryable);
    for item in result(&done).items {
        assert_eq!(item.state, MediaBatchItemState::Cancelled);
        assert_eq!(item.reason.as_deref(), Some(LOGOUT_BEFORE_SUBMISSION));
        assert!(!item.retryable);
    }
    assert_eq!(submissions(&cdn), 0);
    let error = core.retry_media_job("one", &job.id).unwrap_err();
    assert!(codes::MEDIA_JOB_NOT_RETRYABLE.is(&error), "{error:#}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancelled_batch_cannot_be_retried_after_logout_and_login() {
    let (_dir, core, cdn, _) = connected(None, png(2));
    core.store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();
    let items: Vec<_> = (0..3).map(|n| image(&core, &format!("{n}.png"))).collect();
    let job = core
        .send_media_batch("one", "cancel-then-logout", batch(items.clone(), true))
        .await
        .unwrap();
    let cancelled = core.cancel_media_job("one", &job.id).unwrap();
    assert_eq!(cancelled.state, "cancelled");
    assert!(cancelled.retryable);
    core.store
        .begin_logout(&logout_operation("logout-after-cancel"), b"epoch-new")
        .unwrap();
    let after_logout = core.media_job("one", &job.id).unwrap();
    assert!(!after_logout.retryable);
    assert!(result(&after_logout)
        .items
        .iter()
        .all(|item| !item.retryable));
    // Clearing retryable at logout also releases the batch's staged uploads.
    assert!(core.release_upload("one", &items[0].source_id).unwrap());
    simulate_relogin(&core);
    let error = core.retry_media_job("one", &job.id).unwrap_err();
    assert!(codes::MEDIA_JOB_NOT_RETRYABLE.is(&error), "{error:#}");
    assert_eq!(submissions(&cdn), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_a_queued_batch_also_cancels_its_existing_child_job() {
    let (_dir, core, cdn, _) = connected(None, png(2));
    core.store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();
    let items: Vec<_> = (0..3).map(|n| image(&core, &format!("{n}.png"))).collect();
    let job = core
        .send_media_batch("one", "queued-with-child", batch(items.clone(), true))
        .await
        .unwrap();
    let mut row = core.store.media_job("one", &job.id).unwrap();
    let plan: BatchPlan = serde_json::from_slice(
        &core
            .vault
            .open_record("one", &format!("media-job:{}", job.id), &row.payload)
            .unwrap(),
    )
    .unwrap();
    // Simulate a running batch that created item 0's child job before restarting while suspended.
    assert!(core.store.claim_media_job("one", &job.id).unwrap());
    let first_child = core
        .send_media_in_group(
            "one",
            &format!("__batch:{}:0", job.id),
            items[0].send_request("filehelper"),
            plan.media_group,
            None,
        )
        .unwrap();
    assert!(core.store.claim_media_job("one", &first_child.id).unwrap());
    let mut batch_result = result(&job);
    batch_result.items[0].job_id = Some(first_child.id.clone());
    batch_result.items[0].state = MediaBatchItemState::Sending;
    row = core.store.media_job("one", &job.id).unwrap();
    row.data["result"] = serde_json::to_value(&batch_result).unwrap();
    core.store.save_media_job("one", &row).unwrap();
    core.store.recover_media_jobs("one").unwrap();
    assert_eq!(core.media_job("one", &job.id).unwrap().state, "queued");
    assert_eq!(
        core.media_job("one", &first_child.id).unwrap().state,
        "queued"
    );

    let cancelled = core.cancel_media_job("one", &job.id).unwrap();
    assert_eq!(cancelled.state, "cancelled");
    assert!(cancelled.retryable);
    assert_eq!(
        core.media_job("one", &first_child.id).unwrap().state,
        "cancelled"
    );
    let outcome = result(&cancelled);
    for item in &outcome.items {
        assert_eq!(item.state, MediaBatchItemState::Cancelled);
        assert!(item.retryable);
    }
    assert_eq!(
        outcome.items[0].job_id.as_deref(),
        Some(first_child.id.as_str())
    );

    // Bringing the network up must not let the cancelled child send on its own.
    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    assert_eq!(core.resume_media_jobs().unwrap(), 0);
    assert_eq!(submissions(&cdn), 0);
    assert_eq!(
        core.media_job("one", &first_child.id).unwrap().state,
        "cancelled"
    );

    // Retrying the batch sends all three items under the same set, reusing item 0's child job.
    assert_eq!(
        core.retry_media_job("one", &job.id).unwrap().state,
        "queued"
    );
    let done = ended(&core, &job.id).await;
    assert_eq!(done.state, "accepted");
    assert_eq!(submissions(&cdn), 3);
    assert_eq!(child(&core, &job.id, 0).id, first_child.id);
    assert_eq!(child(&core, &job.id, 0).attempts, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recovering_a_cancelled_running_batch_also_cancels_its_child() {
    let (_dir, core, cdn, _) = connected(None, png(2));
    core.store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();
    let items: Vec<_> = (0..2).map(|n| image(&core, &format!("{n}.png"))).collect();
    let job = core
        .send_media_batch("one", "recover-cancel", batch(items.clone(), false))
        .await
        .unwrap();
    assert!(core.store.claim_media_job("one", &job.id).unwrap());
    let first_child = core
        .send_media_in_group(
            "one",
            &format!("__batch:{}:0", job.id),
            items[0].send_request("filehelper"),
            None,
            None,
        )
        .unwrap();
    assert!(core.store.claim_media_job("one", &first_child.id).unwrap());
    // Cancel the running batch: both batch and running child get cancel_requested=1 immediately.
    core.cancel_media_job("one", &job.id).unwrap();
    assert_eq!(core.media_job("one", &job.id).unwrap().state, "running");
    assert!(
        core.media_job("one", &first_child.id)
            .unwrap()
            .cancel_requested
    );
    // Simulate a crash before the workers exit.
    core.store.recover_media_jobs("one").unwrap();
    let recovered = core.media_job("one", &job.id).unwrap();
    assert_eq!(recovered.state, "cancelled");
    assert_eq!(
        core.media_job("one", &first_child.id).unwrap().state,
        "cancelled"
    );
    for item in result(&recovered).items {
        assert_eq!(item.state, MediaBatchItemState::Cancelled);
    }
    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    assert_eq!(core.resume_media_jobs().unwrap(), 0);
    assert_eq!(submissions(&cdn), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_batch_asked_to_stop_is_not_paused() {
    let (_dir, core, _cdn, _) = connected(None, png(2));
    core.store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();
    let items = (0..2).map(|n| image(&core, &format!("{n}.png"))).collect();
    let job = core
        .send_media_batch("one", "stop", batch(items, false))
        .await
        .unwrap();
    assert!(core.store.claim_media_job("one", &job.id).unwrap());
    assert!(core.store.pause_media_batch("one", &job.id, None).unwrap());
    assert_eq!(core.media_job("one", &job.id).unwrap().state, "queued");
    // A cancel that reaches a running batch before its pause leaves it running, so the batch
    // itself records how it ended instead of waiting queued for a claim that never comes.
    assert!(core.store.claim_media_job("one", &job.id).unwrap());
    core.store.cancel_media_job("one", &job.id).unwrap();
    assert!(!core.store.pause_media_batch("one", &job.id, None).unwrap());
    assert_eq!(core.media_job("one", &job.id).unwrap().state, "running");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn uploads_a_batch_may_still_send_are_kept() {
    let (_dir, core, _cdn, _) = connected(None, png(2));
    core.store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();
    let items: Vec<_> = (0..2).map(|n| image(&core, &format!("{n}.png"))).collect();
    let job = core
        .send_media_batch("one", "kept", batch(items.clone(), false))
        .await
        .unwrap();
    let error = core.release_upload("one", &items[1].source_id).unwrap_err();
    assert!(codes::UPLOAD_IN_USE.is(&error), "{error:#}");
    // Once the batch ended with nothing to retry, its uploads are free again.
    let mut row = core.store.media_job("one", &job.id).unwrap();
    row.state = "accepted".into();
    row.retryable = false;
    core.store.save_media_job("one", &row).unwrap();
    assert!(core.release_upload("one", &items[1].source_id).unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ending_batch_waits_for_the_message_of_its_last_item() {
    let (_dir, core, _cdn, _) = connected(None, png(2));
    core.store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();
    let item = image(&core, "0.png");
    let child = core
        .send_media_in_group("one", "late", item.send_request("filehelper"), None, None)
        .unwrap();
    // WeChat accepted the item, and its message reaches the profile a moment later.
    let mut row = core.store.media_job("one", &child.id).unwrap();
    row.state = "accepted".into();
    core.store.save_media_job("one", &row).unwrap();
    let writer = {
        let (core, id) = (core.clone(), child.id.clone());
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let mut row = core.store.media_job("one", &id).unwrap();
            row.data["result"]["messageIds"] = json!(["msg_late"]);
            core.store.save_media_job("one", &row).unwrap();
        })
    };
    let mut result = MediaBatchResult {
        message_ids: vec![],
        media_group: None,
        items: vec![MediaBatchItemOutcome {
            index: 0,
            kind: MediaKind::Image,
            source_id: item.source_id,
            job_id: Some(child.id),
            state: MediaBatchItemState::Accepted,
            server_message_id: None,
            message_id: None,
            reason: None,
            retryable: false,
        }],
    };
    core.await_item_messages("one", &mut result, &AtomicBool::new(false), false)
        .await
        .unwrap();
    writer.await.unwrap();
    assert_eq!(result.items[0].message_id.as_deref(), Some("msg_late"));
}
