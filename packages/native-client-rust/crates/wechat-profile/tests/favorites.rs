//! Favorites sync into `favorite/favorite.db`: the official layout, sync pages,
//! item details, tag links and the typed reads. All data is synthetic.
use rusqlite::Connection;
use std::fs;
use wechat_profile::*;

const LAYOUT: &str = include_str!("../src/layout/favorite.db.sql");
const BIG_ID: u32 = 0x8000_0001;
/// Cursor bytes that are not valid UTF-8.
const ITEM_KEY: &[u8] = b"\x0a\x04\xff\xfe\x00items";
const TAG_KEY: &[u8] = b"\x0a\x02\xc3\x28tags";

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

fn raw(location: &ProfileLocation) -> Connection {
    Connection::open(location.root().join("db_storage").join(FAVORITE_DATABASE)).unwrap()
}

fn options(allow_plaintext: bool) -> WriteOptions {
    WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext,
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

fn item(id: u32, item_type: i32, flag: u32, update_time: u32) -> FavoriteItemChange {
    FavoriteItemChange {
        id,
        item_type,
        flag,
        update_time,
        update_seq: update_time + 1,
    }
}

fn tag(id: u32, name: &str, deleted: bool) -> FavoriteTagChange {
    FavoriteTagChange {
        id,
        name: name.into(),
        deleted,
        seq: id * 10,
    }
}

fn favitem(from: &str, chat: &str, source: &str, tags: &[u32]) -> String {
    let tags: String = tags.iter().map(|t| format!("<tagid>{t}</tagid>")).collect();
    format!(
        "<favitem type=\"1\"><desc>synthetic</desc><source sourcetype=\"1\"><fromusr>{from}</fromusr>\
         <realchatname>{chat}</realchatname><sourceid>{source}</sourceid></source>\
         <tagidlist>{tags}</tagidlist></favitem>"
    )
}

fn detail(id: u32, update_time: u32, xml: String) -> FavoriteDetail {
    FavoriteDetail {
        id,
        flag: 0,
        update_time,
        update_seq: update_time + 1,
        edit_count: 1,
        xml,
    }
}

/// Server IDs of every item waiting for details, in row order.
fn pending(r: &ProfileReader) -> Vec<u32> {
    r.favorite_pending_ids(0, 50)
        .unwrap()
        .into_iter()
        .map(|item| item.id)
        .collect()
}

fn int(db: &Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn layout_is_the_official_schema_in_creation_order() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(LAYOUT).unwrap();
    let mut statement = db
        .prepare(
            "SELECT type,name,sql FROM sqlite_master WHERE sql IS NOT NULL \
             AND name!='sqlite_sequence' ORDER BY rowid",
        )
        .unwrap();
    let rows: Vec<(String, String, String)> = statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    let text: String = rows.iter().map(|(_, _, sql)| format!("{sql};\n")).collect();
    assert_eq!(text, LAYOUT);
    let names: Vec<_> = rows
        .iter()
        .map(|(kind, name, _)| format!("{kind} {name}"))
        .collect();
    assert_eq!(
        names[..6],
        [
            "table fav_db_item",
            "table fav_tag_db_item",
            "table fav_bind_tag_db_item",
            "table config",
            "table buff",
            "table Name2Id",
        ]
    );
    assert_eq!(names.iter().filter(|n| n.starts_with("index ")).count(), 15);
    assert_eq!(int(&db, "PRAGMA user_version"), 0);
    // Both AUTOINCREMENT tables are tracked in sqlite_sequence.
    assert_eq!(
        int(
            &db,
            "SELECT count(*) FROM sqlite_master WHERE name='sqlite_sequence'"
        ),
        1
    );
}

#[test]
fn pages_and_details_are_stored_as_the_official_client_stores_them() {
    let (_d, location, keys) = fixture();
    let o = options(true);
    let tags = apply_favorite_tag_page(
        &location,
        &keys,
        &[
            tag(7, "work", false),
            tag(9, "home", false),
            tag(0, "x", false),
        ],
        TAG_KEY,
        &o,
    )
    .unwrap();
    assert_eq!((tags.saved, tags.skipped), (vec![7, 9], 1));
    let page = apply_favorite_item_page(
        &location,
        &keys,
        &[
            item(100, 1, 0, 1_700_000_000),
            item(BIG_ID, 5, 0, 1_700_000_100),
            item(0, 1, 0, 1),
        ],
        ITEM_KEY,
        &o,
    )
    .unwrap();
    assert_eq!((page.added, page.skipped), (vec![100, BIG_ID], 1));
    let db = raw(&location);
    // The sync message's signed ID is stored sign-extended.
    assert_eq!(
        int(&db, "SELECT server_id FROM fav_db_item WHERE type=5"),
        -2_147_483_647
    );
    assert_eq!(
        int(&db, "SELECT count(*) FROM fav_db_item WHERE sync_status=1 AND upload_status=2 AND content=''"),
        2
    );
    let r = reader(&location, &keys);
    assert_eq!(pending(&r), vec![100, BIG_ID]);
    assert_eq!(
        r.favorite_sync_key(FavoriteSyncKey::Items)
            .unwrap()
            .unwrap(),
        ITEM_KEY
    );
    assert_eq!(
        r.favorite_sync_key(FavoriteSyncKey::Tags).unwrap().unwrap(),
        TAG_KEY
    );
    // Items without details are left out of the list unless asked for.
    assert!(r
        .favorite_items(&FavoriteQuery::default())
        .unwrap()
        .items
        .is_empty());
    let applied = apply_favorite_details(
        &location,
        &keys,
        &[
            detail(
                100,
                1_700_000_000,
                favitem("wxid_synthetic_a", "", "src-1", &[7, 8]),
            ),
            detail(
                BIG_ID,
                1_700_000_100,
                favitem("wxid_synthetic_a", "room@chatroom", "", &[9, 9]),
            ),
            detail(555, 1, favitem("wxid_synthetic_b", "", "", &[])),
        ],
        &o,
    )
    .unwrap();
    // Item 100 names tag 8, which isn't stored, so it stays pending.
    assert_eq!(applied.applied, vec![BIG_ID]);
    assert_eq!(applied.missing, vec![555]);
    assert_eq!(
        applied.unknown_tags,
        vec![FavoriteUnknownTag { item: 100, tag: 8 }]
    );
    // Name2Id rows are shared: one row per name, and no row for an empty name.
    assert_eq!(int(&db, "SELECT count(*) FROM Name2Id"), 2);
    assert_eq!(
        int(
            &db,
            "SELECT count(DISTINCT fromusr_id) FROM fav_db_item WHERE fromusr_id!=0"
        ),
        1
    );
    assert_eq!(
        int(&db, "SELECT realchatname_id FROM fav_db_item WHERE type=1"),
        0
    );
    assert_eq!(
        int(
            &db,
            "SELECT count(*) FROM fav_db_item f JOIN Name2Id n ON n.rowid=f.realchatname_id \
             WHERE n.user_name='room@chatroom' AND f.realchatname='room@chatroom'"
        ),
        1
    );
    assert_eq!(
        int(
            &db,
            "SELECT count(*) FROM fav_db_item WHERE upload_status=2 AND version=1 \
             AND ext_buf='' AND trans_res_status=0 AND upload_error_code=0"
        ),
        2
    );
    assert_eq!(
        int(
            &db,
            "SELECT count(*) FROM fav_bind_tag_db_item b JOIN fav_tag_db_item t ON t.local_id=b.tag_local_id \
             JOIN fav_db_item f ON f.local_id=b.fav_local_id \
             WHERE b.op_code=1 AND b.tag_server_id=t.server_id AND b.fav_server_id=f.server_id"
        ),
        2
    );
    // The cursor keeps its bytes and SQLite type TEXT.
    assert_eq!(
        db.query_row(
            "SELECT typeof(ValueStdStr),CAST(ValueStdStr AS BLOB),ValueInt64,typeof(ValueBlob) FROM config \
             WHERE Key='fav_sync_key'",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, i64>(2)?, r.get::<_, String>(3)?)),
        )
        .unwrap(),
        ("text".into(), ITEM_KEY.to_vec(), 0, "blob".into())
    );
    let r = reader(&location, &keys);
    assert_eq!(pending(&r), vec![100]);
    let big = r.favorite_item(BIG_ID).unwrap().unwrap();
    assert_eq!(big.tag_ids, vec![9]);
    assert_eq!(big.real_chat_name, "room@chatroom");
    assert_eq!(big.sync_status, Some(FavoriteSyncStatus::Complete));
    assert_eq!(big.upload_status, Some(FavoriteUploadStatus::Uploaded));
    let first = r.favorite_item(100).unwrap().unwrap();
    assert_eq!(
        (first.source_id.as_str(), first.tag_ids.clone()),
        ("src-1", vec![7])
    );
    assert!(first.content.starts_with("<favitem"));
    let tags = r.favorite_tags().unwrap();
    assert_eq!(
        tags.iter()
            .map(|t| (t.id, t.name.as_str(), t.item_count))
            .collect::<Vec<_>>(),
        vec![(7, "work", 1), (9, "home", 1)]
    );
}

