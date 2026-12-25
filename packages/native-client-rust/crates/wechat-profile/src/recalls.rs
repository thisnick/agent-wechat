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
    if notice.is_empty()
        || notice.len() > 16 * 1024
        || notice.chars().any(|c| {
            (c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
                || matches!(c, '\u{fffe}' | '\u{ffff}')
        })
    {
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
    use super::build_recall_xml;
    use crate::MediaGroup;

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
}
