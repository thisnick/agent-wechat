use super::*;
use crate::{
    apply_moments_sync, initialize_profile, stage_moment_notice, KeyFile, MomentActionGroupInput,
    MomentActionInput, MomentSyncWrite, ProfileError, ProfileLocation, ProfileReader, ReadOptions,
    WriteOptions, MOMENT_ACTION_COMMENT, MOMENT_ACTION_LIKE, MOMENT_COMMENT_FLAG_MUTED,
};
use rusqlite::Connection;
use tempfile::tempdir;

fn make_profile() -> (tempfile::TempDir, ProfileLocation, KeyFile, WriteOptions) {
    let dir = tempdir().unwrap();
    let (location, keys, _) = initialize_profile(dir.path().join("profile"), &[7; 32]).unwrap();
    let options = WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "moments-feed-status-fixture".into(),
    };
    (dir, location, keys, options)
}

fn reader(location: &ProfileLocation, keys: &KeyFile) -> ProfileReader {
    ProfileReader::open(
        location.clone(),
        keys.clone(),
        ReadOptions {
            stopped_or_consistent_snapshot: true,
            ..Default::default()
        },
    )
    .unwrap()
}

#[test]
fn absent_sns_db_reports_no_indicator_zero_notices_and_noop_mark_read() {
    let (_dir, location, keys, options) = make_profile();
    let sns_path = location.root().join("db_storage/sns/sns.db");
    std::fs::remove_file(&sns_path).unwrap();
    let _ = std::fs::remove_file(sns_path.with_extension("db-wal"));
    let _ = std::fs::remove_file(sns_path.with_extension("db-shm"));
    let r = reader(&location, &keys);
    assert_eq!(r.moment_feed_indicator().unwrap(), None);
    assert_eq!(r.unread_moment_notice_count().unwrap(), 0);
    let read = apply_moment_feed_read(&location, &keys, None, &options).unwrap();
    assert_eq!(read, MomentFeedRead::default());
    assert!(!sns_path.exists());
}

#[test]
fn reads_top_item_with_high_bit_tid_and_applies_monotonic_read_cutoffs() {
    let (_dir, location, keys, options) = make_profile();
    let tid = 15_078_812_808_890_716_707u64; // > i64::MAX
    apply_moments_sync(
        &location,
        &keys,
        &[MomentSyncWrite::TopItem {
            tid,
            username: "wxid_friend".into(),
            create_time: 1_790_000_500,
        }],
        &options,
    )
    .unwrap();

    assert_eq!(
        reader(&location, &keys).moment_feed_indicator().unwrap(),
        Some(MomentFeedIndicatorRecord {
            tid,
            username: "wxid_friend".into(),
            create_time: 1_790_000_500,
            last_read_time: 0,
            is_read: false,
        })
    );

    // Delayed older remote cutoff advances last_read_time but does NOT clear the newer post.
    let older = apply_moment_feed_read(&location, &keys, Some(1_790_000_400), &options).unwrap();
    assert_eq!(
        older,
        MomentFeedRead {
            cleared: false,
            last_read_time: 1_790_000_400,
        }
    );
    let ind = reader(&location, &keys)
        .moment_feed_indicator()
        .unwrap()
        .unwrap();
    assert!(!ind.is_read);
    assert_eq!(ind.last_read_time, 1_790_000_400);

    // Unbounded local mark-read advances last_read_time to create_time and clears unread.
    let cleared = apply_moment_feed_read(&location, &keys, None, &options).unwrap();
    assert_eq!(
        cleared,
        MomentFeedRead {
            cleared: true,
            last_read_time: 1_790_000_500,
        }
    );

    // Repeating is idempotent and reports cleared=false.
    let repeat = apply_moment_feed_read(&location, &keys, None, &options).unwrap();
    assert_eq!(
        repeat,
        MomentFeedRead {
            cleared: false,
            last_read_time: 1_790_000_500,
        }
    );

    // A later sync carrying an older or equal post stays read; a newer post flips back to unread.
    apply_moments_sync(
        &location,
        &keys,
        &[MomentSyncWrite::TopItem {
            tid,
            username: "wxid_friend".into(),
            create_time: 1_790_000_500,
        }],
        &options,
    )
    .unwrap();
    assert!(
        reader(&location, &keys)
            .moment_feed_indicator()
            .unwrap()
            .unwrap()
            .is_read
    );

    let newer_tid = tid + 1;
    apply_moments_sync(
        &location,
        &keys,
        &[MomentSyncWrite::TopItem {
            tid: newer_tid,
            username: "wxid_friend2".into(),
            create_time: 1_790_000_600,
        }],
        &options,
    )
    .unwrap();
    let ind = reader(&location, &keys)
        .moment_feed_indicator()
        .unwrap()
        .unwrap();
    assert_eq!(ind.tid, newer_tid);
    assert!(!ind.is_read);
    assert_eq!(ind.last_read_time, 1_790_000_500);
}

