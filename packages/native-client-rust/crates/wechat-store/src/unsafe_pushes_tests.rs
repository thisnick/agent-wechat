use super::*;
use crate::query_plan_guard::{check_query_plans, ObservedQuery};
use sha2::{Digest, Sha256};

fn make_meta(seq: u64, id: String, form: i64, now: i64) -> UnsafePushStoredMeta {
    UnsafePushStoredMeta {
        id,
        seq,
        source: "sync_control".into(),
        stream: "message".into(),
        command_id: Some(form),
        message_type: None,
        app_message_type: None,
        classification: Some("unknown_native_command".into()),
        reason: Some("unsupported_sync_control".into()),
        system_kind: None,
        peer_kind: None,
        operation_ids: vec![],
        message_id: None,
        received_at: now,
        payload_bytes: 16,
        acknowledged_at: None,
        outcome: None,
    }
}

fn digest(label: &str) -> String {
    format!("{:x}", Sha256::digest(label.as_bytes()))
}

fn settle_retention(store: &Store, now: i64) {
    let mut after = 0;
    for _ in 0..1000 {
        let step = store.retention_step("a", now, after).unwrap();
        after = step.runtime_after;
        if !step.more {
            return;
        }
    }
    panic!("retention did not settle");
}

#[test]
fn unsafe_push_retention_bypasses_per_form_cap_for_pending_when_enabled_and_enforces_512_total_and_30d(
) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("data")).unwrap();
    store.create_account("a").unwrap();
    store.set_allow_unsafe_protocol(true);
    let now = 1_800_000_000i64;

    // 45 pending pushes of the exact same command form exceed the 32-per-form cap.
    for i in 0..45u64 {
        let d = digest(&format!("same-form-{i}"));
        let meta = store
            .enqueue_unsafe_push(
                "a",
                &d,
                |seq, id| make_meta(seq, id, 999, now),
                |_| Ok(format!("sealed-{i}").into_bytes()),
            )
            .unwrap()
            .expect("enqueued");
        assert_eq!(meta.seq, i + 1);
    }
    // Duplicate dedup digest is ignored cleanly.
    assert!(store
        .enqueue_unsafe_push(
            "a",
            &digest("same-form-0"),
            |seq, id| make_meta(seq, id, 999, now),
            |_| Ok(b"dup".to_vec()),
        )
        .unwrap()
        .is_none());

    settle_retention(&store, now);
    let pending = store
        .list_unsafe_pushes("a", UnsafePushStateFilter::Pending, None, 100)
        .unwrap()
        .items;
    assert_eq!(
        pending.len(),
        45,
        "pending pushes must bypass 32-per-form cap while switch is on"
    );
    assert_eq!(store.unsafe_push_counts("a").unwrap(), (45, 0));

    // Acknowledging all 45 returns them to the 32-per-form cap.
    for item in &pending {
        let acked = store
            .ack_unsafe_push("a", item.seq, "handled", now)
            .unwrap()
            .expect("ack");
        assert_eq!(acked.outcome.as_deref(), Some("handled"));
    }
    settle_retention(&store, now);
    let handled = store
        .list_unsafe_pushes("a", UnsafePushStateFilter::Handled, None, 100)
        .unwrap()
        .items;
    assert_eq!(
        handled.len() as i64,
        SKIPPED_CONTROL_PER_FORM,
        "acknowledged pushes must trim back to SKIPPED_CONTROL_PER_FORM"
    );
    assert_eq!(
        store.unsafe_push_counts("a").unwrap(),
        (0, 0),
        "evicting acknowledged pushes must not increment evictedCount"
    );
    // Oldest evicted sequence still reports seq_was_issued = true (410 expired).
    assert!(store.unsafe_push_seq_was_issued("a", 1).unwrap());
    assert!(store.get_unsafe_push("a", 1).unwrap().is_none());
    assert!(!store.unsafe_push_seq_was_issued("a", 999_999).unwrap());

    // Enqueue 520 pending pushes of the same form: total cap 512 keeps newest 512,
    // evicts 8 oldest pending, and increments evictedCount to 8.
    for i in 0..520u64 {
        let d = digest(&format!("burst-{i}"));
        store
            .enqueue_unsafe_push(
                "a",
                &d,
                |seq, id| make_meta(seq, id, 777, now),
                |_| Ok(b"sealed".to_vec()),
            )
            .unwrap();
    }
    settle_retention(&store, now);
    assert_eq!(
        store.unsafe_push_counts("a").unwrap(),
        (SKIPPED_CONTROL_TOTAL as u64, 8)
    );

    // Turning switch off restores 32-per-form cap even for remaining pending pushes.
    store.set_allow_unsafe_protocol(false);
    settle_retention(&store, now);
    let (pending_after_off, evicted_after_off) = store.unsafe_push_counts("a").unwrap();
    assert_eq!(pending_after_off as i64, SKIPPED_CONTROL_PER_FORM);
    assert_eq!(
        evicted_after_off,
        8 + (SKIPPED_CONTROL_TOTAL - SKIPPED_CONTROL_PER_FORM) as u64
    );

    // Record a day marker after the inserted rows (as daily maintenance does),
    // verify rows stay at day 29, then advance 33 days so they expire and count evicted.
    let day = 86_400;
    settle_retention(&store, now + day);
    settle_retention(&store, now + 29 * day);
    assert_eq!(
        store.unsafe_push_counts("a").unwrap().0 as i64,
        SKIPPED_CONTROL_PER_FORM
    );
    settle_retention(&store, now + 33 * day);
    let (pending_after_age, evicted_after_age) = store.unsafe_push_counts("a").unwrap();
    assert_eq!(pending_after_age, 0);
    assert_eq!(
        evicted_after_age,
        evicted_after_off + SKIPPED_CONTROL_PER_FORM as u64
    );

    // Runtime audit must report zero unknown/malformed/oversized rows.
    let audit = store.control("a", |db| crate::audit_runtime(db)).unwrap();
    assert_eq!(
        (
            audit.unknown_rows,
            audit.malformed_rows,
            audit.oversized_rows
        ),
        (0, 0, 0)
    );
}

