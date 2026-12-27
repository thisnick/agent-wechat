//! Edge-case regression tests for automatic continuation of interrupted
//! large-file uploads (logout/re-login ABA fence, reserved readback settlement,
//! submission-receipt guards, and completed-upload reuse rejection).
use super::super::tests::{accepted_media_state, reservation};
use super::tests::{
    control_conn, drop_core_and_release_store, open_core, seed_reserved_file_job, setup,
    upload_large_source, BASE_TIME,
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
async fn reuse_completed_upload_rejected_reservation_settles_to_needs_review() {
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
    assert_eq!(row.state, "needs_review");
    assert_eq!(
        row.error_code.as_deref(),
        Some("file_upload_reservation_rejected")
    );
    assert!(!row.retryable);
    assert_eq!(row.data["result"]["serviceCode"], -24);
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
