use super::*;

fn fixture(encrypted: bool) -> (tempfile::TempDir, ProfileLocation, KeyFile, WriteOptions) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("account");
    let (location, keys) = if encrypted {
        let (location, keys, _) = initialize_profile(&root, &[42; 32]).unwrap();
        (location, keys)
    } else {
        let path = root.join("db_storage/contact/contact.db");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        Connection::open(path)
            .unwrap()
            .execute_batch(include_str!("../layout/contact.db.sql"))
            .unwrap();
        (
            ProfileLocation::new(root).unwrap(),
            KeyFile::empty("account"),
        )
    };
    let options = WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: !encrypted,
        durable_intent_id: "synthetic-business-receipt".into(),
    };
    (directory, location, keys, options)
}

/// A business account's record as `apply_contact_record` takes it: type 1,
/// the verified-account bit and a nickname, no extra fields or controls.
fn input(name: &str) -> ContactRecordProjection {
    ContactRecordProjection::new(
        name.into(),
        RawFields::from([
            ("local_type".into(), SqlValue::Integer("1".into())),
            ("verify_flag".into(), SqlValue::Integer("8".into())),
            ("nick_name".into(), SqlValue::Text("Business".into())),
        ]),
        Vec::new(),
        plan_contact_field_controls(Vec::new(), None),
    )
}

fn apply(
    location: &ProfileLocation,
    keys: &KeyFile,
    input: &ContactRecordProjection,
    business: &BusinessContactProjection,
    options: &WriteOptions,
) -> Result<AppliedContact> {
    apply_contact_record(location, keys, input, Some(business), options)
}

fn counts(database: &Connection) -> Vec<i64> {
    ["name2id", "contact", "biz_info"]
        .iter()
        .map(|table| {
            database
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap()
        })
        .collect()
}

fn open(location: &ProfileLocation, keys: &KeyFile, options: &WriteOptions) -> Connection {
    open_write(
        location,
        "contact/contact.db",
        keys,
        options.allow_plaintext,
    )
    .unwrap()
}

#[test]
fn business_records_use_one_encrypted_transaction_and_replay_idempotently() {
    let (_directory, location, keys, options) = fixture(true);
    let database = open(&location, &keys, &options);
    database
        .execute(
            "INSERT INTO name2id(rowid,username) VALUES(400,'gh_synthetic')",
            [],
        )
        .unwrap();
    let input = input("gh_synthetic");
    let mut business = BusinessContactProjection {
        service_type: 1,
        accept_type: 7,
        child_type: 2,
        brand_flag: u32::MAX,
        home_url: "https://example.invalid/home".into(),
        external_info: "{}".into(),
        brand_info: "brand".into(),
        brand_icon_url: "https://example.invalid/icon".into(),
        brand_list: "list".into(),
        belong: "organization".into(),
    };
    let applied = apply(&location, &keys, &input, &business, &options).unwrap();
    assert_eq!(applied.local_id, 400);
    assert!(applied.changed);
    let extra = || -> Vec<u8> {
        database
            .query_row("SELECT extra_buffer FROM contact WHERE id=400", [], |row| {
                row.get(0)
            })
            .unwrap()
    };
    assert_eq!(extra(), vec![0x68, 1]);
    assert_eq!(
        database
            .query_row(
                "SELECT type,accept_type,child_type,brand_flag,username FROM biz_info WHERE id=400",
                [],
                |row| Ok((
                    row.get::<_, i32>(0)?,
                    row.get::<_, i32>(1)?,
                    row.get::<_, i32>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, String>(4)?
                ))
            )
            .unwrap(),
        (1, 7, 2, i64::from(u32::MAX), "gh_synthetic".into())
    );
    assert!(
        !apply(&location, &keys, &input, &business, &options)
            .unwrap()
            .changed
    );
    business.service_type = 0;
    assert!(
        apply(&location, &keys, &input, &business, &options)
            .unwrap()
            .changed
    );
    assert_eq!(extra(), vec![0x68, 0]);
    // A negative service type is written sign-extended, as an int32.
    business.service_type = -1;
    apply(&location, &keys, &input, &business, &options).unwrap();
    let mut expected = vec![0x68];
    expected.extend_from_slice(&[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 1]);
    assert_eq!(extra(), expected);
    assert!(serde_json::from_value::<BusinessContactProjection>(serde_json::json!({"serviceType":2147483648_i64,"acceptType":0,"childType":0,"brandFlag":0,"homeUrl":"","externalInfo":"","brandInfo":"","brandIconUrl":"","brandList":"","belong":""})).is_err());
}

