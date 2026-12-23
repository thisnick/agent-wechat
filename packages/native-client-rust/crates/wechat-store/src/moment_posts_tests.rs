use super::*;

const OWNER: &str = "owner-generation";
const SEALED_STATE: &[u8] = b"sealed account state";

fn store() -> (tempfile::TempDir, Store) {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(&temp.path().join("data")).unwrap();
    store.create_account("one").unwrap();
    (temp, store)
}

/// The runtime values `begin_moment_post_step` checks, as a connected
/// account that this daemon generation validated has them.
fn authorize(store: &Store) {
    let generation = format!("{:x}", Sha256::digest(SEALED_STATE));
    for (key, value) in [
        ("desired", b"connected".as_slice()),
        ("validated-generation", OWNER.as_bytes()),
        ("account-state", SEALED_STATE),
        (
            "saved-login-accepted-state-generation",
            generation.as_bytes(),
        ),
    ] {
        store.put_runtime("one", key, value).unwrap();
    }
}

fn fence() -> MomentPostFence<'static> {
    MomentPostFence {
        expected: SEALED_STATE,
        epoch: None,
        owner: OWNER,
    }
}

fn op(id: &str) -> Operation {
    Operation {
        id: id.into(),
        account_id: "one".into(),
        kind: MOMENT_POST_KIND.into(),
        state: "queued".into(),
        result: serde_json::to_value(MomentPostResult {
            media: 2,
            ..Default::default()
        })
        .unwrap(),
        created_at: "2026-12-08T00:00:00Z".into(),
        updated_at: "2026-12-08T00:00:00Z".into(),
    }
}

fn create(store: &Store, id: &str, key: &str) -> StoredMomentPost {
    store
        .create_moment_post(
            &op(id),
            key,
            &"a".repeat(64),
            &format!("client-{id}"),
            &[],
            b"sealed plan",
        )
        .unwrap()
        .0
}

#[test]
fn a_post_keeps_its_uploads_until_it_finished_and_settled() {
    let (_temporary, store) = store();
    let sources = vec!["source-1".to_owned(), "source-2".to_owned()];
    store
        .create_moment_post(
            &op("p1"),
            "key-1",
            &"a".repeat(64),
            "client-1",
            &sources,
            b"plan",
        )
        .unwrap();
    let all = |settled| {
        store
            .moment_post_sources_for_release("one", settled)
            .unwrap()
    };
    // Still pending: needed.
    assert_eq!(
        all(0),
        [("source-1".into(), false), ("source-2".into(), false)]
    );
    // Finished just now: released once settled, not before.
    let now = chrono::Utc::now().to_rfc3339();
    store
        .control("one", |db| {
            db.execute(
                "UPDATE moment_posts SET phase='done' WHERE operation_id='p1'",
                [],
            )?;
            db.execute("UPDATE operations SET updated_at=?1 WHERE id='p1'", [&now])?;
            Ok(())
        })
        .unwrap();
    assert!(all(3600).iter().all(|(_, finished)| !*finished));
    assert!(all(0).iter().all(|(_, finished)| *finished));
}

#[test]
fn an_expired_review_releases_its_uploads() {
    let (_temporary, store) = store();
    authorize(&store);
    store
        .create_moment_post(
            &op("review"),
            "review-key",
            &"a".repeat(64),
            "client-review",
            &["source-1".to_owned()],
            b"plan",
        )
        .unwrap();
    assert!(store
        .begin_moment_post_step("one", "review", MomentPostPhase::Posting, &fence())
        .unwrap());
    store.recover_moment_posts("one").unwrap();
    let finished = || store.moment_post_sources_for_release("one", 0).unwrap();
    // Waiting for review: needed.
    assert_eq!(finished(), [("source-1".into(), false)]);
    // Past the review window, retention expires the review and the upload may
    // go, though the post's phase stays `needs_review`.
    let old = (chrono::Utc::now() - chrono::Duration::days(REVIEW_DAYS + 1)).to_rfc3339();
    store
        .control("one", |db| {
            db.execute(
                "UPDATE operations SET updated_at=?1 WHERE id='review'",
                [&old],
            )?;
            Ok(())
        })
        .unwrap();
    let now = crate::unix_seconds();
    assert_eq!(
        store.retention_step("one", now, 0).unwrap().expired_reviews,
        1
    );
    let review = store.moment_post("one", "review").unwrap();
    assert_eq!(review.phase, MomentPostPhase::NeedsReview);
    assert_eq!(review.job().unwrap().state, MomentPostState::Expired);
    assert_eq!(finished(), [("source-1".into(), true)]);
    // Settled by the same cutoff as other finished jobs.
    assert!(store
        .moment_post_sources_for_release("one", 3600)
        .unwrap()
        .iter()
        .all(|(_, finished)| !*finished));
}

