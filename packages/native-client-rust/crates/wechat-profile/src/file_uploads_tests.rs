use super::*;

const PEER: &str = "wxid_peer";
const NOTICE: &str = "7001";
const FILE: &str = "7002";
const NOTICE_XML: &str = "<msg><appmsg><title>report.pdf</title><type>74</type><appattach><totallen>31457280</totallen></appattach></appmsg></msg>";
const FILE_XML: &str = "<msg><appmsg><title>report.pdf</title><type>6</type><appattach><totallen>31457280</totallen><overwrite_newmsgid>7001</overwrite_newmsgid></appattach></appmsg></msg>";

fn setup() -> (tempfile::TempDir, ProfileLocation, KeyFile, WriteOptions) {
    let dir = tempfile::tempdir().unwrap();
    let (location, keys, _) = initialize_profile(dir.path().join("profile"), &[9; 32]).unwrap();
    let options = WriteOptions {
        allow_plaintext: false,
        durable_intent_id: "intent-file-upload-test".into(),
        exclusive_ownership_confirmed: true,
    };
    (dir, location, keys, options)
}

/// Saves an incoming row the way sync does, counted as unread.
fn insert(
    location: &ProfileLocation,
    keys: &KeyFile,
    options: &WriteOptions,
    server: &str,
    subtype: i64,
    content: &str,
    time: i64,
) -> SourceMessageId {
    let mut fields = RawFields::new();
    for (key, value) in [
        ("local_type", (subtype << 32) | 49),
        ("sort_seq", time * 1000),
        ("create_time", time),
        ("status", 3),
        ("upload_status", 0),
        ("download_status", 0),
        ("server_seq", 10),
        ("origin_source", 2),
        ("WCDB_CT_message_content", 4),
        ("WCDB_CT_source", 4),
    ] {
        fields.insert(key.into(), SqlValue::Integer(value.to_string()));
    }
    fields.insert(
        "message_content".into(),
        compressed_profile_field(content.as_bytes()).unwrap(),
    );
    fields.insert(
        "source".into(),
        compressed_profile_field(b"<msgsource><signature>notice</signature></msgsource>").unwrap(),
    );
    fields.insert("compress_content".into(), SqlValue::Text(String::new()));
    let applied = apply_message_projection(
        location,
        keys,
        &MessageProjection {
            peer: PEER.into(),
            sender: PEER.into(),
            from: PEER.into(),
            to: "wxid_self".into(),
            server_message_id: server.into(),
            fields,
            packed_other_fields: vec![88, 0],
        },
        options,
    )
    .unwrap();
    apply_message_session_projection(
        location,
        keys,
        &MessageSessionProjection {
            source: applied.source_id.clone(),
            peer: PEER.into(),
            summary: "report.pdf".into(),
            outgoing: false,
            unread: true,
            sender: Some(PEER.into()),
            sender_display: None,
            created_by_this_intent: true,
        },
        options,
    )
    .unwrap();
    applied.source_id
}