#[test]
fn unsupported_contact_types_and_a_missing_business_gate_do_not_write() {
    let (_directory, location, keys, options) = fixture(false);
    let business = BusinessContactProjection::default();
    for kind in [5, 6, 7, -1] {
        let mut contact = input("gh_synthetic");
        contact
            .fields
            .insert("local_type".into(), SqlValue::Integer(kind.to_string()));
        assert!(apply(&location, &keys, &contact, &business, &options).is_err());
    }
    for name in ["work@openim", "room@chatroom", "support@kefu.openim"] {
        assert!(apply(&location, &keys, &input(name), &business, &options).is_err());
    }
    let mut contact = input("gh_synthetic");
    contact
        .fields
        .insert("verify_flag".into(), SqlValue::Integer("0".into()));
    assert!(apply(&location, &keys, &contact, &business, &options).is_err());
    assert_eq!(counts(&open(&location, &keys, &options)), [0, 0, 0]);
}

#[test]
fn conflicting_contact_or_business_ids_and_duplicate_names_are_atomic_failures() {
    for table in ["contact", "biz_info"] {
        for duplicate in [false, true] {
            let (_directory, location, keys, options) = fixture(false);
            let database = open(&location, &keys, &options);
            database
                .execute(
                    "INSERT INTO name2id(rowid,username) VALUES(10,'gh_synthetic')",
                    [],
                )
                .unwrap();
            if duplicate {
                database.execute(&format!("INSERT INTO {table}(id,username) VALUES(10,'gh_synthetic'),(11,'gh_synthetic')"),[]).unwrap();
            } else {
                database
                    .execute(
                        &format!("INSERT INTO {table}(id,username) VALUES(10,'unrelated')"),
                        [],
                    )
                    .unwrap();
            }
            assert!(apply(
                &location,
                &keys,
                &input("gh_synthetic"),
                &BusinessContactProjection::default(),
                &options
            )
            .is_err());
            let other = if table == "contact" {
                "biz_info"
            } else {
                "contact"
            };
            assert_eq!(
                database
                    .query_row(&format!("SELECT count(*) FROM {other}"), [], |row| row
                        .get::<_, i64>(0))
                    .unwrap(),
                0
            );
            assert_eq!(
                database
                    .query_row("SELECT count(*) FROM name2id", [], |row| row
                        .get::<_, i64>(0))
                    .unwrap(),
                1
            );
        }
    }
}

#[test]
fn an_incompatible_business_schema_commits_no_contact_change() {
    let (_directory, location, keys, options) = fixture(false);
    let database = open(&location, &keys, &options);
    database
        .execute_batch("ALTER TABLE biz_info ADD COLUMN future_field TEXT")
        .unwrap();
    assert!(matches!(
        apply(
            &location,
            &keys,
            &input("gh_synthetic"),
            &BusinessContactProjection::default(),
            &options
        ),
        Err(ProfileError::UnsupportedSchema(_))
    ));
    assert_eq!(counts(&database), [0, 0, 0]);
}

#[test]
fn a_business_value_over_its_bound_rolls_back_the_contact_and_name_map() {
    let (_directory, location, keys, options) = fixture(false);
    let business = BusinessContactProjection {
        brand_info: "x".repeat(4 * 1024 * 1024 + 1),
        ..Default::default()
    };
    assert!(matches!(
        apply(
            &location,
            &keys,
            &input("gh_synthetic"),
            &business,
            &options
        ),
        Err(ProfileError::ResourceLimit)
    ));
    assert_eq!(counts(&open(&location, &keys, &options)), [0, 0, 0]);
}
