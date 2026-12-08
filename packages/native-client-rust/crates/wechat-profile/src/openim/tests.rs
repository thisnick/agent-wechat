use super::details::parse_custom_info;
use super::*;
use crate::writer::open_write;
use crate::{initialize_profile, ProfileReader, ReadOptions};
use rusqlite::Connection;

/// `extra_buffer` of `contact_row`, written out by hand from the field map of
/// `OpenIMContactExtData` (f1, f2, f3, f4 {1, 2}, f5, f7, f9).
const FULL_EXTRA: &[u8] =
    b"\x0a\x04app1\x12\x02w1\x1a\x01t\x22\x06\x08\x01\x12\x02{}\x28\x02\x38\x03\x4a\x08f@finder";

fn fixture() -> (tempfile::TempDir, ProfileLocation, KeyFile, WriteOptions) {
    let directory = tempfile::tempdir().unwrap();
    let (location, keys, _) =
        initialize_profile(directory.path().join("account"), &[42; 32]).unwrap();
    let options = WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "synthetic-openim-intent".into(),
    };
    (directory, location, keys, options)
}

fn database(location: &ProfileLocation, keys: &KeyFile, relative: &str) -> Connection {
    open_write(location, relative, keys, false).unwrap()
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

fn contact_row(username: &str) -> OpenImContactRow {
    OpenImContactRow {
        username: username.into(),
        local_type: 5,
        flag: 1,
        nick_name: "Sample Person".into(),
        remark: "sample remark".into(),
        big_head_url: "https://example.invalid/big".into(),
        small_head_url: "https://example.invalid/small".into(),
        pin_yin_initial: "SP".into(),
        quan_pin: "sampleperson".into(),
        remark_pin_yin_initial: "SR".into(),
        remark_quan_pin: "sampleremark".into(),
        ext: OpenImExtData {
            app_id: "app1".into(),
            desc_wording_id: "w1".into(),
            antispam_ticket: "t".into(),
            custom_info: Some(OpenImCustomInfoData {
                visible: 1,
                detail: "{}".into(),
            }),
            sex: 2,
            ext_flag: 3,
            finder_username: "f@finder".into(),
        },
    }
}

fn group_row(username: &str) -> OpenImChatroomRow {
    OpenImChatroomRow {
        username: username.into(),
        local_type: 1,
        flag: 1,
        ext_flag: 300,
        nick_name: "Sample Group".into(),
        big_head_url: "https://example.invalid/group-big".into(),
        small_head_url: "https://example.invalid/group-small".into(),
        pin_yin_initial: "SG".into(),
        quan_pin: "samplegroup".into(),
    }
}

/// Every `contact` column of `username`'s row, by name.
fn stored(location: &ProfileLocation, keys: &KeyFile, username: &str) -> RawFields {
    database(location, keys, "contact/contact.db")
        .query_row(
            "SELECT * FROM contact WHERE username=?1",
            [username],
            crate::reader::raw,
        )
        .unwrap()
}

fn extra(fields: &RawFields) -> Vec<u8> {
    let Some(SqlValue::Blob(value)) = fields.get("extra_buffer") else {
        panic!("extra_buffer is not a blob");
    };
    STANDARD.decode(value).unwrap()
}

fn column<'a>(fields: &'a RawFields, name: &str) -> &'a SqlValue {
    fields.get(name).unwrap()
}

fn name_id(location: &ProfileLocation, keys: &KeyFile, username: &str) -> Option<i64> {
    database(location, keys, "contact/contact.db")
        .query_row(
            "SELECT rowid FROM name2id WHERE username=?1",
            [username],
            |row| row.get(0),
        )
        .optional()
        .unwrap()
}

/// An older row with columns a WeCom record never sets.
fn seed_contact(location: &ProfileLocation, keys: &KeyFile, username: &str, local_type: i64) {
    let db = database(location, keys, "contact/contact.db");
    db.execute("INSERT INTO name2id(username) VALUES(?1)", [username])
        .unwrap();
    db.execute(
        "INSERT INTO contact(id,username,local_type,alias,remark,head_img_md5,chat_room_notify,\
         is_in_chat_room,verify_flag,description,extra_buffer) \
         VALUES((SELECT rowid FROM name2id WHERE username=?1),?1,?2,'old-alias','old-remark',\
         'old-md5',1,1,8,'old-description',x'0102')",
        params![username, local_type],
    )
    .unwrap();
}

