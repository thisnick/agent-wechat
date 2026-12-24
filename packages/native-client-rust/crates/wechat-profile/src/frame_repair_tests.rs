use super::*;
use crate::compression::tests::frame_without_size;

const DATABASE: &str = "message/message_0.db";

/// Every column of every message row, compressed fields by content.
type Rows = Vec<(String, Vec<rusqlite::types::Value>)>;

struct Profile {
    _dir: tempfile::TempDir,
    location: ProfileLocation,
    keys: KeyFile,
}

fn options() -> WriteOptions {
    WriteOptions {
        allow_plaintext: false,
        durable_intent_id: "intent-frame-repair-test".into(),
        exclusive_ownership_confirmed: true,
    }
}

impl Profile {
    /// An encrypted profile with `chats` chats of `rows` messages, whose
    /// fields are in the form older versions wrote.
    fn new(chats: usize, rows: i64) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (location, keys, _) = initialize_profile(dir.path().join("profile"), &[9; 32]).unwrap();
        let profile = Self {
            _dir: dir,
            location,
            keys,
        };
        for chat in 0..chats {
            let peer = format!("wxid_peer{chat}");
            let server = (chat + 1).to_string();
            let first = message(&peer, &server);
            apply_message_projection(&profile.location, &profile.keys, &first, &options()).unwrap();
        }
        let mut messages = profile.open();
        let tx = messages.transaction().unwrap();
        for name in message_tables(&tx, "", usize::MAX).unwrap() {
            // The first row stays as today's writer saved it.
            for id in 2..=rows {
                let content = format!("<msg>message {id} in {name}</msg>");
                tx.execute(
                    &format!(
                        "INSERT INTO {name}(local_id,server_id,local_type,sort_seq,real_sender_id,\
                         create_time,status,upload_status,download_status,server_seq,origin_source,\
                         source,message_content,compress_content,packed_info_data,\
                         WCDB_CT_message_content,WCDB_CT_source) \
                         VALUES(?1,?1+1000,1,?1,1,?1,3,0,0,?1,2,?2,?3,'',x'5800',4,4)"
                    ),
                    params![
                        id,
                        frame_without_size(b"<msgsource/>"),
                        frame_without_size(content.as_bytes())
                    ],
                )
                .unwrap();
            }
        }
        tx.commit().unwrap();
        profile
    }

    fn open(&self) -> Connection {
        open_write(&self.location, DATABASE, &self.keys, false).unwrap()
    }

    fn pass(&self, from: Option<&CompressedFieldPosition>) -> CompressedFieldRepair {
        apply_compressed_field_sizes(&self.location, &self.keys, from, &options()).unwrap()
    }

    /// Run passes until the end. Returns their total and count.
    fn repair(&self) -> (CompressedFieldRepair, usize) {
        let mut total = CompressedFieldRepair::default();
        for passes in 1..100 {
            let pass = self.pass(total.next.as_ref());
            total.repaired += pass.repaired;
            total.unreadable += pass.unreadable;
            total.unknown_tables += pass.unknown_tables;
            total.skipped_databases += pass.skipped_databases;
            total.next = pass.next;
            if total.next.is_none() {
                return (total, passes);
            }
        }
        panic!("the repair doesn't end");
    }

    /// All rows by content, and how many fields lack their size.
    fn rows(&self) -> (Rows, usize) {
        let messages = self.open();
        let (mut found, mut without_size) = (Vec::new(), 0);
        for name in message_tables(&messages, "", usize::MAX).unwrap() {
            let sql = format!(
                "SELECT {} FROM {name} ORDER BY local_id",
                MESSAGE_COLUMNS.join(",")
            );
            let mut statement = messages.prepare(&sql).unwrap();
            let mut rows = statement.query([]).unwrap();
            while let Some(row) = rows.next().unwrap() {
                let mut values = Vec::new();
                for (index, column) in MESSAGE_COLUMNS.iter().enumerate() {
                    let mut value: rusqlite::types::Value = row.get(index).unwrap();
                    if let rusqlite::types::Value::Blob(bytes) = &mut value {
                        if COMPRESSIBLE.iter().any(|(name, _)| name == column) {
                            without_size += usize::from(lacks_size(bytes));
                            *bytes = decompress(bytes).unwrap_or_else(|| bytes.clone());
                        }
                    }
                    values.push(value);
                }
                found.push((name.clone(), values));
            }
        }
        (found, without_size)
    }
}

fn first_table(messages: &Connection) -> String {
    message_tables(messages, "", 1).unwrap().remove(0)
}

fn message(peer: &str, server: &str) -> MessageProjection {
    let mut fields = RawFields::from([
        (
            "message_content".into(),
            compressed_profile_field(b"first").unwrap(),
        ),
        (
            "source".into(),
            compressed_profile_field(b"<msgsource/>").unwrap(),
        ),
        ("compress_content".into(), SqlValue::Text(String::new())),
    ]);
    for (key, value) in [
        ("local_type", 1),
        ("sort_seq", 1),
        ("create_time", 1),
        ("status", 3),
        ("upload_status", 0),
        ("download_status", 0),
        ("server_seq", 10),
        ("origin_source", 2),
        ("WCDB_CT_message_content", 4),
        ("WCDB_CT_source", 4),
    ] {
        fields.insert(key.into(), SqlValue::Integer(value.to_string()));
    }
    MessageProjection {
        peer: peer.into(),
        sender: peer.into(),
        from: peer.into(),
        to: "wxid_self".into(),
        server_message_id: server.into(),
        fields,
        packed_other_fields: vec![88, 0],
    }
}