#[test]
fn a_client_id_is_used_by_one_job_only() {
    let (_temporary, store) = store();
    create(&store, "p1", "key-1");
    assert!(store
        .moment_post_client_id_used("one", "client-p1")
        .unwrap());
    assert!(!store
        .moment_post_client_id_used("one", "client-p2")
        .unwrap());
    // WeChat would answer a second job under it with the first post.
    let error = store
        .create_moment_post(
            &op("p2"),
            "key-2",
            &"a".repeat(64),
            "client-p1",
            &[],
            b"plan",
        )
        .err();
    assert!(error.is_some());
}

#[test]
fn a_key_returns_its_job_and_another_body_conflicts() {
    let (_temp, store) = store();
    let (first, fresh) = store
        .create_moment_post(&op("p1"), "key", &"a".repeat(64), "client-1", &[], b"plan")
        .unwrap();
    assert!(fresh);
    assert_eq!(first.job().unwrap().state, MomentPostState::Queued);
    assert_eq!(first.result.phase, MomentPostPhase::Pending);
    // The same key and body return the first job with its client ID.
    let (again, fresh) = store
        .create_moment_post(&op("p2"), "key", &"a".repeat(64), "client-2", &[], b"plan")
        .unwrap();
    assert!(!fresh);
    assert_eq!(
        (again.operation.id.as_str(), again.client_id.as_str()),
        ("p1", "client-1")
    );
    let error = store
        .create_moment_post(&op("p3"), "key", &"b".repeat(64), "client-3", &[], b"plan")
        .err()
        .unwrap();
    assert!(codes::IDEMPOTENCY_CONFLICT.is(&error));
    assert!(store.moment_post("one", "p3").is_err());
}

