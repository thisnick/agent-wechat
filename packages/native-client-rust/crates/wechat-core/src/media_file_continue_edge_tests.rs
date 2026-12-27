//! Edge-case regression tests for automatic continuation of interrupted
//! large-file uploads (logout/re-login ABA fence, reserved readback settlement,
//! submission-receipt guards, and completed-upload reuse rejection).
use super::super::storage::release_finished_uploads_with;
use super::super::tests::{accepted_media_state, reservation};
use super::tests::{
    control_conn, drop_core_and_release_store, open_core, restart_gracefully,
    seed_reserved_file_job, setup, upload_large_source, wait_idle, BASE_TIME, LARGE_FILE_BYTES,
    TEST_WAIT,
};
use super::*;
use std::sync::atomic::Ordering;
use wechat_protocol::media_send::{MediaSendResult, SendStatus};
use wechat_store::Operation;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn logout_then_relogin_fences_in_flight_uploads_without_touching_other_kinds() {
    let (dir, core, upstream, clock) = setup(0x61);
    let source = upload_large_source(&core, "aba-logout.bin", 0x61);
    for (id, phase) in [
        ("aba-stop", "uploading"),
        ("aba-crash", "uploading"),
        ("aba-readback", "readback"),
    ] {
        seed_reserved_file_job(&core, id, &source, BASE_TIME as u32, "running", phase, 1);
    }
    // Unrelated running kinds must stay untouched by login clearing `logged-out`.
    let hash = "4".repeat(64);
    for (id, kind, phase) in [
        ("other-batch", "send_batch", "preparing"),
        ("other-sticker", "sticker_acquire", "downloading"),
        ("other-prep", "send", "preparing"),
    ] {
        let key = if matches!(kind, "send" | "send_batch") {
            format!("send:{id}")
        } else {
            format!("{kind}:{id}")
        };
        core.store
            .create_media_job("one", id, &key, &hash, kind, &json!({}), b"p")
            .unwrap();
        assert!(core.store.claim_media_job("one", id).unwrap());
        let mut row = core.store.media_job("one", id).unwrap();
        row.phase = phase.into();
        core.store.save_media_job("one", &row).unwrap();
    }

    // Logout followed by re-login while all jobs remain `running`.
    core.store
        .begin_logout(
            &Operation {
                id: "op-logout-aba".into(),
                account_id: "one".into(),
                kind: "logout".into(),
                state: "queued".into(),
                result: json!({}),
                created_at: "2026-01-01T00:00:00Z".into(),
                updated_at: "2026-01-01T00:00:00Z".into(),
            },
            b"epoch-aba-2",
        )
        .unwrap();
    let new_state = core
        .vault
        .seal(
            "one",
            "account-state",
            &serde_json::to_vec(&accepted_media_state()).unwrap(),
        )
        .unwrap();
    core.store
        .commit_login_authorization(
            "one",
            &new_state,
            Some(b"epoch-aba-2"),
            &core.ownership_generation,
        )
        .unwrap();
    assert!(core.store.runtime("one", "logged-out").unwrap().is_none());

    // Pre-logout `uploading`/`readback` sends are already settled to `needs_review`;
    // live progress checks abort, graceful stop sees AlreadySettled, and retry is refused.
    for id in ["aba-stop", "aba-crash", "aba-readback"] {
        let row = core.store.media_job("one", id).unwrap();
        assert_eq!(row.state, "needs_review", "{id}");
        assert_eq!(
            row.error_code.as_deref(),
            Some("media_authorization_changed"),
            "{id}"
        );
        assert!(!row.retryable, "{id}");
        assert!(!row.cancel_requested, "{id}");
        let active_err = core
            .active_media_job("one", id)
            .err()
            .expect("fenced job must not remain active");
        assert!(codes::MEDIA_AUTHORIZATION_CHANGED.is(&active_err), "{id}");
        assert_eq!(
            core.pause_media_job_on_stop("one", id).unwrap(),
            PauseOnStop::AlreadySettled
        );
        assert!(core.store.retry_media_job("one", id).is_err(), "{id}");
    }

    // Other job kinds keep their own state and durable logout fences untouched.
    for id in ["other-batch", "other-sticker", "other-prep"] {
        let row = core.store.media_job("one", id).unwrap();
        assert_eq!(row.state, "running", "{id}");
        assert!(!row.cancel_requested, "{id}");
    }

    // Crash restart keeps fenced uploads in `needs_review` with zero uploads/submissions.
    drop_core_and_release_store(core).await;
    let restarted = open_core(&dir.path().join("data"), upstream.clone(), clock, false);
    for id in ["aba-stop", "aba-crash", "aba-readback"] {
        let crashed = restarted.store.media_job("one", id).unwrap();
        assert_eq!(crashed.state, "needs_review", "{id}");
        assert_eq!(
            crashed.error_code.as_deref(),
            Some("media_authorization_changed"),
            "{id}"
        );
        assert!(!crashed.retryable, "{id}");
    }
    assert_eq!(upstream.upload_calls.load(Ordering::SeqCst), 0);
    assert_eq!(upstream.submit_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reserved_readback_stop_cancel_and_logout_settle_to_needs_review() {
    let (_dir, core, _upstream, _clock) = setup(0x62);
    let source = upload_large_source(&core, "readback-edges.bin", 0x62);

    // (a) Attempt budget exhausted in `readback` on graceful stop.
    seed_reserved_file_job(
        &core,
        "rb-attempts",
        &source,
        BASE_TIME as u32,
        "running",
        "readback",
        3,
    );
    assert_eq!(
        core.pause_media_job_on_stop("one", "rb-attempts").unwrap(),
        PauseOnStop::Settle(codes::MEDIA_WORKER_STOPPING)
    );
    core.fail_media_job("one", "rb-attempts", codes::MEDIA_WORKER_STOPPING.as_str())
        .unwrap();
    let rb_attempts = core.store.media_job("one", "rb-attempts").unwrap();
    assert_eq!(rb_attempts.state, "needs_review");
    assert_eq!(
        rb_attempts.error_code.as_deref(),
        Some("media_worker_stopping")
    );
    assert!(!rb_attempts.retryable);
    assert!(core.store.retry_media_job("one", "rb-attempts").is_err());

    // (b) Cancelled while in `readback` at attempts < 3.
    seed_reserved_file_job(
        &core,
        "rb-cancel",
        &source,
        BASE_TIME as u32,
        "running",
        "readback",
        1,
    );
    core.store.cancel_media_job("one", "rb-cancel").unwrap();
    assert_eq!(
        core.pause_media_job_on_stop("one", "rb-cancel").unwrap(),
        PauseOnStop::Settle(codes::MEDIA_CANCELLED)
    );
    core.fail_media_job("one", "rb-cancel", codes::MEDIA_CANCELLED.as_str())
        .unwrap();
    let rb_cancel = core.store.media_job("one", "rb-cancel").unwrap();
    assert_eq!(rb_cancel.state, "needs_review");
    assert_eq!(rb_cancel.error_code.as_deref(), Some("media_cancelled"));
    assert!(!rb_cancel.retryable);
    assert!(core.store.retry_media_job("one", "rb-cancel").is_err());

    // (c) Missing `account-state` without `logged-out` marker.
    seed_reserved_file_job(
        &core,
        "rb-no-state",
        &source,
        BASE_TIME as u32,
        "running",
        "readback",
        1,
    );
    core.store.clear_runtime("one", "account-state").unwrap();
    assert_eq!(
        core.pause_media_job_on_stop("one", "rb-no-state").unwrap(),
        PauseOnStop::Settle(codes::AUTH_REQUIRED)
    );
    core.fail_media_job("one", "rb-no-state", codes::AUTH_REQUIRED.as_str())
        .unwrap();
    let rb_no_state = core.store.media_job("one", "rb-no-state").unwrap();
    assert_eq!(rb_no_state.state, "needs_review");
    assert_eq!(rb_no_state.error_code.as_deref(), Some("auth_required"));
    assert!(!rb_no_state.retryable);
    assert!(core.store.retry_media_job("one", "rb-no-state").is_err());

    // (d) Explicit `logged-out` marker while in `readback`.
    seed_reserved_file_job(
        &core,
        "rb-logout",
        &source,
        BASE_TIME as u32,
        "running",
        "readback",
        1,
    );
    core.store
        .put_runtime("one", "logged-out", b"epoch-rb")
        .unwrap();
    assert_eq!(
        core.pause_media_job_on_stop("one", "rb-logout").unwrap(),
        PauseOnStop::Settle(codes::AUTH_REQUIRED)
    );
    core.fail_media_job("one", "rb-logout", codes::AUTH_REQUIRED.as_str())
        .unwrap();
    let rb_logout = core.store.media_job("one", "rb-logout").unwrap();
    assert_eq!(rb_logout.state, "needs_review");
    assert_eq!(rb_logout.error_code.as_deref(), Some("auth_required"));
    assert!(!rb_logout.retryable);
    assert!(core.store.retry_media_job("one", "rb-logout").is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reserved_readback_with_existing_submission_receipt_never_requeues() {
    let (dir, core, upstream, clock) = setup(0x63);
    let source = upload_large_source(&core, "receipt-present.bin", 0x63);
    let plan = seed_reserved_file_job(
        &core,
        "rb-receipt-stop",
        &source,
        BASE_TIME as u32,
        "running",
        "readback",
        1,
    );
    seed_reserved_file_job(
        &core,
        "rb-receipt-crash",
        &source,
        BASE_TIME as u32,
        "running",
        "readback",
        1,
    );
    let conn = control_conn(&core);
    for id in ["rb-receipt-stop", "rb-receipt-crash"] {
        conn.execute(
            "UPDATE media_jobs \
             SET data_json=json_set(data_json,'$.serverMessageId','987654321') \
             WHERE id=?1",
            [id],
        )
        .unwrap();
    }

    // Defensive preflight check rejects `reserving` and `submitting` phases.
    let mut reserving_row = core.store.media_job("one", "rb-receipt-stop").unwrap();
    reserving_row.data["serverMessageId"] = serde_json::Value::Null;
    for bad_phase in ["reserving", "submitting", "completed", "rejected"] {
        reserving_row.phase = bad_phase.into();
        let err = core
            .preflight_reserved_file_continue(&reserving_row, &plan)
            .unwrap_err();
        assert!(
            codes::FILE_RESERVATION_NEEDS_REVIEW.is(&err),
            "phase {bad_phase} must fail preflight"
        );
    }

    // Graceful stop must settle directly to `needs_review` instead of pausing.
    assert_eq!(
        core.pause_media_job_on_stop("one", "rb-receipt-stop")
            .unwrap(),
        PauseOnStop::Settle(codes::FILE_RESERVATION_NEEDS_REVIEW)
    );
    core.fail_media_job(
        "one",
        "rb-receipt-stop",
        codes::FILE_RESERVATION_NEEDS_REVIEW.as_str(),
    )
    .unwrap();
    let stopped = core.store.media_job("one", "rb-receipt-stop").unwrap();
    assert_eq!(stopped.state, "needs_review");
    assert_eq!(
        stopped.error_code.as_deref(),
        Some("file_reservation_needs_review")
    );
    assert!(!stopped.retryable);

    // Crash recovery must settle directly to `needs_review` instead of re-queuing.
    drop_core_and_release_store(core).await;
    let restarted = open_core(&dir.path().join("data"), upstream.clone(), clock, false);
    assert_eq!(restarted.resume_media_jobs().unwrap(), 0);
    let crashed = restarted
        .store
        .media_job("one", "rb-receipt-crash")
        .unwrap();
    assert_eq!(crashed.state, "needs_review");
    assert_eq!(
        crashed.error_code.as_deref(),
        Some("file_reservation_needs_review")
    );
    assert!(!crashed.retryable);
    assert_eq!(upstream.upload_calls.load(Ordering::SeqCst), 0);
    assert_eq!(upstream.submit_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reuse_completed_upload_rejected_reservation_stays_failed() {
    let (_dir, core, _upstream, _clock) = setup(0x64);
    let source = upload_large_source(&core, "reuse-rejected.bin", 0x64);
    let mut plan = seed_reserved_file_job(
        &core,
        "reuse-rej",
        &source,
        BASE_TIME as u32,
        "running",
        "submitting",
        2,
    );
    let auth = core.media_authorization_fence("one").unwrap();
    plan.reservation = Some(reservation());
    plan.reuse_completed_upload = Some(CompletedUploadReuse {
        version: 1,
        source_sha256: source.sha256.clone(),
        plan_binding_sha256: "0".repeat(64),
        authorization: auth,
    });
    core.save_send_plan("one", "reuse-rej", &plan).unwrap();

    core.finish_media_send(
        "one",
        "reuse-rej",
        MediaSendResult {
            status: SendStatus::Rejected,
            service_code: -24,
            server_message_id: None,
            client_id_matches: None,
        },
    )
    .unwrap();

    let row = core.store.media_job("one", "reuse-rej").unwrap();
    assert_eq!(row.state, "failed");
    assert_eq!(row.phase, "completed");
    assert_eq!(
        row.error_code.as_deref(),
        Some("file_upload_reservation_rejected")
    );
    assert!(!row.retryable);
    assert_eq!(row.data["result"]["serviceCode"], -24);
    assert!(core.retry_media_job("one", "reuse-rej").is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reuse_completed_upload_crashed_readback_cancel_and_attempts_settle_to_needs_review() {
    let (dir, core, upstream, clock) = setup(0x65);
    let source = upload_large_source(&core, "reuse-crash.bin", 0x65);
    let auth = core.media_authorization_fence("one").unwrap();
    for (id, attempts, cancel) in [
        ("reuse-cancel", 1, true),
        ("reuse-max-attempts", 3, false),
        ("reuse-ok", 2, false),
    ] {
        let mut plan = seed_reserved_file_job(
            &core,
            id,
            &source,
            (BASE_TIME - FILE_UPLOAD_CONTINUE_WINDOW_SECONDS - 60) as u32,
            "running",
            "readback",
            attempts,
        );
        plan.reuse_completed_upload = Some(CompletedUploadReuse {
            version: 1,
            source_sha256: source.sha256.clone(),
            plan_binding_sha256: "0".repeat(64),
            authorization: auth.clone(),
        });
        core.save_send_plan("one", id, &plan).unwrap();
        if cancel {
            core.store.cancel_media_job("one", id).unwrap();
        }
    }

    drop_core_and_release_store(core).await;
    let restarted = open_core(&dir.path().join("data"), upstream, clock, false);
    for (id, state, code) in [
        ("reuse-cancel", "needs_review", Some("media_cancelled")),
        (
            "reuse-max-attempts",
            "needs_review",
            Some("restart_after_submission"),
        ),
        ("reuse-ok", "queued", Some("worker_interrupted")),
    ] {
        let row = restarted.store.media_job("one", id).unwrap();
        assert_eq!(row.state, state, "{id}");
        assert_eq!(row.error_code.as_deref(), code, "{id}");
        assert!(!row.retryable, "{id}");
    }
}

fn uploaded_large_file(source: &OwnedMediaSource, fill: u8) -> UploadedMedia {
    let mut md5 = md5::Md5::new();
    let chunk = [fill; 65_536];
    let mut remaining = LARGE_FILE_BYTES;
    while remaining > 0 {
        let take = remaining.min(chunk.len());
        md5::Digest::update(&mut md5, &chunk[..take]);
        remaining -= take;
    }
    let md5_hex = format!("{:x}", md5::Digest::finalize(md5));
    UploadedMedia {
        descriptor: MediaDescriptor {
            file_id: format!("large-{}", source.name),
            aes_key: vec![0x11; 16],
            quality: MediaQuality::LargeFile,
            expected_bytes: Some(LARGE_FILE_BYTES as u64),
            expected_md5: Some(md5_hex.clone()),
            strict_size: true,
            expires_at: None,
        },
        plaintext_bytes: LARGE_FILE_BYTES as u32,
        md5: md5_hex,
        sha256: source.sha256.clone(),
        file_name: source.name.clone(),
        width: None,
        height: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manual_retry_of_readback_after_three_hours_submits_once() {
    let (_dir, core, upstream, clock) = setup(0x66);
    let source = upload_large_source(&core, "manual-rb.bin", 0x66);
    let mut rb_plan = seed_reserved_file_job(
        &core,
        "manual-rb-old",
        &source,
        BASE_TIME as u32,
        "failed",
        "readback",
        1,
    );
    rb_plan.uploaded_file = Some(uploaded_large_file(&source, 0x66));
    core.save_send_plan("one", "manual-rb-old", &rb_plan)
        .unwrap();
    control_conn(&core)
        .execute(
            "UPDATE media_jobs SET retryable=1,error_code='transport_unavailable' \
             WHERE id='manual-rb-old'",
            [],
        )
        .unwrap();

    clock.store(
        BASE_TIME + FILE_UPLOAD_CONTINUE_WINDOW_SECONDS + 3_600,
        Ordering::SeqCst,
    );
    let retried = core.retry_media_job("one", "manual-rb-old").unwrap();
    assert_eq!(retried.state, "queued");
    assert!(retried.reason.is_none());
    wait_idle(&core, "manual-rb-old").await;
    let done = core.store.media_job("one", "manual-rb-old").unwrap();
    assert_eq!(done.state, "accepted");
    assert_eq!(done.phase, "completed");
    assert_eq!(done.attempts, 2);
    assert_eq!(done.error_code, None);
    assert_eq!(upstream.upload_calls.load(Ordering::SeqCst), 0);
    assert_eq!(upstream.submit_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queued_auto_continuations_expire_past_three_hours_and_cancel_on_logout() {
    let (dir, core, upstream, clock) = setup(0x66);
    let source = upload_large_source(&core, "auto-queue-wait.bin", 0x66);
    clock.store(BASE_TIME + 60, Ordering::SeqCst);

    // 1. Graceful stop mid-upload while fresh marks `worker_interrupted`.
    seed_reserved_file_job(
        &core,
        "graceful-queue-wait",
        &source,
        BASE_TIME as u32,
        "queued",
        "preparing",
        0,
    );
    let entered = upstream.arm_hold();
    assert_eq!(core.resume_media_jobs().unwrap(), 1);
    entered.recv_timeout(TEST_WAIT).unwrap();
    core.stopping.store(true, Ordering::SeqCst);
    upstream.release();
    wait_idle(&core, "graceful-queue-wait").await;
    let paused = core.store.media_job("one", "graceful-queue-wait").unwrap();
    assert_eq!(paused.state, "queued");
    assert_eq!(paused.phase, "uploading");
    assert_eq!(
        paused.error_code.as_deref(),
        Some(wechat_store::WORKER_INTERRUPTED_ERROR_CODE)
    );

    // 2. Graceful stop in `readback` while fresh also marks `worker_interrupted`.
    let mut rb_stop = seed_reserved_file_job(
        &core,
        "graceful-rb-wait",
        &source,
        BASE_TIME as u32,
        "running",
        "readback",
        1,
    );
    rb_stop.uploaded_file = Some(uploaded_large_file(&source, 0x66));
    core.save_send_plan("one", "graceful-rb-wait", &rb_stop)
        .unwrap();
    assert_eq!(
        core.pause_media_job_on_stop("one", "graceful-rb-wait")
            .unwrap(),
        PauseOnStop::Paused
    );
    assert_eq!(
        core.store
            .media_job("one", "graceful-rb-wait")
            .unwrap()
            .error_code
            .as_deref(),
        Some(wechat_store::WORKER_INTERRUPTED_ERROR_CODE)
    );

    // 3. Crash recovery while fresh re-queues with `worker_interrupted`.
    seed_reserved_file_job(
        &core,
        "crash-queue-wait",
        &source,
        BASE_TIME as u32,
        "running",
        "uploading",
        1,
    );
    let restarted = restart_gracefully(dir.path(), core, upstream.clone(), clock.clone()).await;
    assert_eq!(
        restarted
            .store
            .media_job("one", "crash-queue-wait")
            .unwrap()
            .state,
        "queued"
    );

    // All three queued continuations wait past 3h and expire in preflight.
    clock.store(
        BASE_TIME + FILE_UPLOAD_CONTINUE_WINDOW_SECONDS,
        Ordering::SeqCst,
    );
    let uploads_before = upstream.upload_calls.load(Ordering::SeqCst);
    let submits_before = upstream.submit_calls.load(Ordering::SeqCst);
    assert_eq!(restarted.resume_media_jobs().unwrap(), 3);
    for id in [
        "graceful-queue-wait",
        "graceful-rb-wait",
        "crash-queue-wait",
    ] {
        wait_idle(&restarted, id).await;
        let row = restarted.store.media_job("one", id).unwrap();
        assert_eq!(row.state, "needs_review", "{id}");
        assert_eq!(
            row.error_code.as_deref(),
            Some("file_upload_continue_expired"),
            "{id}"
        );
        assert!(!row.retryable, "{id}");
    }
    assert_eq!(upstream.upload_calls.load(Ordering::SeqCst), uploads_before);
    assert_eq!(upstream.submit_calls.load(Ordering::SeqCst), submits_before);

    // 4. A queued paused reserved upload before sign-out cancels cleanly.
    clock.store(BASE_TIME + 60, Ordering::SeqCst);
    seed_reserved_file_job(
        &restarted,
        "paused-then-logout",
        &source,
        BASE_TIME as u32,
        "running",
        "uploading",
        1,
    );
    assert_eq!(
        restarted
            .pause_media_job_on_stop("one", "paused-then-logout")
            .unwrap(),
        PauseOnStop::Paused
    );
    restarted
        .store
        .begin_logout(
            &Operation {
                id: "op-logout-queued".into(),
                account_id: "one".into(),
                kind: "logout".into(),
                state: "queued".into(),
                result: json!({}),
                created_at: "2026-01-01T00:00:00Z".into(),
                updated_at: "2026-01-01T00:00:00Z".into(),
            },
            b"epoch-queued-logout",
        )
        .unwrap();
    let cancelled = restarted
        .store
        .media_job("one", "paused-then-logout")
        .unwrap();
    assert_eq!(cancelled.state, "cancelled");
    assert_eq!(
        cancelled.error_code.as_deref(),
        Some("logout_before_submission")
    );
    assert!(!cancelled.retryable);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_uninterrupted_large_file_refusal_stays_failed_and_releases_source() {
    let (_dir, core, upstream, _clock) = setup(0x67);
    let source = upload_large_source(&core, "first-refused.bin", 0x67);
    seed_reserved_file_job(
        &core,
        "first-refused",
        &source,
        BASE_TIME as u32,
        "queued",
        "preparing",
        0,
    );
    upstream.reject_submit_code.store(-24, Ordering::SeqCst);

    assert_eq!(core.resume_media_jobs().unwrap(), 1);
    wait_idle(&core, "first-refused").await;

    let row = core.store.media_job("one", "first-refused").unwrap();
    assert_eq!(row.state, "failed");
    assert_eq!(row.phase, "completed");
    assert_eq!(row.attempts, 1);
    assert!(!row.retryable);
    assert_eq!(
        row.error_code.as_deref(),
        Some("file_upload_reservation_rejected")
    );
    assert_eq!(row.data["result"]["serviceCode"], json!(-24));
    assert_eq!(upstream.upload_calls.load(Ordering::SeqCst), 1);
    assert_eq!(upstream.submit_calls.load(Ordering::SeqCst), 1);
    assert!(core.retry_media_job("one", "first-refused").is_err());
    assert_eq!(core.resume_media_jobs().unwrap(), 0);

    // Retention releases the prepared file for `failed` (`retryable = false`)
    // jobs after the 24-hour upload grace period.
    let old_ts = (chrono::Utc::now() - chrono::Duration::hours(25)).to_rfc3339();
    control_conn(&core)
        .execute(
            "UPDATE media_jobs SET updated_at=?1 WHERE id='first-refused'",
            [&old_ts],
        )
        .unwrap();
    assert_eq!(
        release_finished_uploads_with(&core.store, &core.vault, "one").unwrap(),
        1
    );
    assert!(core.store.media_source_metadata("one", &source.id).is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_disk_during_continued_upload_does_not_loop_and_allows_retry() {
    let (dir, core, upstream, clock) = setup(0x68);
    let source = upload_large_source(&core, "disk-full.bin", 0x68);

    // Full disk during continued `uploading` settles to `failed` with
    // `media_storage_full`, does not loop across restarts, and retries cleanly.
    seed_reserved_file_job(
        &core,
        "disk-full-up",
        &source,
        BASE_TIME as u32,
        "queued",
        "uploading",
        1,
    );
    control_conn(&core)
        .execute(
            "UPDATE media_jobs SET error_code=?1 WHERE id='disk-full-up'",
            [wechat_store::WORKER_INTERRUPTED_ERROR_CODE],
        )
        .unwrap();
    core.media_projection_hooks
        .fail_next_source_write(std::io::ErrorKind::StorageFull);
    assert_eq!(core.resume_media_jobs().unwrap(), 1);
    wait_idle(&core, "disk-full-up").await;

    let failed = core.store.media_job("one", "disk-full-up").unwrap();
    assert_eq!(failed.state, "failed");
    assert_eq!(failed.phase, "uploading");
    assert_eq!(failed.attempts, 2);
    assert!(failed.retryable);
    assert_eq!(failed.error_code.as_deref(), Some("media_storage_full"));
    assert_eq!(upstream.upload_calls.load(Ordering::SeqCst), 0);
    assert_eq!(upstream.submit_calls.load(Ordering::SeqCst), 0);
    assert_eq!(core.resume_media_jobs().unwrap(), 0);

    // Restarting while failed must not loop or re-queue automatically.
    let restarted = restart_gracefully(dir.path(), core, upstream.clone(), clock.clone()).await;
    assert_eq!(restarted.resume_media_jobs().unwrap(), 0);
    assert_eq!(
        restarted
            .store
            .media_job("one", "disk-full-up")
            .unwrap()
            .state,
        "failed"
    );

    // Manual retry after freeing space finishes on attempt 3 with 0 new reservations.
    restarted.retry_media_job("one", "disk-full-up").unwrap();
    wait_idle(&restarted, "disk-full-up").await;
    let finished = restarted.store.media_job("one", "disk-full-up").unwrap();
    assert_eq!(finished.state, "accepted");
    assert_eq!(finished.phase, "completed");
    assert_eq!(finished.attempts, 3);
    assert_eq!(finished.error_code, None);
    assert_eq!(upstream.upload_calls.load(Ordering::SeqCst), 1);
    assert_eq!(upstream.submit_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unrelated_source_errors_stay_in_chain_and_readback_disk_full_retries() {
    let (_dir, core, upstream, clock) = setup(0x69);
    let source = upload_large_source(&core, "disk-full-rb.bin", 0x69);

    // 1. Unrelated I/O errors keep their original `std::io::Error` in the chain
    // and are never misclassified as `source_integrity_failed`.
    let plan = seed_reserved_file_job(
        &core,
        "perm-denied-check",
        &source,
        BASE_TIME as u32,
        "queued",
        "uploading",
        1,
    );
    core.media_projection_hooks
        .fail_next_source_write(std::io::ErrorKind::PermissionDenied);
    let perm_err = core
        .load_send_source_file("one", "perm-denied-check", &plan)
        .err()
        .expect("permission denied must fail source decryption");
    assert!(
        perm_err.chain().any(|cause| {
            cause
                .downcast_ref::<std::io::Error>()
                .is_some_and(|io| io.kind() == std::io::ErrorKind::PermissionDenied)
        }),
        "original io::Error must remain in the chain"
    );
    assert_eq!(
        super::super::error_codes::classify_error(&perm_err),
        "media_processing_failed"
    );
    assert!(!codes::SOURCE_INTEGRITY_FAILED.is_in(&perm_err));
    control_conn(&core)
        .execute("DELETE FROM media_jobs WHERE id='perm-denied-check'", [])
        .unwrap();

    // 2. Full disk during continued `readback` stays `failed` + `retryable`
    // without looping, and retries cleanly even past 3 hours.
    let mut rb_plan = seed_reserved_file_job(
        &core,
        "disk-full-rb",
        &source,
        BASE_TIME as u32,
        "queued",
        "readback",
        1,
    );
    rb_plan.uploaded_file = Some(uploaded_large_file(&source, 0x69));
    core.save_send_plan("one", "disk-full-rb", &rb_plan)
        .unwrap();
    control_conn(&core)
        .execute(
            "UPDATE media_jobs SET error_code=?1 WHERE id='disk-full-rb'",
            [wechat_store::WORKER_INTERRUPTED_ERROR_CODE],
        )
        .unwrap();
    core.media_projection_hooks
        .fail_next_source_write(std::io::ErrorKind::StorageFull);
    assert_eq!(core.resume_media_jobs().unwrap(), 1);
    wait_idle(&core, "disk-full-rb").await;
    let rb_failed = core.store.media_job("one", "disk-full-rb").unwrap();
    assert_eq!(rb_failed.state, "failed");
    assert_eq!(rb_failed.phase, "readback");
    assert!(rb_failed.retryable);
    assert_eq!(rb_failed.error_code.as_deref(), Some("media_storage_full"));
    assert_eq!(core.resume_media_jobs().unwrap(), 0);

    clock.store(
        BASE_TIME + FILE_UPLOAD_CONTINUE_WINDOW_SECONDS + 7_200,
        Ordering::SeqCst,
    );
    core.retry_media_job("one", "disk-full-rb").unwrap();
    wait_idle(&core, "disk-full-rb").await;
    assert_eq!(
        core.store.media_job("one", "disk-full-rb").unwrap().state,
        "accepted"
    );
    assert_eq!(upstream.submit_calls.load(Ordering::SeqCst), 1);

    // 3. Unreserved `uploading` or `submitting` sends hitting `media_storage_full`
    // stay `needs_review` (`retryable = false`) and refuse retry.
    let mut unreserved = super::super::tests::file_plan();
    unreserved.request.source_id = source.id.clone();
    initialize_file_upload_ids(&mut unreserved, LARGE_FILE_BYTES).unwrap();
    let sealed = core
        .vault
        .seal(
            "one",
            "media-job:unres-disk",
            &serde_json::to_vec(&unreserved).unwrap(),
        )
        .unwrap();
    core.store
        .create_media_job(
            "one",
            "unres-disk",
            "send:unres-disk",
            &"7".repeat(64),
            "send",
            &json!({"sourceId": source.id}),
            &sealed,
        )
        .unwrap();
    control_conn(&core)
        .execute(
            "UPDATE media_jobs SET state='running',phase='uploading',attempts=1 WHERE id='unres-disk'",
            [],
        )
        .unwrap();
    core.fail_media_job("one", "unres-disk", codes::MEDIA_STORAGE_FULL.as_str())
        .unwrap();
    let unres_row = core.store.media_job("one", "unres-disk").unwrap();
    assert_eq!(unres_row.state, "needs_review");
    assert!(!unres_row.retryable);
    assert!(core.retry_media_job("one", "unres-disk").is_err());

    seed_reserved_file_job(
        &core,
        "sub-disk",
        &source,
        BASE_TIME as u32,
        "running",
        "submitting",
        1,
    );
    core.fail_media_job("one", "sub-disk", codes::MEDIA_STORAGE_FULL.as_str())
        .unwrap();
    let sub_row = core.store.media_job("one", "sub-disk").unwrap();
    assert_eq!(sub_row.state, "needs_review");
    assert!(!sub_row.retryable);
    assert!(core.retry_media_job("one", "sub-disk").is_err());
}

#[test]
fn unmapped_readback_source_error_and_unsafe_storage_never_fall_through() {
    let (_dir, core, _upstream, _clock) = setup(0x6a);
    let source = upload_large_source(&core, "rb-unmapped.bin", 0x6a);

    // 1. Set an invalid `media_sources.payload_file` so `media_source_reader`
    // returns an unmapped error (neither `NotFound` nor `MEDIA_STORAGE_UNSAFE`).
    // A reserved `readback` job must settle to `needs_review` instead of
    // falling through to non-reserved stop/recovery.
    let conn = control_conn(&core);
    let payload_file: String = conn
        .query_row(
            "SELECT payload_file FROM media_sources WHERE id=?1",
            [&source.id],
            |r| r.get(0),
        )
        .unwrap();
    conn.execute(
        "UPDATE media_sources SET payload_file='invalid-name' WHERE id=?1",
        [&source.id],
    )
    .unwrap();

    for (id, signed_out, cancelled, expected_code) in [
        (
            "rb-unmapped-stop",
            false,
            false,
            "file_reservation_needs_review",
        ),
        (
            "rb-unmapped-crash",
            false,
            false,
            "file_reservation_needs_review",
        ),
        ("rb-unmapped-logout", true, false, "auth_required"),
        ("rb-unmapped-cancel", false, true, "media_cancelled"),
    ] {
        core.store.clear_runtime("one", "logged-out").unwrap();
        seed_reserved_file_job(
            &core,
            id,
            &source,
            BASE_TIME as u32,
            "running",
            "readback",
            1,
        );
        if cancelled {
            conn.execute("UPDATE media_jobs SET cancel_requested=1 WHERE id=?1", [id])
                .unwrap();
        }
        if signed_out {
            core.store.put_runtime("one", "logged-out", b"1").unwrap();
        }
        if id == "rb-unmapped-stop" {
            assert_eq!(
                core.pause_media_job_on_stop("one", id).unwrap(),
                PauseOnStop::Settle(codes::FILE_RESERVATION_NEEDS_REVIEW)
            );
            core.fail_media_job("one", id, codes::FILE_RESERVATION_NEEDS_REVIEW.as_str())
                .unwrap();
        } else {
            assert_eq!(core.recover_media_jobs("one").unwrap(), 1, "{id}");
        }
        let row = core.store.media_job("one", id).unwrap();
        assert_eq!(row.state, "needs_review", "{id}");
        assert!(!row.retryable, "{id}");
        assert_eq!(row.error_code.as_deref(), Some(expected_code), "{id}");
        conn.execute("DELETE FROM media_jobs WHERE id=?1", [id])
            .unwrap();
    }
    core.store.clear_runtime("one", "logged-out").unwrap();
    conn.execute(
        "UPDATE media_sources SET payload_file=?1 WHERE id=?2",
        rusqlite::params![&payload_file, &source.id],
    )
    .unwrap();

    // 2. Replacing the payload file with a directory triggers `media_storage_unsafe`.
    // Reserved `readback` must settle to `needs_review` consistently across stop,
    // runtime `fail_media_job`, and crash recovery.
    let payload_path = core
        .store
        .root
        .join("accounts/one/agent/media")
        .join(payload_file);
    std::fs::remove_file(&payload_path).unwrap();
    std::fs::create_dir(&payload_path).unwrap();

    seed_reserved_file_job(
        &core,
        "rb-unsafe-stop",
        &source,
        BASE_TIME as u32,
        "running",
        "readback",
        1,
    );
    assert_eq!(
        core.pause_media_job_on_stop("one", "rb-unsafe-stop")
            .unwrap(),
        PauseOnStop::Settle(codes::MEDIA_STORAGE_UNSAFE)
    );
    core.fail_media_job(
        "one",
        "rb-unsafe-stop",
        codes::MEDIA_STORAGE_UNSAFE.as_str(),
    )
    .unwrap();
    let stop_row = core.store.media_job("one", "rb-unsafe-stop").unwrap();
    assert_eq!(stop_row.state, "needs_review");
    assert!(!stop_row.retryable);
    assert_eq!(stop_row.error_code.as_deref(), Some("media_storage_unsafe"));

    seed_reserved_file_job(
        &core,
        "rb-unsafe-crash",
        &source,
        BASE_TIME as u32,
        "running",
        "readback",
        1,
    );
    assert_eq!(core.recover_media_jobs("one").unwrap(), 1);
    let crash_row = core.store.media_job("one", "rb-unsafe-crash").unwrap();
    assert_eq!(crash_row.state, "needs_review");
    assert!(!crash_row.retryable);
    assert_eq!(
        crash_row.error_code.as_deref(),
        Some("media_storage_unsafe")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn logout_during_rejected_submit_preserves_failed_reservation_state() {
    let (_dir, core, upstream, _clock) = setup(0x6b);
    let source = upload_large_source(&core, "logout-rejected.bin", 0x6b);
    let mut plan = seed_reserved_file_job(
        &core,
        "logout-rej",
        &source,
        BASE_TIME as u32,
        "queued",
        "readback",
        1,
    );
    plan.uploaded_file = Some(uploaded_large_file(&source, 0x6b));
    core.save_send_plan("one", "logout-rej", &plan).unwrap();

    upstream.reject_submit_code.store(-44, Ordering::SeqCst);
    let store_for_hook = core.store.clone();
    *upstream.on_submit.lock().unwrap() = Some(Box::new(move || {
        store_for_hook
            .put_runtime("one", "logged-out", b"1")
            .unwrap();
    }));

    assert_eq!(core.resume_media_jobs().unwrap(), 1);
    wait_idle(&core, "logout-rej").await;

    let row = core.store.media_job("one", "logout-rej").unwrap();
    assert_eq!(row.state, "failed");
    assert_eq!(row.phase, "completed");
    assert!(!row.retryable);
    assert_eq!(
        row.error_code.as_deref(),
        Some("file_upload_reservation_rejected")
    );
    assert_eq!(row.data["result"]["serviceCode"], json!(-44));

    // Post-settlement `fail_media_job` must be a no-op and `retry_media_job`
    // must reject `phase = "completed"`.
    core.fail_media_job("one", "logout-rej", codes::AUTH_REQUIRED.as_str())
        .unwrap();
    let after = core.store.media_job("one", "logout-rej").unwrap();
    assert_eq!(
        after.error_code.as_deref(),
        Some("file_upload_reservation_rejected")
    );
    assert!(!after.retryable);
    control_conn(&core)
        .execute(
            "UPDATE media_jobs SET retryable=1 WHERE id='logout-rej'",
            [],
        )
        .unwrap();
    assert!(core.retry_media_job("one", "logout-rej").is_err());
}

fn seed_failed_photo_readback(core: &Core, id: &str) {
    let img_bytes = super::tests::png(8);
    let img_sha = digest(&img_bytes);
    let img_md5 = hex_string(&wechat_protocol::crypto::md5(&img_bytes));
    let mut reader = std::io::Cursor::new(&img_bytes);
    let photo_source = core
        .upload_source_stream("one", "photo.png", "image/png", &mut reader)
        .unwrap();
    let variant = |quality, file_id: &str| UploadedMedia {
        descriptor: MediaDescriptor {
            file_id: file_id.into(),
            aes_key: vec![0x22; 16],
            quality,
            expected_bytes: Some(img_bytes.len() as u64),
            expected_md5: Some(img_md5.clone()),
            strict_size: true,
            expires_at: None,
        },
        plaintext_bytes: img_bytes.len() as u32,
        md5: img_md5.clone(),
        sha256: img_sha.clone(),
        file_name: "photo.png".into(),
        width: Some(1),
        height: Some(1),
    };
    let mut plan = super::super::tests::file_plan();
    plan.request.kind = MediaKind::Image;
    plan.request.source_id = photo_source.id.clone();
    plan.created_at = BASE_TIME as u32;
    plan.material = Some(UploadMaterial {
        key: vec![0x22; 16],
        file_key: "2".repeat(32),
        task_id: 1,
    });
    plan.uploaded_image = Some(
        ImageUploadReceipt::new(
            UploadedImage {
                original: None,
                standard: variant(MediaQuality::Standard, "img-std"),
                thumbnail: variant(MediaQuality::Thumbnail, "img-thumb"),
            },
            ImageSendQuality::Standard,
        )
        .unwrap(),
    );
    let sealed = core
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
            &"8".repeat(64),
            "send",
            &json!({"sourceId": photo_source.id}),
            &sealed,
        )
        .unwrap();
    control_conn(core)
        .execute(
            "UPDATE media_jobs \
             SET state='failed',phase='readback',attempts=1,retryable=1,\
                 error_code='transport_unavailable' \
             WHERE id=?1",
            [id],
        )
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn readback_failures_retry_after_relogin_while_failed_uploading_stays_fenced() {
    let (_dir, core, upstream, _clock) = setup(0x6c);
    let large_source = upload_large_source(&core, "relogin-rb-file.bin", 0x6c);

    // 1. Photo that failed in `readback` before sign-out.
    seed_failed_photo_readback(&core, "relogin-photo-rb");

    // 2. Reserved large file that failed in `readback` before sign-out.
    let mut file_rb_plan = seed_reserved_file_job(
        &core,
        "relogin-file-rb",
        &large_source,
        BASE_TIME as u32,
        "failed",
        "readback",
        1,
    );
    file_rb_plan.uploaded_file = Some(uploaded_large_file(&large_source, 0x6c));
    core.save_send_plan("one", "relogin-file-rb", &file_rb_plan)
        .unwrap();
    control_conn(&core)
        .execute(
            "UPDATE media_jobs SET retryable=1,error_code='transport_unavailable' \
             WHERE id='relogin-file-rb'",
            [],
        )
        .unwrap();

    // 3. Reserved large file that failed in `uploading` (`media_storage_full`) before sign-out.
    seed_reserved_file_job(
        &core,
        "relogin-file-up",
        &large_source,
        BASE_TIME as u32,
        "failed",
        "uploading",
        1,
    );
    control_conn(&core)
        .execute(
            "UPDATE media_jobs SET retryable=1,error_code='media_storage_full' \
             WHERE id='relogin-file-up'",
            [],
        )
        .unwrap();

    // Sign out, then sign back in with a new login authorization.
    core.store
        .begin_logout(
            &Operation {
                id: "op-relogin-rb".into(),
                account_id: "one".into(),
                kind: "logout".into(),
                state: "queued".into(),
                result: json!({}),
                created_at: "2026-01-01T00:00:00Z".into(),
                updated_at: "2026-01-01T00:00:00Z".into(),
            },
            b"epoch-relogin-rb",
        )
        .unwrap();
    let sealed_state = core
        .vault
        .seal(
            "one",
            "account-state",
            &serde_json::to_vec(&accepted_media_state()).unwrap(),
        )
        .unwrap();
    core.store
        .commit_login_authorization("one", &sealed_state, Some(b"epoch-relogin-rb"), "gen-rb")
        .unwrap();

    // Failed `uploading` stays fenced and non-retryable.
    let fenced_up = core.store.media_job("one", "relogin-file-up").unwrap();
    assert_eq!(fenced_up.state, "failed");
    assert!(!fenced_up.retryable);
    assert_eq!(
        fenced_up.error_code.as_deref(),
        Some("media_authorization_changed")
    );
    assert!(core.retry_media_job("one", "relogin-file-up").is_err());

    // Both `readback` failures remain retryable and finish with 0 uploads and 0 new reservations.
    for id in ["relogin-photo-rb", "relogin-file-rb"] {
        let before = core.store.media_job("one", id).unwrap();
        assert_eq!(before.state, "failed", "{id}");
        assert!(before.retryable, "{id}");
        core.retry_media_job("one", id).unwrap();
        wait_idle(&core, id).await;
        let done = core.store.media_job("one", id).unwrap();
        assert_eq!(done.state, "accepted", "{id}");
        assert_eq!(done.phase, "completed", "{id}");
        assert_eq!(done.attempts, 2, "{id}");
    }
    assert_eq!(upstream.upload_calls.load(Ordering::SeqCst), 0);
    assert_eq!(upstream.submit_calls.load(Ordering::SeqCst), 2);
    let expected_res = reservation();
    assert_eq!(
        *upstream.submitted_reservations.lock().unwrap(),
        vec![
            None,
            Some((
                expected_res.overwrite_newmsgid,
                expected_res.file_upload_token.clone()
            )),
        ]
    );
}
