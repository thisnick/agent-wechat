use super::*;

fn fixture(encrypted: bool) -> (tempfile::TempDir, ProfileLocation, KeyFile, WriteOptions) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("account");
    let (location, keys) = if encrypted {
        let (location, keys, _) = initialize_profile(&root, &[42; 32]).unwrap();
        (location, keys)
    } else {
        for (relative, sql) in [
            ("contact/contact.db", include_str!("layout/contact.db.sql")),
            ("session/session.db", include_str!("layout/session.db.sql")),
        ] {
            let path = root.join("db_storage").join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            Connection::open(path).unwrap().execute_batch(sql).unwrap();
        }
        (
            ProfileLocation::new(&root).unwrap(),
            KeyFile::empty("account"),
        )
    };
    let options = WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: !encrypted,
        durable_intent_id: "synthetic-pin-receipt".into(),
    };
    (temp, location, keys, options)
}

#[test]
fn sparse_new_contacts_initialize_zero_without_resetting_existing_deletion_state() {
    for encrypted in [false, true] {
        let (_temp, location, keys, options) = fixture(encrypted);
        let contact = open_write(&location, "contact/contact.db", &keys, !encrypted).unwrap();
        let patch = |name: &str, fields: RawFields| {
            apply_contact_patch(
                &location,
                &keys,
                &ContactProjection {
                    username: name.into(),
                    fields,
                },
                &options,
            )
            .unwrap();
        };
        patch(
            "new_peer",
            [("flag".into(), SqlValue::Integer("1".into()))]
                .into_iter()
                .collect(),
        );
        let deletion = |name: &str| {
            contact
                .query_row(
                    "SELECT delete_flag FROM contact WHERE username=?1",
                    [name],
                    |row| row.get::<_, Option<i64>>(0),
                )
                .unwrap()
        };
        assert_eq!(deletion("new_peer"), Some(0));
        for (name, value) in [
            ("legacy_peer", SqlValue::Null),
            ("deleted_peer", SqlValue::Integer("1".into())),
        ] {
            patch(name, [("delete_flag".into(), value)].into_iter().collect());
            patch(
                name,
                [("nick_name".into(), SqlValue::Text("Updated name".into()))]
                    .into_iter()
                    .collect(),
            );
            assert_eq!(
                deletion(name),
                if name == "legacy_peer" { None } else { Some(1) }
            );
        }
    }
}
#[test]
fn null_delete_flags_allow_mute_projection_without_normalizing_the_contact_row() {
    for encrypted in [false, true] {
        let (_temp, location, keys, options) = fixture(encrypted);
        let contact = open_write(&location, "contact/contact.db", &keys, !encrypted).unwrap();
        contact.execute_batch("INSERT INTO contact(username,local_type,flag,delete_flag) VALUES('legacy',1,2049,NULL),('deleted',1,2049,1),('malformed',1,2049,'bad');").unwrap();
        assert!(
            apply_contact_mute_patch(&location, &keys, "legacy", true, &options)
                .unwrap()
                .unwrap()
                .changed
        );
        let saved = contact
            .query_row(
                "SELECT flag,delete_flag FROM contact WHERE username='legacy'",
                [],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?)),
            )
            .unwrap();
        assert_eq!(saved, (2561, None));
        for name in ["deleted", "malformed"] {
            assert!(
                apply_contact_mute_patch(&location, &keys, name, true, &options)
                    .unwrap()
                    .is_none()
            );
        }
    }
}
#[test]
fn pin_projection_preserves_other_state_and_replays_without_rewinding_activity() {
    for encrypted in [false, true] {
        let (_temp, location, keys, options) = fixture(encrypted);
        let contact = open_write(&location, "contact/contact.db", &keys, !encrypted).unwrap();
        let session = open_write(&location, "session/session.db", &keys, !encrypted).unwrap();
        contact.execute_batch("INSERT INTO contact(id,username,flag,local_type,delete_flag,is_in_chat_room,chat_room_notify)VALUES(1,'peer',268436099,1,NULL,0,0),(2,'room@chatroom',268435586,2,NULL,1,0);").unwrap();
        session.execute_batch("INSERT INTO SessionTable(username,unread_count,draft,status,is_hidden,sort_timestamp,last_timestamp,last_msg_locald_id)VALUES('peer',4,'Keep draft',7,0,100,90,12),('room@chatroom',2,'Room draft',3,0,100,99,15);").unwrap();
        let saved_flag = || {
            contact
                .query_row(
                    "SELECT flag FROM contact WHERE username='peer'",
                    [],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap()
        };
        let saved_sort = || {
            session
                .query_row(
                    "SELECT sort_timestamp FROM SessionTable WHERE username='peer'",
                    [],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap()
        };
        let baseline = saved_flag();
        let result = apply_contact_pin_patch(&location, &keys, "peer", true, false, 200, &options)
            .unwrap()
            .unwrap();
        assert!(result.changed && result.session_projected);
        assert!(!result.cross_database_atomic);
        assert_eq!(saved_flag(), baseline | 0x800);
        assert_eq!(saved_sort(), 200);
        assert!(
            !apply_contact_pin_patch(&location, &keys, "peer", true, false, 300, &options)
                .unwrap()
                .unwrap()
                .changed
        );
        assert_eq!(saved_sort(), 200);
        session
            .execute(
                "UPDATE SessionTable SET sort_timestamp=400 WHERE username='peer'",
                [],
            )
            .unwrap();
        apply_contact_pin_patch(&location, &keys, "peer", false, false, 250, &options)
            .unwrap()
            .unwrap();
        assert_eq!(saved_flag(), baseline);
        assert_eq!(saved_sort(), 400);
        // Model an interrupted session-first commit before its contact flag.
        session
            .execute(
                "UPDATE SessionTable SET sort_timestamp=500 WHERE username='peer'",
                [],
            )
            .unwrap();
        apply_contact_pin_patch(&location, &keys, "peer", true, true, 450, &options)
            .unwrap()
            .unwrap();
        assert_eq!(saved_flag(), (baseline & !0x10000080) | 0x800);
        assert_eq!(saved_sort(), 500);
        let unrelated = session
            .query_row("SELECT unread_count,draft,status,is_hidden,last_timestamp,last_msg_locald_id FROM SessionTable WHERE username='peer'", [], |row| {
                Ok((row.get::<_,i64>(0)?,row.get::<_,String>(1)?,row.get::<_,i64>(2)?,row.get::<_,i64>(3)?,row.get::<_,i64>(4)?,row.get::<_,i64>(5)?))
            })
            .unwrap();
        assert_eq!(unrelated, (4, "Keep draft".into(), 7, 0, 90, 12));
        apply_contact_pin_patch(&location, &keys, "room@chatroom", true, true, 600, &options)
            .unwrap()
            .unwrap();
        assert_eq!(
            contact
                .query_row(
                    "SELECT flag,chat_room_notify FROM contact WHERE username='room@chatroom'",
                    [],
                    |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
                )
                .unwrap(),
            (2050, 0)
        );
        apply_contact_pin_patch(
            &location,
            &keys,
            "room@chatroom",
            false,
            false,
            700,
            &options,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            session
                .query_row(
                    "SELECT sort_timestamp FROM SessionTable WHERE username='room@chatroom'",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            700
        );
    }
}

#[test]
fn pin_projection_preflights_both_schemas_and_keeps_wal_modes() {
    let (_temp, location, keys, options) = fixture(false);
    let contact = open_write(&location, "contact/contact.db", &keys, true).unwrap();
    let session = open_write(&location, "session/session.db", &keys, true).unwrap();
    contact.execute_batch("PRAGMA journal_mode=WAL;INSERT INTO contact(id,username,flag,local_type,delete_flag,is_in_chat_room)VALUES(1,'peer',1,1,0,0),(2,'no_session',1,1,0,0),(3,'missing_flag',NULL,1,0,0),(4,'filehelper',1,1,0,0),(5,'left@chatroom',2,2,0,2);").unwrap();
    session.execute_batch("PRAGMA journal_mode=WAL;INSERT INTO SessionTable(username,sort_timestamp)VALUES('peer',100),('missing_flag',100),('filehelper',100),('left@chatroom',100);").unwrap();
    for name in [
        "missing",
        "no_session",
        "missing_flag",
        "filehelper",
        "left@chatroom",
    ] {
        assert!(
            apply_contact_pin_patch(&location, &keys, name, true, false, 200, &options)
                .unwrap()
                .is_none(),
            "{name}"
        );
    }
    session
        .execute_batch("ALTER TABLE SessionTable ADD COLUMN unknown_column TEXT;")
        .unwrap();
    assert!(matches!(
        apply_contact_pin_patch(&location, &keys, "peer", true, false, 200, &options),
        Err(ProfileError::UnsupportedSchema(_))
    ));
    assert_eq!(
        contact
            .query_row(
                "SELECT flag FROM contact WHERE username='peer'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    assert_eq!(
        session
            .query_row(
                "SELECT sort_timestamp FROM SessionTable WHERE username='peer'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        100
    );
    session
        .execute_batch("ALTER TABLE SessionTable DROP COLUMN unknown_column;")
        .unwrap();
    let mut unowned = options.clone();
    unowned.exclusive_ownership_confirmed = false;
    assert!(matches!(
        apply_contact_pin_patch(&location, &keys, "peer", true, false, 200, &unowned),
        Err(ProfileError::SnapshotRequired)
    ));
    assert!(apply_contact_pin_patch(&location, &keys, "peer", false, true, 200, &options).is_err());
    apply_contact_pin_patch(&location, &keys, "peer", true, false, 200, &options)
        .unwrap()
        .unwrap();
    for db in [&contact, &session] {
        assert_eq!(
            db.query_row("PRAGMA journal_mode", [], |row| row.get::<_, String>(0))
                .unwrap(),
            "wal"
        );
    }
}

#[test]
fn group_unfold_preserves_notification_state_other_members_and_opaque_fields() {
    let (_temp, location, keys, options) = fixture(false);
    let contact = open_write(&location, "contact/contact.db", &keys, true).unwrap();
    contact.execute_batch("INSERT INTO contact(id,username,flag,local_type,delete_flag,is_in_chat_room,chat_room_notify)VALUES(1,'room@chatroom',268435458,2,NULL,1,0);INSERT INTO chat_room(id,username)VALUES(1,'room@chatroom');").unwrap();
    let before = [
        10, 14, 10, 4, b's', b'e', b'l', b'f', 24, 129, 64, 34, 3, 1, 2, 3, 10, 9, 10, 4, b'p',
        b'e', b'e', b'r', 24, 129, 64, 42, 3, 9, 8, 7,
    ];
    let expected = [
        10, 13, 10, 4, b's', b'e', b'l', b'f', 24, 1, 34, 3, 1, 2, 3, 10, 9, 10, 4, b'p', b'e',
        b'e', b'r', 24, 129, 64, 42, 3, 9, 8, 7,
    ];
    contact
        .execute("UPDATE chat_room SET ext_buffer=?1", [before.as_slice()])
        .unwrap();
    for _ in 0..2 {
        apply_native_group_edit(
            &location,
            &keys,
            "room@chatroom",
            NativeGroupEdit::Unfold { own: "self".into() },
            &options,
        )
        .unwrap();
    }
    assert_eq!(
        contact
            .query_row(
                "SELECT flag,chat_room_notify FROM contact WHERE username='room@chatroom'",
                [],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
            )
            .unwrap(),
        (2, 0)
    );
    assert_eq!(
        contact
            .query_row("SELECT ext_buffer FROM chat_room", [], |row| row
                .get::<_, Vec<u8>>(0))
            .unwrap(),
        expected
    );
    // Invalid contact metadata rolls back even the already prepared packed edit.
    contact
        .execute("UPDATE contact SET flag=4294967296", [])
        .unwrap();
    contact
        .execute("UPDATE chat_room SET ext_buffer=?1", [before.as_slice()])
        .unwrap();
    assert!(apply_native_group_edit(
        &location,
        &keys,
        "room@chatroom",
        NativeGroupEdit::Unfold { own: "self".into() },
        &options
    )
    .is_err());
    assert_eq!(
        contact
            .query_row("SELECT ext_buffer FROM chat_room", [], |row| row
                .get::<_, Vec<u8>>(0))
            .unwrap(),
        before
    );
}

#[test]
fn saved_and_unsaved_groups_stay_pinnable_while_joined() {
    let (_temp, location, keys, options) = fixture(false);
    let contact = open_write(&location, "contact/contact.db", &keys, true).unwrap();
    let session = open_write(&location, "session/session.db", &keys, true).unwrap();
    // local_type 1: saved to Contacts (flag 0x1 | 0x2); 3: removed from
    // Contacts by the official client; 2 with is_in_chat_room 2: left.
    contact.execute_batch("INSERT INTO contact(id,username,flag,local_type,delete_flag,is_in_chat_room,chat_room_notify)VALUES(1,'saved@chatroom',3,1,0,1,1),(2,'unsaved@chatroom',2,3,0,1,1),(3,'left@chatroom',2,2,0,2,1);").unwrap();
    session.execute_batch("INSERT INTO SessionTable(username,sort_timestamp)VALUES('saved@chatroom',100),('unsaved@chatroom',100),('left@chatroom',100);").unwrap();
    for (room, joined) in [
        ("saved@chatroom", true),
        ("unsaved@chatroom", true),
        ("left@chatroom", false),
    ] {
        let result =
            apply_contact_pin_patch(&location, &keys, room, true, false, 200, &options).unwrap();
        assert_eq!(result.is_some(), joined, "{room}");
    }
    let flag = |room: &str| {
        contact
            .query_row(
                "SELECT flag FROM contact WHERE username=?1",
                [room],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
    };
    assert_eq!(flag("saved@chatroom"), 0x803);
    assert_eq!(flag("unsaved@chatroom"), 0x802);
    assert_eq!(flag("left@chatroom"), 2);
}
