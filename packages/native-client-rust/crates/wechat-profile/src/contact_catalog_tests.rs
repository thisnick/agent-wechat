use super::*;
use crate::{KeyFile, ListQuery, OwnedReaderCache, ProfileLocation, ReadOptions, SourceMessageId};
use rusqlite::Connection;

/// Contacts covering each relation, a block, missing and unreadable flags, and
/// the rows a list leaves out. `x'f20103312c32'` is a label list "1,2".
const CONTACTS: &str = "
INSERT INTO contact(id,username,local_type,flag,delete_flag,nick_name,remark,alias,description,extra_buffer) VALUES
 (1,'wx_friend',1,3,0,'Alice','Boss','a_alias','VIP',x'f20103312c32'),
 (2,'wx_blocked',1,11,0,'Bob',NULL,NULL,NULL,NULL),
 (3,'wx_non',0,0,0,'Carl',NULL,NULL,NULL,NULL),
 (4,'wx_non_blockbit',0,8,0,'Dan',NULL,NULL,NULL,NULL),
 (5,'wx_unknown_null',0,NULL,0,'Eve',NULL,NULL,NULL,NULL),
 (6,'wx_unknown_neg',0,-1,0,'Fay',NULL,NULL,NULL,NULL),
 (7,'wx_friend_wide',1,4294967297,0,'Gus',NULL,NULL,NULL,NULL),
 (8,'wx_unknown_wide',0,4294967296,0,'Hal',NULL,NULL,NULL,NULL),
 (9,'wx_deleted',1,3,1,'Del',NULL,NULL,NULL,NULL),
 (10,'wx_removed_3',3,0,0,'Rem3',NULL,NULL,NULL,NULL),
 (11,'wx_removed_4',4,2,0,'Rem4',NULL,NULL,NULL,NULL),
 (12,'room@chatroom',2,2,0,'Room',NULL,NULL,NULL,NULL),
 (13,'wx_null_del',1,3,NULL,'NullDel',NULL,NULL,NULL,NULL),
 (14,'wx_bad_extra',1,3,0,'BadExtra',NULL,NULL,NULL,x'ffff');
";

fn build_contact_db(path: &std::path::Path, with_name2id: bool) -> Connection {
    let dir = path.join("db_storage/contact");
    std::fs::create_dir_all(&dir).unwrap();
    let db = Connection::open(dir.join("contact.db")).unwrap();
    db.execute_batch(include_str!("layout/contact.db.sql"))
        .unwrap();
    db.execute_batch(CONTACTS).unwrap();
    if with_name2id {
        db.execute_batch("INSERT INTO name2id(rowid,username) SELECT id,username FROM contact")
            .unwrap();
    }
    db
}

fn open_plain(root: &std::path::Path) -> ProfileReader {
    ProfileReader::open(
        ProfileLocation::new(root).unwrap(),
        KeyFile::empty(root.file_name().unwrap().to_str().unwrap()),
        ReadOptions {
            allow_plaintext: true,
            stopped_or_consistent_snapshot: true,
            ..Default::default()
        },
    )
    .unwrap()
}

