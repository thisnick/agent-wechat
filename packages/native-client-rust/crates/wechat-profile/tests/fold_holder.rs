//! The folded-chats holder row (`@placeholder_foldgroup`) that
//! `apply_message_session_projection` merges for a message in a folded chat.
use base64::{engine::general_purpose::STANDARD, Engine};
use rusqlite::Connection;
use std::{collections::BTreeMap, fs};
use wechat_profile::*;

const HOLDER: &str = "@placeholder_foldgroup";

struct Profile {
    _dir: tempfile::TempDir,
    location: ProfileLocation,
    keys: KeyFile,
    options: WriteOptions,
}

impl Profile {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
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
            (
                "message/message_resource.db",
                include_str!("../src/layout/message_resource.db.sql"),
            ),
        ] {
            let path = dir.path().join("account/db_storage").join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            Connection::open(path).unwrap().execute_batch(sql).unwrap();
        }
        let location = ProfileLocation::new(dir.path().join("account")).unwrap();
        let profile = Self {
            _dir: dir,
            location,
            keys: KeyFile::empty("account"),
            options: WriteOptions {
                exclusive_ownership_confirmed: true,
                allow_plaintext: true,
                durable_intent_id: "synthetic-accepted-intent".into(),
            },
        };
        // A rebuilt row's extra_buffer: field 10 = 0xffffffff and field 37 =
        // the secondary flags, written by hand.
        let folded = vec![0x50, 0xff, 0xff, 0xff, 0xff, 0x0f, 0xa8, 0x02, 0x80, 0x01];
        let unfolded = vec![0x50, 0xff, 0xff, 0xff, 0xff, 0x0f, 0xa8, 0x02, 0x00];
        let group = [
            ("local_type", 2),
            ("flag", 0x1000_0002),
            ("is_in_chat_room", 1),
        ];
        profile.contact("room@chatroom", &group, None, &[]);
        profile.contact(
            "peer",
            &[("local_type", 1), ("flag", 1)],
            Some(folded),
            &[("nick_name", "Peer")],
        );
        profile.contact(
            "other",
            &[("local_type", 1), ("flag", 1)],
            Some(unfolded.clone()),
            &[],
        );
        // Muted (0x200) but not folded.
        profile.contact(
            "muted",
            &[("local_type", 1), ("flag", 0x201)],
            Some(unfolded),
            &[],
        );
        let names = [("nick_name", "Member nick"), ("remark", "Mem")];
        profile.contact("member", &[("local_type", 1), ("flag", 1)], None, &names);
        profile
    }

    fn contact(
        &self,
        name: &str,
        numbers: &[(&str, i64)],
        extra: Option<Vec<u8>>,
        texts: &[(&str, &str)],
    ) {
        let mut fields: RawFields = numbers
            .iter()
            .map(|(column, value)| ((*column).into(), SqlValue::Integer(value.to_string())))
            .collect();
        fields.insert("delete_flag".into(), SqlValue::Integer("0".into()));
        for (column, value) in texts {
            fields.insert((*column).into(), SqlValue::Text((*value).into()));
        }
        if let Some(extra) = extra {
            fields.insert(
                "extra_buffer".into(),
                SqlValue::Blob(STANDARD.encode(extra)),
            );
        }
        let input = ContactProjection {
            username: name.into(),
            fields,
        };
        apply_contact_patch(&self.location, &self.keys, &input, &self.options).unwrap();
    }

    fn sessions(&self) -> Connection {
        Connection::open(self.location.root().join("db_storage/session/session.db")).unwrap()
    }

    /// Save a text message and project its session as a sync would.
    fn message(&self, peer: &str, sender: &str, sid: &str, time: i64) -> Message {
        let mut fields = BTreeMap::new();
        for (column, value) in [
            ("local_type", 1),
            ("sort_seq", time * 1000),
            ("create_time", time),
            ("status", 3),
            ("upload_status", 0),
            ("download_status", 0),
            ("server_seq", 8),
            ("origin_source", 2),
            ("WCDB_CT_message_content", 0),
            ("WCDB_CT_source", 4),
        ] {
            fields.insert(column.into(), SqlValue::Integer(value.to_string()));
        }
        let source = zstd::stream::encode_all(b"<source/>".as_slice(), 3).unwrap();
        fields.insert("source".into(), SqlValue::Blob(STANDARD.encode(source)));
        fields.insert("message_content".into(), SqlValue::Text("Synthetic".into()));
        fields.insert("compress_content".into(), SqlValue::Text("".into()));
        let input = MessageProjection {
            peer: peer.into(),
            sender: sender.into(),
            from: sender.into(),
            to: "self".into(),
            server_message_id: sid.into(),
            fields,
            packed_other_fields: vec![88, 0],
        };
        let applied = apply_message_projection(&self.location, &self.keys, &input, &self.options);
        Message(MessageSessionProjection {
            source: applied.unwrap().source_id,
            peer: peer.into(),
            summary: format!("Summary {sid}"),
            outgoing: sender == "self",
            unread: true,
            sender: Some(sender.into()),
            sender_display: None,
            created_by_this_intent: true,
        })
    }

    fn project(&self, message: &Message) {
        apply_message_session_projection(&self.location, &self.keys, &message.0, &self.options)
            .unwrap();
    }

    /// The holder row: every column but `username`, in table order.
    fn holder(&self) -> Option<Row> {
        self.sessions()
            .query_row(
                "SELECT type,unread_count,unread_first_msg_srv_id,unread_first_pat_msg_local_id,\
                 unread_first_pat_msg_sort_seq,is_hidden,summary,draft,status,last_timestamp,\
                 sort_timestamp,last_clear_unread_timestamp,last_msg_locald_id,last_msg_type,\
                 last_msg_sub_type,last_msg_sender,last_sender_display_name,last_msg_ext_type \
                 FROM SessionTable WHERE username=?1",
                [HOLDER],
                |r| {
                    Ok(Row {
                        numbers: [0usize, 1, 2, 3, 4, 5]
                            .map(|i| r.get::<_, i64>(i))
                            .into_iter()
                            .chain([8usize, 9, 10, 11, 12, 13, 14, 17].map(|i| r.get::<_, i64>(i)))
                            .collect::<rusqlite::Result<_>>()?,
                        texts: [6usize, 7, 15, 16]
                            .map(|i| r.get::<_, String>(i))
                            .into_iter()
                            .collect::<rusqlite::Result<_>>()?,
                    })
                },
            )
            .ok()
    }
}

