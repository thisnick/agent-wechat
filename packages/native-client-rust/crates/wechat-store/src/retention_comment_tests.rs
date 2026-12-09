//! Moments comment jobs are removed 7 days after they were created, whatever
//! their state.
use super::tests::{error, fixture, operation, payload_length, settle, sql};
use super::*;

#[test]
fn moment_comments_go_seven_days_after_creation_whatever_their_state() {
    let (_temp, store) = fixture();
    let hash = "c".repeat(64);
    let now = unix_seconds();
    // `running` is as old as the others but changed at day 7: it may be
    // sending right now.
    let jobs = [
        ("done", "succeeded"),
        ("refused", "failed"),
        ("review", "needs_review"),
    ];
    let stuck = [
        ("queued", "queued"),
        ("sending", "submitting"),
        ("running", "submitting"),
    ];
    for (id, phase) in jobs.into_iter().chain(stuck) {
        let op = operation(id, crate::MOMENT_COMMENT_KIND);
        store
            .create_moment_comment(
                &op,
                &format!("key-{id}"),
                &hash,
                "sns_comment:1_1_0",
                b"sealed",
            )
            .unwrap();
        let state = crate::MomentCommentPhase::from_name(phase)
            .unwrap()
            .operation_state();
        let changed = if id == "running" {
            at(now, -7)
        } else {
            at(now, 0)
        }
        .to_rfc3339();
        sql(&store, |db| {
            db.execute(
                "UPDATE moment_comments SET phase=?2 WHERE operation_id=?1",
                params![id, phase],
            )?;
            db.execute(
                "UPDATE operations SET state=?2,updated_at=?3 WHERE id=?1",
                params![id, state, changed],
            )?;
            Ok(())
        });
    }
    let kept = |id: &str| store.moment_comment("a", id).is_ok();
    // Until day 7 every job is kept; finished ones lose their text after a day.
    settle(&store, now + 6 * DAY);
    assert!(
        ["done", "refused", "review", "queued", "sending", "running"]
            .iter()
            .all(|id| kept(id))
    );
    assert_eq!(
        payload_length(
            &store,
            "moment_comments",
            "encrypted_request",
            "operation_id",
            "done"
        ),
        0
    );
    // At day 7 each goes whatever its state; the stuck ones are ended first.
    assert_eq!(settle(&store, now + 7 * DAY + 60).retired, 5);
    for id in ["done", "refused", "review", "queued", "sending"] {
        assert_eq!(error(store.operation("a", id)), "operation_expired", "{id}");
    }
    let last_state = |id: &str| -> String {
        sql(&store, |db| {
            let last = "SELECT json_extract(data_json,'$.state') FROM events \
                WHERE json_extract(data_json,'$.id')=?1 ORDER BY sequence DESC LIMIT 1";
            Ok(db.query_row(last, [id], |r| r.get(0))?)
        })
    };
    assert_eq!(
        (last_state("queued"), last_state("sending")),
        ("failed".into(), "needs_review".into())
    );
    // The key no longer dedupes: reusing it starts a new comment.
    assert!(store
        .moment_comment_by_key("a", "key-done", Some(&hash))
        .unwrap()
        .is_none());
    let reused = operation("reused", crate::MOMENT_COMMENT_KIND);
    assert!(
        store
            .create_moment_comment(&reused, "key-done", &hash, "c", b"r")
            .unwrap()
            .1
    );
    // The job that may be running is left alone until it stops changing.
    assert!(kept("running"));
    settle(&store, now + 14 * DAY + 60);
    assert_eq!(error(store.operation("a", "running")), "operation_expired");
}