#[test]
fn contact_catalog_entries_filters_relations_blocked_and_labels_in_one_query() {
    for with_name2id in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("account");
        let db = build_contact_db(&root, with_name2id);
        drop(db);
        let reader = open_plain(&root);

        counters::take();
        let friends = reader
            .contact_catalog_entries(&ContactCatalogQuery {
                search_fields: true,
                ..Default::default()
            })
            .unwrap();
        let counts = counters::take();
        assert_eq!(counts.queries, 1);
        assert!(counts.scanned <= 14, "one pass over the table: {counts:?}");
        let friend_ids: Vec<&str> = friends.iter().map(|e| e.username.as_str()).collect();
        assert_eq!(
            friend_ids,
            vec![
                "wx_friend",
                "wx_blocked",
                "wx_friend_wide",
                "wx_null_del",
                "wx_bad_extra"
            ]
        );
        assert_eq!(friends[0].label_list.as_deref(), Some("1,2"));
        assert_eq!(friends[0].description.as_deref(), Some("VIP"));
        assert_eq!(friends[4].label_list, None);
        let plain = reader
            .contact_catalog_entries(&ContactCatalogQuery::default())
            .unwrap();
        assert_eq!(plain.len(), friends.len());
        assert_eq!(plain[0].remark.as_deref(), Some("Boss"));
        assert_eq!(
            (&plain[0].alias, &plain[0].description, &plain[0].label_list),
            (&None, &None, &None),
            "search-only fields are not read for a plain list"
        );

        let blocked = reader
            .contact_catalog_entries(&ContactCatalogQuery {
                relation: ContactCatalogRelation::All,
                blocked: Some(true),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(
            blocked
                .iter()
                .map(|e| e.username.as_str())
                .collect::<Vec<_>>(),
            vec!["wx_blocked"]
        );

        let non_contacts = reader
            .contact_catalog_entries(&ContactCatalogQuery {
                relation: ContactCatalogRelation::NonContact,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(
            non_contacts
                .iter()
                .map(|e| e.username.as_str())
                .collect::<Vec<_>>(),
            vec!["wx_non", "wx_non_blockbit"]
        );

        let unknown = reader
            .contact_catalog_entries(&ContactCatalogQuery {
                relation: ContactCatalogRelation::Unknown,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(
            unknown
                .iter()
                .map(|e| e.username.as_str())
                .collect::<Vec<_>>(),
            vec!["wx_unknown_null", "wx_unknown_neg", "wx_unknown_wide"]
        );

        let unblocked_all = reader
            .contact_catalog_entries(&ContactCatalogQuery {
                relation: ContactCatalogRelation::All,
                blocked: Some(false),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(unblocked_all.len(), 9);
        assert!(!unblocked_all.iter().any(|e| e.username == "wx_blocked"));

        let everyone = ContactCatalogQuery {
            relation: ContactCatalogRelation::All,
            ..Default::default()
        };
        assert_eq!(
            reader
                .contact_catalog_entries_up_to(&everyone, 10)
                .unwrap()
                .len(),
            10
        );
        assert!(matches!(
            reader.contact_catalog_entries_up_to(&everyone, 9),
            Err(ProfileError::ResourceLimit)
        ));
    }
}

#[test]
fn lookups_use_the_name_index_and_check_it_once_per_change() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("account");
    let db = build_contact_db(&root, true);
    db.execute_batch("PRAGMA journal_mode=WAL;").unwrap();
    // Add an extra deleted name2id entry (as official WeChat leaves behind) to confirm
    // extra name2id rows do not invalidate completeness.
    db.execute(
        "INSERT INTO name2id(rowid, username) VALUES(999, 'wx_gone')",
        [],
    )
    .unwrap();
    drop(db);

    let location = ProfileLocation::new(&root).unwrap();
    let keys = KeyFile::empty("account");
    let options = ReadOptions {
        allow_plaintext: true,
        stopped_or_consistent_snapshot: true,
        ..Default::default()
    };
    let mut cache = OwnedReaderCache::default();

    // The first read creates the WAL file, which changes the database's stamp.
    drop(cache.read(location.clone(), keys.clone(), options.clone()));
    counters::take();
    {
        let reader = cache
            .read(location.clone(), keys.clone(), options.clone())
            .unwrap();
        let wanted = vec![
            "wx_friend".to_owned(),
            "wx_non".to_owned(),
            "wx_missing".to_owned(),
            "wx_gone".to_owned(),
            "wx_friend".to_owned(),
        ];
        let map = reader.contacts_by_usernames(&wanted).unwrap();
        assert_eq!(map.len(), 2);
        assert_eq!(map["wx_friend"].label, "Boss");
        assert_eq!(map["wx_non"].label, "Carl");
        assert_eq!(reader.contact("wx_friend").unwrap().label, "Boss");
    }
    let first = counters::take();
    assert_eq!(first.scanned, 0, "a lookup reads only the rows it returns");
    assert_eq!(first.binding_checks, 1, "checked once on first use");

    // Second request against the same unchanged contact.db generation reuses the cached bool.
    {
        let reader = cache
            .read(location.clone(), keys.clone(), options.clone())
            .unwrap();
        let map = reader
            .contacts_by_usernames(&["wx_blocked".to_owned()])
            .unwrap();
        assert_eq!(map.len(), 1);
    }
    let second = counters::take();
    assert_eq!((second.queries, second.scanned), (1, 0));
    assert_eq!(
        second.binding_checks, 0,
        "the answer is kept while contact.db is unchanged"
    );

    // Mutating contact.db invalidates the cached completeness check.
    let writer = Connection::open(root.join("db_storage/contact/contact.db")).unwrap();
    writer
        .execute(
            "INSERT INTO contact(id, username, local_type, flag, delete_flag, nick_name) \
             VALUES(50, 'wx_unindexed', 1, 3, 0, 'Unindexed')",
            [],
        )
        .unwrap();
    drop(writer);

    let reader = cache.read(location, keys, options).unwrap();
    let map = reader
        .contacts_by_usernames(&["wx_unindexed".to_owned(), "wx_friend".to_owned()])
        .unwrap();
    assert_eq!(map.len(), 2);
    assert_eq!(map["wx_unindexed"].label, "Unindexed");
    let changed = counters::take();
    assert_eq!(
        changed.binding_checks, 1,
        "a changed contact.db is checked again"
    );
    assert!(changed.scanned > 0, "an incomplete name2id is not used");
}

#[test]
fn contacts_by_usernames_reads_past_odd_names_and_refuses_oversized_batches() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("account");
    let db = build_contact_db(&root, false);
    db.execute(
        "INSERT INTO contact(id, username, local_type, flag, delete_flag, nick_name) \
         VALUES(99, 'wx_friend', 1, 3, 0, 'Dup')",
        [],
    )
    .unwrap();
    drop(db);

    let reader = open_plain(&root);
    let contacts = reader
        .contacts_by_usernames(&["wx_friend", "wx_non", "a\0b", ""].map(str::to_owned))
        .unwrap();
    let labels: Vec<_> = contacts
        .iter()
        .map(|(name, contact)| (name.as_str(), contact.label.as_str()))
        .collect();
    assert_eq!(labels, [("wx_friend", "Boss"), ("wx_non", "Carl")]);
    let too_many: Vec<String> = (0..201).map(|i| format!("u_{i}")).collect();
    assert!(matches!(
        reader.contacts_by_usernames(&too_many),
        Err(ProfileError::InvalidQuery)
    ));
    assert!(reader.contacts_by_usernames(&[]).unwrap().is_empty());
}

/// Lists read contacts after checking the whole of `name2id`, and saves look up
/// one name at a time ([`contact_id`]). Both must mean the same row.
#[test]
fn lists_and_saves_find_the_same_contact() {
    let duplicate = "INSERT INTO contact(id,username,local_type,flag,delete_flag,nick_name) \
                     VALUES(99,'wx_friend',1,3,0,'Dup');";
    let second_numbered = format!("{duplicate} UPDATE name2id SET rowid=99 WHERE rowid=1;");
    let cases = [
        ("complete", true, "", 1),
        ("empty", false, "", 1),
        ("one name missing", true, "DELETE FROM name2id WHERE rowid=1;", 1),
        // Its number is a row that isn't there, or another contact's.
        ("wrong", true, "UPDATE name2id SET rowid=70 WHERE rowid=1;", 1),
        (
            "swapped",
            true,
            "UPDATE name2id SET rowid=70 WHERE rowid=1;\
             UPDATE name2id SET rowid=1 WHERE rowid=2;\
             UPDATE name2id SET rowid=2 WHERE rowid=70;",
            1,
        ),
        ("two rows, the first numbered", true, duplicate, 1),
        (
            "two rows, the second numbered",
            true,
            second_numbered.as_str(),
            99,
        ),
        ("two rows, none numbered", false, duplicate, 1),
    ];
    for (case, with_name2id, change, friend) in cases {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("account");
        let db = build_contact_db(&root, with_name2id);
        db.execute_batch(change).unwrap();
        let names: Vec<String> = db
            .prepare("SELECT DISTINCT username FROM contact")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let saved: BTreeMap<String, String> = names
            .iter()
            .map(|name| {
                let id = contact_id(&db, name).unwrap().unwrap();
                (name.clone(), id.to_string())
            })
            .collect();
        drop(db);
        assert_eq!(saved["wx_friend"], friend.to_string(), "{case}");

        let reader = open_plain(&root);
        let listed: BTreeMap<String, String> = reader
            .contacts_by_usernames(&names)
            .unwrap()
            .into_iter()
            .map(|(name, contact)| (name, contact.local_id))
            .collect();
        assert_eq!(listed, saved, "{case}");
        for name in &names {
            // Reading one contact refuses to choose between two rows.
            match reader.contact(name) {
                Ok(contact) => assert_eq!(contact.local_id, saved[name], "{case}"),
                Err(error) => assert!(
                    matches!(error, ProfileError::InvalidMetadata)
                        && name == "wx_friend"
                        && case.starts_with("two rows"),
                    "{case}: {name}: {error}"
                ),
            }
        }
    }
}

/// A pinned and muted friend and a muted group, each with a chat, and one
/// message in the group. Returns the group's message table.
fn build_chats(root: &std::path::Path, with_name2id: bool) -> String {
    let cdb = build_contact_db(root, with_name2id);
    cdb.execute_batch(
        "UPDATE contact SET flag=flag|0x800|0x200 WHERE username='wx_friend';\
         UPDATE contact SET chat_room_notify=0,is_in_chat_room=1,flag=0x10000002 \
          WHERE username='room@chatroom';",
    )
    .unwrap();
    cdb.execute(
        "INSERT INTO chat_room(id, username, owner, ext_buffer) VALUES(12, 'room@chatroom', 'wx_friend', x'')",
        [],
    )
    .unwrap();
    cdb.execute(
        "INSERT INTO chatroom_member(room_id, member_id) VALUES(12, 1)",
        [],
    )
    .unwrap();
    drop(cdb);

    let sdir = root.join("db_storage/session");
    std::fs::create_dir_all(&sdir).unwrap();
    let sdb = Connection::open(sdir.join("session.db")).unwrap();
    sdb.execute_batch(include_str!("layout/session.db.sql"))
        .unwrap();
    sdb.execute(
        "INSERT INTO SessionTable(username, unread_count, sort_timestamp, last_timestamp) \
         VALUES('wx_friend', 0, 100, 100), ('room@chatroom', 0, 90, 90)",
        [],
    )
    .unwrap();
    drop(sdb);

    let mdir = root.join("db_storage/message");
    std::fs::create_dir_all(&mdir).unwrap();
    let mdb = Connection::open(mdir.join("message_0.db")).unwrap();
    let table = format!("Msg_{:x}", md5::Md5::digest(b"room@chatroom"));
    mdb.execute_batch(&format!(
        "CREATE TABLE Name2Id(user_name TEXT PRIMARY KEY, is_session INTEGER);\
         INSERT INTO Name2Id(rowid, user_name, is_session) VALUES(1, 'room@chatroom', 1), (2, 'wx_friend', 0);\
         CREATE TABLE {table}(\
             local_id INTEGER PRIMARY KEY, server_id INTEGER, local_type INTEGER,\
             create_time INTEGER, sort_seq INTEGER, real_sender_id INTEGER,\
             message_content TEXT, source TEXT, WCDB_CT_message_content INTEGER, WCDB_CT_source INTEGER\
         );\
         INSERT INTO {table} VALUES(1, 501, 1, 100, 100000, 2, 'wx_friend:\nhi', '', 0, 0);"
    ))
    .unwrap();
    drop(mdb);
    table
}

#[test]
fn chat_reads_are_the_same_with_the_name_index_and_do_not_scan_for_it() {
    let read = |with_name2id| {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("account");
        let table = build_chats(&root, with_name2id);
        let reader = open_plain(&root);
        read_chats(&reader, table, with_name2id)
    };
    assert_eq!(read(true), read(false));
}

/// Checks the reads a chat list and a group need, and returns their values.
fn read_chats(reader: &ProfileReader, table: String, indexed: bool) -> String {
    counters::take();

    let threads = reader.threads(&ListQuery::default()).unwrap();
    assert_eq!(threads.items[0].label, "Boss");
    let groups = reader.groups(&ListQuery::default()).unwrap();
    assert_eq!(groups.items[0].label, "Room");
    let refs = reader
        .message_references(Some("room@chatroom"), 100)
        .unwrap();
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].peer.as_deref(), Some("room@chatroom"));
    let by_ids = reader
        .messages_by_ids(
            &[SourceMessageId {
                database: "message/message_0.db".into(),
                table,
                local_id: "1".into(),
            }],
            None,
        )
        .unwrap();
    assert_eq!(by_ids.len(), 1);
    assert_eq!(by_ids[0].peer.as_deref(), Some("room@chatroom"));
    let by_srv = reader
        .messages_by_server_id("room@chatroom", "501", None)
        .unwrap();
    assert_eq!(by_srv.len(), 1);
    let mut visited = 0usize;
    reader
        .visit_messages_by_server_ids::<ProfileError>(
            &[("room@chatroom".into(), "501".into())],
            None,
            |_| {
                visited += 1;
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(visited, 1);

    let counts = counters::take();
    assert_eq!(
        counts.label_scans, 0,
        "no read collects every contact's name"
    );
    assert_eq!(
        counts.scanned == 0,
        indexed,
        "names come from the index when it is complete: {counts:?}"
    );

    let peers = vec!["wx_friend".to_owned(), "room@chatroom".to_owned()];
    let pinned = reader.thread_pinned(&peers).unwrap();
    assert_eq!(pinned["wx_friend"], Some(true));
    let muted = reader.thread_muted(&peers).unwrap();
    assert_eq!(muted["wx_friend"], Some(true));
    assert_eq!(muted["room@chatroom"], Some(true));
    let folded = reader.thread_folded(&peers).unwrap();
    assert_eq!(folded["room@chatroom"], Some(true));
    let metadata = reader.peer_metadata(&peers).unwrap();
    assert_eq!(metadata["wx_friend"].local_type, Some(1));
    let contacts: Vec<_> = reader
        .contacts(&ListQuery::default())
        .unwrap()
        .items
        .into_iter()
        .map(|contact| (contact.username, contact.label))
        .collect();
    format!("{pinned:?} {muted:?} {folded:?} {metadata:?} {contacts:?}")
}
