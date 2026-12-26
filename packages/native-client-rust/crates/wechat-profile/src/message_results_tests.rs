use super::*;

// Every byte string here is written out by hand from the official client's
// field layout: `2a` starts the transcript and `32` the translation.

/// Endpoints, a transcript, field 11, a group mark and a field nobody knows.
const FULL: &[u8] = b"\x08\x07\x10\x09\x2a\x09\x08\x02\x12\x05hello\x58\x00\
    \x6a\x04\x08\x01\x10\x01\x9a\x06\x03new";
/// What a new text or voice row holds.
const PLAIN: &[u8] = b"\x08\x07\x10\x09\x58\x00";

#[test]
fn official_values_are_read() {
    let done = |text: &str| Some(SavedTranscript::Done(text.into()));
    assert_eq!(transcript(FULL).unwrap(), done("hello"));
    assert_eq!(transcript(PLAIN).unwrap(), None);
    assert_eq!(transcript(b"").unwrap(), None);
    // Failed, cancelled, and a text whose status says nothing.
    let failed = transcript(b"\x2a\x04\x08\x03\x12\x00").unwrap();
    assert_eq!(failed, Some(SavedTranscript::Failed));
    assert_eq!(transcript(b"\x2a\x04\x08\x00\x12\x00").unwrap(), None);
    assert_eq!(transcript(b"\x2a\x04\x12\x02hi").unwrap(), done("hi"));

    let saved = translation(b"\x32\x0d\x08\x01\x1a\x05salut\x2a\x02fr").unwrap();
    let expected = SavedTranslation {
        text: "salut".into(),
        language: "fr".into(),
    };
    assert_eq!(saved, Some(expected));
    // Cancelled, and asked for without a result.
    assert_eq!(
        translation(b"\x32\x08\x08\x01\x1a\x00\x2a\x02fr").unwrap(),
        None
    );
    assert_eq!(translation(b"\x32\x02\x08\x01").unwrap(), None);
}

#[test]
fn a_result_is_written_as_the_official_client_writes_it() {
    let write = |packed: &[u8], result| updated(packed, result).unwrap();
    assert_eq!(
        write(PLAIN, MessageResult::Transcript("hello")),
        b"\x08\x07\x10\x09\x2a\x09\x08\x02\x12\x05hello\x58\x00"
    );
    assert_eq!(
        write(PLAIN, MessageResult::TranscriptFailed),
        b"\x08\x07\x10\x09\x2a\x04\x08\x03\x12\x00\x58\x00"
    );
    let french = MessageResult::Translation {
        text: "salut",
        language: "fr",
    };
    let translated = b"\x08\x07\x10\x09\x32\x0d\x08\x01\x1a\x05salut\x2a\x02fr\x58\x00";
    assert_eq!(write(PLAIN, french), translated);
    assert_eq!(
        write(PLAIN, MessageResult::TranslationFailed),
        b"\x08\x07\x10\x09\x32\x02\x08\x01\x58\x00"
    );
    // The language and the mark stay when the text is emptied.
    assert_eq!(
        write(translated, MessageResult::TranslationCleared),
        b"\x08\x07\x10\x09\x32\x08\x08\x01\x1a\x00\x2a\x02fr\x58\x00"
    );
    assert_eq!(write(b"", french), &translated[4..19]);
}

#[test]
fn everything_else_in_the_column_is_kept_byte_for_byte() {
    let german = MessageResult::Translation {
        text: "hallo",
        language: "de",
    };
    let written = updated(FULL, german).unwrap();
    assert_eq!(&written[..15], &FULL[..15]);
    assert_eq!(&written[15..30], b"\x32\x0d\x08\x01\x1a\x05hallo\x2a\x02de");
    assert_eq!(&written[30..], &FULL[15..]);

    // Inside the two values as well: unused text fields, an unknown field, a
    // second flag, and numbers and lengths written longer than needed.
    let odd = b"\x10\x89\x00\x32\x16\x08\x82\x00\x12\x01a\x1a\x03old\x22\x01b\x2a\x02fr\x9a\x06\x01x\x08\x07";
    let written = updated(odd, german).unwrap();
    assert_eq!(
        written,
        b"\x10\x89\x00\x32\x17\x08\x03\x12\x01a\x1a\x05hallo\x22\x01b\x2a\x02de\x9a\x06\x01x\x08\x07"
    );
}