fn completion() -> FileUploadCompletion {
    FileUploadCompletion {
        peer: PEER.into(),
        notice_server_id: NOTICE.into(),
        file_server_id: FILE.into(),
        file_subtype: 6,
        content: FILE_XML.into(),
        source: "<msgsource><alnode><fr>1</fr></alnode></msgsource>".into(),
    }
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

/// The session's unread count, first unread server ID and unread entries.
fn unread(location: &ProfileLocation, keys: &KeyFile) -> (i64, i64, Vec<(i64, i64)>) {
    let sessions = open_write(location, "session/session.db", keys, false).unwrap();
    let (count, first) = sessions
        .query_row(
            "SELECT unread_count,unread_first_msg_srv_id FROM SessionTable WHERE username=?1",
            [PEER],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let entries = sessions
        .prepare("SELECT server_id,local_id FROM SessionUnreadListTable_1 ORDER BY create_time")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<std::result::Result<Vec<_>, _>>()
        .unwrap();
    (count, first, entries)
}

/// Every stored column of a row except the four the replacement writes.
fn kept_columns(
    location: &ProfileLocation,
    keys: &KeyFile,
    source: &SourceMessageId,
) -> Vec<String> {
    let raw = reader(location, keys)
        .message(source, None)
        .unwrap()
        .raw_fields;
    [
        "local_id",
        "sort_seq",
        "create_time",
        "status",
        "upload_status",
        "download_status",
        "server_seq",
        "origin_source",
        "real_sender_id",
        "packed_info_data",
    ]
    .iter()
    .map(|column| format!("{column}={:?}", raw.get(*column)))
    .collect()
}

#[test]
fn the_file_overwrites_its_notice_in_place_and_keeps_its_unread_entry() {
    let (_dir, location, keys, options) = setup();
    let notice = insert(
        &location,
        &keys,
        &options,
        NOTICE,
        74,
        NOTICE_XML,
        1_700_000_100,
    );
    let before = kept_columns(&location, &keys, &notice);
    let (count, first, entries) = unread(&location, &keys);
    assert_eq!((count, first, entries.len()), (1, 7001, 1));

    let applied = apply_file_upload_completion(&location, &keys, &completion(), &options).unwrap();
    assert_eq!(applied, Some(notice.clone()));

    let message = reader(&location, &keys)
        .message(&notice, Some("wxid_self"))
        .unwrap();
    assert_eq!(message.server_message_id.as_deref(), Some(FILE));
    assert_eq!(message.local_type, ((6u64 << 32) | 49).to_string());
    assert_eq!(message.content.text.as_deref(), Some(FILE_XML));
    assert_eq!(message.create_time, 1_700_000_100);
    assert_eq!(kept_columns(&location, &keys, &notice), before);
    // One unread message before and after; its entry now names the file.
    let local = notice.local_id.parse::<i64>().unwrap();
    assert_eq!(unread(&location, &keys), (1, 7002, vec![(7002, local)]));

    // A replay with the same input finds the file in place and changes nothing.
    let again = apply_file_upload_completion(&location, &keys, &completion(), &options).unwrap();
    assert_eq!(again, Some(notice.clone()));
    assert_eq!(unread(&location, &keys), (1, 7002, vec![(7002, local)]));
    assert_eq!(kept_columns(&location, &keys, &notice), before);
}

#[test]
fn the_other_notice_form_takes_the_other_file_form() {
    let (_dir, location, keys, options) = setup();
    let notice = insert(
        &location,
        &keys,
        &options,
        NOTICE,
        131,
        NOTICE_XML,
        1_700_000_100,
    );
    let input = FileUploadCompletion {
        file_subtype: 130,
        ..completion()
    };
    assert_eq!(
        apply_file_upload_completion(&location, &keys, &input, &options).unwrap(),
        Some(notice.clone())
    );
    let message = reader(&location, &keys).message(&notice, None).unwrap();
    assert_eq!(message.local_type, ((130u64 << 32) | 49).to_string());
}

#[test]
fn only_an_upload_notice_is_replaced() {
    let (_dir, location, keys, options) = setup();
    // No table, then no row with the notice's server ID.
    assert_eq!(
        apply_file_upload_completion(&location, &keys, &completion(), &options).unwrap(),
        None
    );
    insert(
        &location,
        &keys,
        &options,
        "6999",
        1,
        "<msg><appmsg><type>1</type><title>hi</title></appmsg></msg>",
        1_700_000_050,
    );
    assert_eq!(
        apply_file_upload_completion(&location, &keys, &completion(), &options).unwrap(),
        None
    );
    // A row that isn't a notice keeps its content.
    let text = insert(
        &location,
        &keys,
        &options,
        NOTICE,
        1,
        "<msg><appmsg><type>1</type><title>report.pdf</title></appmsg></msg>",
        1_700_000_100,
    );
    assert_eq!(
        apply_file_upload_completion(&location, &keys, &completion(), &options).unwrap(),
        None
    );
    let message = reader(&location, &keys).message(&text, None).unwrap();
    assert_eq!(message.server_message_id.as_deref(), Some(NOTICE));
    // A file that is already stored under its own server ID is refused.
    let (_dir, location, keys, options) = setup();
    insert(
        &location,
        &keys,
        &options,
        NOTICE,
        74,
        NOTICE_XML,
        1_700_000_100,
    );
    insert(&location, &keys, &options, FILE, 6, FILE_XML, 1_700_000_110);
    assert!(apply_file_upload_completion(&location, &keys, &completion(), &options).is_err());
    // Malformed input is refused before anything is read.
    for input in [
        FileUploadCompletion {
            file_subtype: 74,
            ..completion()
        },
        FileUploadCompletion {
            file_server_id: NOTICE.into(),
            ..completion()
        },
        FileUploadCompletion {
            notice_server_id: "0".into(),
            ..completion()
        },
        FileUploadCompletion {
            content: String::new(),
            ..completion()
        },
    ] {
        assert!(apply_file_upload_completion(&location, &keys, &input, &options).is_err());
    }
}

#[test]
fn removing_a_notice_deletes_its_row_and_its_unread_entry() {
    let (_dir, location, keys, options) = setup();
    let file = insert(&location, &keys, &options, FILE, 6, FILE_XML, 1_700_000_090);
    let notice = insert(
        &location,
        &keys,
        &options,
        NOTICE,
        74,
        NOTICE_XML,
        1_700_000_100,
    );
    assert_eq!(unread(&location, &keys).0, 2);
    // Only a notice row is removed.
    assert_eq!(
        apply_file_upload_notice_removal(&location, &keys, PEER, FILE, &options).unwrap(),
        None
    );
    assert_eq!(
        apply_file_upload_notice_removal(&location, &keys, PEER, NOTICE, &options).unwrap(),
        Some(notice.clone())
    );
    assert!(reader(&location, &keys).message(&notice, None).is_err());
    assert!(reader(&location, &keys).message(&file, None).is_ok());
    let file_local = file.local_id.parse::<i64>().unwrap();
    assert_eq!(
        unread(&location, &keys),
        (1, 7002, vec![(7002, file_local)])
    );
    // A replay finds nothing to remove.
    assert_eq!(
        apply_file_upload_notice_removal(&location, &keys, PEER, NOTICE, &options).unwrap(),
        None
    );
    assert_eq!(unread(&location, &keys).0, 1);
}
