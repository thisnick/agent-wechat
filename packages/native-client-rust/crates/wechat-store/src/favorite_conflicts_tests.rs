use super::*;
use crate::runtime_keys::{runtime_kind, RuntimeLookup};

const T0: i64 = 1_800_000_000;
const HOUR: i64 = FAVORITE_NOTE_CONFLICT_CONFIRMED_TTL_SECS;
const DAY: i64 = FAVORITE_NOTE_CONFLICT_MAX_TTL_SECS;

fn md5(n: u32) -> String {
    format!("{n:032x}")
}

fn fixture() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("data")).unwrap();
    store.create_account("one").unwrap();
    store.create_account("two").unwrap();
    (dir, store)
}

fn pending(
    account: &str,
    original_id: u32,
    digest: &str,
    local_id: i64,
    now: i64,
) -> FavoriteNoteConflictRecord {
    FavoriteNoteConflictRecord::pending(
        account,
        original_id,
        digest,
        local_id,
        format!("{local_id}{now}"),
        format!("src_{local_id:028}"),
        now,
    )
}

#[test]
fn roundtrip_validation_clear_and_account_isolation() {
    let (_dir, store) = fixture();
    let digest = md5(0xabcdef);
    let record = pending("one", 7, &digest, 14, T0);
    assert_eq!(store.favorite_note_conflict_count("one").unwrap(), 0);
    assert_eq!(
        store.favorite_note_conflict("one", 7, &digest, T0).unwrap(),
        None
    );

    store
        .put_favorite_note_conflict("one", &record, T0)
        .unwrap();
    assert_eq!(store.favorite_note_conflict_count("one").unwrap(), 1);
    assert_eq!(
        store.favorite_note_conflict("one", 7, &digest, T0).unwrap(),
        Some(record.clone())
    );
    // Distinct note ID, distinct digest, and distinct account stay separate.
    assert_eq!(
        store.favorite_note_conflict("one", 8, &digest, T0).unwrap(),
        None
    );
    assert_eq!(
        store.favorite_note_conflict("one", 7, &md5(2), T0).unwrap(),
        None
    );
    assert_eq!(
        store.favorite_note_conflict("two", 7, &digest, T0).unwrap(),
        None
    );
    assert_eq!(store.favorite_note_conflict_count("two").unwrap(), 0);

    store
        .clear_favorite_note_conflict("one", 7, &digest)
        .unwrap();
    assert_eq!(store.favorite_note_conflict_count("one").unwrap(), 0);
    assert_eq!(
        store.favorite_note_conflict("one", 7, &digest, T0).unwrap(),
        None
    );

    // Invalid keys and values are refused.
    assert!(store.favorite_note_conflict("one", 0, &digest, T0).is_err());
    assert!(store
        .favorite_note_conflict("one", 7, "not-an-md5", T0)
        .is_err());
    assert!(store
        .favorite_note_conflict("one", 7, &digest.to_uppercase(), T0)
        .is_err());

    let mut bad = record.clone();
    bad.account = "two".into();
    assert!(store.put_favorite_note_conflict("one", &bad, T0).is_err());

    let mut bad = record.clone();
    bad.local_id = 0;
    assert!(store.put_favorite_note_conflict("one", &bad, T0).is_err());

    let mut bad = record.clone();
    bad.client_id.clear();
    assert!(store.put_favorite_note_conflict("one", &bad, T0).is_err());

    let mut bad = record.clone();
    bad.source_id.clear();
    assert!(store.put_favorite_note_conflict("one", &bad, T0).is_err());

    let mut bad = record.clone();
    bad.expires_at = bad.created_at + DAY + 1;
    assert!(store.put_favorite_note_conflict("one", &bad, T0).is_err());

    assert!(store
        .confirm_favorite_note_conflict("one", 7, &digest, 0, T0)
        .is_err());
}

#[test]
fn confirmed_record_expires_one_hour_after_confirmation_and_caps_at_24_hours() {
    let (_dir, store) = fixture();
    let digest = md5(1);
    let record = pending("one", 7, &digest, 10, T0);
    store
        .put_favorite_note_conflict("one", &record, T0)
        .unwrap();
    assert_eq!(record.expires_at, T0 + DAY);

    // Confirm at T0 + 120s -> expires at T0 + 120s + 1h.
    let confirmed_at = T0 + 120;
    assert!(store
        .confirm_favorite_note_conflict("one", 7, &digest, 42, confirmed_at)
        .unwrap());
    let stored = store
        .favorite_note_conflict("one", 7, &digest, confirmed_at)
        .unwrap()
        .unwrap();
    assert_eq!(stored.copy_id, Some(42));
    assert_eq!(stored.expires_at, confirmed_at + HOUR);

    // Repeating confirm later inside the window does not extend expiry.
    assert!(store
        .confirm_favorite_note_conflict("one", 7, &digest, 42, confirmed_at + 1_800)
        .unwrap());
    let after_repeat = store
        .favorite_note_conflict("one", 7, &digest, confirmed_at + HOUR - 1)
        .unwrap()
        .unwrap();
    assert_eq!(after_repeat.expires_at, confirmed_at + HOUR);
    assert_eq!(
        store
            .sweep_expired_favorite_note_conflicts("one", confirmed_at + HOUR - 1)
            .unwrap(),
        0
    );
    assert_eq!(store.favorite_note_conflict_count("one").unwrap(), 1);

    // At exactly 1 hour after confirmation, sweep removes it.
    assert_eq!(
        store
            .sweep_expired_favorite_note_conflicts("one", confirmed_at + HOUR)
            .unwrap(),
        1
    );
    assert_eq!(store.favorite_note_conflict_count("one").unwrap(), 0);

    // Confirming at 23h30m after creation still caps expiry at 24h from creation.
    let late_digest = md5(2);
    let late = pending("one", 7, &late_digest, 11, T0);
    store.put_favorite_note_conflict("one", &late, T0).unwrap();
    assert!(store
        .confirm_favorite_note_conflict("one", 7, &late_digest, 43, T0 + DAY - 1_800)
        .unwrap());
    let stored_late = store
        .favorite_note_conflict("one", 7, &late_digest, T0 + DAY - 1)
        .unwrap()
        .unwrap();
    assert_eq!(stored_late.expires_at, T0 + DAY);
    assert_eq!(
        store
            .sweep_expired_favorite_note_conflicts("one", T0 + DAY)
            .unwrap(),
        1
    );
    assert_eq!(store.favorite_note_conflict_count("one").unwrap(), 0);
}

