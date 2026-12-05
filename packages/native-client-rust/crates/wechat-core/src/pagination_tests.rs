use super::*;
use std::sync::Arc;
fn rows(ids: &[(&str, &str)]) -> Vec<Value> {
    ids.iter()
        .map(|(id, name)| json!({"id":id,"displayName":name}))
        .collect()
}
fn metadata(ids: &[&str]) -> Value {
    json!({"sourceGeneration":"test","coverage":"partial","order":ids})
}
#[test]
fn paging_retains_membership_order_updates_and_tombstones_across_restart() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("store");
    let core = Core::new(Arc::new(wechat_store::Store::open(&path).unwrap()), None).unwrap();
    core.create_account("a").unwrap();
    let first = core
        .paginate_values(
            "a",
            "query",
            &CatalogQuery {
                limit: Some(1),
                search: Some("match".into()),
                ..Default::default()
            },
            rows(&[("a", "match a"), ("b", "match b"), ("c", "match c")]),
            metadata(&["a", "b", "c"]),
        )
        .unwrap();
    let cursor = first["nextCursor"].as_str().unwrap().to_owned();
    drop(core);
    let core = Core::new(Arc::new(wechat_store::Store::open(&path).unwrap()), None).unwrap();
    let second = core
        .paginate_values(
            "a",
            "query",
            &CatalogQuery {
                limit: Some(2),
                cursor: Some(cursor.clone()),
                search: Some("match".into()),
                ..Default::default()
            },
            rows(&[("d", "match late old timestamp"), ("b", "renamed")]),
            metadata(&["d", "b"]),
        )
        .unwrap();
    assert_eq!(second["items"][0]["id"], "b");
    assert_eq!(second["items"][0]["displayName"], "renamed");
    assert_eq!(second["items"][1]["id"], "c");
    assert_eq!(second["items"][1]["deleted"], true);
    assert!(second["nextCursor"].is_null());
    assert!(core
        .paginate_values(
            "a",
            "other-query",
            &CatalogQuery {
                cursor: Some(cursor),
                ..Default::default()
            },
            rows(&[]),
            metadata(&[])
        )
        .unwrap_err()
        .to_string()
        .contains("invalid_cursor"));
}
#[test]
fn thread_order_uses_saved_pins_and_timestamps_before_paging_and_retains_old_views() {
    let temp = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let profile = temp.path().join("fixture");
    let password = [42u8; 32];
    let (_, keys, _) = wechat_profile::initialize_profile(&profile, &password).unwrap();
    let open = |relative: &str| {
        let db = rusqlite::Connection::open(profile.join("db_storage").join(relative)).unwrap();
        assert_eq!(
            unsafe { rusqlite::ffi::sqlite3_key(db.handle(), password.as_ptr().cast(), 32) },
            0
        );
        db.execute_batch(
            "PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;",
        )
        .unwrap();
        db
    };
    let contact = open("contact/contact.db");
    let session = open("session/session.db");
    for index in 0..205 {
        let peer = format!("peer{index:03}");
        contact
            .execute(
                "INSERT INTO contact(username,local_type,flag,delete_flag) VALUES(?1,1,?2,0)",
                rusqlite::params![peer, if index >= 203 { 0x801 } else { 1 }],
            )
            .unwrap();
        let sort = if index == 204 { 1 } else { 1000 - index };
        let last = match index {
            203 => 1002,
            202 => 2000,
            _ => sort,
        };
        session
            .execute(
                "INSERT INTO SessionTable(username,sort_timestamp,last_timestamp) VALUES(?1,?2,?3)",
                rusqlite::params![peer, sort, last],
            )
            .unwrap();
    }
    drop(contact);
    drop(session);
    let store = Arc::new(wechat_store::Store::open(&temp.path().join("data")).unwrap());
    store.attach("a", &profile, true).unwrap();
    let key_path = temp.path().join("keys.json");
    keys.write_new(&key_path).unwrap();
    store.set_keys_file("a", &key_path).unwrap();
    let core = Core::new(store, None).unwrap();
    let first = core
        .catalog_page(
            "a",
            "threads",
            None,
            &CatalogQuery {
                limit: Some(2),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(first["items"][0]["id"], "peer203");
    assert_eq!(first["items"][1]["id"], "peer204");
    let cursor = first["nextCursor"].as_str().unwrap().to_owned();
    let old_order = first["order"].clone();
    // Unpinning changes the canonical sort timestamp. New messages can
    // have a newer last timestamp than their saved sort timestamp.
    let contact = open("contact/contact.db");
    contact
        .execute("UPDATE contact SET flag=1 WHERE username='peer203'", [])
        .unwrap();
    drop(contact);
    let session = open("session/session.db");
    session
        .execute(
            "UPDATE SessionTable SET sort_timestamp=2500 WHERE username='peer203'",
            [],
        )
        .unwrap();
    session
        .execute(
            "UPDATE SessionTable SET last_timestamp=3000 WHERE username IN ('peer200','peer201')",
            [],
        )
        .unwrap();
    drop(session);
    let fresh = core
        .catalog_page(
            "a",
            "threads",
            None,
            &CatalogQuery {
                limit: Some(5),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        fresh["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["peer204", "peer200", "peer201", "peer203", "peer202"]
    );
    assert!(fresh["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|item| item.get("sortTimestamp").is_none() && item.get("lastTimestamp").is_none()));
    let later = core
        .catalog_page(
            "a",
            "threads",
            None,
            &CatalogQuery {
                limit: Some(2),
                cursor: Some(cursor),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(later["order"], old_order);
    assert_eq!(later["items"][0]["id"], "peer202");
    assert_eq!(later["items"][1]["id"], "peer000");
}

#[test]
fn member_search_matches_nickname_alias_and_name_in_group_behind_a_remark() {
    let temp = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let profile = temp.path().join("fixture");
    let password = [42u8; 32];
    let (_, keys, _) = wechat_profile::initialize_profile(&profile, &password).unwrap();
    let contact =
        rusqlite::Connection::open(profile.join("db_storage/contact/contact.db")).unwrap();
    assert_eq!(
        unsafe { rusqlite::ffi::sqlite3_key(contact.handle(), password.as_ptr().cast(), 32) },
        0
    );
    contact
        .execute_batch(
            "PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;",
        )
        .unwrap();
    // Each member's saved name in the group, encoded as the official
    // chat_room.ext_buffer stores it.
    let mut names_in_group = Vec::new();
    for (username, name) in [("wxid_a1", "Lantern"), ("wxid_b2", "Quiet")] {
        let mut entry = vec![0x0a, username.len() as u8];
        entry.extend_from_slice(username.as_bytes());
        entry.extend([0x12, name.len() as u8]);
        entry.extend_from_slice(name.as_bytes());
        names_in_group.extend([0x0a, entry.len() as u8]);
        names_in_group.extend(entry);
    }
    contact
        .execute_batch(
            "INSERT INTO contact(id,username,nick_name,remark,alias,local_type,delete_flag) VALUES
                 (1,'room@chatroom','Room',NULL,NULL,2,0),
                 (2,'wxid_a1','Serena','Book club','sreads42',1,0),
                 (3,'wxid_b2','Other',NULL,NULL,1,0);
                 INSERT INTO chatroom_member(room_id,member_id) VALUES(1,2),(1,3);",
        )
        .unwrap();
    contact
            .execute(
                "INSERT INTO chat_room(id,username,owner,ext_buffer) VALUES(1,'room@chatroom','wxid_b2',?1)",
                [names_in_group],
            )
            .unwrap();
    drop(contact);
    let store = Arc::new(wechat_store::Store::open(&temp.path().join("data")).unwrap());
    store.attach("a", &profile, true).unwrap();
    let key_path = temp.path().join("keys.json");
    keys.write_new(&key_path).unwrap();
    store.set_keys_file("a", &key_path).unwrap();
    let core = Core::new(store, None).unwrap();
    let search = |text: &str| {
        let page = core
            .catalog_page(
                "a",
                "members",
                Some("room@chatroom"),
                &CatalogQuery {
                    search: Some(text.to_owned()),
                    ..Default::default()
                },
            )
            .unwrap();
        page["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    // The remark is the display name, so the nickname, WeChat ID and name
    // in the group are only searchable as their own fields.
    assert_eq!(search("book"), ["wxid_a1"]);
    assert_eq!(search("SERENA"), ["wxid_a1"]);
    assert_eq!(search("sreads42"), ["wxid_a1"]);
    assert_eq!(search("lantern"), ["wxid_a1"]);
    assert_eq!(search("serena lantern"), ["wxid_a1"]);
    assert_eq!(search("quiet"), ["wxid_b2"]);
    assert!(search("serena quiet").is_empty());
    let page = core
        .catalog_page(
            "a",
            "members",
            Some("room@chatroom"),
            &CatalogQuery::default(),
        )
        .unwrap();
    let member = &page["items"][0];
    assert_eq!(member["displayName"], "Book club");
    assert_eq!(member["nickname"], "Serena");
    assert_eq!(member["alias"], "sreads42");
    assert_eq!(member["roomDisplayName"], "Lantern");
    assert_eq!(page["items"][1]["alias"], Value::Null);
}

#[test]
fn account_message_search_retains_cross_thread_membership_and_peers() {
    use md5::Digest;
    let temp = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let profile = temp.path().join("fixture");
    let password = [42u8; 32];
    let (_, keys, _) = wechat_profile::initialize_profile(&profile, &password).unwrap();
    let database = profile.join("db_storage/message/message_0.db");
    let db = rusqlite::Connection::open(&database).unwrap();
    assert_eq!(
        unsafe { rusqlite::ffi::sqlite3_key(db.handle(), password.as_ptr().cast(), 32) },
        0
    );
    db.execute_batch(
        "PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;",
    )
    .unwrap();
    for (index, peer) in [(1, "first-peer"), (2, "second@chatroom")] {
        let table = format!("Msg_{:x}", md5::Md5::digest(peer.as_bytes()));
        db.execute(
            "INSERT INTO Name2Id(rowid,user_name,is_session)VALUES(?1,?2,1)",
            rusqlite::params![index, peer],
        )
        .unwrap();
        db.execute_batch(&format!("CREATE TABLE {table}(local_id INTEGER PRIMARY KEY,server_id INTEGER,local_type INTEGER,create_time INTEGER,real_sender_id INTEGER,message_content TEXT,source TEXT,WCDB_CT_message_content INTEGER,WCDB_CT_source INTEGER);")).unwrap();
        db.execute(
            &format!("INSERT INTO {table} VALUES(1,?1,1,?1,1,'match original','',0,0)"),
            [index * 2],
        )
        .unwrap();
    }
    let first_table = format!("Msg_{:x}", md5::Md5::digest(b"first-peer"));
    db.execute_batch(&format!(
        "INSERT INTO {first_table} VALUES(2,3,1,3,1,'match middle','',0,0);"
    ))
    .unwrap();
    let store = Arc::new(wechat_store::Store::open(&temp.path().join("data")).unwrap());
    store.attach("a", &profile, true).unwrap();
    let key_path = temp.path().join("keys.json");
    keys.write_new(&key_path).unwrap();
    store.set_keys_file("a", &key_path).unwrap();
    let core = Core::new(store, None).unwrap();
    core.create_account("b").unwrap();
    let first = core
        .catalog_page(
            "a",
            "messages",
            None,
            &CatalogQuery {
                limit: Some(1),
                search: Some("match".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(first["items"][0]["threadId"], "second@chatroom");
    assert!(first.get("message_threads").is_none());
    let cursor = first["nextCursor"].as_str().unwrap().to_owned();
    // Retained peers survive name-map removal and a search-matching edit.
    db.execute_batch(&format!("UPDATE {first_table} SET message_content='edited' WHERE local_id=2;DELETE FROM {first_table} WHERE local_id=1;DELETE FROM Name2Id;INSERT INTO {first_table} VALUES(3,99,NULL,99,1,'late malformed row','',0,0);")).unwrap();
    let next = core
        .catalog_page(
            "a",
            "messages",
            None,
            &CatalogQuery {
                limit: Some(2),
                search: Some("match".into()),
                cursor: Some(cursor.clone()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(next["items"][0]["threadId"], "first-peer");
    assert_eq!(next["items"][0]["body"], "edited");
    assert_eq!(next["items"][1]["deleted"], true);
    assert!(next["nextCursor"].is_null());
    for (account, subject, search) in [
        ("a", Some("first-peer"), "match"),
        ("a", None, "changed"),
        ("b", None, "match"),
    ] {
        assert!(core
            .catalog_page(
                account,
                "messages",
                subject,
                &CatalogQuery {
                    cursor: Some(cursor.clone()),
                    search: Some(search.into()),
                    ..Default::default()
                }
            )
            .unwrap_err()
            .to_string()
            .contains("invalid_cursor"));
    }
}

#[test]
fn message_continuation_only_resolves_retained_page_rows() {
    use md5::Digest;
    let temp = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let profile = temp.path().join("fixture");
    let password = [42u8; 32];
    let (_, keys, _) = wechat_profile::initialize_profile(&profile, &password).unwrap();
    let table = format!("Msg_{:x}", md5::Md5::digest(b"peer"));
    let database = profile.join("db_storage/message/message_0.db");
    let mut db = rusqlite::Connection::open(&database).unwrap();
    assert_eq!(
        unsafe { rusqlite::ffi::sqlite3_key(db.handle(), password.as_ptr().cast(), 32) },
        0
    );
    db.execute_batch(&format!("PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;INSERT INTO Name2Id(user_name,is_session)VALUES('peer',1);CREATE TABLE {table}(local_id INTEGER PRIMARY KEY,server_id INTEGER,local_type INTEGER,create_time INTEGER,real_sender_id INTEGER,message_content TEXT,source TEXT,WCDB_CT_message_content INTEGER,WCDB_CT_source INTEGER);")).unwrap();
    let tx = db.transaction().unwrap();
    for local in 1..=2048 {
        tx.execute(
            &format!("INSERT INTO {table} VALUES(?1,?1,1,?1,1,'original','',0,0)"),
            [local],
        )
        .unwrap();
    }
    tx.commit().unwrap();
    let store = std::sync::Arc::new(wechat_store::Store::open(&temp.path().join("data")).unwrap());
    store.attach("a", &profile, true).unwrap();
    let key_path = temp.path().join("keys.json");
    keys.write_new(&key_path).unwrap();
    store.set_keys_file("a", &key_path).unwrap();
    let core = Core::new(store, None).unwrap();
    let first = core
        .catalog_page(
            "a",
            "messages",
            Some("peer"),
            &CatalogQuery {
                limit: Some(1),
                ..Default::default()
            },
        )
        .unwrap();
    let cursor = first["nextCursor"].as_str().unwrap().to_owned();
    // Edits and deletions in the original membership must be reflected;
    // unrelated late rows must never be decoded for this continuation.
    db.execute_batch(&format!("UPDATE {table} SET message_content='edited' WHERE local_id=2047;DELETE FROM {table} WHERE local_id=2046;INSERT INTO {table} VALUES(3000,3000,NULL,0,1,'late malformed row','',0,0);")).unwrap();
    let next = core
        .catalog_page(
            "a",
            "messages",
            Some("peer"),
            &CatalogQuery {
                limit: Some(2),
                cursor: Some(cursor.clone()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(next["items"][0]["body"], "edited");
    assert_eq!(next["items"][0]["threadId"], "peer");
    assert_eq!(next["items"][1]["deleted"], true);
    let missing = crate::message_id(&wechat_profile::SourceMessageId {
        database: "message/message_0.db".into(),
        table: table.clone(),
        local_id: "2046".into(),
    })
    .unwrap();
    assert_eq!(next["items"][1]["id"], missing);
    assert_eq!(next["items"].as_array().unwrap().len(), 2);
    assert!(core
        .catalog_page(
            "a",
            "messages",
            Some("another_peer"),
            &CatalogQuery {
                cursor: Some(cursor),
                ..Default::default()
            }
        )
        .unwrap_err()
        .to_string()
        .contains("invalid_cursor"));
    db.execute("DELETE FROM Name2Id WHERE user_name='peer'", [])
        .unwrap();
    let later = core
        .catalog_page(
            "a",
            "messages",
            Some("peer"),
            &CatalogQuery {
                limit: Some(1),
                cursor: Some(next["nextCursor"].as_str().unwrap().into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(later["items"][0]["threadId"], "peer");
    let mut unavailable = keys.clone();
    let relative = "message/message_0.db";
    let salt = unavailable.databases[relative].salt;
    unavailable.databases.insert(
        relative.into(),
        wechat_profile::DatabaseKey::new(relative.into(), salt, [7; 32]).unwrap(),
    );
    let unavailable_path = temp.path().join("unavailable-keys.json");
    unavailable.write_new(&unavailable_path).unwrap();
    core.store.set_keys_file("a", &unavailable_path).unwrap();
    let error = core
        .catalog_page(
            "a",
            "messages",
            Some("peer"),
            &CatalogQuery {
                cursor: Some(next["nextCursor"].as_str().unwrap().into()),
                ..Default::default()
            },
        )
        .unwrap_err();
    assert!(matches!(
        error.downcast_ref::<wechat_profile::ProfileError>(),
        Some(wechat_profile::ProfileError::KeyMismatch(_))
    ));
}

#[test]
fn cursor_rejects_tampering_and_cross_account_use() {
    let temp = tempfile::tempdir().unwrap();
    let core = Core::new(
        Arc::new(wechat_store::Store::open(&temp.path().join("store")).unwrap()),
        None,
    )
    .unwrap();
    core.create_account("a").unwrap();
    core.create_account("b").unwrap();
    let page = core
        .paginate_values(
            "a",
            "query",
            &CatalogQuery {
                limit: Some(1),
                ..Default::default()
            },
            rows(&[("a", "a"), ("b", "b")]),
            metadata(&["a", "b"]),
        )
        .unwrap();
    let cursor = page["nextCursor"].as_str().unwrap().to_owned();
    assert!(core
        .paginate_values(
            "b",
            "query",
            &CatalogQuery {
                cursor: Some(cursor.clone()),
                ..Default::default()
            },
            rows(&[]),
            metadata(&[])
        )
        .is_err());
    let mut bytes = URL_SAFE_NO_PAD.decode(cursor).unwrap();
    bytes[5] ^= 1;
    assert!(core
        .paginate_values(
            "a",
            "query",
            &CatalogQuery {
                cursor: Some(URL_SAFE_NO_PAD.encode(bytes)),
                ..Default::default()
            },
            rows(&[]),
            metadata(&[])
        )
        .is_err());
}

#[test]
fn catalog_search_single_term_matches_any_field() {
    let item = json!({"id":"wxid_example","displayName":"Mira"});
    assert!(catalog_item_matches(
        &item,
        &catalog_search_terms(Some("wxid_"))
    ));
    assert!(catalog_item_matches(
        &item,
        &catalog_search_terms(Some("MIRA"))
    ));
    assert!(!catalog_item_matches(
        &item,
        &catalog_search_terms(Some("nobody"))
    ));
}

#[test]
fn catalog_search_terms_are_anded_across_fields() {
    let item = json!({"id":"wxid_example","displayName":"Mira","nickname":"Mira"});
    // Nickname and WeChat ID may be combined in either order.
    assert!(catalog_item_matches(
        &item,
        &catalog_search_terms(Some("mira wxid_example"))
    ));
    assert!(catalog_item_matches(
        &item,
        &catalog_search_terms(Some("wxid_example mira"))
    ));
    // A term that matches no field rejects the whole query.
    assert!(!catalog_item_matches(
        &item,
        &catalog_search_terms(Some("mira otherid"))
    ));
}

#[test]
fn catalog_search_ignores_extra_whitespace_and_empty_queries() {
    let item = json!({"id":"wxid_example","displayName":"Mira"});
    assert!(catalog_item_matches(
        &item,
        &catalog_search_terms(Some("  mira   wxid_example  "))
    ));
    assert!(catalog_item_matches(
        &item,
        &catalog_search_terms(Some("   "))
    ));
    assert!(catalog_item_matches(&item, &catalog_search_terms(None)));
}

#[test]
#[expect(clippy::too_many_lines)]
fn contacts_groups_and_members_sort_alphabetically_with_pinyin_and_stable_cursors() {
    let temp = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let profile = temp.path().join("fixture");
    let password = [43u8; 32];
    let (_, keys, _) = wechat_profile::initialize_profile(&profile, &password).unwrap();
    let open = |relative: &str| {
        let db = rusqlite::Connection::open(profile.join("db_storage").join(relative)).unwrap();
        assert_eq!(
            unsafe { rusqlite::ffi::sqlite3_key(db.handle(), password.as_ptr().cast(), 32) },
            0
        );
        db.execute_batch(
            "PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;",
        )
        .unwrap();
        db
    };
    let db = open("contact/contact.db");
    // Usernames intentionally reverse alphabetical order vs display/pinyin order.
    let contact_rows = [
        (1, "u_01", "⭐ VIP", None, None, None, None, None),
        (
            2,
            "u_02",
            "张伟",
            Some("zhangwei"),
            Some("ZW"),
            None,
            None,
            None,
        ),
        (3, "u_03", "Bob", Some("Bob"), Some("BOB"), None, None, None),
        (4, "u_04", "陈明", None, None, None, None, None),
        (
            5,
            "u_05",
            "Zoe",
            Some("Zoe"),
            Some("ZOE"),
            Some("安娜"),
            Some("anna"),
            Some("AN"),
        ),
        (
            6,
            "u_06",
            "alice",
            Some("alice"),
            Some("ALICE"),
            None,
            None,
            None,
        ),
    ];
    for (id, user, nick, qp, pyi, rem, rqp, rpyi) in contact_rows {
        db.execute(
                "INSERT INTO contact(id,username,local_type,flag,delete_flag,nick_name,quan_pin,pin_yin_initial,remark,remark_quan_pin,remark_pin_yin_initial) VALUES(?1,?2,1,1,0,?3,?4,?5,?6,?7,?8)",
                rusqlite::params![id, user, nick, qp, pyi, rem, rqp, rpyi],
            )
            .unwrap();
    }
    // Two groups whose usernames reverse their alphabetical/pinyin order.
    db.execute(
            "INSERT INTO contact(id,username,local_type,flag,delete_flag,nick_name,quan_pin,pin_yin_initial) VALUES(10,'g_01@chatroom',2,2,0,'项目组','xiangmuzu','XMZ')",
            [],
        )
        .unwrap();
    db.execute(
            "INSERT INTO contact(id,username,local_type,flag,delete_flag,nick_name,quan_pin,pin_yin_initial) VALUES(11,'g_02@chatroom',2,2,0,'Alpha Team','AlphaTeam','ALPHATEAM')",
            [],
        )
        .unwrap();
    db.execute(
            "INSERT INTO chat_room(id,username,owner) VALUES(1,'g_01@chatroom','u_06'),(2,'g_02@chatroom','u_06')",
            [],
        )
        .unwrap();
    // Add members to g_01@chatroom (including non-friend with NULL pinyin u_04).
    for member_id in [1, 2, 3, 4, 5, 6] {
        db.execute(
            "INSERT INTO chatroom_member(room_id,member_id) VALUES(1,?1)",
            [member_id],
        )
        .unwrap();
    }
    drop(db);
    let store = Arc::new(wechat_store::Store::open(&temp.path().join("data")).unwrap());
    store.attach("a", &profile, true).unwrap();
    let key_path = temp.path().join("keys.json");
    keys.write_new(&key_path).unwrap();
    store.set_keys_file("a", &key_path).unwrap();
    let core = Core::new(store, None).unwrap();

    // Paginate contacts 2 per page and verify full alphabetical+pinyin order across pages.
    let p1 = core
        .catalog_page(
            "a",
            "contacts",
            None,
            &CatalogQuery {
                limit: Some(2),
                ..Default::default()
            },
        )
        .unwrap();
    let ids1: Vec<_> = p1["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(ids1, vec!["u_06", "u_05"]); // alice, 安娜 (remark)
    let cursor = p1["nextCursor"].as_str().unwrap().to_owned();

    // Rename u_02 mid-pagination: existing cursor view stays stable; fresh query re-sorts.
    let db = open("contact/contact.db");
    db.execute(
            "UPDATE contact SET nick_name='Aaron', quan_pin='', pin_yin_initial='' WHERE username='u_02'",
            [],
        )
        .unwrap();
    drop(db);

    let p2 = core
        .catalog_page(
            "a",
            "contacts",
            None,
            &CatalogQuery {
                limit: Some(10),
                cursor: Some(cursor),
                ..Default::default()
            },
        )
        .unwrap();
    let ids2: Vec<_> = p2["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap().to_owned())
        .collect();
    // Old cursor view retains the remaining items in original view order without duplicates.
    assert_eq!(ids2, vec!["u_03", "u_04", "u_02", "u_01"]);

    // Fresh query immediately reflects Aaron first (despite empty quan_pin!).
    let fresh = core
        .catalog_page("a", "contacts", None, &CatalogQuery::default())
        .unwrap();
    let fresh_ids: Vec<_> = fresh["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        fresh_ids,
        vec!["u_02", "u_06", "u_05", "u_03", "u_04", "u_01"]
    );

    // Groups sort alphabetically using contact pinyin metadata.
    let groups = core
        .catalog_page("a", "groups", None, &CatalogQuery::default())
        .unwrap();
    let group_ids: Vec<_> = groups["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(group_ids, vec!["g_02@chatroom", "g_01@chatroom"]);

    // Group members sort alphabetically including fallback pinyin for NULL rows.
    let members = core
        .catalog_page(
            "a",
            "members",
            Some("g_01@chatroom"),
            &CatalogQuery::default(),
        )
        .unwrap();
    let member_ids: Vec<_> = members["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        member_ids,
        vec!["u_02", "u_06", "u_05", "u_03", "u_04", "u_01"]
    );
}

#[test]
fn an_unknown_catalog_item_is_the_declared_not_found_code() {
    let temp = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let profile = temp.path().join("fixture");
    let (_, keys, _) = wechat_profile::initialize_profile(&profile, &[42u8; 32]).unwrap();
    let store = Arc::new(wechat_store::Store::open(&temp.path().join("data")).unwrap());
    store.attach("a", &profile, true).unwrap();
    let key_path = temp.path().join("keys.json");
    keys.write_new(&key_path).unwrap();
    store.set_keys_file("a", &key_path).unwrap();
    let core = Core::new(store, None).unwrap();
    for kind in ["threads", "contacts", "groups"] {
        let error = core.catalog_item("a", kind, "nobody").unwrap_err();
        // `GET /threads/{id}`, `/contacts/{id}` and `/groups/{id}` report this
        // as 404 not_found from the code itself, not from the "no rows" text.
        assert!(wechat_error::codes::NOT_FOUND.is(&error), "{kind}: {error}");
    }
}
