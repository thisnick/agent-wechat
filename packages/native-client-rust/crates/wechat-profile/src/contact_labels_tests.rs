use super::*;
use crate::writer::open_write;
use rusqlite::Connection;

fn fixture() -> (tempfile::TempDir, ProfileLocation, KeyFile, WriteOptions) {
    let directory = tempfile::tempdir().unwrap();
    let (location, keys, _) =
        initialize_profile(directory.path().join("account"), &[42; 32]).unwrap();
    let options = WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "synthetic-label-receipt".into(),
    };
    (directory, location, keys, options)
}

fn contact_db(location: &ProfileLocation, keys: &KeyFile) -> Connection {
    open_write(location, "contact/contact.db", keys, false).unwrap()
}

fn reader(location: &ProfileLocation, keys: &KeyFile) -> ProfileReader {
    ProfileReader::open(
        location.clone(),
        keys.clone(),
        ReadOptions {
            allow_plaintext: false,
            stopped_or_consistent_snapshot: true,
            ..Default::default()
        },
    )
    .unwrap()
}

/// A contact `extra_buffer` in the shape the official Linux client stored for
/// a lab contact before any label: f1, f11, f19, f30 = "" and a nested f43.
/// Written out by hand; the f43 bytes are the observed shape, counter 0x2a.
const OFFICIAL_SHAPE: &[u8] = b"\x08\x01\x58\x03\x98\x01\x00\xf2\x01\x00\xda\x02\x16\x08\x01\x12\x12\x08\x01\x10\x2a\x18\x03\x22\x02\x08\x0a\x22\x02\x08\x0b\x22\x02\x08\x0c";

fn insert_contact(db: &Connection, username: &str, extra: Option<&[u8]>) {
    db.execute(
        "INSERT INTO contact(username,local_type,flag,delete_flag,verify_flag,extra_buffer) VALUES(?1,1,3,0,0,?2)",
        params![username, extra],
    )
    .unwrap();
}

fn extra(db: &Connection, username: &str) -> Vec<u8> {
    db.query_row(
        "SELECT extra_buffer FROM contact WHERE username=?1",
        [username],
        |row| row.get(0),
    )
    .unwrap()
}

#[test]
fn label_table_is_replaced_whole_in_reply_order() {
    let (_directory, location, keys, options) = fixture();
    assert!(reader(&location, &keys)
        .contact_labels()
        .unwrap()
        .is_empty());
    let first = vec![(1, "lab-tag-a".to_string()), (2, "lab-tag-b".to_string())];
    assert!(replace_contact_labels(&location, &keys, &first, &options).unwrap());
    assert!(!replace_contact_labels(&location, &keys, &first, &options).unwrap());
    // The lab saw the server reorder after a rename: (2, b, 0), (1, a2, 1).
    let renamed = vec![(2, "lab-tag-b".to_string()), (1, "lab-tag-a2".to_string())];
    assert!(replace_contact_labels(&location, &keys, &renamed, &options).unwrap());
    let rows = reader(&location, &keys).contact_labels().unwrap();
    assert_eq!(
        rows.iter()
            .map(|l| (l.id, l.name.as_str(), l.sort_order))
            .collect::<Vec<_>>(),
        vec![(2, "lab-tag-b", 0), (1, "lab-tag-a2", 1)]
    );
    // A deleted label disappears with the next full list.
    assert!(replace_contact_labels(&location, &keys, &renamed[1..], &options).unwrap());
    assert_eq!(reader(&location, &keys).contact_labels().unwrap().len(), 1);
    assert!(replace_contact_labels(&location, &keys, &[], &options).unwrap());
    assert!(reader(&location, &keys)
        .contact_labels()
        .unwrap()
        .is_empty());
    for invalid in [
        vec![(0, "zero".to_string())],
        vec![(3, "x".to_string()), (3, "y".to_string())],
    ] {
        assert!(replace_contact_labels(&location, &keys, &invalid, &options).is_err());
    }
}

#[test]
fn label_list_is_field_thirty_and_other_fields_stay_byte_for_byte() {
    let (_directory, location, keys, options) = fixture();
    let db = contact_db(&location, &keys);
    insert_contact(&db, "peer", Some(OFFICIAL_SHAPE));
    insert_contact(&db, "bare", None);
    drop(db);
    let applied = apply_contact_label_list(&location, &keys, "peer", "1,2", &options)
        .unwrap()
        .unwrap();
    assert!(applied.changed);
    let db = contact_db(&location, &keys);
    let mut expected = OFFICIAL_SHAPE.to_vec();
    expected.splice(7..10, b"\xf2\x01\x031,2".iter().copied());
    assert_eq!(extra(&db, "peer"), expected);
    drop(db);
    // Same value again: nothing to write.
    assert!(
        !apply_contact_label_list(&location, &keys, "peer", "1,2", &options)
            .unwrap()
            .unwrap()
            .changed
    );
    // The leading empty segment the lab saw is kept verbatim.
    apply_contact_label_list(&location, &keys, "peer", ",1", &options).unwrap();
    let contact = reader(&location, &keys).contact("peer").unwrap();
    assert_eq!(contact_label_list(&contact).unwrap().as_deref(), Some(",1"));
    // No labels for a row with none saved: nothing is written.
    assert!(
        !apply_contact_label_list(&location, &keys, "bare", "", &options)
            .unwrap()
            .unwrap()
            .changed
    );
    let stored: Option<Vec<u8>> = contact_db(&location, &keys)
        .query_row(
            "SELECT extra_buffer FROM contact WHERE username='bare'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored, None);
    // A row without an extra buffer gets one holding only field 30.
    apply_contact_label_list(&location, &keys, "bare", "5", &options).unwrap();
    assert_eq!(
        extra(&contact_db(&location, &keys), "bare"),
        b"\xf2\x01\x015"
    );
    // Clearing a saved list writes the empty string.
    apply_contact_label_list(&location, &keys, "bare", "", &options).unwrap();
    assert_eq!(
        extra(&contact_db(&location, &keys), "bare"),
        b"\xf2\x01\x00"
    );
    // No row: nothing is created.
    assert!(
        apply_contact_label_list(&location, &keys, "absent", "1", &options)
            .unwrap()
            .is_none()
    );
    assert!(apply_contact_label_list(&location, &keys, "peer", "1\n2", &options).is_err());
}

#[test]
fn field_thirty_with_another_wire_type_is_refused() {
    // f30 as a varint.
    assert!(label_list_in(b"\x08\x01\xf0\x01\x05").is_err());
    assert!(with_label_list(b"\x08\x01\xf0\x01\x05", "1").is_err());
    // Repeated f30.
    assert!(label_list_in(b"\xf2\x01\x011\xf2\x01\x012").is_err());
    assert_eq!(label_list_in(b"\x08\x01").unwrap(), None);
}