struct Message(MessageSessionProjection);

impl Message {
    fn local(&self) -> i64 {
        self.0.source.local_id.parse().unwrap()
    }
}

#[derive(Debug, PartialEq)]
struct Row {
    /// type, unread_count, unread_first_msg_srv_id,
    /// unread_first_pat_msg_local_id, unread_first_pat_msg_sort_seq,
    /// is_hidden, status, last_timestamp, sort_timestamp,
    /// last_clear_unread_timestamp, last_msg_locald_id, last_msg_type,
    /// last_msg_sub_type, last_msg_ext_type.
    numbers: Vec<i64>,
    /// summary, draft, last_msg_sender, last_sender_display_name.
    texts: Vec<String>,
}

fn row(unread: i64, time: i64, local: i64, summary: &str, sender: &str, display: &str) -> Row {
    Row {
        numbers: vec![0, unread, 0, 0, 0, 0, 0, time, time, 0, local, 1, 0, 0],
        texts: vec![summary.into(), "".into(), sender.into(), display.into()],
    }
}

#[test]
fn a_folded_chat_message_creates_and_advances_the_holder_row() {
    let profile = Profile::new();
    // A deletion record for the holder is cleared when the row is created.
    let sessions = profile.sessions();
    sessions
        .execute(
            "INSERT INTO SessionDeleteTable(username,delete_time) VALUES(?1,5)",
            [HOLDER],
        )
        .unwrap();
    assert!(profile.holder().is_none());

    // A group member's message: the member's ID and remark, not the group.
    let first = profile.message("room@chatroom", "member", "1", 100);
    profile.project(&first);
    let expected = row(1, 100, first.local(), "Summary 1", "member", "Mem");
    assert_eq!(profile.holder(), Some(expected));
    let deleted: i64 = sessions
        .query_row("SELECT count(*) FROM SessionDeleteTable", [], |r| r.get(0))
        .unwrap();
    assert_eq!(deleted, 0);
    // The chat's own row is written as before.
    let room: (i64, i64, String) = sessions
        .query_row(
            "SELECT unread_count,is_hidden,summary FROM SessionTable WHERE username='room@chatroom'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(room, (1, 0, "Summary 1".into()));

    // A retry after the commit adds nothing.
    profile.project(&first);
    assert_eq!(profile.holder().unwrap().numbers[1], 1);

    // A folded direct chat's newer message: the chat is its sender.
    let direct = profile.message("peer", "peer", "2", 200);
    profile.project(&direct);
    let expected = row(2, 200, direct.local(), "Summary 2", "peer", "Peer");
    assert_eq!(profile.holder(), Some(expected));

    // An older message still counts, but doesn't replace the newer summary.
    let older = profile.message("room@chatroom", "member", "3", 150);
    profile.project(&older);
    let expected = row(3, 200, direct.local(), "Summary 2", "peer", "Peer");
    assert_eq!(profile.holder(), Some(expected));

    // An own message adds no unread and shows no sender name.
    let own = profile.message("peer", "self", "4", 300);
    profile.project(&own);
    let expected = row(3, 300, own.local(), "Summary 4", "self", "");
    assert_eq!(profile.holder(), Some(expected));
}

#[test]
fn only_messages_saved_into_folded_chats_merge_and_each_merge_shows_the_row() {
    let profile = Profile::new();
    let first = profile.message("peer", "peer", "1", 100);
    profile.project(&first);
    let before = profile.holder();
    assert!(before.is_some());

    // Unfolded chats, muted or not, leave the row alone.
    for (peer, sid) in [("other", "2"), ("muted", "3")] {
        profile.project(&profile.message(peer, peer, sid, 200));
    }
    assert_eq!(profile.holder(), before);

    // A row the session merely adopts (not saved by this intent) isn't merged.
    let mut adopted = profile.message("peer", "peer", "4", 300);
    adopted.0.created_by_this_intent = false;
    profile.project(&adopted);
    assert_eq!(profile.holder(), before);

    // Hiding the row in the official client is undone by the next merge,
    // and send-failed status bits are cleared.
    profile
        .sessions()
        .execute(
            "UPDATE SessionTable SET is_hidden=1,status=0xc01 WHERE username=?1",
            [HOLDER],
        )
        .unwrap();
    let next = profile.message("peer", "peer", "5", 400);
    profile.project(&next);
    let holder = profile.holder().unwrap();
    assert_eq!((holder.numbers[5], holder.numbers[6]), (0, 1));
    assert_eq!(holder.numbers[1], 2);
}

/// The chat's own summary and unread count.
fn chat(profile: &Profile, peer: &str) -> (String, i64) {
    profile
        .sessions()
        .query_row(
            "SELECT summary,unread_count FROM SessionTable WHERE username=?1",
            [peer],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
}

#[test]
fn an_unreadable_contact_db_still_saves_the_chat_and_skips_the_holder() {
    // A contact table of another layout, without the columns the fold check
    // reads.
    let profile = Profile::new();
    let message = profile.message("peer", "peer", "1", 100);
    let contacts = profile
        .location
        .root()
        .join("db_storage/contact/contact.db");
    Connection::open(&contacts)
        .unwrap()
        .execute_batch("ALTER TABLE contact RENAME COLUMN extra_buffer TO other_buffer")
        .unwrap();
    profile.project(&message);
    assert_eq!(chat(&profile, "peer"), ("Summary 1".into(), 1));
    assert!(profile.holder().is_none());

    // A contact.db that doesn't open: not SQLite, and no key for it.
    let profile = Profile::new();
    let message = profile.message("peer", "peer", "1", 100);
    let contacts = profile
        .location
        .root()
        .join("db_storage/contact/contact.db");
    fs::write(&contacts, vec![0x5a; 8192]).unwrap();
    profile.project(&message);
    assert_eq!(chat(&profile, "peer"), ("Summary 1".into(), 1));
    assert!(profile.holder().is_none());
}

#[test]
fn recalls_never_update_the_holder() {
    let profile = Profile::new();
    // A message saved already recalled shows the notice in its chat only.
    let mut recalled = profile.message("peer", "peer", "1", 100);
    recalled.0.summary = "[Message recalled]".into();
    recalled.0.unread = false;
    apply_recalled_message_session_projection(
        &profile.location,
        &profile.keys,
        &recalled.0,
        &profile.options,
    )
    .unwrap();
    assert_eq!(chat(&profile, "peer"), ("[Message recalled]".into(), 0));
    assert!(profile.holder().is_none());

    // A later recall rewrites the chat's row but keeps the holder's original
    // summary, as Linux's revokemsg handling does.
    let message = profile.message("peer", "peer", "2", 200);
    profile.project(&message);
    let merged = profile.holder().unwrap();
    assert_eq!(merged.texts[0], "Summary 2");
    let recall = apply_recall_projection(
        &profile.location,
        &profile.keys,
        "peer",
        "2",
        None,
        &profile.options,
    );
    assert!(recall.unwrap().is_some());
    assert_eq!(chat(&profile, "peer").0, "[Message recalled]");
    assert_eq!(profile.holder(), Some(merged));
}
