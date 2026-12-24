//! Expected `extra_buffer` bytes in these tests were computed with a separate
//! Python protobuf encoder, not with this crate. The field-control entries have
//! the shape the official Linux client saved in field 43 for a lab contact
//! (group 1 covering ModContact fields 10, 11 and 12), with made-up versions.
use super::*;
use crate::writer::open_write;

/// Group 1, version 5, fields 10, 11, 12.
const GROUP1_V5: &str = "0801100518032202080a2202080b2202080c";
/// Group 1, version 6, fields 10, 11, 12.
const GROUP1_V6: &str = "0801100618032202080a2202080b2202080c";
/// Group 4, version 9, field 87.
const GROUP4_V9: &str = "08041009180122020857";
/// A saved row in the official shape: f2 = 1, f13 = 4, f30 = "5", f39 = "{}",
/// f43 = [group 1 v5] and an unknown f50.
const SAVED: &str =
    "10016804f2010135ba02027b7dda0216080112120801100518032202080a2202080b2202080c9203020801";

fn bytes(hex: &str) -> Vec<u8> {
    hex::decode(hex).unwrap()
}

fn fixture() -> (tempfile::TempDir, ProfileLocation, KeyFile, WriteOptions) {
    let directory = tempfile::tempdir().unwrap();
    let (location, keys, _) =
        initialize_profile(directory.path().join("account"), &[42; 32]).unwrap();
    let options = WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "synthetic-contact-record".into(),
    };
    (directory, location, keys, options)
}