#[test]
fn unsafe_push_queries_satisfy_query_plan_guard() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("data")).unwrap();
    store.create_account("a").unwrap();
    store.set_allow_unsafe_protocol(true);
    let now = 1_800_000_000i64;
    let before = store.counts();

    let meta = store
        .enqueue_unsafe_push(
            "a",
            &digest("plan-check-1"),
            |seq, id| make_meta(seq, id, 888, now),
            |_| Ok(b"sealed".to_vec()),
        )
        .unwrap()
        .unwrap();
    let _ = store
        .has_unsafe_push_dedup("a", &digest("plan-check-1"))
        .unwrap();
    let _ = store
        .list_unsafe_pushes("a", UnsafePushStateFilter::Pending, None, 20)
        .unwrap();
    let _ = store
        .list_unsafe_pushes("a", UnsafePushStateFilter::Handled, None, 20)
        .unwrap();
    let _ = store
        .list_unsafe_pushes("a", UnsafePushStateFilter::All, Some(0), 20)
        .unwrap();
    let _ = store.get_unsafe_push("a", meta.seq).unwrap();
    let _ = store.unsafe_push_seq_was_issued("a", meta.seq).unwrap();
    let _ = store.unsafe_push_counts("a").unwrap();
    let _ = store.list_retained_skipped_controls("a", 20).unwrap();
    let _ = store.list_retained_favorite_skips("a", 20).unwrap();
    let _ = store
        .ack_unsafe_push("a", meta.seq, "handled", now)
        .unwrap();
    settle_retention(&store, now);

    let _ = before;
    let observed: Vec<ObservedQuery> = store
        .executed_sql()
        .iter()
        .map(ObservedQuery::from)
        .collect();
    let findings = check_query_plans(&observed).unwrap();
    assert!(
        findings.is_empty(),
        "unsafe push queries must never regress query plans:\n{}",
        findings
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    );
}
