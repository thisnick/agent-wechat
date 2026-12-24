//! Expected `status` values are written out from the official client's masks,
//! not computed from this module's constants.
use super::*;
use rusqlite::Connection;
use std::{collections::BTreeMap, fs};

struct Fixture {
    _directory: tempfile::TempDir,
    location: ProfileLocation,
    keys: KeyFile,
    options: WriteOptions,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let account = directory.path().join("account");
        let path = account.join("db_storage/session/session.db");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let database = Connection::open(path).unwrap();
        database
            .execute_batch(include_str!("layout/session.db.sql"))
            .unwrap();
        database
            .execute_batch(
                "INSERT INTO SessionTable(username,unread_count,status,summary,last_msg_type,\
                 last_timestamp,last_clear_unread_timestamp,draft)\
                 VALUES('peer',2,263175,'hello',1,100,20,'keep'),\
                 ('typed',0,NULL,NULL,3,100,20,''),\
                 ('named',0,0,'',0,100,20,''),\
                 ('empty',0,4,'',0,0,0,''),\
                 ('null',NULL,NULL,NULL,NULL,NULL,NULL,NULL);\
                 UPDATE SessionTable SET last_sender_display_name='Ann' WHERE username='named';",
            )
            .unwrap();
        Self {
            location: ProfileLocation::new(account).unwrap(),
            _directory: directory,
            keys: KeyFile {
                account_binding: "account".into(),
                databases: BTreeMap::new(),
                image_dat: None,
            },
            options: WriteOptions {
                exclusive_ownership_confirmed: true,
                allow_plaintext: true,
                durable_intent_id: "synthetic-unread-mark".into(),
            },
        }
    }

    fn mark(&self, thread: &str, unread: bool) -> bool {
        apply_thread_unread_mark(&self.location, &self.keys, thread, unread, &self.options).unwrap()
    }

    fn database(&self) -> Connection {
        Connection::open(self.location.storage.join("session/session.db")).unwrap()
    }

    fn status(&self, thread: &str) -> Option<i64> {
        self.database()
            .query_row(
                "SELECT status FROM SessionTable WHERE username=?1",
                [thread],
                |row| row.get(0),
            )
            .unwrap()
    }

    /// Every column of a row except `status`.
    fn rest(&self, thread: &str) -> Vec<rusqlite::types::Value> {
        self.database()
            .query_row(
                "SELECT * FROM SessionTable WHERE username=?1",
                [thread],
                |row| {
                    let names = row.as_ref();
                    (0..names.column_count())
                        .filter(|index| names.column_name(*index).unwrap() != "status")
                        .map(|index| row.get(index))
                        .collect()
                },
            )
            .unwrap()
    }
}

#[test]
fn the_mark_follows_the_preview_and_touches_no_other_bit_or_column() {
    let fixture = Fixture::new();
    // 263175 is 0x40407: unrelated low and high bits that must survive.
    for (thread, before, marked, cleared) in [
        ("peer", Some(263_175), 0x4_1407, 0x4_0407),
        ("typed", None, 0x1000, 0),
        ("named", Some(0), 0x1000, 0),
        ("empty", Some(4), 0x2004, 4),
        ("null", None, 0x2000, 0),
    ] {
        assert_eq!(fixture.status(thread), before);
        let rest = fixture.rest(thread);
        for (unread, status) in [(true, marked), (false, cleared)] {
            // Repeating the change leaves the same row.
            for _ in 0..2 {
                assert!(fixture.mark(thread, unread));
                assert_eq!(fixture.status(thread), Some(status), "{thread}");
            }
        }
        assert_eq!(fixture.rest(thread), rest);
    }
}

#[test]
fn a_chat_without_a_session_gets_no_row() {
    let fixture = Fixture::new();
    assert!(!fixture.mark("absent", true));
    let rows: i64 = fixture
        .database()
        .query_row("SELECT COUNT(*) FROM SessionTable", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 5);
}

#[test]
fn reading_the_chat_clears_the_mark_even_without_unread_messages() {
    let fixture = Fixture::new();
    for thread in ["typed", "peer"] {
        fixture.mark(thread, true);
        let read = mark_read_thread(
            &fixture.location,
            &fixture.keys,
            thread,
            100,
            &fixture.options,
        )
        .unwrap();
        assert_eq!(read.unread_count_after, 0);
    }
    assert_eq!(fixture.status("typed"), Some(0));
    assert_eq!(fixture.status("peer"), Some(0x4_0407));
    // An unmarked row keeps the NULL it had.
    mark_read_thread(
        &fixture.location,
        &fixture.keys,
        "null",
        100,
        &fixture.options,
    )
    .unwrap();
    assert_eq!(fixture.status("null"), None);
}

#[test]
fn threads_report_the_mark_and_the_badge_the_official_client_shows() {
    let thread = |unread: Option<i64>, status: Option<SqlValue>| Thread {
        username: "peer".into(),
        label: "Peer".into(),
        unread_count: unread,
        hidden: None,
        sort_timestamp: None,
        last_timestamp: None,
        raw_fields: status
            .into_iter()
            .map(|status| ("status".into(), status))
            .collect(),
    };
    let integer = |status: i64| Some(SqlValue::Integer(status.to_string()));
    for (unread, status, marked, badge) in [
        (Some(0), integer(0x1000), Some(true), Some(1)),
        (Some(2), integer(0x1007), Some(true), Some(3)),
        (Some(0), integer(0x2000), Some(true), Some(1)),
        (Some(2), integer(0x2000), Some(true), Some(2)),
        (Some(2), integer(0x3000), Some(false), Some(2)),
        (Some(2), integer(0x0fff), Some(false), Some(2)),
        (Some(2), Some(SqlValue::Null), Some(false), Some(2)),
        (Some(2), None, None, Some(2)),
        (None, integer(0x1000), Some(true), None),
    ] {
        let thread = thread(unread, status);
        assert_eq!(thread.marked_unread(), marked);
        assert_eq!(thread.badge_count(), badge);
    }
}

#[test]
fn unowned_profiles_and_invalid_names_are_refused() {
    let mut fixture = Fixture::new();
    let mark = |fixture: &Fixture, thread: &str| {
        apply_thread_unread_mark(
            &fixture.location,
            &fixture.keys,
            thread,
            true,
            &fixture.options,
        )
    };
    assert!(mark(&fixture, "peer\n").is_err());
    fixture.options.exclusive_ownership_confirmed = false;
    assert!(mark(&fixture, "peer").is_err());
    assert_eq!(fixture.status("peer"), Some(263_175));
}
