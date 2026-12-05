//! Pat lines (49/62): the empty group sender, the session's unread rules and
//! deletion on recall.
use rusqlite::Connection;
use std::{collections::BTreeMap, fs};
use wechat_profile::*;

fn fixture() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    for (name, sql) in [
        (
            "contact/contact.db",
            include_str!("../src/layout/contact.db.sql"),
        ),
        (
            "session/session.db",
            include_str!("../src/layout/session.db.sql"),
        ),
        (
            "message/message_0.db",
            include_str!("../src/layout/message_0.db.sql"),
        ),
    ] {
        let p = d.path().join("account/db_storage").join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        Connection::open(p).unwrap().execute_batch(sql).unwrap();
    }
    d
}

fn options() -> WriteOptions {
    WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: true,
        durable_intent_id: "synthetic-pat-intent".into(),
    }
}

fn row(peer: &str, sender: &str, sid: &str, time: i64, local_type: u64) -> MessageProjection {
    let mut f = BTreeMap::new();
    for (k, v) in [
        ("local_type", local_type as i64),
        ("sort_seq", time * 1000),
        ("create_time", time),
        ("status", 3),
        ("upload_status", 0),
        ("download_status", 0),
        ("server_seq", 8),
        ("origin_source", 0),
        ("WCDB_CT_message_content", 0),
        ("WCDB_CT_source", 0),
    ] {
        f.insert(k.into(), SqlValue::Integer(v.to_string()));
    }
    f.insert("source".into(), SqlValue::Text("<msgsource/>".into()));
    f.insert("message_content".into(), SqlValue::Text("synthetic".into()));
    f.insert("compress_content".into(), SqlValue::Text(String::new()));
    MessageProjection {
        peer: peer.into(),
        sender: sender.into(),
        from: peer.into(),
        to: peer.into(),
        server_message_id: sid.into(),
        fields: f,
        packed_other_fields: vec![],
    }
}

fn session(
    peer: &str,
    source: &SourceMessageId,
    summary: &str,
    sender: Option<&str>,
) -> MessageSessionProjection {
    MessageSessionProjection {
        source: source.clone(),
        peer: peer.into(),
        summary: summary.into(),
        outgoing: false,
        unread: true,
        sender: sender.map(Into::into),
        sender_display: None,
        created_by_this_intent: true,
    }
}

type SessionRow = (i64, i64, i64, i64, i64, String, i64);

fn session_row(root: &std::path::Path, peer: &str) -> SessionRow {
    Connection::open(root.join("account/db_storage/session/session.db"))
        .unwrap()
        .query_row(
            "SELECT unread_count,unread_first_pat_msg_local_id,unread_first_pat_msg_sort_seq,last_msg_locald_id,last_msg_sub_type,summary,last_timestamp FROM SessionTable WHERE username=?1",
            [peer],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
        )
        .unwrap()
}

