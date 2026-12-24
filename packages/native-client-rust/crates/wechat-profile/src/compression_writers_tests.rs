//! Every operation that saves a compressed message field, run against one
//! profile whose stored frames are then checked. Add new writers here.
use crate::writer::{find_database, open_write};
use crate::*;

const PEER: &str = "wxid_peer";

fn row(server: &str, local_type: i64, time: i64, content: &str) -> MessageProjection {
    let mut fields = RawFields::from([
        (
            "message_content".into(),
            compressed_profile_field(content.as_bytes()).unwrap(),
        ),
        (
            "source".into(),
            compressed_profile_field(b"<msgsource/>").unwrap(),
        ),
        ("compress_content".into(), SqlValue::Text(String::new())),
    ]);
    for (key, value) in [
        ("local_type", local_type),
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
    MessageProjection {
        peer: PEER.into(),
        sender: PEER.into(),
        from: PEER.into(),
        to: "wxid_self".into(),
        server_message_id: server.into(),
        fields,
        packed_other_fields: vec![88, 0],
    }
}

/// The local ID, column and content of each compressed field. Fails on a frame
/// that doesn't state its size.
fn stored_frames(messages: &rusqlite::Connection, table: &str) -> Vec<(i64, String)> {
    let mut found = Vec::new();
    for column in ["message_content", "source"] {
        let sql = format!(
            "SELECT local_id,{column} FROM {table} WHERE WCDB_CT_{column}=4 ORDER BY local_id"
        );
        let mut statement = messages.prepare(&sql).unwrap();
        let rows = statement
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)))
            .unwrap();
        for row in rows {
            let (id, frame) = row.unwrap();
            let content = compression::decompress(&frame).unwrap();
            assert_eq!(
                zstd::zstd_safe::get_frame_content_size(&frame).unwrap(),
                Some(content.len() as u64),
                "{column} of row {id} doesn't state its size"
            );
            found.push((id, String::from_utf8(content).unwrap()));
        }
    }
    found
}

#[test]
fn every_writer_states_the_size_of_its_frames() {
    let dir = tempfile::tempdir().unwrap();
    let (location, keys, _) = initialize_profile(dir.path().join("profile"), &[9; 32]).unwrap();
    let options = WriteOptions {
        allow_plaintext: false,
        durable_intent_id: "intent-compression-test".into(),
        exclusive_ownership_confirmed: true,
    };
    let app = |subtype: i64| (subtype << 32) | 49;
    let mut table = String::new();
    for (index, (server, local_type)) in [
        ("7001", 1),
        ("7002", app(40)),
        ("7003", app(74)),
        ("7004", 34),
    ]
    .into_iter()
    .enumerate()
    {
        let input = row(server, local_type, 100 + index as i64, "<before/>");
        let applied = apply_message_projection(&location, &keys, &input, &options).unwrap();
        table = applied.source_id.table.clone();
        let session = MessageSessionProjection {
            source: applied.source_id,
            peer: PEER.into(),
            summary: "Before".into(),
            outgoing: false,
            unread: true,
            sender: None,
            sender_display: None,
            created_by_this_intent: true,
        };
        apply_message_session_projection(&location, &keys, &session, &options).unwrap();
    }

    let expansion = AppMessageExpansion::Expanded {
        subtype: 19,
        content: "<expanded/>".into(),
        summary: "Expanded".into(),
    };
    apply_app_message_expansion(&location, &keys, PEER, "7002", &expansion, &options)
        .unwrap()
        .unwrap();
    let file = FileUploadCompletion {
        peer: PEER.into(),
        notice_server_id: "7003".into(),
        file_server_id: "8003".into(),
        file_subtype: 6,
        content: "<file/>".into(),
        source: "<msgsource><file/></msgsource>".into(),
    };
    apply_file_upload_completion(&location, &keys, &file, &options)
        .unwrap()
        .unwrap();
    apply_voice_message_update(&location, &keys, PEER, "7004", "<voice/>", &options)
        .unwrap()
        .unwrap();
    let text = IncomingText {
        peer: PEER.into(),
        own_username: "wxid_self".into(),
        server_message_id: "7005".into(),
        server_sequence: 11,
        create_time: 200,
        content: "Text".into(),
        source_xml: "<msgsource><text/></msgsource>".into(),
        unread: true,
    };
    apply_incoming_text(&location, &keys, &text, &options).unwrap();

    let database = find_database(&location, "message_0.db").unwrap();
    let messages = open_write(&location, &database, &keys, false).unwrap();
    let plain = "<msgsource/>";
    let expected = [
        (1, "<before/>"),
        (2, "<expanded/>"),
        (3, "<file/>"),
        (4, "<voice/>"),
        (1, plain),
        (2, plain),
        (3, "<msgsource><file/></msgsource>"),
        (4, plain),
        (5, "<msgsource><text/></msgsource>"),
    ]
    .map(|(id, content)| (id, content.to_owned()));
    assert_eq!(stored_frames(&messages, &table), expected);
}
