//! WeChat can deliver a message again after the official client changed what it
//! keeps with the row, such as a saved transcript or translation.
use super::encrypted_roundtrip::{add, state};
use super::*;
use wechat_protocol::{protobuf as p, wire::SyncBatch};

const GROUP_PHOTO: &str = "<msg><img aeskey=\"00112233445566778899aabbccddeeff\" length=\"1\"/>\
    <extcommoninfo><groupinfo><type>1</type><id>0123456789abcdef0123456789abcdef</id>\
    <count>2</count></groupinfo></extcommoninfo></msg>";
const VOICE: &str = "<msg><voicemsg endflag=\"1\" length=\"12\" voicelength=\"1000\" \
    voiceformat=\"4\" clientmsgid=\"synthetic\" fromusername=\"peer\"/></msg>";
const QUOTE: &str = "<msg><appmsg><title>Reply</title><type>57</type><refermsg><type>1</type>\
    <svrid>9</svrid><content>Quoted</content></refermsg></appmsg></msg>";

/// What the official client adds to `packed_info_data`, written out by hand
/// from its field layout: the type of message, a label and the bytes.
const SAVED: &[(u32, &str, &[u8])] = &[
    (34, "transcript", b"\x2a\x09\x08\x02\x12\x05hello"),
    (34, "failed transcript", b"\x2a\x04\x08\x03\x12\x00"),
    (
        34,
        "translated transcript",
        b"\x2a\x09\x08\x02\x12\x05hello\x32\x0d\x08\x01\x1a\x05salut\x2a\x02fr",
    ),
    (1, "translation", b"\x32\x0d\x08\x01\x1a\x05salut\x2a\x02fr"),
    (
        1,
        "cancelled translation",
        b"\x32\x08\x08\x01\x1a\x00\x2a\x02fr",
    ),
    (
        49,
        "translated reply",
        b"\x32\x0d\x08\x01\x1a\x05salut\x2a\x02fr",
    ),
    (3, "image details", b"\x1a\x04\x08\x01\x10\x01"),
    (1, "unknown field", b"\x9a\x06\x03new"),
];

fn message_db(core: &Core) -> rusqlite::Connection {
    let (location, _) = core.profile_location_keys("one").unwrap();
    let path = location.root().join("db_storage/message/message_0.db");
    let db = rusqlite::Connection::open(path).unwrap();
    let password = &state().database_password;
    assert_eq!(
        unsafe { rusqlite::ffi::sqlite3_key(db.handle(), password.as_ptr().cast(), 32) },
        0
    );
    db.execute_batch(
        "PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;",
    )
    .unwrap();
    db
}

fn table() -> String {
    use md5::{Digest, Md5};
    format!("Msg_{:x}", Md5::digest(b"peer"))
}

/// Every column of the row, to show that nothing in it changed.
fn row(core: &Core, server: u64) -> Vec<rusqlite::types::Value> {
    let sql = format!("SELECT * FROM {} WHERE server_id=?1", table());
    message_db(core)
        .query_row(&sql, [server as i64], |row| {
            (0..17).map(|column| row.get(column)).collect()
        })
        .unwrap()
}

fn set_packed(core: &Core, server: u64, packed: Option<&[u8]>) {
    let sql = format!(
        "UPDATE {} SET packed_info_data=?2 WHERE server_id=?1",
        table()
    );
    let changed = message_db(core)
        .execute(&sql, rusqlite::params![server as i64, packed])
        .unwrap();
    assert_eq!(changed, 1);
}

fn packed(core: &Core, server: u64) -> Vec<u8> {
    let sql = format!(
        "SELECT packed_info_data FROM {} WHERE server_id=?1",
        table()
    );
    message_db(core)
        .query_row(&sql, [server as i64], |row| row.get(0))
        .unwrap()
}

fn batch(value: u32, commands: Vec<SyncCommand>) -> SyncBatch {
    let key = p::message(&[p::uint(1, 1), p::uint(2, value.into())]).unwrap();
    SyncBatch {
        code: 0,
        flags: 0,
        cursor: p::message(&[p::uint(1, 1), p::bytes(2, &key)]).unwrap(),
        continuation: false,
        commands,
    }
}