#[test]
fn a_failure_never_replaces_a_result() {
    assert_eq!(
        updated(FULL, MessageResult::TranscriptFailed).unwrap(),
        FULL
    );
    let translated = b"\x32\x0d\x08\x01\x1a\x05salut\x2a\x02fr";
    let failed = updated(translated, MessageResult::TranslationFailed).unwrap();
    assert_eq!(failed, translated);
    // Nothing to clear.
    let cleared = updated(PLAIN, MessageResult::TranslationCleared).unwrap();
    assert_eq!(cleared, PLAIN);
}

#[test]
fn a_column_that_cannot_be_read_is_not_changed() {
    for damaged in [
        b"\x28\x01".as_slice(),             // a number where the transcript is
        b"\x2a\x05\x08\x02".as_slice(),     // a length past the end
        b"\x2a\x02\x10\x01".as_slice(),     // a number where its text is
        b"\x2a\x03\x12\x01\xff".as_slice(), // text that is not UTF-8
    ] {
        assert!(updated(damaged, MessageResult::TranscriptFailed).is_err());
        assert!(transcript(damaged).is_err());
    }
}

#[test]
fn a_recalled_message_keeps_only_the_other_fields() {
    let mut packed = FULL.to_vec();
    packed.extend_from_slice(b"\x32\x02\x08\x01\x42\x02\x38\x01");
    let expected = [&FULL[..4], &FULL[15..]].concat();
    assert_eq!(without_results(&packed).unwrap(), expected);
}

#[test]
fn a_field_written_in_parts_is_merged_and_written_once() {
    // The transcript in two parts, as protobuf allows, around another field.
    let parts = b"\x2a\x04\x08\x03\x12\x00\x58\x00\x2a\x04\x12\x02hi";
    assert_eq!(
        transcript(parts).unwrap(),
        Some(SavedTranscript::Done("hi".into()))
    );
    assert_eq!(
        updated(parts, MessageResult::Transcript("hello")).unwrap(),
        b"\x2a\x09\x08\x02\x12\x05hello\x58\x00"
    );
}

#[test]
fn an_empty_text_and_one_too_long_to_read_back_are_refused() {
    let french = |text| MessageResult::Translation {
        text,
        language: "fr",
    };
    for empty in [MessageResult::Transcript(""), french("")] {
        assert!(matches!(
            updated(FULL, empty),
            Err(ProfileError::InvalidMetadata)
        ));
    }
    let long = "a".repeat(MAX_PROTO_BYTES);
    for long in [MessageResult::Transcript(&long), french(&long)] {
        assert!(matches!(
            updated(PLAIN, long),
            Err(ProfileError::ResourceLimit)
        ));
    }
}

const TABLE: &str = "Msg_0123456789abcdef0123456789abcdef";

struct Profile {
    directory: tempfile::TempDir,
    location: ProfileLocation,
    keys: KeyFile,
    options: WriteOptions,
}

impl Profile {
    /// A plain message database with one row per entry: its type and column.
    fn new(rows: &[(i64, Option<&[u8]>)]) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let folder = directory.path().join("account/db_storage/message");
        std::fs::create_dir_all(&folder).unwrap();
        let db = rusqlite::Connection::open(folder.join("message_0.db")).unwrap();
        db.execute_batch(include_str!("layout/message_0.db.sql"))
            .unwrap();
        db.execute_batch(
            &include_str!("layout/conversation.sql").replace("__MESSAGE_TABLE__", TABLE),
        )
        .unwrap();
        for (kind, packed) in rows {
            db.execute(
                &format!(
                    "INSERT INTO {TABLE}(server_id,local_type,packed_info_data) VALUES(7,?1,?2)"
                ),
                rusqlite::params![kind, packed],
            )
            .unwrap();
        }
        let location = ProfileLocation::new(directory.path().join("account")).unwrap();
        Self {
            directory,
            location,
            keys: KeyFile::empty("account"),
            options: WriteOptions {
                exclusive_ownership_confirmed: true,
                allow_plaintext: true,
                durable_intent_id: "synthetic".into(),
            },
        }
    }

    fn apply(&self, local_id: i64, result: MessageResult<'_>) -> Result<bool> {
        let source = SourceMessageId {
            database: "message/message_0.db".into(),
            table: TABLE.into(),
            local_id: local_id.to_string(),
        };
        apply_message_result(&self.location, &self.keys, &source, result, &self.options)
    }

    fn row(&self, local_id: i64) -> Vec<rusqlite::types::Value> {
        let path = "account/db_storage/message/message_0.db";
        rusqlite::Connection::open(self.directory.path().join(path))
            .unwrap()
            .query_row(
                &format!("SELECT * FROM {TABLE} WHERE local_id=?1"),
                [local_id],
                |row| (0..17).map(|column| row.get(column)).collect(),
            )
            .unwrap()
    }
}