#[test]
fn list_filters_and_pages_newest_first() {
    let (_d, location, keys) = fixture();
    let o = options(true);
    apply_favorite_tag_page(&location, &keys, &[tag(7, "work", false)], TAG_KEY, &o).unwrap();
    let changes: Vec<_> = (1..=5)
        .map(|id| item(id, if id % 2 == 0 { 2 } else { 1 }, 0, 1000 + id))
        .collect();
    apply_favorite_item_page(&location, &keys, &changes, ITEM_KEY, &o).unwrap();
    let details: Vec<_> = (1..=5)
        .map(|id| {
            let tags: &[u32] = if id <= 2 { &[7] } else { &[] };
            detail(id, 1000 + id, favitem("wxid_synthetic", "", "", tags))
        })
        .collect();
    apply_favorite_details(&location, &keys, &details, &o).unwrap();
    let r = reader(&location, &keys);
    let ids = |page: &FavoritePage| page.items.iter().map(|i| i.id).collect::<Vec<_>>();
    let mut query = FavoriteQuery {
        limit: Some(2),
        ..Default::default()
    };
    let mut seen = vec![];
    loop {
        let page = r.favorite_items(&query).unwrap();
        seen.extend(ids(&page));
        match page.next_cursor {
            Some(cursor) => query.cursor = Some(cursor),
            None => break,
        }
    }
    assert_eq!(seen, vec![5, 4, 3, 2, 1]);
    let by_type = r
        .favorite_items(&FavoriteQuery {
            item_type: Some(2),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(ids(&by_type), vec![4, 2]);
    let by_tag = r
        .favorite_items(&FavoriteQuery {
            tag: Some(7),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(ids(&by_tag), vec![2, 1]);
    // A cursor belongs to its query.
    let first = r
        .favorite_items(&FavoriteQuery {
            limit: Some(1),
            ..Default::default()
        })
        .unwrap();
    assert!(matches!(
        r.favorite_items(&FavoriteQuery {
            tag: Some(7),
            cursor: first.next_cursor,
            ..Default::default()
        }),
        Err(ProfileError::InvalidCursor)
    ));
}

#[test]
fn updates_tombstones_and_deleted_tags_follow_the_official_rules() {
    let (_d, location, keys) = fixture();
    let o = options(true);
    apply_favorite_tag_page(
        &location,
        &keys,
        &[tag(7, "work", false), tag(9, "home", false)],
        TAG_KEY,
        &o,
    )
    .unwrap();
    apply_favorite_item_page(
        &location,
        &keys,
        &[item(1, 1, 0, 10), item(2, 1, 0, 10), item(3, 1, 0, 10)],
        ITEM_KEY,
        &o,
    )
    .unwrap();
    apply_favorite_details(
        &location,
        &keys,
        &[
            detail(1, 10, favitem("wxid_synthetic", "", "", &[7, 9])),
            detail(2, 10, favitem("wxid_synthetic", "", "", &[7])),
        ],
        &o,
    )
    .unwrap();
    let db = raw(&location);
    assert_eq!(int(&db, "SELECT count(*) FROM fav_bind_tag_db_item"), 3);
    // Item 1 changes (complete -> needs update); item 3 still has no details.
    let page = apply_favorite_item_page(
        &location,
        &keys,
        &[
            item(1, 2, 0, 20),
            item(3, 1, 0, 20),
            item(2, 1, FAVORITE_FLAG_DELETED, 20),
            item(99, 1, FAVORITE_FLAG_DELETED, 20),
        ],
        b"next",
        &o,
    )
    .unwrap();
    assert_eq!((page.updated, page.deleted), (vec![1, 3], vec![2]));
    assert_eq!(
        int(
            &db,
            "SELECT sync_status*100+type*10+(update_time=20) FROM fav_db_item WHERE server_id=1"
        ),
        221
    );
    assert_eq!(
        int(&db, "SELECT sync_status FROM fav_db_item WHERE server_id=3"),
        1
    );
    assert_eq!(
        int(
            &db,
            "SELECT count(*) FROM fav_db_item WHERE server_id IN (2,99)"
        ),
        0
    );
    assert_eq!(
        int(
            &db,
            "SELECT count(*) FROM fav_bind_tag_db_item WHERE fav_server_id=2"
        ),
        0
    );
    // The item keeps its content until the new details arrive.
    assert!(reader(&location, &keys)
        .favorite_item(1)
        .unwrap()
        .unwrap()
        .content
        .starts_with("<favitem"));
    assert_eq!(pending(&reader(&location, &keys)), vec![1, 3]);
    // Renaming keeps the row; deleting removes it and its links.
    let tags = apply_favorite_tag_page(
        &location,
        &keys,
        &[tag(9, "renamed", false), tag(7, "", true)],
        b"t2",
        &o,
    )
    .unwrap();
    assert_eq!((tags.saved, tags.deleted), (vec![9], vec![7]));
    let r = reader(&location, &keys);
    assert_eq!(
        r.favorite_tags()
            .unwrap()
            .iter()
            .map(|t| (t.id, t.name.clone(), t.item_count))
            .collect::<Vec<_>>(),
        vec![(9, "renamed".to_string(), 1)]
    );
    assert_eq!(r.favorite_item(1).unwrap().unwrap().tag_ids, vec![9]);
    assert_eq!(
        r.favorite_sync_key(FavoriteSyncKey::Items)
            .unwrap()
            .unwrap(),
        b"next"
    );
}

#[test]
fn unreadable_details_stay_pending_and_bad_input_is_refused() {
    let (_d, location, keys) = fixture();
    let o = options(true);
    apply_favorite_item_page(
        &location,
        &keys,
        &[item(1, 1, 0, 10), item(2, 1, 0, 10)],
        ITEM_KEY,
        &o,
    )
    .unwrap();
    let applied = apply_favorite_details(
        &location,
        &keys,
        &[
            detail(1, 10, "<msg/>".into()),
            detail(2, 10, favitem("bad\u{1}name", "", "", &[])),
        ],
        &o,
    )
    .unwrap();
    assert_eq!(applied.rejected, vec![1, 2]);
    assert_eq!(pending(&reader(&location, &keys)), vec![1, 2]);
    assert!(matches!(
        apply_favorite_item_page(&location, &keys, &[], b"", &o),
        Err(ProfileError::InvalidMetadata)
    ));
    assert!(matches!(
        apply_favorite_item_page(&location, &keys, &[], ITEM_KEY, &options(false)),
        Err(ProfileError::KeyUnavailable(_))
    ));
}

#[test]
fn an_unknown_layout_is_refused_for_writes_and_reads() {
    let (_d, location, keys) = fixture();
    raw(&location)
        .execute_batch("ALTER TABLE fav_db_item ADD COLUMN future TEXT")
        .unwrap();
    assert!(matches!(
        apply_favorite_item_page(
            &location,
            &keys,
            &[item(1, 1, 0, 10)],
            ITEM_KEY,
            &options(true)
        ),
        Err(ProfileError::UnsupportedSchema(_))
    ));
    assert_eq!(int(&raw(&location), "SELECT count(*) FROM fav_db_item"), 0);
    assert!(matches!(
        reader(&location, &keys).favorite_tags(),
        Err(ProfileError::UnsupportedSchema(_))
    ));
}

#[test]
fn a_profile_without_favorites_gets_an_empty_official_database() {
    let root = tempfile::tempdir().unwrap();
    let password = [42; 32];
    let (location, mut keys, _) =
        initialize_profile(root.path().join("account"), &password).unwrap();
    assert!(keys.databases.contains_key(FAVORITE_DATABASE));
    // An older profile: no favorite.db yet, but another file in its folder.
    let folder = location.root().join("db_storage/favorite");
    fs::remove_file(folder.join("favorite.db")).unwrap();
    keys.databases.remove(FAVORITE_DATABASE);
    fs::write(folder.join("unknown.bin"), b"kept").unwrap();
    let o = options(false);
    assert!(reader(&location, &keys)
        .favorite_items(&FavoriteQuery::default())
        .unwrap()
        .items
        .is_empty());
    assert!(matches!(
        apply_initialize_favorites(&location, &keys, &[43; 32], &o),
        Err(ProfileError::KeyMismatch(_))
    ));
    let key = apply_initialize_favorites(&location, &keys, &password, &o).unwrap();
    assert_eq!(key.relative_path, FAVORITE_DATABASE);
    keys.databases.insert(key.relative_path.clone(), key);
    assert_eq!(
        verify_profile_password(&location, &keys, &password).unwrap(),
        11
    );
    assert_eq!(fs::read(folder.join("unknown.bin")).unwrap(), b"kept");
    let before = fs::read(folder.join("favorite.db")).unwrap();
    assert!(apply_initialize_favorites(&location, &keys, &password, &o).is_err());
    assert_eq!(fs::read(folder.join("favorite.db")).unwrap(), before);
    apply_favorite_item_page(&location, &keys, &[item(1, 1, 0, 10)], ITEM_KEY, &o).unwrap();
    let r = ProfileReader::open(
        location.clone(),
        keys.clone(),
        ReadOptions {
            stopped_or_consistent_snapshot: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(pending(&r), vec![1]);
    assert_eq!(
        r.favorite_sync_key(FavoriteSyncKey::Items)
            .unwrap()
            .unwrap(),
        ITEM_KEY
    );
}
