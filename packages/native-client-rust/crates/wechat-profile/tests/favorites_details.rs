//! Favorites details beyond the first store: replacing them, deleted items,
//! the edit count, and resetting the official search index's range so it is
//! rebuilt. All data is synthetic.
use rusqlite::Connection;
use std::fs;
use wechat_profile::*;

const LAYOUT: &str = include_str!("../src/layout/favorite.db.sql");
/// The official `favorite_fts.db` `table_info` and its four rows, with the
/// full-text table left out (it needs the official tokenizer).
const SEARCH: &str = "CREATE TABLE table_info(Key TEXT PRIMARY KEY, ValueInt64 INTEGER, \
    ValueDouble REAL, ValueStdStr TEXT, ValueBlob BLOB);
    INSERT INTO table_info(Key,ValueInt64,ValueDouble,ValueStdStr,ValueBlob) VALUES
    ('fav_fts_table_version',1,0.0,'',x''),('fav_fts_is_ready',1,0.0,'',x''),
    ('fav_fts_start_id',1,0.0,'',x''),('fav_fts_end_id',12,0.0,'',x'');";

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

fn search_path(location: &ProfileLocation) -> std::path::PathBuf {
    location
        .root()
        .join("db_storage")
        .join(FAVORITE_SEARCH_DATABASE)
}

fn detail(id: u32, update_time: u32) -> FavoriteDetail {
    FavoriteDetail {
        id,
        flag: 0,
        update_time,
        update_seq: update_time,
        edit_count: 1,
        xml: format!("<favitem type=\"1\"><desc>v{update_time}</desc></favitem>"),
    }
}

fn change(id: u32, update_time: u32) -> FavoriteItemChange {
    FavoriteItemChange {
        id,
        item_type: 1,
        flag: 0,
        update_time,
        update_seq: update_time,
    }
}