#[test]
fn unread_notice_count_ignores_muted_and_retracted_notices() {
    let (_dir, location, keys, options) = make_profile();
    let unread_like = stage_moment_notice(
        &MomentActionGroupInput {
            id: 10,
            client_id: "c1".into(),
            current: MomentActionInput {
                from_username: "wxid_a".into(),
                kind: MOMENT_ACTION_LIKE,
                create_time: 100,
                ..Default::default()
            },
            ..Default::default()
        },
        "wxid_self",
    );
    let muted_comment = stage_moment_notice(
        &MomentActionGroupInput {
            id: 10,
            client_id: "c2".into(),
            current: MomentActionInput {
                from_username: "wxid_b".into(),
                kind: MOMENT_ACTION_COMMENT,
                create_time: 101,
                content: "muted".into(),
                comment_id: 5,
                comment_flag: MOMENT_COMMENT_FLAG_MUTED,
                ..Default::default()
            },
            ..Default::default()
        },
        "wxid_self",
    );
    let retracted_comment = stage_moment_notice(
        &MomentActionGroupInput {
            id: 10,
            client_id: "c3".into(),
            current: MomentActionInput {
                from_username: "wxid_c".into(),
                kind: MOMENT_ACTION_COMMENT,
                create_time: 102,
                content: "gone".into(),
                comment_id: 6,
                ..Default::default()
            },
            ..Default::default()
        },
        "wxid_self",
    );
    apply_moments_sync(
        &location,
        &keys,
        &[
            MomentSyncWrite::Notice(unread_like),
            MomentSyncWrite::Notice(muted_comment),
            MomentSyncWrite::Notice(retracted_comment),
            MomentSyncWrite::RetractComment {
                feed_id: 10,
                comment_id: 6,
                comment64_id: 0,
            },
        ],
        &options,
    )
    .unwrap();
    assert_eq!(
        reader(&location, &keys)
            .unread_moment_notice_count()
            .unwrap(),
        1
    );
}

#[test]
fn apply_moment_feed_read_refuses_modified_top_item_schema() {
    let (_dir, location, keys, options) = make_profile();
    let relative = crate::writer::find_database(&location, "sns.db").unwrap();
    let db = crate::writer::open_write(&location, &relative, &keys, false).unwrap();
    db.execute("ALTER TABLE SnsTopItem_1 ADD COLUMN extra INTEGER", [])
        .unwrap();
    drop(db);
    let err = apply_moment_feed_read(&location, &keys, None, &options).unwrap_err();
    assert!(matches!(err, ProfileError::UnsupportedSchema(_)));
}

#[test]
fn apply_moment_feed_read_handles_sns_db_without_top_item_table() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("wxid_partial");
    let sns_path = root.join("db_storage/sns/sns.db");
    std::fs::create_dir_all(sns_path.parent().unwrap()).unwrap();
    let db = Connection::open(&sns_path).unwrap();
    db.execute_batch(
        "CREATE TABLE SnsTimeLine(tid INTEGER PRIMARY KEY DESC, user_name TEXT, content TEXT, pack_info_buf TEXT);",
    )
    .unwrap();
    drop(db);
    let location = ProfileLocation::new(root).unwrap();
    let keys = KeyFile::empty("wxid_partial");
    let options = WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: true,
        durable_intent_id: "partial-sns".into(),
    };
    assert_eq!(
        apply_moment_feed_read(&location, &keys, Some(100), &options).unwrap(),
        MomentFeedRead::default()
    );
}
