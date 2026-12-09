//! Favorites the account adds itself: the row stored before the add request
//! and the server's answer stored on it, then the sync that follows. All data
//! is synthetic.
use rusqlite::Connection;
use std::fs;
use wechat_profile::*;

const LAYOUT: &str = include_str!("../src/layout/favorite.db.sql");
const BIG_ID: u32 = 0x8000_0001;
const SOURCE: &str = "wxid_peer#4000000000000000001";

fn fixture() -> (tempfile::TempDir, ProfileLocation, KeyFile) {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("account/db_storage/favorite/favorite.db");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    Connection::open(&path)
        .unwrap()
        .execute_batch(LAYOUT)
        .unwrap();
    let location = ProfileLocation::new(d.path().join("account")).unwrap();
    (d, location, KeyFile::empty("account"))
}

fn options() -> WriteOptions {
    WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: true,
        durable_intent_id: "synthetic-favorites".into(),
    }
}

fn reader(location: &ProfileLocation, keys: &KeyFile) -> ProfileReader {
    ProfileReader::open(
        location.clone(),
        keys.clone(),
        ReadOptions {
            stopped_or_consistent_snapshot: true,
            allow_plaintext: true,
            ..Default::default()
        },
    )
    .unwrap()
}

fn raw(location: &ProfileLocation) -> Connection {
    Connection::open(location.root().join("db_storage").join(FAVORITE_DATABASE)).unwrap()
}

fn row(db: &Connection, local_id: i64) -> (i64, i64, i64, i64, i64, i64, i64) {
    db.query_row(
        "SELECT server_id,update_seq,version,update_time,sync_status,upload_status,\
         upload_error_code FROM fav_db_item WHERE local_id=?1",
        [local_id],
        |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        },
    )
    .unwrap()
}

fn xml(source: &str) -> String {
    format!(
        "<favitem type=\"1\"><ctrlflag>0</ctrlflag><version>0</version><desc>synthetic</desc>\
         <source sourcetype=\"21\" sourceid=\"{source}\"><fromusr>wxid_peer</fromusr>\
         <tousr>wxid_peer</tousr><realchatname>wxid_self</realchatname>\
         <msgid>4000000000000000001</msgid><createtime>1800000000</createtime></source></favitem>"
    )
}

fn new_item() -> FavoriteNewItem {
    FavoriteNewItem {
        item_type: 1,
        source_id: SOURCE.into(),
        from_user: "wxid_peer".into(),
        real_chat_name: "wxid_self".into(),
        xml: xml(SOURCE),
        update_time: 1_800_000_000,
    }
}