#[test]
fn contact_row_is_replaced_whole() {
    let (_directory, location, keys, options) = fixture();
    let name = "sample@openim";
    seed_contact(&location, &keys, name, 6);
    let applied = apply_openim_contact(&location, &keys, &contact_row(name), &options).unwrap();
    assert!(applied.changed);
    assert_eq!(Some(applied.local_id), name_id(&location, &keys, name));
    let row = stored(&location, &keys, name);
    assert_eq!(
        column(&row, "id"),
        &SqlValue::Integer(applied.local_id.to_string())
    );
    assert_eq!(column(&row, "local_type"), &SqlValue::Integer("5".into()));
    assert_eq!(
        column(&row, "remark"),
        &SqlValue::Text("sample remark".into())
    );
    assert_eq!(
        column(&row, "remark_quan_pin"),
        &SqlValue::Text("sampleremark".into())
    );
    for cleared in ["alias", "head_img_md5", "description", "encrypt_username"] {
        assert_eq!(
            column(&row, cleared),
            &SqlValue::Text(String::new()),
            "{cleared}"
        );
    }
    for cleared in [
        "chat_room_notify",
        "is_in_chat_room",
        "verify_flag",
        "delete_flag",
    ] {
        assert_eq!(
            column(&row, cleared),
            &SqlValue::Integer("0".into()),
            "{cleared}"
        );
    }
    assert_eq!(extra(&row), FULL_EXTRA);
    // The same record again changes nothing.
    let replay = apply_openim_contact(&location, &keys, &contact_row(name), &options).unwrap();
    assert_eq!(replay.local_id, applied.local_id);
    assert!(!replay.changed);
    // A later record without a remark or ticket clears what the first set.
    let mut later = contact_row(name);
    later.local_type = 6;
    later.flag = 0;
    later.remark.clear();
    later.remark_quan_pin.clear();
    later.ext.antispam_ticket.clear();
    later.ext.custom_info = None;
    later.ext.ext_flag = 300;
    assert!(
        apply_openim_contact(&location, &keys, &later, &options)
            .unwrap()
            .changed
    );
    let row = stored(&location, &keys, name);
    assert_eq!(column(&row, "remark"), &SqlValue::Text(String::new()));
    assert_eq!(
        column(&row, "remark_quan_pin"),
        &SqlValue::Text(String::new())
    );
    assert_eq!(column(&row, "local_type"), &SqlValue::Integer("6".into()));
    assert_eq!(column(&row, "flag"), &SqlValue::Integer("0".into()));
    assert_eq!(
        extra(&row),
        b"\x0a\x04app1\x12\x02w1\x28\x02\x38\xac\x02\x4a\x08f@finder"
    );
    let count: i64 = database(&location, &keys, "contact/contact.db")
        .query_row(
            "SELECT count(*) FROM contact WHERE username=?1",
            [name],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
}

#[test]
fn empty_values_are_left_out_of_extra_buffer() {
    let (_directory, location, keys, options) = fixture();
    let mut row = contact_row("bare@openim");
    row.ext = OpenImExtData::default();
    apply_openim_contact(&location, &keys, &row, &options).unwrap();
    let (kind, length): (String, i64) = database(&location, &keys, "contact/contact.db")
        .query_row(
            "SELECT typeof(extra_buffer),length(extra_buffer) FROM contact WHERE username=?1",
            ["bare@openim"],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((kind.as_str(), length), ("blob", 0));
    // A present custom info with empty fields is still written as field 4.
    row.ext.custom_info = Some(OpenImCustomInfoData::default());
    apply_openim_contact(&location, &keys, &row, &options).unwrap();
    assert_eq!(extra(&stored(&location, &keys, "bare@openim")), b"\x22\x00");
}

#[test]
fn only_wecom_contacts_with_local_type_5_or_6_are_written() {
    let (_directory, location, keys, options) = fixture();
    for (name, local_type) in [
        ("friend@openim", 5),
        ("other@openim", 6),
        ("desk@kefu.openim", 6),
    ] {
        let mut row = contact_row(name);
        row.local_type = local_type;
        apply_openim_contact(&location, &keys, &row, &options).unwrap();
    }
    for (name, local_type) in [
        ("sample@openim", 1),
        ("sample@openim", 7),
        ("wxid_sample", 5),
        ("sample@im.chatroom", 5),
        ("sample@chatroom", 6),
        ("@openim", 5),
        ("sample@openim.example", 5),
    ] {
        let mut row = contact_row(name);
        row.local_type = local_type;
        assert!(matches!(
            apply_openim_contact(&location, &keys, &row, &options),
            Err(ProfileError::InvalidMetadata)
        ));
        assert_eq!(name_id(&location, &keys, name), None, "{name}");
    }
}

#[test]
fn removal_deletes_contact_and_requests_but_keeps_name_map_and_messages() {
    let (_directory, location, keys, options) = fixture();
    let name = "sample@openim";
    let first = apply_openim_contact(&location, &keys, &contact_row(name), &options).unwrap();
    apply_openim_contact(&location, &keys, &contact_row("other@openim"), &options).unwrap();
    let general = database(&location, &keys, "general/general.db");
    for user in [name, "other@openim"] {
        general
            .execute(
                "INSERT INTO FMessageTable(user_name_,type_,timestamp_,encrypt_user_name_,content_,\
                 is_sender_,ticket_,scene_,fmessage_detail_buf_,remark_,label_ids_) \
                 VALUES(?1,37,100,'','synthetic request',0,'synthetic-ticket',3,'','','')",
                [user],
            )
            .unwrap();
    }
    drop(general);
    let messages = database(&location, &keys, "message/message_0.db");
    messages
        .execute(
            "INSERT INTO Name2Id(user_name,is_session) VALUES(?1,1)",
            [name],
        )
        .unwrap();
    messages
        .execute_batch(
            "CREATE TABLE Msg_synthetic(local_id INTEGER PRIMARY KEY, message_content TEXT);\
             INSERT INTO Msg_synthetic(local_id,message_content) VALUES(1,'kept');",
        )
        .unwrap();
    drop(messages);

    let removed = delete_openim_contact(&location, &keys, name, &options).unwrap();
    assert_eq!(
        removed,
        RemovedOpenImContact {
            contact_rows: 1,
            request_rows: 1,
        }
    );
    let contact = database(&location, &keys, "contact/contact.db");
    let remaining: Vec<String> = contact
        .prepare("SELECT username FROM contact ORDER BY username")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<std::result::Result<_, _>>()
        .unwrap();
    assert_eq!(remaining, ["other@openim"]);
    drop(contact);
    assert_eq!(name_id(&location, &keys, name), Some(first.local_id));
    let requests: Vec<String> = database(&location, &keys, "general/general.db")
        .prepare("SELECT user_name_ FROM FMessageTable")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<std::result::Result<_, _>>()
        .unwrap();
    assert_eq!(requests, ["other@openim"]);
    let messages = database(&location, &keys, "message/message_0.db");
    let kept: (i64, i64) = messages
        .query_row(
            "SELECT (SELECT count(*) FROM Name2Id WHERE user_name=?1),\
             (SELECT count(*) FROM Msg_synthetic)",
            [name],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(kept, (1, 1));
    drop(messages);

    // Replays and unknown names delete nothing and add no name-map row.
    for user in [name, "never@openim"] {
        assert_eq!(
            delete_openim_contact(&location, &keys, user, &options).unwrap(),
            RemovedOpenImContact::default()
        );
    }
    assert_eq!(name_id(&location, &keys, "never@openim"), None);
    assert!(delete_openim_contact(&location, &keys, "wxid_sample", &options).is_err());
    // A later record reuses the kept name-map ID.
    let again = apply_openim_contact(&location, &keys, &contact_row(name), &options).unwrap();
    assert_eq!(again.local_id, first.local_id);
}

#[test]
fn wecom_group_row_holds_only_field_10_in_extra_buffer() {
    let (_directory, location, keys, options) = fixture();
    let name = "room@im.chatroom";
    seed_contact(&location, &keys, name, 2);
    let applied = apply_openim_chatroom(&location, &keys, &group_row(name), &options).unwrap();
    assert!(applied.changed);
    let row = stored(&location, &keys, name);
    // Field 10 (tag 0x50) holding varint 300, written out by hand.
    assert_eq!(extra(&row), b"\x50\xac\x02");
    assert_eq!(column(&row, "local_type"), &SqlValue::Integer("1".into()));
    assert_eq!(
        column(&row, "nick_name"),
        &SqlValue::Text("Sample Group".into())
    );
    assert_eq!(
        column(&row, "quan_pin"),
        &SqlValue::Text("samplegroup".into())
    );
    assert_eq!(column(&row, "remark"), &SqlValue::Text(String::new()));
    assert_eq!(
        column(&row, "is_in_chat_room"),
        &SqlValue::Integer("0".into())
    );
    assert!(
        !apply_openim_chatroom(&location, &keys, &group_row(name), &options)
            .unwrap()
            .changed
    );
    let mut unsaved = group_row(name);
    unsaved.local_type = 2;
    unsaved.flag = 0;
    unsaved.ext_flag = 0;
    apply_openim_chatroom(&location, &keys, &unsaved, &options).unwrap();
    assert_eq!(extra(&stored(&location, &keys, name)), b"\x50\x00");
    for (name, local_type) in [
        ("room@im.chatroom", 3),
        ("room@chatroom", 1),
        ("sample@openim", 1),
        ("@im.chatroom", 1),
    ] {
        let mut row = group_row(name);
        row.local_type = local_type;
        assert!(matches!(
            apply_openim_chatroom(&location, &keys, &row, &options),
            Err(ProfileError::InvalidMetadata)
        ));
    }
}

fn resource(update_time: i64) -> OpenImResourceRows {
    OpenImResourceRows {
        lang_id: 1,
        app_id: "app1".into(),
        update_time,
        wordings: vec![
            OpenImWordingRow {
                wording_id: "w1".into(),
                wording: "Sample Company".into(),
                pinyin: "SC".into(),
                quan_pin: "samplecompany".into(),
            },
            OpenImWordingRow {
                wording_id: "w2".into(),
                wording: "Second Company".into(),
                pinyin: "SC".into(),
                quan_pin: "secondcompany".into(),
            },
        ],
        app: Some(("acct1".into(), vec![0x08, 0x01])),
        account_type: Some(("acct1".into(), b"\x0a\x05acct1".to_vec())),
    }
}

type WordingRow = (i64, String, String, String, String, String, i64, Vec<u8>);

fn wordings(location: &ProfileLocation, keys: &KeyFile) -> Vec<WordingRow> {
    database(location, keys, "contact/contact.db")
        .prepare(
            "SELECT lang_id,app_id,wording_id,wording,pinyin,quan_pin,update_time,ext_buffer \
             FROM openim_wording ORDER BY lang_id,app_id,wording_id",
        )
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
                row.get(7)?,
            ))
        })
        .unwrap()
        .collect::<std::result::Result<_, _>>()
        .unwrap()
}

