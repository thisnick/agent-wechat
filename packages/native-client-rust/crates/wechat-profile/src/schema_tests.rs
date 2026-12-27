use super::*;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

/// A message database with one table for each chat, reduced to the columns
/// that the official client's four indexes need.
fn message_database(chats: usize) -> Connection {
    let db = Connection::open_in_memory().unwrap();
    for chat in 0..chats {
        let table = format!("Msg_{chat:032x}");
        db.execute_batch(&format!(
            "CREATE TABLE {table}(local_id INTEGER PRIMARY KEY AUTOINCREMENT,server_id INTEGER,\
             local_type INTEGER,sort_seq INTEGER,real_sender_id INTEGER);
             CREATE INDEX {table}_SENDERID ON {table}(real_sender_id);
             CREATE INDEX {table}_SERVERID ON {table}(server_id);
             CREATE INDEX {table}_SORTSEQ ON {table}(sort_seq);
             CREATE INDEX {table}_TYPE_SEQ ON {table}(local_type,sort_seq);"
        ))
        .unwrap();
    }
    db
}

/// SQLite's own count of the work `run` did, in hundreds of instructions.
fn work(db: &Connection, run: impl FnOnce(&Connection)) -> u64 {
    let steps = Arc::new(AtomicU64::new(0));
    let counted = steps.clone();
    db.progress_handler(
        100,
        Some(move || {
            counted.fetch_add(1, Ordering::Relaxed);
            false
        }),
    );
    run(db);
    db.progress_handler(0, None::<fn() -> bool>);
    steps.load(Ordering::Relaxed)
}

/// Checking a message database once cost the square of its number of chats.
#[test]
fn a_schema_check_reads_each_definition_once() {
    let inspected = |chats| {
        work(&message_database(chats), |db| {
            let report = inspect(db, "message/message_0.db").unwrap();
            assert_eq!(report.tables.len(), chats + 1);
        })
    };
    let (some, many) = (inspected(200), inspected(800));
    assert!(
        many < some * 6,
        "checking 4 times as many chats took {many} steps, not about 4 times {some}"
    );
}

#[test]
fn a_table_check_finds_its_indexes_and_triggers() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE first(id INTEGER PRIMARY KEY,name TEXT UNIQUE,kind INTEGER);
         CREATE INDEX first_kind ON first(kind) WHERE kind>0;
         CREATE TRIGGER b_first AFTER INSERT ON first BEGIN SELECT 1; END;
         CREATE TRIGGER a_first AFTER DELETE ON first BEGIN SELECT 2; END;
         CREATE TABLE second(id INTEGER);
         CREATE INDEX second_id ON second(id);
         CREATE TRIGGER c_second AFTER INSERT ON second BEGIN SELECT 3; END;",
    )
    .unwrap();
    let whole = inspect(&db, "test").unwrap();
    let named = inspect_named_table(&db, "first").unwrap().unwrap();
    for first in [&named, &whole.tables[0]] {
        assert_eq!(first.name, "first");
        let indexes: Vec<_> = first
            .indexes
            .iter()
            .map(|index| (index.name.as_str(), index.definition.as_deref()))
            .collect();
        assert_eq!(
            indexes,
            [
                (
                    "first_kind",
                    Some("CREATE INDEX first_kind ON first(kind) WHERE kind>0")
                ),
                // SQLite makes this one for UNIQUE, without a definition.
                ("sqlite_autoindex_first_1", None),
            ]
        );
        let triggers: Vec<_> = first
            .triggers
            .iter()
            .map(|(name, definition)| (name.as_str(), definition.as_deref()))
            .collect();
        assert_eq!(
            triggers,
            [
                (
                    "a_first",
                    Some("CREATE TRIGGER a_first AFTER DELETE ON first BEGIN SELECT 2; END")
                ),
                (
                    "b_first",
                    Some("CREATE TRIGGER b_first AFTER INSERT ON first BEGIN SELECT 1; END")
                ),
            ]
        );
    }
    assert_eq!(whole.tables[1].triggers.len(), 1);
    assert!(inspect_named_table(&db, "third").unwrap().is_none());
}