#[test]
fn group_pat_has_the_empty_sender_no_field_11_and_never_counts_as_unread() {
    let d = fixture();
    let loc = ProfileLocation::new(d.path().join("account")).unwrap();
    let keys = KeyFile::empty("account");
    let o = options();
    let room = "1234@chatroom";
    // Only a pat line may have no sender.
    let mut text = row(room, "", "40", 100, 1);
    assert!(apply_message_projection(&loc, &keys, &text, &o).is_err());
    text.sender = "member".into();
    let text = apply_message_projection(&loc, &keys, &text, &o).unwrap();
    apply_message_session_projection(
        &loc,
        &keys,
        &session(room, &text.source_id, "hello", Some("member")),
        &o,
    )
    .unwrap();
    assert_eq!(session_row(d.path(), room).0, 1);

    let pat = apply_message_projection(&loc, &keys, &row(room, "", "41", 101, PAT_LOCAL_TYPE), &o)
        .unwrap();
    let messages =
        Connection::open(d.path().join("account/db_storage/message/message_0.db")).unwrap();
    let (sender, packed): (i64, Vec<u8>) = messages
        .query_row(
            &format!(
                "SELECT real_sender_id,packed_info_data FROM \"{}\" WHERE local_id=?1",
                pat.source_id.table
            ),
            [pat.source_id.local_id.parse::<i64>().unwrap()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let empty: i64 = messages
        .query_row("SELECT rowid FROM Name2Id WHERE user_name=''", [], |r| {
            r.get(0)
        })
        .unwrap();
    let room_id: i64 = messages
        .query_row(
            "SELECT rowid FROM Name2Id WHERE user_name=?1",
            [room],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(sender, empty);
    // Fields 1 and 2 both name the room; no field 11 follows.
    assert_eq!(packed, vec![8, room_id as u8, 16, room_id as u8]);

    let summary = "\"Mei\" patted \"Dan\"";
    apply_message_session_projection(
        &loc,
        &keys,
        &session(room, &pat.source_id, summary, None),
        &o,
    )
    .unwrap();
    let local = pat.source_id.local_id.parse::<i64>().unwrap();
    assert_eq!(
        session_row(d.path(), room),
        (1, local, 101_000, local, 62, summary.into(), 101)
    );
    // A later pat leaves the first unread pat recorded.
    let later =
        apply_message_projection(&loc, &keys, &row(room, "", "42", 102, PAT_LOCAL_TYPE), &o)
            .unwrap();
    apply_message_session_projection(
        &loc,
        &keys,
        &session(room, &later.source_id, summary, None),
        &o,
    )
    .unwrap();
    let after = session_row(d.path(), room);
    assert_eq!((after.0, after.1, after.2), (1, local, 101_000));
}

#[test]
fn deleting_a_recalled_pat_moves_the_session_back_and_replays() {
    let d = fixture();
    let loc = ProfileLocation::new(d.path().join("account")).unwrap();
    let keys = KeyFile::empty("account");
    let o = options();
    let peer = "peer";
    let text = apply_message_projection(&loc, &keys, &row(peer, peer, "50", 200, 1), &o).unwrap();
    apply_message_session_projection(
        &loc,
        &keys,
        &session(peer, &text.source_id, "hello", None),
        &o,
    )
    .unwrap();
    let pat =
        apply_message_projection(&loc, &keys, &row(peer, peer, "51", 201, PAT_LOCAL_TYPE), &o)
            .unwrap();
    apply_message_session_projection(
        &loc,
        &keys,
        &session(peer, &pat.source_id, "\"Peer\" patted me", None),
        &o,
    )
    .unwrap();
    // A row of another type is refused and kept.
    assert!(delete_projected_message(&loc, &keys, &text.source_id, PAT_LOCAL_TYPE, &o).is_err());
    assert!(delete_projected_message(&loc, &keys, &pat.source_id, PAT_LOCAL_TYPE, &o).unwrap());
    assert!(find_projected_message(&loc, &keys, peer, "51", &o)
        .unwrap()
        .is_none());
    assert!(find_projected_message(&loc, &keys, peer, "50", &o)
        .unwrap()
        .is_some());
    let text_local = text.source_id.local_id.parse::<i64>().unwrap();
    assert_eq!(
        session_row(d.path(), peer),
        (1, 0, 0, text_local, 0, String::new(), 200)
    );
    // The caller supplies the earlier row's summary.
    let mut restore = session(peer, &text.source_id, "hello", None);
    restore.unread = false;
    restore.created_by_this_intent = false;
    apply_message_session_projection(&loc, &keys, &restore, &o).unwrap();
    assert_eq!(session_row(d.path(), peer).5, "hello");
    // A replay deletes nothing and leaves the session alone.
    assert!(!delete_projected_message(&loc, &keys, &pat.source_id, PAT_LOCAL_TYPE, &o).unwrap());
    assert_eq!(session_row(d.path(), peer).5, "hello");
}

#[test]
fn deleting_the_only_row_leaves_the_session_without_a_message() {
    let d = fixture();
    let loc = ProfileLocation::new(d.path().join("account")).unwrap();
    let keys = KeyFile::empty("account");
    let o = options();
    let pat = apply_message_projection(
        &loc,
        &keys,
        &row("peer", "peer", "60", 300, PAT_LOCAL_TYPE),
        &o,
    )
    .unwrap();
    apply_message_session_projection(
        &loc,
        &keys,
        &session("peer", &pat.source_id, "pat", None),
        &o,
    )
    .unwrap();
    assert!(delete_projected_message(&loc, &keys, &pat.source_id, PAT_LOCAL_TYPE, &o).unwrap());
    let after = session_row(d.path(), "peer");
    assert_eq!(
        (after.0, after.3, after.4, after.5.as_str(), after.6),
        (0, 0, 0, "", 300)
    );
}
