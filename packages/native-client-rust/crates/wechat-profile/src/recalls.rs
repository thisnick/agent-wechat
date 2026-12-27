//! Narrow, journal-owned recall projection for the supported official schemas.
use crate::{
    projection::{check_known_table, ownership},
    schema::quote_identifier,
    writer::{find_database, open_write},
    *,
};
use quick_xml::{
    events::{BytesEnd, BytesStart, BytesText, Event},
    Writer,
};
use rusqlite::params;

// Related XML serializers live in `wechat-protocol/src/xml.rs` and `wechat-core/src/xml_writer.rs`;
// this helper additionally encodes `\r` as `&#13;` so XML 1.0 normalization preserves CRLF notices.
/// The notice that replaces a recalled message. A recalled member of a group
/// of photos and videos keeps the group's `<extcommoninfo>` after
/// `<revokemsg>`, as the official client stores it.
fn build_recall_xml(notice: &str, revoked_at: i64, group: Option<&MediaGroup>) -> String {
    let mut writer = Writer::new(Vec::new());
    let mut sysmsg = BytesStart::new("sysmsg");
    sysmsg.push_attribute(("type", "revokemsg"));
    writer
        .write_event(Event::Start(sysmsg))
        .expect("in-memory XML write cannot fail");
    writer
        .write_event(Event::Start(BytesStart::new("revokemsg")))
        .expect("in-memory XML write cannot fail");
    writer
        .write_event(Event::Start(BytesStart::new("content")))
        .expect("in-memory XML write cannot fail");
    // Preserve carriage returns through XML 1.0 end-of-line normalization.
    let escaped = quick_xml::escape::escape(notice).replace('\r', "&#13;");
    writer
        .write_event(Event::Text(BytesText::from_escaped(&escaped)))
        .expect("in-memory XML write cannot fail");
    writer
        .write_event(Event::End(BytesEnd::new("content")))
        .expect("in-memory XML write cannot fail");
    writer
        .write_event(Event::Start(BytesStart::new("revoketime")))
        .expect("in-memory XML write cannot fail");
    let revoked_at = revoked_at.to_string();
    writer
        .write_event(Event::Text(BytesText::new(&revoked_at)))
        .expect("in-memory XML write cannot fail");
    writer
        .write_event(Event::End(BytesEnd::new("revoketime")))
        .expect("in-memory XML write cannot fail");
    writer
        .write_event(Event::End(BytesEnd::new("revokemsg")))
        .expect("in-memory XML write cannot fail");
    if let Some(group) = group {
        writer
            .write_event(Event::Text(BytesText::from_escaped(group.to_xml())))
            .expect("in-memory XML write cannot fail");
    }
    writer
        .write_event(Event::End(BytesEnd::new("sysmsg")))
        .expect("in-memory XML write cannot fail");
    String::from_utf8(writer.into_inner()).expect("quick-xml produces valid UTF-8")
}

/// Replace the live row while preserving its source/server identity and ordering.
/// Media cache files and unknown official files have independent lifetimes.
pub fn apply_recall_projection(
    location: &ProfileLocation,
    keys: &KeyFile,
    peer: &str,
    server_id: &str,
    recalled_at: Option<i64>,
    options: &WriteOptions,
) -> Result<Option<SourceMessageId>> {
    apply_recall_projection_with_notice(location, keys, peer, server_id, recalled_at, None, options)
}

/// Whether `ch` is allowed by XML 1.0 production `[2] Char`:
/// `#x9 | #xA | #xD | [#x20-#xD7FF] | [#xE000-#xFFFD] | [#x10000-#x10FFFF]`.
///
/// Mirrors `wechat_core::xml_writer::is_xml_1_0_char`; kept crate-private so
/// this published crate does not add a public helper.
fn is_xml_1_0_char(ch: char) -> bool {
    matches!(
        ch,
        '\t' | '\n'
            | '\r'
            | '\u{20}'..='\u{d7ff}'
            | '\u{e000}'..='\u{fffd}'
            | '\u{10000}'..='\u{10ffff}'
    )
}