#[test]
fn replaced_details_are_reported_apart_from_first_details() {
    let (_d, location, keys) = fixture();
    let o = options();
    apply_favorite_item_page(&location, &keys, &[change(1, 1), change(2, 1)], b"k1", &o).unwrap();
    let first = apply_favorite_details(&location, &keys, &[detail(1, 1)], &o).unwrap();
    assert_eq!((first.applied, first.replaced), (vec![1], vec![]));
    // Item 1 changes on the server; item 2 gets its first details.
    apply_favorite_item_page(&location, &keys, &[change(1, 2)], b"k2", &o).unwrap();
    let second =
        apply_favorite_details(&location, &keys, &[detail(1, 2), detail(2, 2)], &o).unwrap();
    assert_eq!((second.applied, second.replaced), (vec![1, 2], vec![1]));
    // The same content again replaces nothing the search index holds.
    let again = apply_favorite_details(&location, &keys, &[detail(1, 2)], &o).unwrap();
    assert_eq!((again.applied, again.replaced), (vec![1], vec![]));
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

fn tagged(id: u32, tags: &str) -> FavoriteDetail {
    FavoriteDetail {
        xml: format!("<favitem type=\"1\"><desc>t</desc><tagidlist>{tags}</tagidlist></favitem>"),
        ..detail(id, 1)
    }
}

#[test]
fn an_item_naming_an_unknown_tag_stays_pending_until_the_tag_is_stored() {
    let (_d, location, keys) = fixture();
    let o = options();
    let tag = |id: u32| FavoriteTagChange {
        id,
        name: format!("tag {id}"),
        deleted: false,
        seq: id,
    };
    apply_favorite_tag_page(&location, &keys, &[tag(4)], b"t1", &o).unwrap();
    apply_favorite_item_page(&location, &keys, &[change(1, 1)], b"k1", &o).unwrap();
    let first = tagged(1, "<tagid>4</tagid><tagid>5</tagid><tagid>5</tagid>");
    let applied =
        apply_favorite_details(&location, &keys, std::slice::from_ref(&first), &o).unwrap();
    assert_eq!(applied.applied, Vec::<u32>::new());
    assert_eq!(
        applied.unknown_tags,
        vec![FavoriteUnknownTag { item: 1, tag: 5 }]
    );
    let row = reader(&location, &keys).favorite_item(1).unwrap().unwrap();
    assert_eq!(
        (row.sync_status, row.tag_ids, row.content.is_empty()),
        (Some(FavoriteSyncStatus::NeedsUpdate), vec![4], false)
    );
    let pending = reader(&location, &keys)
        .favorite_pending_ids(0, 10)
        .unwrap();
    assert_eq!(pending.iter().map(|p| p.id).collect::<Vec<_>>(), vec![1]);
    // Once the tag is stored, reading the details again links it and
    // completes the item; the content is unchanged, so nothing is replaced.
    apply_favorite_tag_page(&location, &keys, &[tag(5)], b"t2", &o).unwrap();
    let applied = apply_favorite_details(&location, &keys, &[first], &o).unwrap();
    assert_eq!((applied.applied, applied.replaced), (vec![1], vec![]));
    assert!(applied.unknown_tags.is_empty());
    let row = reader(&location, &keys).favorite_item(1).unwrap().unwrap();
    assert_eq!(
        (row.sync_status, row.tag_ids),
        (Some(FavoriteSyncStatus::Complete), vec![4, 5])
    );
}

#[test]
fn tag_ids_that_are_not_numbers_do_not_reject_the_details() {
    let (_d, location, keys) = fixture();
    let o = options();
    apply_favorite_item_page(&location, &keys, &[change(1, 1)], b"k1", &o).unwrap();
    let applied = apply_favorite_details(
        &location,
        &keys,
        &[tagged(
            1,
            "<tagid></tagid><tagid>abc</tagid><tagid>-2</tagid>",
        )],
        &o,
    )
    .unwrap();
    assert_eq!((applied.applied, applied.rejected), (vec![1], vec![]));
    assert!(applied.unknown_tags.is_empty());
}

#[test]
fn pending_items_are_listed_once_and_paged_by_row() {
    let (_d, location, keys) = fixture();
    let o = options();
    let big = 0x8000_0002;
    apply_favorite_item_page(
        &location,
        &keys,
        &[change(big, 1), change(2, 1), change(3, 1)],
        b"k1",
        &o,
    )
    .unwrap();
    // An item saved from this device can also have a row holding its
    // unsigned ID; both rows are one item.
    Connection::open(location.root().join("db_storage").join(FAVORITE_DATABASE))
        .unwrap()
        .execute(
            "INSERT INTO fav_db_item(server_id,type,sync_status,upload_status,content) \
             VALUES(?1,1,2,2,'')",
            [i64::from(big)],
        )
        .unwrap();
    let r = reader(&location, &keys);
    let all = r.favorite_pending_ids(0, 10).unwrap();
    assert_eq!(
        all.iter().map(|p| (p.local_id, p.id)).collect::<Vec<_>>(),
        vec![(1, big), (2, 2), (3, 3)]
    );
    let first = r.favorite_pending_ids(0, 2).unwrap();
    assert_eq!(first.len(), 2);
    // Paging moves past rows, not items: the unsigned row of the first item
    // comes after the cursor, so a caller paging through skips IDs it has
    // already asked for.
    let rest = r.favorite_pending_ids(first[1].local_id, 2).unwrap();
    assert_eq!(
        rest.iter().map(|p| (p.local_id, p.id)).collect::<Vec<_>>(),
        vec![(3, 3), (4, big)]
    );
    assert!(matches!(
        r.favorite_pending_ids(0, 0),
        Err(ProfileError::InvalidQuery)
    ));
}

#[test]
fn deleted_details_are_skipped_and_the_edit_count_is_the_version() {
    let (_d, location, keys) = fixture();
    let o = options();
    apply_favorite_item_page(&location, &keys, &[change(1, 1), change(2, 1)], b"k1", &o).unwrap();
    let mut edited = detail(1, 2);
    edited.edit_count = 3;
    let mut deleted = detail(2, 2);
    deleted.flag = FAVORITE_FLAG_DELETED;
    let applied = apply_favorite_details(&location, &keys, &[edited, deleted], &o).unwrap();
    assert_eq!((applied.applied, applied.deleted), (vec![1], vec![2]));
    let reader = ProfileReader::open(
        location.clone(),
        keys.clone(),
        ReadOptions {
            stopped_or_consistent_snapshot: true,
            allow_plaintext: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(reader.favorite_item(1).unwrap().unwrap().version, 3);
    // The deleted item keeps its row, still waiting for details, until the
    // item stream deletes it.
    let row = reader.favorite_item(2).unwrap().unwrap();
    assert_eq!(
        (row.content.as_str(), row.sync_status, row.version),
        ("", Some(FavoriteSyncStatus::NoDetail), 0)
    );
}

#[test]
fn reindex_resets_only_the_indexed_range() {
    let (_d, location, keys) = fixture();
    let o = options();
    assert_eq!(
        apply_favorite_search_reindex(&location, &keys, &o).unwrap(),
        FavoriteSearchReindex::NoIndex
    );
    let db = Connection::open(search_path(&location)).unwrap();
    db.execute_batch("CREATE TABLE other(x)").unwrap();
    assert_eq!(
        apply_favorite_search_reindex(&location, &keys, &o).unwrap(),
        FavoriteSearchReindex::NoRange
    );
    db.execute_batch(SEARCH).unwrap();
    for _ in 0..2 {
        assert_eq!(
            apply_favorite_search_reindex(&location, &keys, &o).unwrap(),
            FavoriteSearchReindex::Reset
        );
    }
    let rows: Vec<(String, i64)> = db
        .prepare("SELECT Key,ValueInt64 FROM table_info ORDER BY Key")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    let expected = [
        ("fav_fts_end_id", 0),
        ("fav_fts_is_ready", 1),
        ("fav_fts_start_id", 0),
        ("fav_fts_table_version", 1),
    ];
    assert_eq!(
        rows,
        expected
            .map(|(key, value)| (key.to_string(), value))
            .to_vec()
    );
    // Without plaintext permission and without a key, the index is left alone.
    let strict = WriteOptions {
        allow_plaintext: false,
        ..options()
    };
    db.execute(
        "UPDATE table_info SET ValueInt64=5 WHERE Key='fav_fts_end_id'",
        [],
    )
    .unwrap();
    assert_eq!(
        apply_favorite_search_reindex(&location, &keys, &strict).unwrap(),
        FavoriteSearchReindex::NoIndex
    );
}

#[test]
fn a_search_index_of_another_layout_is_refused() {
    let (_d, location, keys) = fixture();
    Connection::open(search_path(&location))
        .unwrap()
        .execute_batch("CREATE TABLE table_info(Key TEXT PRIMARY KEY, Value INTEGER)")
        .unwrap();
    assert!(matches!(
        apply_favorite_search_reindex(&location, &keys, &options()),
        Err(ProfileError::UnsupportedSchema(_))
    ));
}