type CatalogRows = (
    Vec<(i64, String, String, i64, Vec<u8>)>,
    Vec<(i64, String, i64, Vec<u8>)>,
);

fn catalogs(location: &ProfileLocation, keys: &KeyFile) -> CatalogRows {
    let db = database(location, keys, "contact/contact.db");
    let apps = db
        .prepare("SELECT lang_id,app_id,acct_type_id,update_time,ext_buffer FROM openim_appid")
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })
        .unwrap()
        .collect::<std::result::Result<_, _>>()
        .unwrap();
    let types = db
        .prepare("SELECT lang_id,acc_type_id,update_time,ext_buffer FROM openim_acct_type")
        .unwrap()
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .unwrap()
        .collect::<std::result::Result<_, _>>()
        .unwrap();
    (apps, types)
}

#[test]
fn resource_rows_are_upserted_in_place() {
    let (_directory, location, keys, options) = fixture();
    save_openim_resource(&location, &keys, &resource(1_700_000_000), &options).unwrap();
    let first = wordings(&location, &keys);
    assert_eq!(first.len(), 2);
    assert_eq!(
        first[0],
        (
            1,
            "app1".into(),
            "w1".into(),
            "Sample Company".into(),
            "SC".into(),
            "samplecompany".into(),
            1_700_000_000,
            Vec::new(),
        )
    );
    let kind: String = database(&location, &keys, "contact/contact.db")
        .query_row(
            "SELECT typeof(ext_buffer) FROM openim_wording LIMIT 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(kind, "blob");
    let first_catalogs = catalogs(&location, &keys);
    assert_eq!(
        first_catalogs,
        (
            vec![(
                1,
                "app1".into(),
                "acct1".into(),
                1_700_000_000,
                vec![0x08, 0x01]
            )],
            vec![(1, "acct1".into(), 1_700_000_000, b"\x0a\x05acct1".to_vec())],
        )
    );
    // Replaying the same reply leaves the same rows.
    save_openim_resource(&location, &keys, &resource(1_700_000_000), &options).unwrap();
    assert_eq!(wordings(&location, &keys), first);
    assert_eq!(catalogs(&location, &keys), first_catalogs);
    // A later reply naming one wording replaces it and its time; w2 stays.
    let mut later = resource(1_700_000_060);
    later.wordings.truncate(1);
    later.wordings[0].wording = "Renamed Company".into();
    later.account_type = None;
    save_openim_resource(&location, &keys, &later, &options).unwrap();
    let rows = wordings(&location, &keys);
    assert_eq!(rows.len(), 2);
    assert_eq!(
        (rows[0].3.as_str(), rows[0].6),
        ("Renamed Company", 1_700_000_060)
    );
    assert_eq!(
        (rows[1].3.as_str(), rows[1].6),
        ("Second Company", 1_700_000_000)
    );
    let (apps, types) = catalogs(&location, &keys);
    assert_eq!(apps[0].3, 1_700_000_060);
    assert_eq!(types[0].2, 1_700_000_000);

    let profile = reader(&location, &keys);
    assert_eq!(
        profile.openim_wording_update_time("app1", 1, "w1").unwrap(),
        Some(1_700_000_060)
    );
    assert_eq!(
        profile.openim_wording_update_time("app1", 1, "w2").unwrap(),
        Some(1_700_000_000)
    );
    assert_eq!(
        profile.openim_wording_update_time("app1", 2, "w1").unwrap(),
        None
    );
    assert_eq!(
        profile.openim_wording_update_time("app2", 1, "w1").unwrap(),
        None
    );

    let mut other_language = resource(1);
    other_language.lang_id = 4;
    assert!(save_openim_resource(&location, &keys, &other_language, &options).is_err());
}

#[test]
fn custom_info_is_parsed_like_linux() {
    let json = br#"{
        "items": [{"title": "ignored root key"}],
        "custom_info": [
            {"title": "Phone", "detail": [
                {"action": 1, "desc_type": 0, "desc": "+1 555 0100", "icon": "phone.png",
                 "action_param": {"tel": "+15550100", "url": "u", "mail_to": "m",
                                  "name": "n", "pagepath": "p", "icon_width": 10}},
                {"desc": "second detail is ignored"}]},
            {"key": "no title"},
            {"title": 5, "detail": []},
            {"title": "Site", "detail": [
                {"desc": "example", "action_param": "https://example.invalid/",
                 "image_url": ["a.png", 3, "b.png"], "value": "ignored", "text": "ignored"}]},
            {"title": "Bare"},
            {"title": "Wrong types", "detail": [{"action": "1", "desc_type": 1.5, "desc": 7}]},
            {"title": "Detail not an array", "detail": {"desc": "x"}}
        ]
    }"#;
    let lines = parse_custom_info(json);
    let titles: Vec<_> = lines.iter().map(|line| line.title.as_str()).collect();
    assert_eq!(
        titles,
        [
            "Phone",
            "Site",
            "Bare",
            "Wrong types",
            "Detail not an array"
        ]
    );
    assert_eq!(
        lines[0],
        OpenImCustomLine {
            title: "Phone".into(),
            text: "+1 555 0100".into(),
            icon: "phone.png".into(),
            action: Some(1),
            desc_type: Some(0),
            url: "u".into(),
            tel: "+15550100".into(),
            mail_to: "m".into(),
            name: "n".into(),
            page_path: "p".into(),
            image_urls: vec![],
        }
    );
    assert_eq!(
        lines[1],
        OpenImCustomLine {
            title: "Site".into(),
            text: "example".into(),
            url: "https://example.invalid/".into(),
            image_urls: vec!["a.png".into(), "b.png".into()],
            ..OpenImCustomLine::default()
        }
    );
    for title_only in &lines[2..] {
        assert_eq!(
            title_only,
            &OpenImCustomLine {
                title: title_only.title.clone(),
                ..OpenImCustomLine::default()
            }
        );
    }
    for malformed in [
        &b"{not json"[..],
        b"[]",
        br#"{"custom_info": {}}"#,
        b"\xff\xfe",
        b"",
    ] {
        assert!(parse_custom_info(malformed).is_empty());
    }
    let oversized = format!(
        r#"{{"custom_info":[{{"title":"{}"}}]}}"#,
        "x".repeat(256 * 1024)
    );
    assert!(parse_custom_info(oversized.as_bytes()).is_empty());
}