#[test]
fn steps_are_fenced_on_authorization_and_one_request_flies_at_a_time() {
    let (_temp, store) = store();
    create(&store, "p", "key");
    let error = store
        .begin_moment_post_step("one", "p", MomentPostPhase::Uploading, &fence())
        .unwrap_err();
    assert!(codes::AUTHORIZATION_GENERATION_CHANGED.is(&error));
    authorize(&store);
    assert!(store
        .begin_moment_post_step("one", "p", MomentPostPhase::Uploading, &fence())
        .unwrap());
    let job = store.moment_post("one", "p").unwrap();
    assert!(job.in_flight);
    assert_eq!(job.job().unwrap().state, MomentPostState::Running);
    assert_eq!(job.result.remote_outcome, MomentPostOutcome::Unknown);
    // The post request cannot start while an upload is in flight.
    assert!(!store
        .begin_moment_post_step("one", "p", MomentPostPhase::Posting, &fence())
        .unwrap());
    store
        .record_moment_post_upload("one", "p", b"plan with one upload", 1)
        .unwrap();
    let job = store.moment_post("one", "p").unwrap();
    assert!(!job.in_flight);
    assert_eq!(job.encrypted_request, b"plan with one upload");
    assert_eq!(
        (job.result.uploaded, job.result.remote_outcome),
        (1, MomentPostOutcome::NotAttempted)
    );
    assert!(store
        .begin_moment_post_step("one", "p", MomentPostPhase::Posting, &fence())
        .unwrap());
    let done = store
        .finish_moment_post(
            "one",
            "p",
            &MomentPostResult {
                phase: MomentPostPhase::Done,
                moment_id: Some("14200000000000000301".into()),
                remote_outcome: MomentPostOutcome::Accepted,
                uploaded: 1,
                media: 1,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(done.state, MomentPostState::Succeeded);
    // A done job may only gain a profile error.
    let mut noted = done.result.clone();
    noted.profile_error = Some("moments_request_failed".into());
    store.finish_moment_post("one", "p", &noted).unwrap();
    let mut failed = noted;
    failed.phase = MomentPostPhase::Failed;
    let error = store.finish_moment_post("one", "p", &failed).unwrap_err();
    assert!(codes::INVALID_MOMENT_POST_TRANSITION.is(&error));
}

#[test]
fn after_a_restart_anything_that_may_have_reached_wechat_needs_review() {
    let (_temp, store) = store();
    authorize(&store);
    for (id, key) in [
        ("pending", "k1"),
        ("between-uploads", "k2"),
        ("uploading", "k3"),
        ("posting", "k4"),
    ] {
        create(&store, id, key);
    }
    for id in ["between-uploads", "uploading"] {
        assert!(store
            .begin_moment_post_step("one", id, MomentPostPhase::Uploading, &fence())
            .unwrap());
    }
    store
        .record_moment_post_upload("one", "between-uploads", b"plan", 1)
        .unwrap();
    assert!(store
        .begin_moment_post_step("one", "posting", MomentPostPhase::Posting, &fence())
        .unwrap());
    assert_eq!(store.recover_moment_posts("one").unwrap(), 4);
    let phase = |id: &str| {
        let job = store.moment_post("one", id).unwrap();
        assert!(!job.in_flight);
        assert_eq!(job.result.code.as_deref(), Some("moment_post_interrupted"));
        (job.result.phase, job.result.remote_outcome)
    };
    assert_eq!(
        phase("pending"),
        (MomentPostPhase::Failed, MomentPostOutcome::NotAttempted)
    );
    assert_eq!(
        phase("between-uploads"),
        (MomentPostPhase::Failed, MomentPostOutcome::NotAttempted)
    );
    assert_eq!(
        phase("uploading"),
        (MomentPostPhase::NeedsReview, MomentPostOutcome::Unknown)
    );
    assert_eq!(
        phase("posting"),
        (MomentPostPhase::NeedsReview, MomentPostOutcome::Unknown)
    );
    // Nothing ended is started again.
    for id in ["pending", "uploading", "posting"] {
        assert!(!store
            .begin_moment_post_step("one", id, MomentPostPhase::Posting, &fence())
            .unwrap());
    }
    assert_eq!(store.recover_moment_posts("one").unwrap(), 0);
}

#[test]
fn finished_posts_compact_and_their_keys_retire() {
    let (_temp, store) = store();
    authorize(&store);
    create(&store, "done", "done-key");
    assert!(store
        .begin_moment_post_step("one", "done", MomentPostPhase::Posting, &fence())
        .unwrap());
    store
        .finish_moment_post(
            "one",
            "done",
            &MomentPostResult {
                phase: MomentPostPhase::Done,
                moment_id: Some("1".into()),
                remote_outcome: MomentPostOutcome::Accepted,
                ..Default::default()
            },
        )
        .unwrap();
    create(&store, "review", "review-key");
    assert!(store
        .begin_moment_post_step("one", "review", MomentPostPhase::Posting, &fence())
        .unwrap());
    store.recover_moment_posts("one").unwrap();
    let usage = store.storage_usage("one").unwrap();
    assert!(usage
        .tables
        .iter()
        .any(|t| t.name == "moment_posts" && t.rows == 2));
    assert_eq!(usage.unresolved.get("momentPostsNeedReview"), Some(&1));
    let settle = |now: i64| {
        let mut after = 0;
        for _ in 0..1000 {
            let step = store.retention_step("one", now, after).unwrap();
            after = step.runtime_after;
            if !step.more {
                return;
            }
        }
        panic!("retention did not settle");
    };
    let day = 86_400;
    let now = crate::unix_seconds();
    settle(now + 2 * day);
    assert!(store
        .moment_post("one", "done")
        .unwrap()
        .encrypted_request
        .is_empty());
    // The uncertain one keeps its plan for review until it expires.
    assert!(!store
        .moment_post("one", "review")
        .unwrap()
        .encrypted_request
        .is_empty());
    settle(now + 8 * day);
    let review = store.moment_post("one", "review").unwrap();
    assert!(review.encrypted_request.is_empty());
    assert_eq!(review.job().unwrap().state, MomentPostState::Expired);
    assert_eq!(review.result.review_expired, Some(true));
    // The same key still returns the compacted job.
    let (again, fresh) = store
        .create_moment_post(&op("other"), "done-key", &"a".repeat(64), "c", &[], b"p")
        .unwrap();
    assert!(!fresh && again.operation.id == "done");
    settle(now + 120 * day);
    let error = store.moment_post("one", "done").err().unwrap();
    assert!(codes::OPERATION_EXPIRED.is(&error));
    let error = store
        .create_moment_post(&op("again"), "done-key", &"a".repeat(64), "c", &[], b"p")
        .err()
        .unwrap();
    assert!(codes::IDEMPOTENCY_KEY_EXPIRED.is(&error));
}

#[test]
fn a_deletion_receipt_is_removed_after_thirty_days() {
    let (_temp, store) = store();
    let settle = |now: i64| {
        let mut after = 0;
        for _ in 0..1000 {
            let step = store.retention_step("one", now, after).unwrap();
            after = step.runtime_after;
            if !step.more {
                return;
            }
        }
        panic!("retention did not settle");
    };
    let key = "moment-deleted:9305357566071262703";
    store.put_runtime("one", key, b"1796700000").unwrap();
    let day = 86_400;
    let now = crate::unix_seconds();
    // The first pass marks the day; a receipt is kept for 30 days.
    settle(now);
    settle(now + 29 * day);
    assert!(store.runtime("one", key).unwrap().is_some());
    settle(now + 32 * day);
    assert!(store.runtime("one", key).unwrap().is_none());
}

#[derive(Serialize)]
struct PublishedStub<'a> {
    #[serde(rename = "momentId")]
    moment_id: &'a str,
}

impl EventPayload for PublishedStub<'_> {
    const KIND: EventKind = EventKind::MomentPublished;
}

