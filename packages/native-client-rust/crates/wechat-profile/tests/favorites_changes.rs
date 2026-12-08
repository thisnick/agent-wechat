//! Changes the account made itself: confirmed item deletions and the tags a
//! tag request returned, stored without moving either sync cursor. All data
//! is synthetic.
use rusqlite::Connection;
use std::fs;
use wechat_profile::*;

const LAYOUT: &str = include_str!("../src/layout/favorite.db.sql");
const BIG_ID: u32 = 0x8000_0001;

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

fn raw(location: &ProfileLocation) -> Connection {
    Connection::open(location.root().join("db_storage").join(FAVORITE_DATABASE)).unwrap()
}

fn int(db: &Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}

fn change(id: u32) -> FavoriteItemChange {
    FavoriteItemChange {
        id,
        item_type: 1,
        flag: 0,
        update_time: 100,
        update_seq: 101,
    }
}

fn tag(id: u32, name: &str, deleted: bool, seq: u32) -> FavoriteTagChange {
    FavoriteTagChange {
        id,
        name: name.into(),
        deleted,
        seq,
    }
}

fn detail(id: u32, tags: &[u32]) -> FavoriteDetail {
    let tags: String = tags.iter().map(|t| format!("<tagid>{t}</tagid>")).collect();
    FavoriteDetail {
        id,
        flag: 0,
        update_time: 100,
        update_seq: 101,
        edit_count: 1,
        xml: format!(
            "<favitem type=\"1\"><desc>synthetic</desc><tagidlist>{tags}</tagidlist></favitem>"
        ),
    }
}

fn cursors(db: &Connection) -> Vec<(String, Vec<u8>)> {
    let mut statement = db
        .prepare("SELECT Key,CAST(ValueStdStr AS BLOB) FROM config ORDER BY Key")
        .unwrap();
    statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn confirmed_deletions_remove_rows_and_links_but_not_cursors() {
    let (_d, location, keys) = fixture();
    let o = options();
    apply_favorite_tag_page(&location, &keys, &[tag(5, "work", false, 1)], b"t1", &o).unwrap();
    let items = [change(1), change(2), change(BIG_ID)];
    apply_favorite_item_page(&location, &keys, &items, b"i1", &o).unwrap();
    let details = [detail(1, &[5]), detail(2, &[5]), detail(BIG_ID, &[5])];
    apply_favorite_details(&location, &keys, &details, &o).unwrap();
    let db = raw(&location);
    let before = cursors(&db);
    assert_eq!(int(&db, "SELECT COUNT(*) FROM fav_bind_tag_db_item"), 3);

    let applied = apply_favorite_deletions(&location, &keys, &[1, BIG_ID, 9, 0], &o).unwrap();
    assert_eq!(applied.deleted, [1, BIG_ID]);
    assert_eq!(applied.missing, [9, 0]);
    assert_eq!(int(&db, "SELECT COUNT(*) FROM fav_db_item"), 1);
    assert_eq!(int(&db, "SELECT server_id FROM fav_db_item"), 2);
    assert_eq!(int(&db, "SELECT COUNT(*) FROM fav_bind_tag_db_item"), 1);
    assert_eq!(
        int(&db, "SELECT fav_server_id FROM fav_bind_tag_db_item"),
        2
    );
    assert_eq!(cursors(&db), before);
    // The tag is still stored: the server deletes it on the tag stream if it
    // lost its last item.
    assert_eq!(int(&db, "SELECT COUNT(*) FROM fav_tag_db_item"), 1);

    // Deleting again changes nothing, and the deletion that arrives on the
    // item stream afterwards finds nothing left.
    let again = apply_favorite_deletions(&location, &keys, &[1], &o).unwrap();
    assert_eq!((again.deleted, again.missing), (vec![], vec![1]));
    let tombstone = FavoriteItemChange {
        flag: FAVORITE_FLAG_DELETED,
        ..change(1)
    };
    let page = apply_favorite_item_page(&location, &keys, &[tombstone], b"i2", &o).unwrap();
    assert!(page.deleted.is_empty());
}

#[test]
fn returned_tags_are_stored_without_moving_the_tag_cursor() {
    let (_d, location, keys) = fixture();
    let o = options();
    apply_favorite_tag_page(&location, &keys, &[tag(5, "work", false, 1)], b"t1", &o).unwrap();
    apply_favorite_item_page(&location, &keys, &[change(1)], b"i1", &o).unwrap();
    apply_favorite_details(&location, &keys, &[detail(1, &[5])], &o).unwrap();
    let db = raw(&location);
    let before = cursors(&db);

    // A binding request created tag 7; a rename request renamed tag 5.
    let changes = [tag(7, "新标签", false, 2), tag(5, "office", false, 3)];
    let applied = apply_favorite_tags(&location, &keys, &changes, &o).unwrap();
    assert_eq!(applied.saved, [7, 5]);
    let names: Vec<(i64, String, i64)> = db
        .prepare("SELECT server_id,name,seq FROM fav_tag_db_item ORDER BY server_id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(names, [(5, "office".into(), 3), (7, "新标签".into(), 2)]);
    // The rename keeps the tag's row, so its item link stays.
    assert_eq!(int(&db, "SELECT COUNT(*) FROM fav_bind_tag_db_item"), 1);

    // A confirmed tag delete removes the tag and its links.
    let deleted = apply_favorite_tags(&location, &keys, &[tag(5, "", true, 0)], &o).unwrap();
    assert_eq!(deleted.deleted, [5]);
    assert_eq!(int(&db, "SELECT COUNT(*) FROM fav_tag_db_item"), 1);
    assert_eq!(int(&db, "SELECT COUNT(*) FROM fav_bind_tag_db_item"), 0);
    assert_eq!(cursors(&db), before);
}

#[test]
fn change_writes_need_the_official_layout_and_ownership() {
    let (_d, location, keys) = fixture();
    let unowned = WriteOptions {
        exclusive_ownership_confirmed: false,
        ..options()
    };
    assert!(apply_favorite_deletions(&location, &keys, &[1], &unowned).is_err());
    assert!(apply_favorite_tags(&location, &keys, &[tag(1, "a", false, 1)], &unowned).is_err());
    raw(&location)
        .execute_batch("ALTER TABLE fav_tag_db_item ADD COLUMN future TEXT")
        .unwrap();
    assert!(matches!(
        apply_favorite_deletions(&location, &keys, &[1], &options()),
        Err(ProfileError::UnsupportedSchema(_))
    ));
    assert!(matches!(
        apply_favorite_tags(&location, &keys, &[], &options()),
        Err(ProfileError::UnsupportedSchema(_))
    ));
}