#[test]
fn details_read_extra_buffer_and_resolve_wording_ids() {
    let (_directory, location, keys, options) = fixture();
    let mut labels = resource(1_700_000_000);
    labels.wordings = vec![
        OpenImWordingRow {
            wording_id: "label1@im.wxwork".into(),
            wording: "Sample Company".into(),
            pinyin: String::new(),
            quan_pin: String::new(),
        },
        OpenImWordingRow {
            wording_id: "label1".into(),
            wording: "not a wording ID".into(),
            pinyin: String::new(),
            quan_pin: String::new(),
        },
    ];
    save_openim_resource(&location, &keys, &labels, &options).unwrap();
    // Only Simplified Chinese labels are read.
    labels.lang_id = 2;
    labels.wordings = vec![OpenImWordingRow {
        wording_id: "label2@im.wxwork".into(),
        wording: "Traditional label".into(),
        pinyin: String::new(),
        quan_pin: String::new(),
    }];
    save_openim_resource(&location, &keys, &labels, &options).unwrap();
    let mut row = contact_row("sample@openim");
    row.local_type = 6;
    row.ext.custom_info = Some(OpenImCustomInfoData {
        visible: 1,
        detail: r#"{"custom_info":[
            {"title":"Company","detail":[{"desc_type":1,"desc":"label1@im.wxwork"}]},
            {"title":"Missing","detail":[{"desc_type":1,"desc":"label2@im.wxwork"}]},
            {"title":"Not type 1","detail":[{"desc_type":0,"desc":"label1@im.wxwork"}]},
            {"title":"No suffix","detail":[{"desc_type":1,"desc":"label1"}]}]}"#
            .into(),
    });
    apply_openim_contact(&location, &keys, &row, &options).unwrap();

    let details = reader(&location, &keys)
        .openim_details("sample@openim")
        .unwrap()
        .unwrap();
    assert_eq!(details.local_type, 6);
    assert_eq!(details.sex, 2);
    assert_eq!(details.channels_username, "f@finder");
    assert_eq!(details.antispam_ticket, "t");
    let texts: Vec<_> = details
        .custom_lines
        .iter()
        .map(|line| line.text.as_str())
        .collect();
    assert_eq!(
        texts,
        [
            "Sample Company",
            "label2@im.wxwork",
            "label1@im.wxwork",
            "label1"
        ]
    );
}