#[test]
fn an_added_favorite_is_stored_in_the_official_stages() {
    let (_d, location, keys) = fixture();
    let o = options();
    let local = apply_favorite_new_item(&location, &keys, &new_item(), &o).unwrap();
    let db = raw(&location);
    // Before the request: no server ID, sync status 3, uploading.
    assert_eq!(row(&db, local), (0, 0, 0, 1_800_000_000, 3, 1, 0));
    let names: (String, i64, String, i64) = db
        .query_row(
            "SELECT fromusr,fromusr_id,realchatname,realchatname_id FROM fav_db_item",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    // The official client leaves the name ID columns 0 on a new row.
    let ids: i64 = db
        .query_row("SELECT count(*) FROM Name2Id", [], |r| r.get(0))
        .unwrap();
    assert_eq!(ids, 0);
    assert_eq!(names, ("wxid_peer".into(), 0, "wxid_self".into(), 0));
    // Not listed until it is on the server, but found by its source ID.
    let profile = reader(&location, &keys);
    assert!(profile
        .favorite_items(&FavoriteQuery::default())
        .unwrap()
        .items
        .is_empty());
    let found = profile.favorite_source_rows(SOURCE).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(
        (found[0].local_id, found[0].id, found[0].update_time),
        (local, 0, 1_800_000_000)
    );
    assert_eq!(
        found[0].upload_status,
        Some(FavoriteUploadStatus::Uploading)
    );

    // The server added it as a large ID.
    let added = FavoriteUploadResult::Added {
        id: BIG_ID,
        update_seq: 200_059,
        version: 1,
        update_time: 1_800_000_005,
    };
    assert_eq!(
        apply_favorite_upload_result(&location, &keys, local, &added, &o).unwrap(),
        Some(local)
    );
    assert_eq!(
        row(&db, local),
        (i64::from(BIG_ID as i32), 200_059, 1, 1_800_000_005, 3, 2, 0)
    );
    let listed = reader(&location, &keys)
        .favorite_item(BIG_ID)
        .unwrap()
        .unwrap();
    assert_eq!(
        (listed.local_id, listed.source_id.as_str()),
        (local, SOURCE)
    );

    // The item stream then changes the same row, and its details replace the
    // XML with the server's copy.
    let change = FavoriteItemChange {
        id: BIG_ID,
        item_type: 1,
        flag: 0,
        update_time: 1_800_000_006,
        update_seq: 200_060,
    };
    let page = apply_favorite_item_page(&location, &keys, &[change], b"i1", &o).unwrap();
    assert_eq!(page.updated, [BIG_ID]);
    assert_eq!(row(&db, local).4, 2);
    let stored = xml(SOURCE).replace("</favitem>", "<taglist></taglist></favitem>");
    let detail = FavoriteDetail {
        id: BIG_ID,
        flag: 0,
        update_time: 1_800_000_006,
        update_seq: 200_060,
        edit_count: 1,
        xml: stored,
    };
    let details = apply_favorite_details(&location, &keys, &[detail], &o).unwrap();
    assert_eq!(details.applied, [BIG_ID]);
    assert_eq!(int(&db, "SELECT COUNT(*) FROM fav_db_item"), 1);
}

fn int(db: &Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn refused_and_repeated_adds_are_recorded_on_the_row() {
    let (_d, location, keys) = fixture();
    let o = options();
    let local = apply_favorite_new_item(&location, &keys, &new_item(), &o).unwrap();
    let db = raw(&location);

    let refused = FavoriteUploadResult::Refused { code: -1, id: None };
    assert!(
        apply_favorite_upload_result(&location, &keys, local, &refused, &o)
            .unwrap()
            .is_some()
    );
    assert_eq!(row(&db, local), (0, 0, 0, 1_800_000_000, 3, 3, -1));

    // Sending again marks it uploading and clears the code; the time, and so
    // the client ID, stays.
    assert!(apply_favorite_upload_started(&location, &keys, local, &o).unwrap());
    assert_eq!(row(&db, local), (0, 0, 0, 1_800_000_000, 3, 1, 0));

    // A refusal that still names an ID keeps it.
    let with_id = FavoriteUploadResult::Refused {
        code: -2,
        id: Some(9),
    };
    apply_favorite_upload_result(&location, &keys, local, &with_id, &o).unwrap();
    assert_eq!(row(&db, local), (9, 0, 0, 1_800_000_000, 3, 3, -2));

    // Moving its time later sets only the time and the status.
    let touched = FavoriteUploadResult::Touched {
        update_time: 1_800_000_100,
    };
    apply_favorite_upload_result(&location, &keys, local, &touched, &o).unwrap();
    assert_eq!(row(&db, local), (9, 0, 0, 1_800_000_100, 3, 2, 0));

    // A row that is gone reports false.
    assert!(!apply_favorite_upload_started(&location, &keys, 99, &o).unwrap());
    assert!(
        apply_favorite_upload_result(&location, &keys, 99, &touched, &o)
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_synced_item_replaces_the_pending_add_of_its_message() {
    let (_d, location, keys) = fixture();
    let o = options();
    apply_favorite_new_item(&location, &keys, &new_item(), &o).unwrap();
    // An earlier add whose reply was lost arrives by sync.
    let change = FavoriteItemChange {
        id: 7,
        item_type: 1,
        flag: 0,
        update_time: 1_800_000_001,
        update_seq: 5,
    };
    apply_favorite_item_page(&location, &keys, &[change], b"i1", &o).unwrap();
    let detail = FavoriteDetail {
        id: 7,
        flag: 0,
        update_time: 1_800_000_001,
        update_seq: 5,
        edit_count: 1,
        xml: xml(SOURCE),
    };
    apply_favorite_details(&location, &keys, &[detail], &o).unwrap();
    let rows = reader(&location, &keys)
        .favorite_source_rows(SOURCE)
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, 7);
    assert!(reader(&location, &keys)
        .favorite_source_rows("other")
        .unwrap()
        .is_empty());
}

#[test]
fn an_add_answered_after_its_item_synced_keeps_one_row() {
    let (_d, location, keys) = fixture();
    let o = options();
    let pending = apply_favorite_new_item(&location, &keys, &new_item(), &o).unwrap();
    // The item arrives by sync, without details yet, while the add is in flight.
    let change = FavoriteItemChange {
        id: 7,
        item_type: 1,
        flag: 0,
        update_time: 1_800_000_001,
        update_seq: 5,
    };
    apply_favorite_item_page(&location, &keys, &[change], b"i1", &o).unwrap();
    let added = FavoriteUploadResult::Added {
        id: 7,
        update_seq: 5,
        version: 1,
        update_time: 1_800_000_002,
    };
    let kept = apply_favorite_upload_result(&location, &keys, pending, &added, &o)
        .unwrap()
        .unwrap();
    assert_ne!(kept, pending);
    let db = raw(&location);
    assert_eq!(int(&db, "SELECT COUNT(*) FROM fav_db_item"), 1);
    assert_eq!(int(&db, "SELECT server_id FROM fav_db_item"), 7);
    assert_eq!(
        reader(&location, &keys)
            .favorite_items(&FavoriteQuery {
                include_without_details: true,
                ..FavoriteQuery::default()
            })
            .unwrap()
            .items
            .len(),
        1
    );
}

#[test]
fn pending_content_and_source_ids_can_be_repaired() {
    let (_d, location, keys) = fixture();
    let o = options();
    let pending = apply_favorite_new_item(&location, &keys, &new_item(), &o).unwrap();
    let cleared = xml(SOURCE).replace("synthetic", "cleared");
    assert!(apply_favorite_pending_content(&location, &keys, pending, &cleared, &o).unwrap());
    let db = raw(&location);
    let content: String = db
        .query_row("SELECT content FROM fav_db_item", [], |r| r.get(0))
        .unwrap();
    assert_eq!(content, cleared);
    // A row on the server is not pending.
    db.execute("UPDATE fav_db_item SET server_id=3", [])
        .unwrap();
    assert!(!apply_favorite_pending_content(&location, &keys, pending, "<favitem/>", &o).unwrap());

    // A row an earlier build stored without its source ID gets it back from
    // its XML; a row whose XML has none stays empty.
    db.execute("UPDATE fav_db_item SET source_id=''", [])
        .unwrap();
    db.execute(
        "INSERT INTO fav_db_item(server_id,type,content,source_id) VALUES(4,1,'<favitem/>','')",
        [],
    )
    .unwrap();
    assert_eq!(
        apply_favorite_source_repair(&location, &keys, &o).unwrap(),
        1
    );
    let rows = reader(&location, &keys)
        .favorite_source_rows(SOURCE)
        .unwrap();
    assert_eq!((rows.len(), rows[0].id), (1, 3));
    assert_eq!(
        apply_favorite_source_repair(&location, &keys, &o).unwrap(),
        0
    );
}

#[test]
fn source_repair_reaches_rows_after_many_it_cannot_repair() {
    let (_d, location, keys) = fixture();
    let o = options();
    apply_favorite_new_item(&location, &keys, &new_item(), &o).unwrap();
    let db = raw(&location);
    // More rows than one page holds name an empty source ID, before the one
    // row whose XML names a real one.
    for id in 10..460 {
        db.execute(
            "INSERT INTO fav_db_item(server_id,type,content,source_id) \
             VALUES(?1,1,'<favitem type=\"1\"><source sourceid=\"\"/></favitem>','')",
            [id],
        )
        .unwrap();
    }
    let content: String = db
        .query_row(
            "SELECT content FROM fav_db_item WHERE server_id=0",
            [],
            |r| r.get(0),
        )
        .unwrap();
    db.execute("DELETE FROM fav_db_item WHERE server_id=0", [])
        .unwrap();
    db.execute(
        "INSERT INTO fav_db_item(server_id,type,content,source_id) VALUES(900,1,?1,'')",
        [content],
    )
    .unwrap();
    assert_eq!(
        apply_favorite_source_repair(&location, &keys, &o).unwrap(),
        1
    );
    let rows = reader(&location, &keys)
        .favorite_source_rows(SOURCE)
        .unwrap();
    assert_eq!((rows.len(), rows[0].id), (1, 900));
}

#[test]
fn only_a_row_not_on_the_server_is_removed_as_unsent() {
    let (_d, location, keys) = fixture();
    let o = options();
    let local = apply_favorite_new_item(&location, &keys, &new_item(), &o).unwrap();
    let db = raw(&location);
    // A row the server has is kept.
    db.execute("UPDATE fav_db_item SET server_id=3", [])
        .unwrap();
    assert!(!apply_favorite_unsent_removed(&location, &keys, local, &o).unwrap());
    let count = |db: &Connection| -> i64 {
        db.query_row("SELECT count(*) FROM fav_db_item", [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(count(&db), 1);
    // A pending row is removed.
    db.execute("UPDATE fav_db_item SET server_id=0", [])
        .unwrap();
    assert!(apply_favorite_unsent_removed(&location, &keys, local, &o).unwrap());
    assert_eq!(count(&db), 0);
    assert!(!apply_favorite_unsent_removed(&location, &keys, local, &o).unwrap());
}

#[test]
fn new_items_need_ids_and_ownership() {
    let (_d, location, keys) = fixture();
    let unowned = WriteOptions {
        exclusive_ownership_confirmed: false,
        ..options()
    };
    assert!(apply_favorite_new_item(&location, &keys, &new_item(), &unowned).is_err());
    let no_source = FavoriteNewItem {
        source_id: String::new(),
        ..new_item()
    };
    assert!(apply_favorite_new_item(&location, &keys, &no_source, &options()).is_err());
    let bad_name = FavoriteNewItem {
        from_user: "a\nb".into(),
        ..new_item()
    };
    assert!(apply_favorite_new_item(&location, &keys, &bad_name, &options()).is_err());
    let added = FavoriteUploadResult::Added {
        id: 0,
        update_seq: 0,
        version: 0,
        update_time: 0,
    };
    assert!(apply_favorite_upload_result(&location, &keys, 1, &added, &options()).is_err());
}

fn xml_with_version(source: &str, version: u32, desc: &str) -> String {
    format!(
        "<favitem type=\"1\"><ctrlflag>0</ctrlflag><version>{version}</version><desc>{desc}</desc>\
         <source sourcetype=\"21\" sourceid=\"{source}\"><fromusr>wxid_peer</fromusr>\
         <tousr>wxid_peer</tousr><realchatname>wxid_self</realchatname>\
         <msgid>4000000000000000001</msgid><createtime>1800000000</createtime></source></favitem>"
    )
}

#[test]
fn a_confirmed_edit_replaces_the_content_once() {
    let (_d, location, keys) = fixture();
    let o = options();
    let local = apply_favorite_new_item(&location, &keys, &new_item(), &o).unwrap();
    // Simulate a row whose 402 edit_count (`version` column = 5, e.g. from tag
    // changes) is already higher than the XML `<version>` (1).
    let added = FavoriteUploadResult::Added {
        id: BIG_ID,
        update_seq: 200_059,
        version: 5,
        update_time: 1_800_000_005,
    };
    apply_favorite_upload_result(&location, &keys, local, &added, &o).unwrap();
    let db = raw(&location);
    db.execute(
        "UPDATE fav_db_item SET content=?1 WHERE local_id=?2",
        rusqlite::params![xml_with_version(SOURCE, 1, "synthetic"), local],
    )
    .unwrap();
    let edited = xml_with_version(SOURCE, 2, "edited");
    let edit = FavoriteEdited {
        id: BIG_ID,
        xml: edited.clone(),
        update_seq: 200_070,
        update_time: 1_800_000_009,
    };
    assert!(apply_favorite_edited(&location, &keys, &edit, &o).unwrap());
    // Content, sequence and time advance; `version` (edit_count = 5) and
    // `sync_status` stay unchanged for the next 402.
    assert_eq!(
        row(&db, local),
        (i64::from(BIG_ID as i32), 200_070, 5, 1_800_000_009, 3, 2, 0)
    );
    let content: String = db
        .query_row("SELECT content FROM fav_db_item", [], |r| r.get(0))
        .unwrap();
    assert_eq!(content, edited);
    // Storing the same edit again changes nothing.
    assert!(!apply_favorite_edited(&location, &keys, &edit, &o).unwrap());
    assert_eq!(row(&db, local).2, 5);
    // An edit with XML `<version>0</version>`, missing `<version>`, no row, or
    // XML that does not parse fails or changes nothing.
    let zero_version = FavoriteEdited {
        xml: xml_with_version(SOURCE, 0, "zero"),
        ..edit.clone()
    };
    assert!(apply_favorite_edited(&location, &keys, &zero_version, &o).is_err());
    let missing_version = FavoriteEdited {
        xml: "<favitem type=\"18\"/>".into(),
        ..edit.clone()
    };
    assert!(apply_favorite_edited(&location, &keys, &missing_version, &o).is_err());
    let missing = FavoriteEdited {
        id: 9,
        ..edit.clone()
    };
    assert!(!apply_favorite_edited(&location, &keys, &missing, &o).unwrap());
    let broken = FavoriteEdited {
        xml: "<favitem>".into(),
        update_seq: 200_080,
        ..edit
    };
    assert!(apply_favorite_edited(&location, &keys, &broken, &o).is_err());
    assert_eq!(row(&db, local).1, 200_070);
}

#[test]
fn apply_favorite_edited_gates_on_xml_version_and_preserves_column_and_sync_status() {
    let (_d, location, keys) = fixture();
    let o = options();
    let local = apply_favorite_new_item(&location, &keys, &new_item(), &o).unwrap();
    // 402 edit_count (`version` column = 5) differs from XML `<version>` (1).
    let added = FavoriteUploadResult::Added {
        id: BIG_ID,
        update_seq: 200_059,
        version: 5,
        update_time: 1_800_000_005,
    };
    apply_favorite_upload_result(&location, &keys, local, &added, &o).unwrap();
    let db = raw(&location);
    db.execute(
        "UPDATE fav_db_item SET content=?1 WHERE local_id=?2",
        rusqlite::params![xml_with_version(SOURCE, 1, "v1"), local],
    )
    .unwrap();
    let content_of = |db: &Connection| -> String {
        db.query_row("SELECT content FROM fav_db_item", [], |r| r.get(0))
            .unwrap()
    };

    // With update_seq == 0: writes when the stored XML `<version>` is lower
    // than the edit's (even though the `version` column is already 5), keeps
    // `update_seq`, `update_time`, `version` and `sync_status`, and a replay
    // does nothing.
    let v2_xml = xml_with_version(SOURCE, 2, "v2");
    let v2_zero_seq = FavoriteEdited {
        id: BIG_ID,
        xml: v2_xml.clone(),
        update_seq: 0,
        update_time: 0,
    };
    assert!(apply_favorite_edited(&location, &keys, &v2_zero_seq, &o).unwrap());
    assert_eq!(
        row(&db, local),
        (i64::from(BIG_ID as i32), 200_059, 5, 1_800_000_005, 3, 2, 0)
    );
    assert_eq!(content_of(&db), v2_xml);
    assert!(!apply_favorite_edited(&location, &keys, &v2_zero_seq, &o).unwrap());
    assert_eq!(row(&db, local).2, 5);
    // An older XML version with update_seq == 0 does not overwrite.
    let v1_zero_seq = FavoriteEdited {
        xml: xml_with_version(SOURCE, 1, "v1"),
        ..v2_zero_seq.clone()
    };
    assert!(!apply_favorite_edited(&location, &keys, &v1_zero_seq, &o).unwrap());
    assert_eq!(content_of(&db), v2_xml);

    // An item page moves update_seq to the edit's seq (200_070) and leaves
    // the row NeedsUpdate (sync_status = 2) with stale XML `<version>2</version>`.
    let page = FavoriteItemChange {
        id: BIG_ID,
        item_type: 1,
        flag: 0,
        update_time: 1_800_000_010,
        update_seq: 200_070,
    };
    apply_favorite_item_page(&location, &keys, &[page], b"i1", &o).unwrap();
    assert_eq!(row(&db, local).4, FavoriteSyncStatus::NeedsUpdate.stored());
    assert_eq!(content_of(&db), v2_xml);

    // The edit for `<version>3</version>` writes its XML while keeping
    // `version` = 5 and keeping `sync_status` = NeedsUpdate (2) so the pending
    // 402 still runs. Replaying it does nothing.
    let v3_xml = xml_with_version(SOURCE, 3, "v3");
    let v3 = FavoriteEdited {
        id: BIG_ID,
        xml: v3_xml.clone(),
        update_seq: 200_070,
        update_time: 1_800_000_010,
    };
    assert!(apply_favorite_edited(&location, &keys, &v3, &o).unwrap());
    assert_eq!(
        row(&db, local),
        (i64::from(BIG_ID as i32), 200_070, 5, 1_800_000_010, 2, 2, 0)
    );
    assert_eq!(content_of(&db), v3_xml);
    assert!(!apply_favorite_edited(&location, &keys, &v3, &o).unwrap());

    // Never overwrite a row whose stored XML `<version>` is already higher,
    // even when update_seq is higher and the row is NeedsUpdate.
    let page2 = FavoriteItemChange {
        id: BIG_ID,
        item_type: 1,
        flag: 0,
        update_time: 1_800_000_015,
        update_seq: 200_080,
    };
    apply_favorite_item_page(&location, &keys, &[page2], b"i2", &o).unwrap();
    let stale_v2 = FavoriteEdited {
        id: BIG_ID,
        xml: xml_with_version(SOURCE, 2, "stale"),
        update_seq: 200_090,
        update_time: 1_800_000_020,
    };
    assert!(!apply_favorite_edited(&location, &keys, &stale_v2, &o).unwrap());
    assert_eq!(content_of(&db), v3_xml);
    assert_eq!(
        row(&db, local),
        (i64::from(BIG_ID as i32), 200_080, 5, 1_800_000_015, 2, 2, 0)
    );

    // When a row is NeedsUpdate at a strictly higher seq (200_080) with stale
    // `<version>3</version>` content, an edit with `<version>4</version>` and
    // an earlier seq (200_075) writes the newer content without lowering
    // `update_seq` or `update_time` and without clearing NeedsUpdate.
    let v4_xml = xml_with_version(SOURCE, 4, "v4-earlier-seq");
    let earlier_seq = FavoriteEdited {
        id: BIG_ID,
        xml: v4_xml.clone(),
        update_seq: 200_075,
        update_time: 1_800_000_012,
    };
    assert!(apply_favorite_edited(&location, &keys, &earlier_seq, &o).unwrap());
    assert_eq!(content_of(&db), v4_xml);
    assert_eq!(
        row(&db, local),
        (i64::from(BIG_ID as i32), 200_080, 5, 1_800_000_015, 2, 2, 0)
    );

    // A stored row with an unparseable XML `<version>` is left alone.
    let bad_stored = "<favitem type=\"18\"><version>bad</version></favitem>";
    db.execute(
        "UPDATE fav_db_item SET content=?1 WHERE local_id=?2",
        rusqlite::params![bad_stored, local],
    )
    .unwrap();
    let v5 = FavoriteEdited {
        id: BIG_ID,
        xml: xml_with_version(SOURCE, 5, "v5"),
        update_seq: 200_095,
        update_time: 1_800_000_025,
    };
    assert!(!apply_favorite_edited(&location, &keys, &v5, &o).unwrap());
    assert_eq!(content_of(&db), bad_stored);
}

#[test]
fn matching_rows_filters_by_type_and_needle_and_puts_server_rows_first() {
    let (_d, location, keys) = fixture();
    let o = options();
    let needle = "a3506176752a9773c59003b4e02a9fd6";
    // Empty needle is rejected.
    assert!(matches!(
        reader(&location, &keys).favorite_rows_matching(18, ""),
        Err(ProfileError::InvalidQuery)
    ));
    // Insert a pending note (server_id = 0), a different-type item with the
    // same needle, and a synced note (server_id = 42).
    let pending_xml = format!(
        "<favitem type=\"18\"><title>Conflicting edit(2026-12-9)</title>\
         <source sourcetype=\"6\" sourceid=\"s_pending\"/>\
         <datalist><dataitem datatype=\"8\"><fullmd5>{needle}</fullmd5></dataitem></datalist></favitem>"
    );
    let pending_local = apply_favorite_new_item(
        &location,
        &keys,
        &FavoriteNewItem {
            item_type: 18,
            source_id: "s_pending".into(),
            from_user: "wxid_self".into(),
            real_chat_name: String::new(),
            xml: pending_xml.clone(),
            update_time: 1_800_000_010,
        },
        &o,
    )
    .unwrap();
    let other_type = apply_favorite_new_item(
        &location,
        &keys,
        &FavoriteNewItem {
            item_type: 1,
            source_id: "s_text".into(),
            from_user: "wxid_self".into(),
            real_chat_name: String::new(),
            xml: format!("<favitem type=\"1\"><desc>{needle}</desc></favitem>"),
            update_time: 1_800_000_011,
        },
        &o,
    )
    .unwrap();
    let synced_xml = format!(
        "<favitem type=\"18\"><title>Conflicting edit(2026-12-9)</title>\
         <source sourcetype=\"6\" sourceid=\"s_synced\"/>\
         <datalist><dataitem datatype=\"8\"><fullmd5>{needle}</fullmd5></dataitem></datalist></favitem>"
    );
    let synced_local = apply_favorite_new_item(
        &location,
        &keys,
        &FavoriteNewItem {
            item_type: 18,
            source_id: "s_synced".into(),
            from_user: "wxid_self".into(),
            real_chat_name: String::new(),
            xml: synced_xml.clone(),
            update_time: 1_800_000_012,
        },
        &o,
    )
    .unwrap();
    apply_favorite_upload_result(
        &location,
        &keys,
        synced_local,
        &FavoriteUploadResult::Added {
            id: 42,
            update_seq: 100,
            version: 1,
            update_time: 1_800_000_013,
        },
        &o,
    )
    .unwrap();

    let found = reader(&location, &keys)
        .favorite_rows_matching(18, needle)
        .unwrap();
    assert_eq!(found.len(), 2);
    assert_eq!((found[0].id, found[0].local_id), (42, synced_local));
    assert_eq!((found[1].id, found[1].local_id), (0, pending_local));
    assert_ne!(found[0].local_id, other_type);
    assert!(reader(&location, &keys)
        .favorite_rows_matching(18, "absent")
        .unwrap()
        .is_empty());
}
