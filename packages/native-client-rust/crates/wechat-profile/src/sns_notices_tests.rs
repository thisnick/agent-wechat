//! Marking Moments interaction notices read in `sns/sns.db`.
use super::*;
use crate::{initialize_profile, ProfileLocation, ProfileReader, ReadOptions, WriteOptions};
use rusqlite::Connection;
use std::collections::BTreeMap;

const BIG: u64 = 1 << 63;
const OWN: &str = "wxid_sample_self";

fn profile() -> (
    tempfile::TempDir,
    ProfileLocation,
    crate::KeyFile,
    WriteOptions,
) {
    let temp = tempfile::tempdir().unwrap();
    let (location, keys, _) = initialize_profile(temp.path().join("profile"), &[7; 32]).unwrap();
    let options = WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "moments-notices-read-fixture".into(),
    };
    (temp, location, keys, options)
}

fn reader(location: &ProfileLocation, keys: &crate::KeyFile) -> ProfileReader {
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

fn sql<T>(
    location: &ProfileLocation,
    keys: &crate::KeyFile,
    run: impl FnOnce(&Connection) -> rusqlite::Result<T>,
) -> T {
    let relative = crate::writer::find_database(location, "sns.db").unwrap();
    let db = crate::writer::open_write(location, &relative, keys, false).unwrap();
    run(&db).unwrap()
}

fn notice(client_id: &str, create_time: u32) -> MomentSyncWrite {
    let mut staged = stage_moment_notice(
        &MomentActionGroupInput {
            id: BIG + 1,
            client_id: client_id.into(),
            current: MomentActionInput {
                from_username: "wxid_friend".into(),
                to_username: OWN.into(),
                from_nickname: "Friend".into(),
                to_nickname: "Self".into(),
                kind: MOMENT_ACTION_COMMENT,
                create_time,
                content: "nice".into(),
                comment_id: 12,
                ..Default::default()
            },
            ..Default::default()
        },
        OWN,
    );
    staged.create_time = create_time;
    MomentSyncWrite::Notice(staged)
}

#[test]
fn missing_sns_database_and_missing_or_empty_table_are_safe_noops() {
    // Missing sns.db: returns zeroed result and does not create sns.db.
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("account");
    std::fs::create_dir_all(root.join("db_storage")).unwrap();
    let location = ProfileLocation::new(root.clone()).unwrap();
    let keys = crate::KeyFile {
        account_binding: "account".into(),
        databases: BTreeMap::new(),
        image_dat: None,
    };
    let options = WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: true,
        durable_intent_id: "missing-sns-db".into(),
    };
    assert_eq!(
        apply_moment_notices_read(&location, &keys, None, &options).unwrap(),
        MomentNoticesRead::default()
    );
    assert!(!root.join("db_storage/sns/sns.db").exists());

    // Existing sns.db without SnsMessage_tmp3 table: returns zeroed result.
    let sns_path = root.join("db_storage/sns/sns.db");
    std::fs::create_dir_all(sns_path.parent().unwrap()).unwrap();
    let db = Connection::open(&sns_path).unwrap();
    db.execute_batch(
        "CREATE TABLE SnsTimeLine(tid INTEGER PRIMARY KEY DESC, user_name TEXT, content TEXT, pack_info_buf TEXT);",
    )
    .unwrap();
    drop(db);
    assert_eq!(
        apply_moment_notices_read(&location, &keys, Some(100), &options).unwrap(),
        MomentNoticesRead::default()
    );

    // Encrypted initialized profile with empty SnsMessage_tmp3 table.
    let (_temp, location, keys, options) = profile();
    assert_eq!(
        apply_moment_notices_read(&location, &keys, None, &options).unwrap(),
        MomentNoticesRead::default()
    );
}