#[test]
fn details_parse_hand_written_extra_buffer() {
    let (_directory, location, keys, _options) = fixture();
    // Written out by hand, not by `encode_openim_ext`: fields out of order,
    // field 5 twice (the last value wins), fields 6 and 8 and an unknown field
    // 12 present.
    let hand = [
        &b"\x0a\x04app1\x1a\x02tk\x30\x01\x28\x01\x22\x23\x08\x01\x12\x1f"[..],
        br#"{"custom_info":[{"title":"T"}]}"#,
        b"\x28\x02\x40\x01\x4a\x0bhand@finder\x62\x01x",
    ]
    .concat();
    let db = database(&location, &keys, "contact/contact.db");
    for (name, local_type, extra) in [
        ("hand@openim", 6, hand.as_slice()),
        ("friend@openim", 5, b"".as_slice()),
        ("wxid_sample", 1, b"\x08\x01".as_slice()),
        ("truncated@openim", 6, b"\x0a\x05ab".as_slice()),
        ("wrong-wire@openim", 6, b"\x2a\x00".as_slice()),
    ] {
        db.execute(
            "INSERT INTO contact(username,local_type,extra_buffer) VALUES(?1,?2,?3)",
            params![name, local_type, extra],
        )
        .unwrap();
    }
    drop(db);
    let profile = reader(&location, &keys);
    let details = profile.openim_details("hand@openim").unwrap().unwrap();
    assert_eq!(details.local_type, 6);
    assert_eq!(details.sex, 2);
    assert_eq!(details.antispam_ticket, "tk");
    assert_eq!(details.channels_username, "hand@finder");
    assert_eq!(details.custom_lines.len(), 1);
    assert_eq!(details.custom_lines[0].title, "T");
    assert_eq!(
        profile.openim_details("friend@openim").unwrap(),
        Some(OpenImContactDetails {
            local_type: 5,
            ..OpenImContactDetails::default()
        })
    );
    assert_eq!(profile.openim_details("wxid_sample").unwrap(), None);
    assert_eq!(profile.openim_details("missing@openim").unwrap(), None);
    for malformed in ["truncated@openim", "wrong-wire@openim"] {
        assert!(matches!(
            profile.openim_details(malformed),
            Err(ProfileError::InvalidMetadata)
        ));
    }
}