#[test]
fn finish_moment_post_and_announce_is_atomic_and_emits_only_on_first_done() {
    let (_temp, store) = store();
    authorize(&store);
    create(&store, "p1", "k1");
    assert!(store
        .begin_moment_post_step("one", "p1", MomentPostPhase::Posting, &fence())
        .unwrap());
    let tid = "14200000000000000301";
    let key = format!("moment-published:{tid}");
    let receipt = format!("event:{key}");
    let done = MomentPostResult {
        phase: MomentPostPhase::Done,
        moment_id: Some(tid.into()),
        remote_outcome: MomentPostOutcome::Accepted,
        ..Default::default()
    };
    let payload = PublishedStub { moment_id: tid };
    let published_count = |store: &Store| {
        store
            .events("one", 0, 100)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == EventKind::MomentPublished.as_str())
            .count()
    };

    // Abort when writing the receipt: the whole transaction rolls back.
    let trigger = format!(
        "CREATE TEMP TRIGGER fail_pub BEFORE INSERT ON runtime \
         WHEN NEW.key='{receipt}' BEGIN SELECT RAISE(ABORT, 'stopped'); END;"
    );
    store
        .control("one", |db| Ok(db.execute_batch(&trigger)?))
        .unwrap();
    assert!(store
        .finish_moment_post_and_announce("one", "p1", &done, &key, &payload)
        .is_err());
    assert_eq!(
        store.moment_post("one", "p1").unwrap().phase,
        MomentPostPhase::Posting
    );
    assert_eq!(published_count(&store), 0);
    assert!(store.runtime("one", &receipt).unwrap().is_none());
    store
        .control("one", |db| Ok(db.execute_batch("DROP TRIGGER fail_pub")?))
        .unwrap();

    // First transition into Done commits both operation state and event once.
    let job = store
        .finish_moment_post_and_announce("one", "p1", &done, &key, &payload)
        .unwrap();
    assert_eq!(job.state, MomentPostState::Succeeded);
    assert_eq!(published_count(&store), 1);
    assert!(store.runtime("one", &receipt).unwrap().is_some());

    // Follow-up Done -> Done (e.g. profile_error) never emits, even with a fresh key.
    let mut with_err = done.clone();
    with_err.profile_error = Some("moments_request_failed".into());
    store
        .finish_moment_post_and_announce("one", "p1", &with_err, "moment-published:other", &payload)
        .unwrap();
    assert_eq!(published_count(&store), 1);
    assert!(store
        .runtime("one", "event:moment-published:other")
        .unwrap()
        .is_none());

    // Non-Done terminal transitions do not emit moment.published.
    create(&store, "p2", "k2");
    let failed = MomentPostResult {
        phase: MomentPostPhase::Failed,
        remote_outcome: MomentPostOutcome::NotAttempted,
        ..Default::default()
    };
    store
        .finish_moment_post_and_announce("one", "p2", &failed, "moment-published:999", &payload)
        .unwrap();
    assert_eq!(published_count(&store), 1);

    // Pre-existing receipt still transitions to Done without duplicating the event.
    create(&store, "p3", "k3");
    assert!(store
        .begin_moment_post_step("one", "p3", MomentPostPhase::Posting, &fence())
        .unwrap());
    let job3 = store
        .finish_moment_post_and_announce("one", "p3", &done, &key, &payload)
        .unwrap();
    assert_eq!(job3.state, MomentPostState::Succeeded);
    assert_eq!(published_count(&store), 1);
}