/// Preserve the server's replacement text as XML text, never as markup.
pub fn apply_recall_projection_with_notice(
    location: &ProfileLocation,
    keys: &KeyFile,
    peer: &str,
    server_id: &str,
    recalled_at: Option<i64>,
    replacement_text: Option<&str>,
    options: &WriteOptions,
) -> Result<Option<SourceMessageId>> {
    ownership(location, keys, options)?;
    let notice = replacement_text.unwrap_or("[Message recalled]");
    if notice.is_empty() || notice.len() > 16 * 1024 || !notice.chars().all(is_xml_1_0_char) {
        return Err(ProfileError::InvalidMetadata);
    }
    let sources = crate::projection::shards::find_projected_messages(
        location, keys, peer, server_id, options,
    )?;
    let Some(primary) = sources.first().cloned() else {
        return Ok(None);
    };
    // Recall any older duplicate copy in `message_0.db` before the canonical
    // `biz_message_0.db` copy so interrupted work stays retryable and recalled
    // text does not remain readable in either shard.
    for source in sources.iter().rev() {
        recall_single_row(
            location,
            keys,
            peer,
            server_id,
            source,
            recalled_at,
            notice,
            options,
        )?;
    }
    Ok(Some(primary))
}

#[allow(clippy::too_many_arguments)]
fn recall_single_row(
    location: &ProfileLocation,
    keys: &KeyFile,
    peer: &str,
    server_id: &str,
    source: &SourceMessageId,
    recalled_at: Option<i64>,
    notice: &str,
    options: &WriteOptions,
) -> Result<()> {
    let sid = server_id
        .parse::<u64>()
        .map_err(|_| ProfileError::InvalidMetadata)?;
    let local = source
        .local_id
        .parse::<i64>()
        .map_err(|_| ProfileError::InvalidMetadata)?;
    let mut messages = open_write(location, &source.database, keys, options.allow_plaintext)?;
    crate::writer::exact_columns(
        &messages,
        &source.database,
        &source.table,
        crate::writer::MESSAGE_COLUMNS,
    )?;
    let session_db = find_database(location, "session.db")?;
    let mut sessions = open_write(location, &session_db, keys, options.allow_plaintext)?;
    check_known_table(&sessions, "SessionTable")?;
    let resource_db = find_database(location, "message_resource.db")?;
    let mut resources = open_write(location, &resource_db, keys, options.allow_plaintext)?;
    for table in [
        "ChatName2Id",
        "MessageResourceInfo",
        "MessageResourceDetail",
    ] {
        check_known_table(&resources, table)?;
    }
    let table = quote_identifier(&source.table);
    let (created, sort): (i64, i64) = messages.query_row(
        &format!("SELECT create_time,sort_seq FROM {table} WHERE local_id=?1 AND server_id=?2"),
        params![local, sid as i64],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    // The caller retains the operation receipt for recovery. Clean search in
    // its own transaction before clearing this row; either phase can be replayed.
    let group = crate::media_groups::row_media_group(&messages, &source.table, local)?;
    remove_recalled_search(location, keys, peer, server_id, source, created, options)?;
    let xml = build_recall_xml(notice, recalled_at.unwrap_or(0), group.as_ref());
    let tx = messages.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let packed: rusqlite::types::Value = tx.query_row(
        &format!("SELECT packed_info_data FROM {table} WHERE local_id=?1 AND server_id=?2"),
        params![local, sid as i64],
        |r| r.get(0),
    )?;
    // The official client drops the message's transcript and translation too.
    // A column that can't be read doesn't hold up the recall.
    let stripped = crate::message_results::packed_bytes(packed.clone())
        .filter(|bytes| !bytes.is_empty())
        .and_then(|bytes| crate::message_results::without_results(&bytes).ok());
    let packed = stripped.map_or(packed, rusqlite::types::Value::Blob);
    tx.execute(
        "INSERT INTO Name2Id(user_name,is_session) VALUES('',0) ON CONFLICT(user_name) DO NOTHING",
        [],
    )?;
    let sender: i64 = tx.query_row("SELECT rowid FROM Name2Id WHERE user_name=''", [], |r| {
        r.get(0)
    })?;
    tx.execute(
        &format!(
            "UPDATE {table} SET local_type=10000,status=4,real_sender_id=?3,message_content=?4,\
             compress_content=NULL,WCDB_CT_message_content=0,packed_info_data=?5 \
             WHERE local_id=?1 AND server_id=?2"
        ),
        params![local, sid as i64, sender, xml, packed],
    )?;
    tx.commit()?;
    // Each database has its own transaction. The caller's durable marker and
    // projection journal permit retry after any intermediate commit.
    let tx = resources.transaction()?;
    tx.execute("DELETE FROM MessageResourceDetail WHERE message_id IN (SELECT message_id FROM MessageResourceInfo WHERE chat_id=(SELECT rowid FROM ChatName2Id WHERE user_name=?1) AND message_svr_id=?2 AND message_local_id=?3 AND message_create_time=?4)",params![peer,sid as i64,local,created])?;
    tx.execute("DELETE FROM MessageResourceInfo WHERE chat_id=(SELECT rowid FROM ChatName2Id WHERE user_name=?1) AND message_svr_id=?2 AND message_local_id=?3 AND message_create_time=?4",params![peer,sid as i64,local,created])?;
    tx.commit()?;
    if !crate::projection::shards::paired_shard_has_newer_row(
        location, keys, peer, source, local, created, sort, options,
    )? {
        let tx = sessions.transaction()?;
        tx.execute("UPDATE SessionTable SET summary=?4,last_msg_type=10000,last_msg_sub_type=0,last_msg_sender='',last_sender_display_name='' WHERE username=?1 AND last_msg_locald_id=?2 AND last_timestamp=?3",params![peer,local,created,notice])?;
        tx.commit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{apply_recall_projection_with_notice, build_recall_xml, is_xml_1_0_char};
    use crate::{
        apply_message_projection, apply_message_session_projection, initialize_profile, ListQuery,
        MediaGroup, MessageProjection, MessageSessionProjection, ProfileError, ProfileReader,
        RawFields, ReadOptions, SqlValue, WriteOptions,
    };

    #[test]
    fn a_recalled_group_member_keeps_its_group() {
        let group = MediaGroup::new("0123456789abcdef0123456789abcdef", 4, 1)
            .unwrap()
            .with_media_expire_at(1_700_432_000);
        let xml = build_recall_xml("recalled", 1_700_000_000, Some(&group));
        assert!(xml.ends_with(
            "</revoketime></revokemsg><extcommoninfo><groupinfo><type>1</type>\
             <id>0123456789abcdef0123456789abcdef</id><count>4</count></groupinfo>\
             <media_expire_at>1700432000</media_expire_at></extcommoninfo></sysmsg>"
        ));
        assert_eq!(MediaGroup::parse(&xml), Some(group));
    }

    #[test]
    fn recall_xml_escapes_markup_and_preserves_carriage_returns() {
        let xml = build_recall_xml("Line 1\r\n<notice> & \"quote\" 's'", 1_700_000_000, None);
        assert_eq!(
            xml,
            "<sysmsg type=\"revokemsg\"><revokemsg><content>Line 1&#13;\n&lt;notice&gt; &amp; &quot;quote&quot; &apos;s&apos;</content><revoketime>1700000000</revoketime></revokemsg></sysmsg>"
        );
    }

    #[test]
    fn xml_1_0_char_matches_xml_parser_and_preserves_del_and_c1_controls() {
        for ch in [
            '\t',
            '\n',
            '\r',
            ' ',
            '\u{7f}',
            '\u{80}',
            '\u{85}',
            '\u{9f}',
            '\u{d7ff}',
            '\u{e000}',
            '\u{fffd}',
            '\u{10000}',
            '\u{10ffff}',
        ] {
            assert!(is_xml_1_0_char(ch), "expected allowed U+{:04X}", ch as u32);
            let notice = format!("\"{ch}Ann\" recalled a message");
            let xml = build_recall_xml(&notice, 1_700_000_000, None);
            let doc = roxmltree::Document::parse(&xml).unwrap();
            let content = doc
                .descendants()
                .find(|n| n.has_tag_name("content"))
                .unwrap();
            let expected = if ch == '\r' {
                "\"\rAnn\" recalled a message".to_owned()
            } else {
                notice
            };
            assert_eq!(content.text(), Some(expected.as_str()));
        }
        for ch in [
            '\u{0000}', '\u{0001}', '\u{0008}', '\u{000b}', '\u{000c}', '\u{000e}', '\u{001f}',
            '\u{fffe}', '\u{ffff}',
        ] {
            assert!(!is_xml_1_0_char(ch), "expected refused U+{:04X}", ch as u32);
            assert!(roxmltree::Document::parse(&format!("<r>{ch}</r>")).is_err());
        }
    }

    fn seed_text_row(
        location: &crate::ProfileLocation,
        keys: &crate::KeyFile,
        peer: &str,
        server_id: &str,
        create_time: i64,
        body: &str,
        options: &WriteOptions,
    ) -> crate::SourceMessageId {
        let mut fields = RawFields::new();
        for (k, v) in [
            ("local_type", 1i64),
            ("sort_seq", create_time * 1000),
            ("create_time", create_time),
            ("status", 3),
            ("upload_status", 0),
            ("download_status", 0),
            ("server_seq", create_time),
            ("origin_source", 2),
            ("WCDB_CT_message_content", 0),
            ("WCDB_CT_source", 0),
        ] {
            fields.insert(k.into(), SqlValue::Integer(v.to_string()));
        }
        fields.insert("message_content".into(), SqlValue::Text(body.into()));
        fields.insert("source".into(), SqlValue::Text(String::new()));
        fields.insert("compress_content".into(), SqlValue::Text(String::new()));
        let applied = apply_message_projection(
            location,
            keys,
            &MessageProjection {
                peer: peer.into(),
                sender: peer.into(),
                from: peer.into(),
                to: "synthetic_self".into(),
                server_message_id: server_id.into(),
                fields,
                packed_other_fields: vec![],
            },
            options,
        )
        .unwrap();
        apply_message_session_projection(
            location,
            keys,
            &MessageSessionProjection {
                source: applied.source_id.clone(),
                peer: peer.into(),
                summary: body.into(),
                outgoing: false,
                unread: true,
                sender: Some(peer.into()),
                sender_display: None,
                created_by_this_intent: true,
            },
            options,
        )
        .unwrap();
        applied.source_id
    }

    #[test]
    fn apply_recall_projection_with_notice_accepts_xml_1_0_controls_and_rejects_disallowed_chars() {
        let temp = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let (location, keys, _) =
            initialize_profile(temp.path().join("account"), &[42u8; 32]).unwrap();
        let options = WriteOptions {
            exclusive_ownership_confirmed: true,
            durable_intent_id: "recall-xml-1-0-test".into(),
            allow_plaintext: false,
        };
        let guarded = seed_text_row(
            &location,
            &keys,
            "peer",
            "100",
            1_700_000_100,
            "Protected original text",
            &options,
        );
        for bad in [
            '\u{0000}', '\u{0001}', '\u{0008}', '\u{000b}', '\u{000c}', '\u{000e}', '\u{001f}',
            '\u{fffe}', '\u{ffff}',
        ] {
            let notice = format!("\"{bad}Ann\" recalled a message");
            let err = apply_recall_projection_with_notice(
                &location,
                &keys,
                "peer",
                "100",
                Some(1_700_000_101),
                Some(&notice),
                &options,
            )
            .unwrap_err();
            assert!(
                matches!(err, ProfileError::InvalidMetadata),
                "expected InvalidMetadata for U+{:04X}, got {err:?}",
                bad as u32
            );
        }
        let reader = ProfileReader::open(
            location.clone(),
            keys.clone(),
            ReadOptions {
                stopped_or_consistent_snapshot: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            reader
                .message(&guarded, None)
                .unwrap()
                .content
                .text
                .as_deref(),
            Some("Protected original text")
        );
        drop(reader);

        for (index, ch) in ['\u{007f}', '\u{0085}', '\u{009f}'].into_iter().enumerate() {
            let server_id = format!("{}", 200 + index);
            let create_time = 1_700_000_200 + index as i64;
            let original = format!("Secret body {index}");
            let source = seed_text_row(
                &location,
                &keys,
                "peer",
                &server_id,
                create_time,
                &original,
                &options,
            );
            let notice = format!("\"{ch}Ann\" recalled a message");
            let projected = apply_recall_projection_with_notice(
                &location,
                &keys,
                "peer",
                &server_id,
                Some(create_time + 1),
                Some(&notice),
                &options,
            )
            .unwrap();
            assert_eq!(projected, Some(source.clone()));
            let reader = ProfileReader::open(
                location.clone(),
                keys.clone(),
                ReadOptions {
                    stopped_or_consistent_snapshot: true,
                    ..Default::default()
                },
            )
            .unwrap();
            let row = reader.message(&source, None).unwrap();
            assert_eq!(row.local_type, "10000");
            let xml = row.content.text.as_deref().unwrap();
            assert!(!xml.contains(&original));
            let doc = roxmltree::Document::parse(xml).unwrap();
            let content = doc
                .descendants()
                .find(|n| n.has_tag_name("content"))
                .unwrap();
            assert_eq!(content.text(), Some(notice.as_str()));
            let thread = reader
                .threads(&ListQuery::default())
                .unwrap()
                .items
                .into_iter()
                .find(|t| t.username == "peer")
                .unwrap();
            assert_eq!(
                thread.raw_fields.get("summary"),
                Some(&SqlValue::Text(notice))
            );
        }
    }
}
