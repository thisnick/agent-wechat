//! Which sticker jobs keep their plans for local repair or reuse.
use super::tests::{fixture, has_plan, settle, sql, sticker_job};
use super::*;
use serde_json::json;

/// Newer uncertain jobs must not push out the only record of a sticker WeChat
/// accepted, but the review window still ends it.
#[test]
fn an_accepted_sticker_send_is_kept_for_the_whole_review_window_and_no_longer() {
    let (_temp, store) = fixture();
    let accepted = || json!({"serverAcceptance":"accepted","profileWriteback":"pending"});
    let uncertain = || json!({"serverAcceptance":"uncertain"});
    let written = json!({"serverAcceptance":"accepted","profileWriteback":"complete"});
    for (id, kind, data, days) in [
        ("accepted", "sticker_send", accepted(), REVIEW_DAYS - 1),
        ("past-window", "sticker_send", accepted(), REVIEW_DAYS + 1),
        ("uncertain", "sticker_send", uncertain(), REVIEW_DAYS - 1),
        ("written", "sticker_send", written, REVIEW_DAYS - 1),
        ("saved", "sticker_saved", accepted(), REVIEW_DAYS - 1),
        ("pack", "sticker_pack", accepted(), REVIEW_DAYS - 1),
    ] {
        sticker_job(&store, id, kind, data, "needs_review", days);
    }
    for n in 0..REVIEW_LIMIT {
        let id = format!("newer-{n}");
        sticker_job(&store, &id, "sticker_send", uncertain(), "needs_review", 1);
    }

    settle(&store, unix_seconds());

    assert!(has_plan(&store, "accepted"));
    assert!(has_plan(&store, "newer-0"));
    let repairable = store.media_writeback_candidates("a", 101).unwrap();
    assert_eq!(repairable, [("job".to_string(), "accepted".to_string())]);
    for id in ["past-window", "uncertain", "written", "saved", "pack"] {
        let job = store.media_job("a", id).unwrap();
        assert_eq!(job.error_code.as_deref(), Some("review_expired"), "{id}");
        assert!(job.payload.is_empty(), "{id} kept its plan");
    }
}

/// A job that failed after WeChat accepted it follows the same window as an
/// uncertain one, and its image goes once its plan has.
#[test]
fn accepted_sticker_jobs_that_failed_are_kept_for_the_review_window_only() {
    let (_temp, store) = fixture();
    let now = unix_seconds();
    let minute = 60;
    let accepted = |image: &str| json!({"serverAcceptance":"accepted","profileWriteback":"blocked","sourceId":image});
    for state in ["failed", "needs_review"] {
        for kind in ["sticker_send", "sticker_saved", "sticker_pack"] {
            let id = format!("{state}-{kind}");
            sticker_job(&store, &id, kind, accepted(&id), state, 0);
        }
    }
    // Interrupted while reading the list back: it could still be retried.
    for kind in ["sticker_send", "sticker_saved", "sticker_pack"] {
        let id = format!("retryable-{kind}");
        sticker_job(&store, &id, kind, accepted(&id), "failed", 0);
    }
    sql(&store, |db| {
        db.execute(
            "UPDATE media_jobs SET retryable=1 WHERE id LIKE 'retryable-%'",
            [],
        )?;
        db.execute("UPDATE media_jobs SET updated_at=?1", [cutoff(now, 0)])?;
        Ok(())
    });
    let ids = sql(&store, |db| {
        super::ids(db, "SELECT id FROM media_jobs ORDER BY id", [])
    });
    let released = || {
        let mut sources = store
            .sticker_preparation_sources_for_release("a", 0)
            .unwrap();
        sources.retain(|(_, done)| *done);
        sources.into_iter().map(|(id, _)| id).collect::<Vec<_>>()
    };

    settle(&store, now + REVIEW_DAYS * DAY - minute);
    for id in &ids {
        assert!(has_plan(&store, id), "{id} lost its plan early");
    }
    assert!(released().is_empty());

    settle(&store, now + REVIEW_DAYS * DAY + minute);
    for id in &ids {
        assert!(!has_plan(&store, id), "{id} kept its plan");
        assert!(!store.media_job("a", id).unwrap().retryable, "{id}");
    }
    for id in ["failed-sticker_send", "retryable-sticker_send"] {
        assert!(released().contains(&id.to_string()), "{id}");
    }
    assert!(store
        .media_writeback_candidates("a", 101)
        .unwrap()
        .is_empty());
    let failed = store.media_job("a", "failed-sticker_send").unwrap();
    assert_eq!(failed.state, "failed");
}

#[test]
fn an_emptied_acquisition_releases_its_archive() {
    let (_temp, store) = fixture();
    let now = unix_seconds();
    for (id, packs) in [("kept", "first"), ("emptied", "second")] {
        sticker_job(
            &store,
            id,
            "sticker_acquire",
            json!({"packId":packs,"preparationId":id,"serverAcceptance":"accepted","profileWriteback":"not_applicable"}),
            "available",
            30,
        );
        store
            .put_media_asset(
                "a",
                &MediaAssetRecord {
                    id: format!("{id}_archive"),
                    message_id: None,
                    variant: "original".into(),
                    kind: "file".into(),
                    metadata: json!({"state":"available","jobId":id,"preparationExpiresAt":now - DAY}),
                    plan: b"sealed".to_vec(),
                    payload: Some(b"archive".to_vec()),
                },
            )
            .unwrap();
    }
    sql(&store, |db| {
        db.execute("UPDATE media_jobs SET payload=x'' WHERE id='emptied'", [])?;
        Ok(())
    });
    assert_eq!(
        store
            .expire_sticker_preparation_assets("a", now, 10)
            .unwrap(),
        1
    );
    let state = |id: &str| store.media_asset("a", id).unwrap().metadata["state"].clone();
    assert_eq!(state("kept_archive"), "available");
    assert_eq!(state("emptied_archive"), "expired");
}