#[test]
fn a_repair_adds_every_size_and_changes_nothing_else() {
    // More fields than one pass saves, in more than one table.
    let rows = FIELDS_SAVED as i64 / 2;
    let profile = Profile::new(3, rows);
    let fields = 3 * (rows as usize - 1) * 2;
    let (before, without_size) = profile.rows();
    assert_eq!(without_size, fields);

    let (total, passes) = profile.repair();
    assert_eq!((total.repaired, total.unreadable), (fields, 0));
    assert!(passes >= fields / FIELDS_SAVED, "{passes} passes");
    let (after, without_size) = profile.rows();
    assert_eq!(without_size, 0);
    assert_eq!(after, before);

    let (again, _) = profile.repair();
    assert_eq!(again, CompressedFieldRepair::default());
}

#[test]
fn an_interrupted_repair_starts_again_and_skips_what_is_done() {
    let rows = FIELDS_SAVED as i64;
    let profile = Profile::new(1, rows);
    let (before, fields) = profile.rows();
    let first = profile.pass(None);
    assert!(first.next.is_some());
    assert!(first.repaired > 0 && first.repaired < fields);
    assert_eq!(profile.rows().1, fields - first.repaired);

    // The position is lost with the process.
    let (rest, _) = profile.repair();
    assert_eq!(rest.repaired, fields - first.repaired);
    assert_eq!(profile.rows(), (before, 0));
}

#[test]
fn fields_that_cannot_be_read_and_unmarked_ones_stay_as_they_are() {
    let profile = Profile::new(1, 5);
    let messages = profile.open();
    let table = first_table(&messages);
    let mut cut = frame_without_size(&b"synthetic message ".repeat(20));
    cut.pop();
    let plain = frame_without_size(b"not marked as compressed");
    for (id, state, bytes) in [(2, 4, &cut), (3, 0, &plain)] {
        messages
            .execute(
                &format!(
                    "UPDATE {table} SET message_content=?2,WCDB_CT_message_content=?3 \
                     WHERE local_id=?1"
                ),
                params![id, bytes, state],
            )
            .unwrap();
    }
    let (total, _) = profile.repair();
    // Rows 2 to 5 have two fields each, of which these two aren't repaired.
    assert_eq!((total.repaired, total.unreadable), (6, 1));
    for (id, bytes) in [(2, &cut), (3, &plain)] {
        let sql = format!("SELECT message_content FROM {table} WHERE local_id=?1");
        let stored: Vec<u8> = messages.query_row(&sql, [id], |r| r.get(0)).unwrap();
        assert_eq!(&stored, bytes, "row {id}");
    }
}

#[test]
fn a_field_changed_meanwhile_keeps_its_new_value() {
    let profile = Profile::new(1, 2);
    let mut messages = profile.open();
    let table = first_table(&messages);
    let old = frame_without_size(b"<msgsource/>");
    let repair = |old: Vec<u8>| Repair {
        local_id: 2,
        field: 1,
        new: with_size(&old).unwrap(),
        old,
    };
    let mut pass = CompressedFieldRepair::default();
    let stale = vec![(table.clone(), vec![repair(frame_without_size(b"earlier"))])];
    save(&mut messages, &stale, &mut pass).unwrap();
    assert_eq!(pass.repaired, 0);
    let current = vec![(table, vec![repair(old)])];
    save(&mut messages, &current, &mut pass).unwrap();
    assert_eq!(pass.repaired, 1);
}

#[test]
fn a_table_with_an_unknown_layout_is_left_alone() {
    let profile = Profile::new(2, 3);
    let messages = profile.open();
    let table = first_table(&messages);
    let extra = format!("ALTER TABLE {table} ADD COLUMN later INTEGER");
    messages.execute_batch(&extra).unwrap();
    let (total, _) = profile.repair();
    assert_eq!((total.repaired, total.unknown_tables), (4, 1));
}

#[test]
fn a_pass_reads_a_bounded_number_of_chats() {
    let profile = Profile::new(1, 1);
    let messages = profile.open();
    let layout: String = messages
        .query_row(
            "SELECT sql FROM sqlite_master WHERE name=?1",
            [first_table(&messages)],
            |row| row.get(0),
        )
        .unwrap();
    let first = first_table(&messages);
    let chats = 2 * ROWS_READ / ROWS_PER_TABLE;
    let empty: String = (0..chats)
        .map(|chat| layout.replace(&first, &format!("Msg_{chat:032x}")) + ";")
        .collect();
    messages.execute_batch(&empty).unwrap();
    let (total, passes) = profile.repair();
    assert_eq!((total.repaired, total.unknown_tables), (0, 0));
    assert_eq!(passes, 3);
}

#[test]
fn every_message_database_is_repaired_and_one_without_a_key_is_skipped() {
    let mut profile = Profile::new(1, 3);
    let second = "message/message_1.db";
    let folder = profile.location.root().join("db_storage/message");
    profile
        .open()
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .unwrap();
    fs::copy(folder.join("message_0.db"), folder.join("message_1.db")).unwrap();
    fs::copy(folder.join("message_0.db"), folder.join("biz_message_0.db")).unwrap();
    let databases = &mut profile.keys.databases;
    let key = databases[DATABASE].clone();
    databases.insert(second.into(), key);
    let (total, _) = profile.repair();
    // Two fields of two rows in each of the two databases that open.
    assert_eq!((total.repaired, total.skipped_databases), (8, 1));
}

#[test]
fn a_table_with_a_trigger_is_left_alone() {
    let profile = Profile::new(1, 3);
    let messages = profile.open();
    let table = first_table(&messages);
    let trigger = format!("CREATE TRIGGER later AFTER UPDATE ON {table} BEGIN SELECT 1; END");
    messages.execute_batch(&trigger).unwrap();
    let (total, _) = profile.repair();
    assert_eq!((total.repaired, total.unknown_tables), (0, 1));
}