fn body(kind: u32) -> &'static [u8] {
    match kind {
        3 => GROUP_PHOTO.as_bytes(),
        34 => VOICE.as_bytes(),
        49 => QUOTE.as_bytes(),
        _ => b"Text",
    }
}

fn redeliver(core: &Arc<Core>, kind: u32, label: &str) {
    let before = row(core, 42);
    let delivered = vec![
        add(kind, "peer", "synthetic_self", body(kind), 42, 100),
        add(1, "peer", "synthetic_self", b"Later text", 43, 101),
    ];
    let again = batch(2, delivered);
    let cursor = again.cursor.clone();
    let result = core.commit_sync_batch("one", again).unwrap();
    assert_eq!(
        result["projection"]["projectedCommands"], 2,
        "{label}: {result}"
    );
    assert_eq!(
        result["projection"]["pendingBatches"], 0,
        "{label}: {result}"
    );
    assert_eq!(core.cursor("one").unwrap(), cursor, "{label}");
    assert_eq!(core.store.pending_sync_count("one").unwrap(), 0, "{label}");
    assert_eq!(row(core, 42), before, "{label}: the row changed");
    row(core, 43);
}

fn fixture(kind: u32) -> (tempfile::TempDir, Arc<Core>) {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&directory.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store, None).unwrap();
    core.test_managed_profile("one", &state()).unwrap();
    let first = add(kind, "peer", "synthetic_self", body(kind), 42, 100);
    core.commit_sync_batch("one", batch(1, vec![first]))
        .unwrap();
    (directory, core)
}

#[test]
fn a_message_delivered_again_keeps_what_the_official_client_saved_with_it() {
    for (kind, label, saved) in SAVED {
        let (_directory, core) = fixture(*kind);
        let mut bytes = packed(&core, 42);
        bytes.extend_from_slice(saved);
        set_packed(&core, 42, Some(&bytes));
        redeliver(&core, *kind, label);
    }
}

#[test]
fn a_message_delivered_again_leaves_an_empty_or_rewritten_column_alone() {
    let (_directory, core) = fixture(1);
    set_packed(&core, 42, None);
    redeliver(&core, 1, "no packed fields");
    // The official client clears the group photo's unread flag.
    let (_directory, core) = fixture(3);
    let mut bytes = packed(&core, 42);
    assert_eq!(
        bytes.split_off(bytes.len() - 6),
        b"\x6a\x04\x08\x01\x10\x01"
    );
    bytes.extend_from_slice(b"\x6a\x04\x08\x01\x10\x00");
    set_packed(&core, 42, Some(&bytes));
    redeliver(&core, 3, "group photo that was read");
}

#[test]
fn a_recall_removes_the_saved_transcript_and_translation() {
    let (_directory, core) = fixture(34);
    let plain = packed(&core, 42);
    let mut bytes = plain.clone();
    bytes
        .extend_from_slice(b"\x2a\x09\x08\x02\x12\x05hello\x32\x0d\x08\x01\x1a\x05salut\x2a\x02fr");
    set_packed(&core, 42, Some(&bytes));
    let saved = |core: &Core| {
        let items = core.messages("one", "peer", None, None).unwrap()["items"].clone();
        let source = crate::source_message_id(items[0]["id"].as_str().unwrap()).unwrap();
        let reader = core.profile_reader("one").unwrap();
        let message = reader.message(&source, Some("synthetic_self")).unwrap();
        (message.saved_transcript(), message.saved_translation())
    };
    let (transcript, translation) = saved(&core);
    let done = wechat_profile::SavedTranscript::Done("hello".into());
    assert_eq!(transcript, Some(done));
    let translation = translation.unwrap();
    assert_eq!(
        (&*translation.text, &*translation.language),
        ("salut", "fr")
    );

    let recall = "<sysmsg type='revokemsg'><revokemsg><session>peer</session><msgid>12</msgid>\
        <newmsgid>42</newmsgid><replacemsg>Recalled</replacemsg><revoketime>0</revoketime>\
        </revokemsg></sysmsg>";
    let recall = add(10002, "peer", "synthetic_self", recall.as_bytes(), 999, 110);
    core.commit_sync_batch("one", batch(2, vec![recall]))
        .unwrap();
    assert_eq!(packed(&core, 42), plain);
    assert_eq!(saved(&core), (None, None));
}