#[test]
fn partial_cutoff_full_clear_zero_cutoff_and_idempotent_repeat() {
    let (_temp, location, keys, options) = profile();
    apply_moments_sync(
        &location,
        &keys,
        &[notice("a", 10), notice("b", 20), notice("c", 30)],
        &options,
    )
    .unwrap();

    // Partial cutoff marks <= 20 read and leaves 30 unread.
    let partial = apply_moment_notices_read(&location, &keys, Some(20), &options).unwrap();
    assert_eq!(
        partial,
        MomentNoticesRead {
            updated: 2,
            max_create_time: 30,
        }
    );
    let unread = reader(&location, &keys)
        .moment_notices(None, 10, true)
        .unwrap();
    assert_eq!(
        unread.iter().map(|n| n.create_time).collect::<Vec<_>>(),
        [30]
    );

    // Repeating the same cutoff updates nothing.
    let repeat_partial = apply_moment_notices_read(&location, &keys, Some(20), &options).unwrap();
    assert_eq!(
        repeat_partial,
        MomentNoticesRead {
            updated: 0,
            max_create_time: 30,
        }
    );

    // Cutoff 0 marks all remaining unread rows read.
    let all_zero = apply_moment_notices_read(&location, &keys, Some(0), &options).unwrap();
    assert_eq!(
        all_zero,
        MomentNoticesRead {
            updated: 1,
            max_create_time: 30,
        }
    );
    assert!(reader(&location, &keys)
        .moment_notices(None, 10, true)
        .unwrap()
        .is_empty());

    // Local full mark-read (None) on already-read rows is idempotent and still
    // reports the highest stored create_time.
    let repeat_full = apply_moment_notices_read(&location, &keys, None, &options).unwrap();
    assert_eq!(
        repeat_full,
        MomentNoticesRead {
            updated: 0,
            max_create_time: 30,
        }
    );
}

#[test]
fn nullable_columns_and_unsafe_schema_or_ownership_are_handled_safely() {
    let (_temp, location, keys, mut options) = profile();
    sql(&location, &keys, |db| {
        db.execute_batch(
            "INSERT INTO SnsMessage_tmp3(create_time,is_unread) VALUES(NULL,1),(10,NULL),(25,1);",
        )
    });
    // Positive cutoff leaves the NULL create_time row and NULL is_unread row untouched.
    let partial = apply_moment_notices_read(&location, &keys, Some(20), &options).unwrap();
    assert_eq!(
        partial,
        MomentNoticesRead {
            updated: 0,
            max_create_time: 25,
        }
    );
    // Full clear marks both unread rows (NULL create_time and 25) read, leaving NULL is_unread untouched.
    let full = apply_moment_notices_read(&location, &keys, None, &options).unwrap();
    assert_eq!(
        full,
        MomentNoticesRead {
            updated: 2,
            max_create_time: 25,
        }
    );
    let states: Vec<(Option<i64>, Option<i64>)> = sql(&location, &keys, |db| {
        let mut q =
            db.prepare("SELECT create_time,is_unread FROM SnsMessage_tmp3 ORDER BY local_id")?;
        let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect();
        rows
    });
    assert_eq!(
        states,
        [(None, Some(0)), (Some(10), None), (Some(25), Some(0))]
    );

    // Unowned writes and mismatched account bindings are rejected.
    options.exclusive_ownership_confirmed = false;
    assert!(apply_moment_notices_read(&location, &keys, None, &options).is_err());
    options.exclusive_ownership_confirmed = true;
    let mut wrong_keys = keys.clone();
    wrong_keys.account_binding = "other".into();
    assert!(apply_moment_notices_read(&location, &wrong_keys, None, &options).is_err());

    // Unexpected triggers on SnsMessage_tmp3 fail closed.
    sql(&location, &keys, |db| {
        db.execute_batch(
            "CREATE TRIGGER unexpected AFTER UPDATE ON SnsMessage_tmp3 BEGIN SELECT 1; END;",
        )
    });
    assert!(matches!(
        apply_moment_notices_read(&location, &keys, None, &options),
        Err(ProfileError::UnsupportedSchema(_))
    ));
}