#[test]
fn only_the_one_column_of_the_one_row_changes() {
    let profile = Profile::new(&[(34, Some(PLAIN)), (34, None), (RECALLED, Some(PLAIN))]);
    let before: Vec<_> = (1..=3).map(|id| profile.row(id)).collect();
    let hello = MessageResult::Transcript("hello");
    assert!(profile.apply(1, hello).unwrap());
    // Again, as after a lost answer.
    assert!(profile.apply(1, hello).unwrap());
    assert!(profile.apply(2, hello).unwrap());
    let written = |packed: &[u8]| rusqlite::types::Value::Blob(packed.to_vec());
    let expected = [
        written(b"\x08\x07\x10\x09\x2a\x09\x08\x02\x12\x05hello\x58\x00"),
        written(b"\x2a\x09\x08\x02\x12\x05hello"),
    ];
    for (index, packed) in expected.into_iter().enumerate() {
        let mut row = before[index].clone();
        let column = crate::writer::MESSAGE_COLUMNS
            .iter()
            .position(|name| *name == "packed_info_data")
            .unwrap();
        row[column] = packed;
        assert_eq!(profile.row(index as i64 + 1), row);
    }
    // A recalled message and a missing one take no result.
    assert!(!profile.apply(3, hello).unwrap());
    assert_eq!(profile.row(3), before[2]);
    assert!(!profile.apply(4, hello).unwrap());
}

/// SQLite lets text stand in the column, and the reader takes it.
#[test]
fn a_column_stored_as_text_takes_a_result() {
    let profile = Profile::new(&[(34, None), (34, None)]);
    let path = "account/db_storage/message/message_0.db";
    let db = rusqlite::Connection::open(profile.directory.path().join(path)).unwrap();
    let set = format!("UPDATE {TABLE} SET packed_info_data=?2 WHERE local_id=?1");
    db.execute(&set, rusqlite::params![1, ""]).unwrap();
    db.execute(&set, rusqlite::params![2, 7]).unwrap();
    let hello = MessageResult::Transcript("hello");
    assert!(profile.apply(1, hello).unwrap());
    let written = Value::Blob(b"\x2a\x09\x08\x02\x12\x05hello".to_vec());
    assert!(profile.row(1).contains(&written));
    // A number is nothing this build knows.
    let before = profile.row(2);
    assert!(profile.apply(2, hello).is_err());
    assert_eq!(profile.row(2), before);
}

#[test]
fn a_result_saved_meanwhile_is_kept() {
    let profile = Profile::new(&[(34, Some(PLAIN))]);
    let path = "account/db_storage/message/message_0.db";
    let mut other = rusqlite::Connection::open(profile.directory.path().join(path)).unwrap();
    let writing = other
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    std::thread::scope(|scope| {
        let saving = scope.spawn(|| profile.apply(1, MessageResult::Transcript("hello")));
        // Another writer has the row and adds a translation before it lets go.
        writing
            .execute(
                &format!("UPDATE {TABLE} SET packed_info_data=?1 WHERE local_id=1"),
                [b"\x08\x07\x10\x09\x32\x0d\x08\x01\x1a\x05salut\x2a\x02fr\x58\x00".as_slice()],
            )
            .unwrap();
        writing.commit().unwrap();
        assert!(saving.join().unwrap().unwrap());
    });
    let column = crate::writer::MESSAGE_COLUMNS
        .iter()
        .position(|name| *name == "packed_info_data")
        .unwrap();
    assert_eq!(
        profile.row(1)[column],
        rusqlite::types::Value::Blob(
            b"\x08\x07\x10\x09\x2a\x09\x08\x02\x12\x05hello\x32\x0d\x08\x01\x1a\x05salut\x2a\x02fr\x58\x00"
                .to_vec()
        )
    );
}