fn database(location: &ProfileLocation, keys: &KeyFile) -> Connection {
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

fn insert_saved(location: &ProfileLocation, keys: &KeyFile, username: &str, extra: &[u8]) {
    let db = database(location, keys);
    db.execute(
        "INSERT INTO name2id(rowid,username) VALUES(400,?1)",
        [username],
    )
    .unwrap();
    db.execute(
        "INSERT INTO contact(id,username,local_type,flag,remark,small_head_url,extra_buffer) \
         VALUES(400,?1,1,3,'saved remark','https://example.invalid/small',?2)",
        params![username, extra],
    )
    .unwrap();
}

fn saved_extra(location: &ProfileLocation, keys: &KeyFile, username: &str) -> Vec<u8> {
    database(location, keys)
        .query_row(
            "SELECT extra_buffer FROM contact WHERE username=?1",
            [username],
            |row| row.get(0),
        )
        .unwrap()
}

fn column(location: &ProfileLocation, keys: &KeyFile, username: &str, name: &str) -> String {
    database(location, keys)
        .query_row(
            &format!("SELECT {name} FROM contact WHERE username=?1"),
            [username],
            |row| row.get(0),
        )
        .unwrap()
}

fn control(hex: &str) -> ContactFieldControl {
    control_entry(&bytes(hex)).unwrap()
}

fn text(value: &str) -> SqlValue {
    SqlValue::Text(value.into())
}

fn integer(value: i64) -> SqlValue {
    SqlValue::Integer(value.to_string())
}

/// A record with a few columns, f2 = 2, f10 = 1 and f30 = "".
fn record(
    location: &ProfileLocation,
    keys: &KeyFile,
    options: &WriteOptions,
    username: &str,
    incoming: Option<&[ContactFieldControl]>,
) -> ContactRecordProjection {
    let saved = saved_contact_field_controls(location, keys, username, options).unwrap();
    ContactRecordProjection::new(
        username.into(),
        RawFields::from([
            ("local_type".into(), integer(1)),
            ("flag".into(), integer(3)),
            ("remark".into(), text("record remark")),
            ("small_head_url".into(), text("")),
        ]),
        vec![
            ContactExtField::varint(2, 2),
            ContactExtField::varint(10, 1),
            ContactExtField::bytes(30, Vec::new()),
        ],
        plan_contact_field_controls(saved, incoming),
    )
}

#[test]
fn a_new_row_gets_every_record_field_and_the_accepted_control() {
    let (_directory, location, keys, options) = fixture();
    let incoming = [control(GROUP1_V5)];
    let input = ContactRecordProjection::new(
        "peer".into(),
        RawFields::from([
            ("local_type".into(), integer(1)),
            ("flag".into(), integer(3)),
            ("nick_name".into(), text("Peer")),
        ]),
        vec![
            ContactExtField::varint(2, 2),
            ContactExtField::bytes(4, b"hi".to_vec()),
            ContactExtField::bytes(5, b"US".to_vec()),
            ContactExtField::bytes(6, b"California".to_vec()),
            ContactExtField::bytes(7, b"Oakland".to_vec()),
            ContactExtField::varint(8, 3),
            ContactExtField::varint(10, 0xffff_ffff),
            ContactExtField::bytes(30, Vec::new()),
            ContactExtField::bytes(35, b"x/y".to_vec()),
            ContactExtField::varint(41, 1_700_000_000),
        ],
        plan_contact_field_controls(Vec::new(), Some(&incoming)),
    );
    assert!(
        apply_contact_record(&location, &keys, &input, None, &options)
            .unwrap()
            .changed
    );
    assert_eq!(
        saved_extra(&location, &keys, "peer"),
        bytes(
            "1002220268692a025553320a43616c69666f726e69613a074f616b6c616e64400350ffffffff0f\
             f201009a0203782f79c80280e2cfaa06da0216080112120801100518032202080a2202080b2202080c"
        )
    );
    // The same record again, planned against the saved control, changes nothing.
    let saved = saved_contact_field_controls(&location, &keys, "peer", &options).unwrap();
    let mut again = input.clone();
    again.plan = plan_contact_field_controls(saved, Some(&incoming));
    assert!(
        !apply_contact_record(&location, &keys, &again, None, &options)
            .unwrap()
            .changed
    );
    // A plan made before the first write is refused now.
    assert!(apply_contact_record(&location, &keys, &input, None, &options).is_err());
    let contact = reader(&location, &keys).contact("peer").unwrap();
    assert_eq!(contact.nickname.as_deref(), Some("Peer"));
    let profile = contact_profile(&contact).unwrap();
    assert_eq!(
        profile,
        ContactProfile {
            sex: 2,
            signature: Some("hi".into()),
            country: Some("US".into()),
            province: Some("California".into()),
            city: Some("Oakland".into()),
            source: 3,
            remark_image_url: Some("x/y".into()),
            added_at: 1_700_000_000,
            rebuilt: true,
        }
    );
    assert_eq!(
        saved_contact_field_controls(&location, &keys, "peer", &options).unwrap(),
        vec![ContactFieldControl::new(
            1,
            5,
            vec![10, 11, 12],
            bytes(GROUP1_V5)
        )]
    );
}

#[test]
fn a_control_that_is_not_newer_keeps_the_saved_values_it_covers() {
    let (_directory, location, keys, options) = fixture();
    insert_saved(&location, &keys, "peer", &bytes(SAVED));
    let input = record(
        &location,
        &keys,
        &options,
        "peer",
        Some(&[control(GROUP1_V5)]),
    );
    assert_eq!(input.plan.kept, BTreeSet::from([10, 11, 12]));
    apply_contact_record(&location, &keys, &input, None, &options).unwrap();
    // Remark stays; f13, f39 and f50 are carried; f30 is rebuilt; f43 stays.
    assert_eq!(column(&location, &keys, "peer", "remark"), "saved remark");
    assert_eq!(
        saved_extra(&location, &keys, "peer"),
        bytes(
            "100250016804f20100ba02027b7dda0216080112120801100518032202080a2202080b2202080c\
             9203020801"
        )
    );
    // An ordinary contact's empty small avatar URL replaces the saved one.
    assert_eq!(column(&location, &keys, "peer", "small_head_url"), "");

    // A newer version is accepted and saved.
    let input = record(
        &location,
        &keys,
        &options,
        "peer",
        Some(&[control(GROUP1_V6)]),
    );
    assert!(input.plan.kept.is_empty());
    apply_contact_record(&location, &keys, &input, None, &options).unwrap();
    assert_eq!(column(&location, &keys, "peer", "remark"), "record remark");
    assert_eq!(
        saved_extra(&location, &keys, "peer"),
        bytes(
            "100250016804f20100ba02027b7dda0216080112120801100618032202080a2202080b2202080c\
             9203020801"
        )
    );

    // A record without field 89 clears the saved controls and keeps nothing.
    let mut input = record(&location, &keys, &options, "peer", None);
    input.fields.insert("remark".into(), text("third"));
    apply_contact_record(&location, &keys, &input, None, &options).unwrap();
    assert_eq!(column(&location, &keys, "peer", "remark"), "third");
    assert_eq!(
        saved_extra(&location, &keys, "peer"),
        bytes("100250016804f20100ba02027b7d9203020801")
    );

    // A record whose field 89 is an empty list saves an empty list: the
    // official client stored f43 = 08 00 for such a record.
    let input = record(&location, &keys, &options, "peer", Some(&[]));
    apply_contact_record(&location, &keys, &input, None, &options).unwrap();
    assert_eq!(
        saved_extra(&location, &keys, "peer"),
        bytes("100250016804f20100ba02027b7dda020208009203020801")
    );
}

#[test]
fn kept_extra_fields_come_from_the_saved_row_and_unnamed_groups_are_copied() {
    let (_directory, location, keys, options) = fixture();
    // f41 = 5 and f43 = [group 1 v5, group 4 v9].
    let saved =
        bytes("c80205da0222080212120801100518032202080a2202080b2202080c120a08041009180122020857");
    insert_saved(&location, &keys, "peer", &saved);
    let mut input = record(
        &location,
        &keys,
        &options,
        "peer",
        Some(&[control(GROUP4_V9)]),
    );
    input.extra = vec![
        ContactExtField::varint(10, 1),
        ContactExtField::varint(41, 1_700_000_000),
    ];
    assert_eq!(input.plan.kept, BTreeSet::from([87]));
    apply_contact_record(&location, &keys, &input, None, &options).unwrap();
    // f41 keeps 5; group 4 stays, and group 1, which the record didn't name,
    // is copied after it. Its remark fields are not kept.
    assert_eq!(
        saved_extra(&location, &keys, "peer"),
        bytes(
            "5001c80205da02220802120a0804100918012202085712120801100518032202080a2202080b\
             2202080c"
        )
    );
    assert_eq!(column(&location, &keys, "peer", "remark"), "record remark");
}

#[test]
fn a_kept_extra_field_the_saved_row_lacks_is_cleared() {
    let (_directory, location, keys, options) = fixture();
    // f43 = [group 4 v9] and no f41.
    insert_saved(
        &location,
        &keys,
        "peer",
        &bytes("da020e0801120a08041009180122020857"),
    );
    let mut input = record(
        &location,
        &keys,
        &options,
        "peer",
        Some(&[control(GROUP4_V9)]),
    );
    input.extra = vec![
        ContactExtField::varint(10, 1),
        ContactExtField::varint(41, 1_700_000_000),
    ];
    apply_contact_record(&location, &keys, &input, None, &options).unwrap();
    assert_eq!(
        saved_extra(&location, &keys, "peer"),
        bytes("5001da020e0801120a08041009180122020857")
    );
}

#[test]
fn a_group_keeps_its_saved_small_avatar_when_the_record_has_none() {
    let (_directory, location, keys, options) = fixture();
    insert_saved(&location, &keys, "room@chatroom", &[]);
    let input = record(&location, &keys, &options, "room@chatroom", None);
    apply_contact_record(&location, &keys, &input, None, &options).unwrap();
    assert_eq!(
        column(&location, &keys, "room@chatroom", "small_head_url"),
        "https://example.invalid/small"
    );
}

#[test]
fn a_business_record_saves_its_service_type_and_details() {
    let (_directory, location, keys, options) = fixture();
    // The saved f13 = 4 is replaced.
    insert_saved(&location, &keys, "gh_synthetic", &bytes("6804"));
    let mut input = record(&location, &keys, &options, "gh_synthetic", None);
    input.fields.insert("verify_flag".into(), integer(8));
    input.extra = vec![ContactExtField::varint(10, 1)];
    let business = BusinessContactProjection {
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
    apply_contact_record(&location, &keys, &input, Some(&business), &options).unwrap();
    assert_eq!(
        saved_extra(&location, &keys, "gh_synthetic"),
        bytes("50016801")
    );
    let accept_type: i64 = database(&location, &keys)
        .query_row("SELECT accept_type FROM biz_info WHERE id=400", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(accept_type, 7);
    // Without the verified-account bit the business write is refused.
    input.fields.insert("verify_flag".into(), integer(0));
    assert!(apply_contact_record(&location, &keys, &input, Some(&business), &options).is_err());
}

#[test]
fn a_plan_made_against_other_saved_controls_is_refused() {
    let (_directory, location, keys, options) = fixture();
    insert_saved(&location, &keys, "peer", &bytes(SAVED));
    let mut input = record(&location, &keys, &options, "peer", None);
    input.plan = plan_contact_field_controls(Vec::new(), Some(&[control(GROUP1_V5)]));
    assert!(matches!(
        apply_contact_record(&location, &keys, &input, None, &options),
        Err(ProfileError::InvalidMetadata)
    ));
}

#[test]
fn records_setting_reserved_columns_or_fields_are_refused() {
    let (_directory, location, keys, options) = fixture();
    let base = record(&location, &keys, &options, "peer", None);
    for column in ["id", "username", "extra_buffer"] {
        let mut input = base.clone();
        input.fields.insert(column.into(), integer(1));
        assert!(apply_contact_record(&location, &keys, &input, None, &options).is_err());
    }
    for number in [1, 13, 39, 42, 43, 50] {
        let mut input = base.clone();
        input.extra.push(ContactExtField::varint(number, 1));
        assert!(apply_contact_record(&location, &keys, &input, None, &options).is_err());
    }
}

#[test]
fn control_plans_follow_version_order() {
    let saved = vec![
        ContactFieldControl::new(1, 5, vec![10], b"one".to_vec()),
        ContactFieldControl::new(2, 3, vec![61], b"two".to_vec()),
    ];
    let incoming = [
        // Version 0 is ignored, so group 1 is copied forward.
        ContactFieldControl::new(1, 0, vec![10], b"zero".to_vec()),
        // Older than saved: keeps the saved entry and both field lists.
        ContactFieldControl::new(2, 2, vec![60], b"old".to_vec()),
        // A new group is accepted.
        ContactFieldControl::new(3, 1, vec![8], b"new".to_vec()),
    ];
    let plan = plan_contact_field_controls(saved.clone(), Some(&incoming));
    assert_eq!(plan.kept, BTreeSet::from([60, 61]));
    assert_eq!(
        plan.stored
            .unwrap()
            .iter()
            .map(|entry| entry.raw.as_slice())
            .collect::<Vec<_>>(),
        vec![b"two".as_slice(), b"new", b"one"]
    );
    let plan = plan_contact_field_controls(saved, None);
    assert!(plan.kept.is_empty());
    assert_eq!(plan.stored, None);
}

#[test]
fn profiles_read_raw_values_and_rows_without_a_rebuild() {
    let (_directory, location, keys, _options) = fixture();
    let db = database(&location, &keys);
    // f2 = -1 as a sign-extended int32, f4 not UTF-8, f5 empty, f8 repeated.
    let odd = bytes("10ffffffffffffffffff0122019f2a00400140024a00");
    db.execute(
        "INSERT INTO contact(username,local_type,extra_buffer) VALUES('odd',1,?1),('bare',1,NULL)",
        [odd],
    )
    .unwrap();
    drop(db);
    let reader = reader(&location, &keys);
    let profile = contact_profile(&reader.contact("odd").unwrap()).unwrap();
    assert_eq!(
        profile,
        ContactProfile {
            sex: -1,
            source: 2,
            ..Default::default()
        }
    );
    assert_eq!(
        contact_profile(&reader.contact("bare").unwrap()).unwrap(),
        ContactProfile::default()
    );
}

#[test]
fn a_saved_buffer_that_does_not_parse_reads_as_empty() {
    let (_directory, location, keys, options) = fixture();
    // A truncated varint: the official parser leaves such a buffer empty.
    insert_saved(&location, &keys, "peer", &bytes("08"));
    assert!(
        saved_contact_field_controls(&location, &keys, "peer", &options)
            .unwrap()
            .is_empty()
    );
    let input = record(&location, &keys, &options, "peer", None);
    apply_contact_record(&location, &keys, &input, None, &options).unwrap();
    assert_eq!(
        saved_extra(&location, &keys, "peer"),
        bytes("10025001f20100")
    );
}

#[test]
fn a_wecom_row_reads_as_no_profile_details() {
    let (_directory, location, keys, _options) = fixture();
    let db = database(&location, &keys);
    // An OpenIM-format buffer: {4: {1: 1, 2: "{}"}, 5: 1}.
    db.execute(
        "INSERT INTO contact(username,local_type,extra_buffer) \
         VALUES('w@openim',5,?1),('k@kefu.openim',7,?1)",
        [bytes("2206080112027b7d2801")],
    )
    .unwrap();
    drop(db);
    let reader = reader(&location, &keys);
    for name in ["w@openim", "k@kefu.openim"] {
        assert_eq!(
            contact_profile(&reader.contact(name).unwrap()).unwrap(),
            ContactProfile::default()
        );
    }
}
