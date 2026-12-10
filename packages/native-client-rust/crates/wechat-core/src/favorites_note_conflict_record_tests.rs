use super::*;
use wechat_store::runtime_keys::{runtime_kind, RuntimeLookup};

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
    assert_eq!(
        sweep_expired(&store, "one", confirmed_at + HOUR - 1).unwrap(),
        0
    );
    assert_eq!(count(&store, "one").unwrap(), 1);

    // At exactly 1 hour after confirmation, sweep removes it.
    assert_eq!(
        sweep_expired(&store, "one", confirmed_at + HOUR).unwrap(),
        1
    );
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
    assert_eq!(sweep_expired(&store, "one", T0 + DAY).unwrap(), 1);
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
    assert_eq!(sweep_expired(&store, "one", T0 + DAY - 1).unwrap(), 0);
    let work = store.counts().since(&before);
    assert_eq!(
        work.write_transaction_count(),
        0,
        "sweep with nothing expired must take no write lock: {}",
        work.describe()
    );
    assert_eq!(count(&store, "one").unwrap(), 1);

    // Removed at the 24-hour cap.
    assert_eq!(sweep_expired(&store, "one", T0 + DAY).unwrap(), 1);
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