#[test]
fn pending_record_is_removed_at_24_hour_cap_and_clean_sweep_takes_no_write() {
    let (_dir, store) = fixture();
    let digest = md5(7);
    store
        .put_favorite_note_conflict("one", &pending("one", 7, &digest, 3, T0), T0)
        .unwrap();
    assert_eq!(store.favorite_note_conflict_count("one").unwrap(), 1);

    // Still live 1 second before the 24-hour cap, and clean sweep takes no write.
    let before = store.counts();
    assert_eq!(
        store
            .sweep_expired_favorite_note_conflicts("one", T0 + DAY - 1)
            .unwrap(),
        0
    );
    let work = store.counts().since(&before);
    assert_eq!(
        work.write_transaction_count(),
        0,
        "sweep with nothing expired must take no write lock: {}",
        work.describe()
    );
    assert_eq!(store.favorite_note_conflict_count("one").unwrap(), 1);

    // Removed at the 24-hour cap.
    assert_eq!(
        store
            .sweep_expired_favorite_note_conflicts("one", T0 + DAY)
            .unwrap(),
        1
    );
    assert_eq!(store.favorite_note_conflict_count("one").unwrap(), 0);
}

#[test]
fn per_account_cap_of_64_evicts_oldest_without_touching_other_runtime_keys() {
    let (_dir, store) = fixture();
    assert_eq!(MAX_FAVORITE_NOTE_CONFLICTS, 64);
    store.put_runtime("one", "desired", b"connected").unwrap();
    let total = MAX_FAVORITE_NOTE_CONFLICTS as u32 + 5;
    for index in 1..=total {
        let now = T0 + i64::from(index);
        let record = pending("one", 7, &md5(index), i64::from(index), now);
        store
            .put_favorite_note_conflict("one", &record, now)
            .unwrap();
    }
    let check_now = T0 + i64::from(total);
    assert_eq!(
        store.favorite_note_conflict_count("one").unwrap(),
        MAX_FAVORITE_NOTE_CONFLICTS
    );
    // The oldest 5 records were evicted; the newest 64 remain.
    for index in 1..=5 {
        assert_eq!(
            store
                .favorite_note_conflict("one", 7, &md5(index), check_now)
                .unwrap(),
            None,
            "oldest record {index} should have been evicted"
        );
    }
    for index in 6..=total {
        assert_eq!(
            store
                .favorite_note_conflict("one", 7, &md5(index), check_now)
                .unwrap()
                .map(|r| r.local_id),
            Some(i64::from(index)),
            "recent record {index} should be kept"
        );
    }
    // Unrelated runtime notes were not touched.
    assert_eq!(
        store.runtime("one", "desired").unwrap().as_deref(),
        Some(b"connected".as_slice())
    );
}

#[test]
fn conflict_key_is_registered_audited_and_aged_by_retention() {
    let (_dir, store) = fixture();
    let digest = md5(42);
    let key = favorite_note_conflict_key(7, &digest).unwrap();
    assert!(matches!(
        runtime_kind(&key),
        RuntimeLookup::Kind(kind) if kind.prefix == FAVORITE_NOTE_CONFLICT_PREFIX
    ));
    let now = crate::unix_seconds();
    store
        .put_favorite_note_conflict("one", &pending("one", 7, &digest, 9, now), now)
        .unwrap();
    let audit = store.control("one", |db| crate::audit_runtime(db)).unwrap();
    assert_eq!(audit.unknown_rows, 0);
    assert_eq!(audit.malformed_rows, 0);
    assert_eq!(audit.oversized_rows, 0);

    let settle = |at: i64| {
        let mut after = 0;
        for _ in 0..1000 {
            let step = store.retention_step("one", at, after).unwrap();
            after = step.runtime_after;
            if !step.more {
                return;
            }
        }
        panic!("retention did not settle");
    };
    let day = 86_400;
    settle(now);
    settle(now + 6 * day);
    assert_eq!(store.favorite_note_conflict_count("one").unwrap(), 1);
    settle(now + 9 * day);
    assert_eq!(store.favorite_note_conflict_count("one").unwrap(), 0);
}
