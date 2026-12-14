//! A batch sends its items one after another as their own send jobs, carries one set on every
//! item when asked, continues past a failed item and, on retry, sends again only the items that
//! can be retried.
use super::super::send::tests::{connected, png, HeldCdn};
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_set_sends_each_item_in_order_with_one_group() {
    let (_dir, core, cdn, _) = connected(None, png(2));
    let items = (0..3).map(|n| image(&core, &format!("{n}.png"))).collect();
    let before = wechat_protocol::wire::unix_time().unwrap();
    let job = core
        .send_media_batch("one", "set", batch(items, true))
        .unwrap();
    let after = wechat_protocol::wire::unix_time().unwrap();
    assert_eq!(job.kind, SEND_BATCH_KIND);
    let job = ended(&core, &job.id).await;
    assert_eq!(job.state, "accepted");
    assert_eq!(job.reason, None);
    assert!(!job.retryable);

    let groups = groups(&cdn);
    assert_eq!(groups.len(), 3);
    let group = groups[0].expect("every item of a set carries its group");
    assert!(groups.iter().all(|each| *each == Some(group)));
    assert_eq!(group.count(), 3);
    let expires = group.media_expire_at().unwrap();
    assert!((before + 14 * 86_400..=after + 14 * 86_400).contains(&expires));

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
async fn retry_sends_the_cancelled_items_and_retries_a_failed_item_job() {
    let (_dir, core, cdn, _) = connected(None, png(2));
    // While the account is disconnected, the batch waits queued, as a single send does.
    core.store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();
    let items: Vec<_> = (0..3).map(|n| image(&core, &format!("{n}.png"))).collect();
    let job = core
        .send_media_batch("one", "again", batch(items.clone(), true))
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
    assert!(groups(&cdn).iter().all(|group| *group == plan.media_group));
    // Nothing is left to send again.
    let error = core.retry_media_job("one", &job.id).unwrap_err();
    assert!(codes::MEDIA_JOB_NOT_RETRYABLE.is(&error));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_batch_is_checked_whole_before_it_is_queued() {
    let (_dir, core, _cdn, _) = connected(None, png(2));
    let one = image(&core, "0.png");
    let reject = |request, code: wechat_error::ErrorCode| {
        let error = core.send_media_batch("one", "bad", request).unwrap_err();
        assert!(code.is(&error), "{error:#}");
    };
    reject(batch(vec![one.clone()], false), codes::INVALID_MEDIA_BATCH);
    reject(
        batch(vec![one.clone(); 100], false),
        codes::INVALID_MEDIA_BATCH,
    );
    let mut file = one.clone();
    file.kind = MediaKind::File;
    reject(
        batch(vec![one.clone(), file], false),
        codes::INVALID_MEDIA_BATCH,
    );
    reject(
        batch(vec![one.clone(); 2], true),
        codes::MEDIA_SET_TOO_SMALL,
    );
    let mut missing = one.clone();
    missing.source_id = "missing".into();
    assert!(core
        .send_media_batch("one", "bad", batch(vec![one.clone(), missing], false))
        .is_err());
    assert!(core.store.media_job_by_key("one", "send:bad").is_err());

    // The same key and request return the first job; another request under it is refused.
    let first = core
        .send_media_batch("one", "same", batch(vec![one.clone(); 3], true))
        .unwrap();
    let again = core
        .send_media_batch("one", "same", batch(vec![one.clone(); 3], true))
        .unwrap();
    assert_eq!(again.id, first.id);
    let error = core
        .send_media_batch("one", "same", batch(vec![one; 3], false))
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
