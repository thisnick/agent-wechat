use super::*;
use wechat_store::runtime_keys::{runtime_kind, RuntimeLookup};

const T0: i64 = 1_800_000_000;
const SKEW: i64 = FAVORITE_NOTE_CONFLICT_CLOCK_SKEW_SECS;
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

fn pending(local_id: i64, now: i64) -> FavoriteNoteConflictRecord {
    FavoriteNoteConflictRecord::pending(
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
    let record = pending(14, T0);
    assert_eq!(count(&store, "one").unwrap(), 0);
    assert_eq!(get(&store, "one", 7, &digest, T0).unwrap(), None);

    put(&store, "one", 7, &digest, &record, T0).unwrap();
    assert_eq!(count(&store, "one").unwrap(), 1);
    assert_eq!(
        get(&store, "one", 7, &digest, T0).unwrap(),
        Some(record.clone())
    );
    // Distinct note ID, distinct digest, and distinct account stay separate.
    assert_eq!(get(&store, "one", 8, &digest, T0).unwrap(), None);
    assert_eq!(get(&store, "one", 7, &md5(2), T0).unwrap(), None);
    assert_eq!(get(&store, "two", 7, &digest, T0).unwrap(), None);
    assert_eq!(count(&store, "two").unwrap(), 0);

    clear(&store, "one", 7, &digest).unwrap();
    assert_eq!(count(&store, "one").unwrap(), 0);
    assert_eq!(get(&store, "one", 7, &digest, T0).unwrap(), None);

    // Invalid keys and values are refused.
    assert!(get(&store, "one", 0, &digest, T0).is_err());
    assert!(get(&store, "one", 7, "not-an-md5", T0).is_err());
    assert!(get(&store, "one", 7, &digest.to_uppercase(), T0).is_err());

    let mut bad = record.clone();
    bad.local_id = 0;
    assert!(put(&store, "one", 7, &digest, &bad, T0).is_err());

    let mut bad = record.clone();
    bad.client_id.clear();
    assert!(put(&store, "one", 7, &digest, &bad, T0).is_err());

    let mut bad = record.clone();
    bad.source_id.clear();
    assert!(put(&store, "one", 7, &digest, &bad, T0).is_err());

    let mut bad = record.clone();
    bad.expires_at = bad.created_at + DAY + 1;
    assert!(put(&store, "one", 7, &digest, &bad, T0).is_err());

    assert!(confirm(&store, "one", 7, &digest, 0, T0).is_err());
}

#[test]
fn confirmed_note_expires_one_hour_after_confirmation_and_caps_at_24_hours() {
    let (_dir, store) = fixture();
    let digest = md5(1);
    let record = pending(10, T0);
    put(&store, "one", 7, &digest, &record, T0).unwrap();
    assert_eq!(record.expires_at, T0 + DAY);

    // Confirm at T0 + 120s -> expires at T0 + 120s + 1h.
    let confirmed_at = T0 + 120;
    assert!(confirm(&store, "one", 7, &digest, 42, confirmed_at).unwrap());
    let stored = get(&store, "one", 7, &digest, confirmed_at)
        .unwrap()
        .unwrap();
    assert_eq!(stored.copy_id, Some(42));
    assert_eq!(stored.expires_at, confirmed_at + HOUR);

    // Repeating confirm later inside the window does not extend expiry.
    assert!(confirm(&store, "one", 7, &digest, 42, confirmed_at + 1_800).unwrap());
    let after_repeat = get(&store, "one", 7, &digest, confirmed_at + HOUR - 1)
        .unwrap()
        .unwrap();
    assert_eq!(after_repeat.expires_at, confirmed_at + HOUR);
    let (removed, live) = sweep_expired(&store, "one", confirmed_at + HOUR - 1).unwrap();
    assert_eq!(removed, 0);
    assert_eq!(live.len(), 1);
    assert_eq!(live[0].1, after_repeat);
    assert_eq!(count(&store, "one").unwrap(), 1);

    // At exactly 1 hour after confirmation, sweep removes it.
    let (removed, live) = sweep_expired(&store, "one", confirmed_at + HOUR).unwrap();
    assert_eq!(removed, 1);
    assert!(live.is_empty());
    assert_eq!(count(&store, "one").unwrap(), 0);

    // Confirming at 23h30m after creation still caps expiry at 24h from creation.
    let late_digest = md5(2);
    let late = pending(11, T0);
    put(&store, "one", 7, &late_digest, &late, T0).unwrap();
    assert!(confirm(&store, "one", 7, &late_digest, 43, T0 + DAY - 1_800).unwrap());
    let stored_late = get(&store, "one", 7, &late_digest, T0 + DAY - 1)
        .unwrap()
        .unwrap();
    assert_eq!(stored_late.expires_at, T0 + DAY);
    assert_eq!(sweep_expired(&store, "one", T0 + DAY).unwrap().0, 1);
    assert_eq!(count(&store, "one").unwrap(), 0);
}

#[test]
fn pending_note_is_removed_at_24_hour_cap_and_clean_sweep_takes_no_write() {
    let (_dir, store) = fixture();
    let digest = md5(7);
    put(&store, "one", 7, &digest, &pending(3, T0), T0).unwrap();
    assert_eq!(count(&store, "one").unwrap(), 1);

    // Still live 1 second before the 24-hour cap, and clean sweep takes no write.
    let before = store.counts();
    let (removed, live) = sweep_expired(&store, "one", T0 + DAY - 1).unwrap();
    assert_eq!(removed, 0);
    assert_eq!(live.len(), 1);
    let work = store.counts().since(&before);
    assert_eq!(
        work.write_transaction_count(),
        0,
        "sweep with nothing expired must take no write lock: {}",
        work.describe()
    );
    assert_eq!(count(&store, "one").unwrap(), 1);

    // Removed at the 24-hour cap.
    assert_eq!(sweep_expired(&store, "one", T0 + DAY).unwrap().0, 1);
    assert_eq!(count(&store, "one").unwrap(), 0);
}

#[test]
fn per_account_cap_of_64_evicts_oldest_without_touching_other_runtime_keys() {
    let (_dir, store) = fixture();
    assert_eq!(MAX_FAVORITE_NOTE_CONFLICTS, 64);
    store.put_runtime("one", "desired", b"connected").unwrap();
    let total = MAX_FAVORITE_NOTE_CONFLICTS as u32 + 5;
    for index in 1..=total {
        let now = T0 + i64::from(index);
        put(
            &store,
            "one",
            7,
            &md5(index),
            &pending(i64::from(index), now),
            now,
        )
        .unwrap();
    }
    let check_now = T0 + i64::from(total);
    assert_eq!(count(&store, "one").unwrap(), MAX_FAVORITE_NOTE_CONFLICTS);
    // The oldest 5 records were evicted; the newest 64 remain.
    for index in 1..=5 {
        assert_eq!(
            get(&store, "one", 7, &md5(index), check_now).unwrap(),
            None,
            "oldest record {index} should have been evicted"
        );
    }
    for index in 6..=total {
        assert_eq!(
            get(&store, "one", 7, &md5(index), check_now)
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
fn serialized_note_is_registered_audited_and_removed_by_retention_within_24_hours() {
    let (dir, store) = fixture();
    let digest = md5(42);
    let entry_key = key(7, &digest).unwrap();
    assert!(matches!(
        runtime_kind(&entry_key),
        RuntimeLookup::Kind(kind) if kind.prefix == FAVORITE_NOTE_CONFLICT_PREFIX
    ));
    put(&store, "one", 7, &digest, &pending(9, T0), T0).unwrap();

    // Audit recognizes the note with zero unknown/malformed/oversized rows.
    let db = rusqlite::Connection::open(dir.path().join("data/accounts/one/agent/control.sqlite"))
        .unwrap();
    let audit = wechat_store::audit_runtime(&db).unwrap();
    assert_eq!(audit.unknown_rows, 0);
    assert_eq!(audit.malformed_rows, 0);
    assert_eq!(audit.oversized_rows, 0);
    assert_eq!(
        audit.families["favorite-note-conflict:<…:…>"].growth,
        "perJob"
    );

    // Sidecar retention keeps it until 24 hours and removes it at 24 hours.
    store.retention_step("one", T0 + DAY - 1, 0).unwrap();
    assert_eq!(count(&store, "one").unwrap(), 1);
    store.retention_step("one", T0 + DAY, 0).unwrap();
    assert_eq!(count(&store, "one").unwrap(), 0);
}

#[test]
fn clock_skew_and_inverted_timestamps_expire_records_and_confirm_respects_bounds() {
    let (_dir, store) = fixture();

    // Record created exactly 5 minutes in the future with 1h expiry is still live.
    let mut within_skew = pending(1, T0 + SKEW);
    within_skew.expires_at = T0 + SKEW + HOUR;
    assert!(!within_skew.is_expired(T0));

    // created_at > now + 5 min is expired even when expires_at <= now + 24h.
    let mut future_created = pending(2, T0 + SKEW + 1);
    future_created.expires_at = T0 + SKEW + 1 + HOUR;
    assert!(future_created.is_expired(T0));
    let k_future = key(7, &md5(2)).unwrap();
    store
        .put_runtime(
            "one",
            &k_future,
            &serde_json::to_vec(&future_created).unwrap(),
        )
        .unwrap();
    assert_eq!(get(&store, "one", 7, &md5(2), T0).unwrap(), None);
    assert_eq!(count(&store, "one").unwrap(), 0);

    // expires_at > now + 24 h (e.g. pending record after a 1s backward clock jump)
    // is expired and removed.
    let backward_pending = pending(3, T0);
    assert!(backward_pending.is_expired(T0 - 1));
    put(&store, "one", 7, &md5(3), &backward_pending, T0).unwrap();
    assert_eq!(sweep_expired(&store, "one", T0 - 1).unwrap().0, 1);
    assert_eq!(count(&store, "one").unwrap(), 0);

    // expires_at < created_at is expired even when now < expires_at.
    let mut inverted = pending(4, T0 + 100);
    inverted.expires_at = T0 + 50;
    assert!(inverted.is_expired(T0));
    let k_inverted = key(7, &md5(4)).unwrap();
    store
        .put_runtime("one", &k_inverted, &serde_json::to_vec(&inverted).unwrap())
        .unwrap();
    assert_eq!(sweep_expired(&store, "one", T0).unwrap().0, 1);
    assert_eq!(count(&store, "one").unwrap(), 0);

    // confirm_key with a 2-minute backward clock skew (inside the 5 min window)
    // on a record whose expires_at is within now + 24h succeeds and never writes
    // expires_at < created_at.
    let mut skewed = pending(5, T0);
    skewed.expires_at = T0 + 12 * HOUR;
    put(&store, "one", 7, &md5(5), &skewed, T0).unwrap();
    let skewed_now = T0 - 120;
    assert!(confirm(&store, "one", 7, &md5(5), 55, skewed_now).unwrap());
    let confirmed = get(&store, "one", 7, &md5(5), skewed_now).unwrap().unwrap();
    assert_eq!(confirmed.copy_id, Some(55));
    assert!(confirmed.expires_at >= confirmed.created_at);
    assert_eq!(confirmed.expires_at, skewed_now + HOUR);

    // confirm_key after a 2-hour backward jump must NOT write expires_at < created_at:
    // it treats the record as expired, clears it, and returns false.
    let mut far_skewed = pending(6, T0);
    far_skewed.expires_at = T0 + 12 * HOUR;
    put(&store, "one", 7, &md5(6), &far_skewed, T0).unwrap();
    assert!(!confirm(&store, "one", 7, &md5(6), 56, T0 - 2 * HOUR).unwrap());
    assert!(store
        .runtime("one", &key(7, &md5(6)).unwrap())
        .unwrap()
        .is_none());
}

#[test]
fn per_account_cap_never_evicts_just_written_record_after_backward_clock_step() {
    let (_dir, store) = fixture();
    // Fill the account with 64 confirmed records created at T0 + 100 .. T0 + 163.
    for index in 1..=(MAX_FAVORITE_NOTE_CONFLICTS as u32) {
        let created = T0 + 99 + i64::from(index);
        let digest = md5(index);
        put(
            &store,
            "one",
            7,
            &digest,
            &pending(i64::from(index), created),
            created,
        )
        .unwrap();
        assert!(confirm(&store, "one", 7, &digest, 100 + index, created).unwrap());
    }
    assert_eq!(count(&store, "one").unwrap(), MAX_FAVORITE_NOTE_CONFLICTS);

    // Step the clock backward to T0 + 50 (earlier than every existing record,
    // still within the 5 min skew allowance of T0 + 163 so all 64 stay live).
    let stepped_back = T0 + 50;
    let newest_digest = md5(65);
    put(
        &store,
        "one",
        7,
        &newest_digest,
        &pending(65, stepped_back),
        stepped_back,
    )
    .unwrap();

    assert_eq!(count(&store, "one").unwrap(), MAX_FAVORITE_NOTE_CONFLICTS);
    // The record just written must NOT be evicted even though its created_at is oldest.
    assert_eq!(
        get(&store, "one", 7, &newest_digest, stepped_back)
            .unwrap()
            .map(|r| r.local_id),
        Some(65)
    );
    // The oldest existing record (#1, created at T0 + 100) was evicted instead.
    assert_eq!(get(&store, "one", 7, &md5(1), stepped_back).unwrap(), None);
    for index in 2..=(MAX_FAVORITE_NOTE_CONFLICTS as u32) {
        assert!(
            get(&store, "one", 7, &md5(index), stepped_back)
                .unwrap()
                .is_some(),
            "existing record {index} should remain"
        );
    }
}

#[test]
fn invalid_parsed_records_are_removed_and_ignored_on_every_read() {
    let (_dir, store) = fixture();
    // Build parsed-but-invalid records covering every validate() failure mode,
    // including expires_at > created_at + 24h while still inside [T0, T0 + 24h].
    let invalid_cases = [
        (1u32, {
            let mut r = pending(1, T0);
            r.local_id = 0;
            r
        }),
        (2u32, {
            let mut r = pending(2, T0);
            r.client_id.clear();
            r
        }),
        (3u32, {
            let mut r = pending(3, T0);
            r.source_id.clear();
            r
        }),
        (4u32, {
            let mut r = pending(4, T0);
            r.copy_id = Some(0);
            r
        }),
        (5u32, {
            let mut r = pending(5, T0 - 10 * HOUR);
            r.expires_at = T0 + 14 * HOUR + 1;
            r
        }),
    ];

    // 1. get() removes and ignores every parsed-but-invalid record.
    for (id, bad) in &invalid_cases {
        let digest = md5(*id);
        let entry_key = key(7, &digest).unwrap();
        store
            .put_runtime("one", &entry_key, &serde_json::to_vec(bad).unwrap())
            .unwrap();
        assert_eq!(get(&store, "one", 7, &digest, T0).unwrap(), None);
        assert!(store.runtime("one", &entry_key).unwrap().is_none());
    }

    // 2. confirm_key() removes and ignores every parsed-but-invalid record.
    for (id, bad) in &invalid_cases {
        let digest = md5(*id);
        let entry_key = key(7, &digest).unwrap();
        store
            .put_runtime("one", &entry_key, &serde_json::to_vec(bad).unwrap())
            .unwrap();
        assert!(!confirm_key(&store, "one", &entry_key, 99, T0).unwrap());
        assert!(store.runtime("one", &entry_key).unwrap().is_none());
    }

    // 3. sweep_expired() removes all invalid records, counts them, and returns only valid live ones.
    for (id, bad) in &invalid_cases {
        let entry_key = key(7, &md5(*id)).unwrap();
        store
            .put_runtime("one", &entry_key, &serde_json::to_vec(bad).unwrap())
            .unwrap();
    }
    let valid_digest = md5(100);
    let valid_key = key(7, &valid_digest).unwrap();
    let valid_record = pending(100, T0);
    store
        .put_runtime(
            "one",
            &valid_key,
            &serde_json::to_vec(&valid_record).unwrap(),
        )
        .unwrap();
    let (removed, live) = sweep_expired(&store, "one", T0).unwrap();
    assert_eq!(removed, invalid_cases.len());
    assert_eq!(live, vec![(valid_key.clone(), valid_record.clone())]);
    assert_eq!(count(&store, "one").unwrap(), 1);

    // 4. put()'s scan also removes invalid existing records while keeping valid ones.
    for (id, bad) in &invalid_cases {
        let entry_key = key(7, &md5(*id)).unwrap();
        store
            .put_runtime("one", &entry_key, &serde_json::to_vec(bad).unwrap())
            .unwrap();
    }
    put(&store, "one", 7, &md5(101), &pending(101, T0), T0).unwrap();
    assert_eq!(count(&store, "one").unwrap(), 2);
    assert!(get(&store, "one", 7, &valid_digest, T0).unwrap().is_some());
    assert!(get(&store, "one", 7, &md5(101), T0).unwrap().is_some());
}
