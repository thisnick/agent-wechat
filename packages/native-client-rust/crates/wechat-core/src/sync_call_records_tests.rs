//! Call records end to end: a type-50 AddMsg received through sync saved as
//! the official client saves it, with its chat-list summary, unread rule and
//! `message.committed`, and the records it saves nothing for.
use super::sync_projection::encrypted_roundtrip::{add, state};
use super::*;
use wechat_profile::{ListQuery, MessageQuery, SqlValue};
use wechat_protocol::{protobuf as p, wire::SyncCommand};

const OWN: &str = "synthetic_self";

// A server call bubble with the elements the official Linux 4.1.13.26 reader
// takes (see `call_records_tests.rs`); values synthetic.
// A server bubble; each timestamp names its own call (room and invite IDs).
fn bubble(room_type: u32, red_dot: u32, text: &str, timestamp_ms: u64) -> String {
    let room = 4_242_424_242 + timestamp_ms / 1000;
    let invite = 12_345 + timestamp_ms / 1000;
    format!(
        "<voipmsg type=\"VoIPBubbleMsg\"><VoIPBubbleMsg><msg><![CDATA[{text}]]></msg><room_type>{room_type}</room_type><red_dot>{red_dot}</red_dot><roomid>{room}</roomid><roomkey>1717171717</roomkey><business>0</business><inviteid64>0</inviteid64><inviteid>{invite}</inviteid><timestamp>{timestamp_ms}</timestamp><duration>0</duration></VoIPBubbleMsg></voipmsg>"
    )
}

// A type-50 AddMsg with a Status, MsgSource and MsgSeq the saved row must not
// take, and field 15 when given. A server ID of 0 leaves field 12 out.
fn call_command(
    from: &str,
    to: &str,
    body: &str,
    sid: u64,
    time: u32,
    f15: Option<u64>,
) -> SyncCommand {
    let mut fields = vec![
        p::uint(1, 1),
        p::bytes(2, &p::bytes(1, from.as_bytes())),
        p::bytes(3, &p::bytes(1, to.as_bytes())),
        p::uint(4, 50),
        p::bytes(5, &p::bytes(1, body.as_bytes())),
        p::uint(6, 3),
        p::uint(7, 0),
        p::bytes(8, &p::buffer(b"")),
        p::uint(9, time.into()),
        p::bytes(10, b"<msgsource><tmp_node/></msgsource>"),
        p::uint(13, 9),
    ];
    if sid != 0 {
        fields.push(p::uint(12, sid));
    }
    if let Some(value) = f15 {
        fields.push(p::uint(15, value));
    }
    SyncCommand {
        id: 5,
        payload: p::message(&fields).unwrap(),
    }
}

fn fixture() -> (tempfile::TempDir, Arc<Store>, Arc<Core>) {
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store.clone(), None).unwrap();
    core.test_managed_profile("one", &state()).unwrap();
    (temporary, store, core)
}

fn call_rows(core: &Core, thread: &str) -> Vec<wechat_profile::Message> {
    core.profile_reader("one")
        .unwrap()
        .messages(&MessageQuery {
            chat: Some(thread.into()),
            own_username: Some(OWN.into()),
            limit: Some(50),
            ..Default::default()
        })
        .unwrap()
        .items
        .into_iter()
        .filter(|row| row.message_type == i64::from(crate::call_records::CALL_RECORD_TYPE))
        .collect()
}

fn session(core: &Core, thread: &str) -> Option<wechat_profile::Thread> {
    core.profile_reader("one")
        .unwrap()
        .threads(&ListQuery {
            limit: Some(50),
            ..Default::default()
        })
        .unwrap()
        .items
        .into_iter()
        .find(|item| item.username == thread)
}

fn field(fields: &wechat_profile::RawFields, name: &str) -> String {
    match fields.get(name) {
        Some(SqlValue::Integer(value) | SqlValue::Text(value)) => value.clone(),
        other => panic!("unexpected {name}: {other:?}"),
    }
}

fn events(store: &Store, kind: &str) -> Vec<Value> {
    store
        .events("one", 0, 200)
        .unwrap()
        .into_iter()
        .filter(|event| event.kind == kind)
        .map(|event| event.data)
        .collect()
}

fn api_message(core: &Core, row: &wechat_profile::Message) -> Value {
    core.message("one", &crate::message_id(&row.id).unwrap())
        .unwrap()
}

#[test]
fn missed_call_is_the_official_row_and_counts_as_unread() {
    let (_temporary, store, core) = fixture();
    let xml = bubble(1, 1, "Call canceled by other user", 1_800_000_123_456);
    let call = call_command("peer", OWN, &xml, 700, 101, None);
    core.apply_sync_command("one", &call, "missed", "live")
        .unwrap();

    let [row] = call_rows(&core, "peer").try_into().unwrap();
    assert_eq!(row.local_type, "50");
    assert_eq!(row.server_message_id.as_deref(), Some("700"));
    assert_eq!(row.sender.as_deref(), Some("peer"));
    // The time is the bubble's, not the AddMsg's; Status, MsgSeq and
    // MsgSource are not taken.
    for (name, value) in [
        ("create_time", "1800000123"),
        ("sort_seq", "1800000123000"),
        ("status", "2"),
        ("server_seq", "0"),
        ("origin_source", "1"),
        ("upload_status", "0"),
        ("download_status", "0"),
        ("WCDB_CT_message_content", "4"),
        ("WCDB_CT_source", "0"),
    ] {
        assert_eq!(field(&row.raw_fields, name), value, "{name}");
    }
    assert_eq!(row.source.text.as_deref().unwrap_or_default(), "");
    assert_eq!(row.content.text.as_deref(), Some(xml.as_str()));

    let thread = session(&core, "peer").unwrap();
    assert_eq!(thread.unread_count, Some(1));
    assert_eq!(field(&thread.raw_fields, "summary"), "Voice Call");
    assert_eq!(field(&thread.raw_fields, "last_msg_type"), "50");

    let message = api_message(&core, &row);
    assert_eq!(message["type"], 50);
    assert_eq!(message["direction"], "incoming");
    assert_eq!(message["summary"]["kind"], "call");
    assert_eq!(message["summary"]["media"], "voice");
    assert_eq!(
        message["summary"]["displayText"],
        "Call canceled by other user"
    );
    let committed = events(&store, "message.committed");
    assert_eq!(committed.len(), 1);
    assert_eq!(committed[0]["threadId"], "peer");
    assert_eq!(committed[0]["direction"], "incoming");

    // The same record again saves nothing and isn't announced again: its
    // call already has a saved bubble.
    core.apply_sync_command("one", &call, "missed-again", "live")
        .unwrap();
    assert_eq!(call_rows(&core, "peer").len(), 1);
    assert_eq!(events(&store, "message.committed").len(), 1);
    assert!(store.runtime("one", "missed-again").unwrap().is_some());
    let observed = |classification: &'static str| {
        core.sync_counts()
            .get(&crate::SyncWork::ControlObserved {
                projection: crate::ControlProjection::NoLocalEffect,
                classification,
            })
            .copied()
            .unwrap_or(0)
    };
    assert_eq!(observed("call_record_for_saved_call"), 1);
    // After a restart, which forgets saved calls, the saved server ID still
    // keeps it out.
    *core.seen_call_bubbles.lock().unwrap() = Default::default();
    core.apply_sync_command("one", &call, "missed-after-restart", "live")
        .unwrap();
    assert_eq!(call_rows(&core, "peer").len(), 1);
    assert_eq!(observed("call_record_already_saved"), 1);
}

#[test]
fn ended_and_suppressed_calls_add_no_unread() {
    let (_temporary, store, core) = fixture();
    let ended = bubble(0, 0, "Duration 01:05", 1_800_000_200_000);
    core.apply_sync_command(
        "one",
        &call_command("peer", OWN, &ended, 701, 200, None),
        "ended",
        "live",
    )
    .unwrap();
    let thread = session(&core, "peer").unwrap();
    assert_eq!(thread.unread_count, Some(0));
    assert_eq!(field(&thread.raw_fields, "summary"), "Video Call");

    // A missed call with field 15 bit 0 set doesn't count either.
    let missed = bubble(1, 1, "Not answered", 1_800_000_300_000);
    core.apply_sync_command(
        "one",
        &call_command("peer", OWN, &missed, 702, 300, Some(1)),
        "suppressed",
        "live",
    )
    .unwrap();
    let thread = session(&core, "peer").unwrap();
    assert_eq!(thread.unread_count, Some(0));
    assert_eq!(field(&thread.raw_fields, "summary"), "Voice Call");
    assert_eq!(call_rows(&core, "peer").len(), 2);
    assert_eq!(events(&store, "message.committed").len(), 2);
}

#[test]
fn own_call_from_another_device_is_saved_as_outgoing() {
    let (_temporary, store, core) = fixture();
    let xml = bubble(1, 0, "Canceled", 0);
    let before = chrono::Utc::now().timestamp();
    core.apply_sync_command(
        "one",
        &call_command(OWN, "peer", &xml, 703, 400, None),
        "own",
        "live",
    )
    .unwrap();
    let [row] = call_rows(&core, "peer").try_into().unwrap();
    assert_eq!(row.sender.as_deref(), Some(OWN));
    // A timestamp of 0 saves the time it was saved, not the AddMsg's.
    assert!(row.create_time >= before);
    assert_eq!(
        field(&row.raw_fields, "sort_seq"),
        (row.create_time * 1000).to_string()
    );
    let message = api_message(&core, &row);
    assert_eq!(message["direction"], "outgoing");
    assert_eq!(session(&core, "peer").unwrap().unread_count, Some(0));
    assert_eq!(
        events(&store, "message.committed")[0]["direction"],
        "outgoing"
    );
}

#[test]
fn records_the_client_saves_nothing_for_finish_without_a_row() {
    let (_temporary, store, core) = fixture();
    let no_ids = "<voipmsg type=\"VoIPBubbleMsg\"><VoIPBubbleMsg><room_type>1</room_type><red_dot>1</red_dot><roomid>0</roomid><inviteid>0</inviteid></VoIPBubbleMsg></voipmsg>";
    for (receipt, body, sid) in [
        ("no-ids", no_ids, 710),
        ("not-xml", "voip_content_voice", 711),
        ("other-root", "<sysmsg type=\"voip\"/>", 712),
        (
            "legacy-no-room",
            "<voipinvitemsg><roomid>0</roomid><invitetype>1</invitetype></voipinvitemsg>",
            713,
        ),
    ] {
        core.apply_sync_command(
            "one",
            &call_command("peer", OWN, body, sid, 500, None),
            receipt,
            "live",
        )
        .unwrap();
        assert!(
            store.runtime("one", receipt).unwrap().is_some(),
            "{receipt}"
        );
        assert!(store
            .runtime("one", &format!("skipped-control:{receipt}"))
            .unwrap()
            .is_none());
    }
    assert!(call_rows(&core, "peer").is_empty());
    assert!(session(&core, "peer").is_none());
    assert!(events(&store, "message.committed").is_empty());
    let counts = core.sync_counts();
    assert_eq!(
        counts.get(&crate::SyncWork::ControlObserved {
            projection: crate::ControlProjection::NoLocalEffect,
            classification: "call_record_without_call",
        }),
        Some(&2)
    );
    assert_eq!(
        counts.get(&crate::SyncWork::ControlObserved {
            projection: crate::ControlProjection::NoLocalEffect,
            classification: "unreadable_call_record",
        }),
        Some(&2)
    );
}

#[test]
fn expired_legacy_invitation_is_saved_as_a_missed_call() {
    let (_temporary, store, core) = fixture();
    let invite = "<voipinvitemsg><roomid>55667788</roomid><key>123</key><status>1</status><invitetype>1</invitetype></voipinvitemsg>";
    core.apply_sync_command(
        "one",
        &call_command("peer", OWN, invite, 720, 1_000, None),
        "legacy",
        "live",
    )
    .unwrap();
    let [row] = call_rows(&core, "peer").try_into().unwrap();
    // Saved under the room ID, at the AddMsg's time, as the client's own
    // "Not answered" record.
    assert_eq!(row.server_message_id.as_deref(), Some("55667788"));
    assert_eq!(row.create_time, 1_000);
    assert_eq!(
        row.content.text.as_deref(),
        Some(
            crate::call_records::local_record_xml(
                false,
                crate::call_records::NOT_ANSWERED_WORDING,
                0
            )
            .as_str()
        )
    );
    assert_eq!(field(&row.raw_fields, "status"), "2");
    assert_eq!(field(&row.raw_fields, "origin_source"), "1");
    let thread = session(&core, "peer").unwrap();
    assert_eq!(thread.unread_count, Some(1));
    assert_eq!(field(&thread.raw_fields, "summary"), "Voice Call");
    let message = api_message(&core, &row);
    assert_eq!(message["summary"]["outcome"], "not_answered");
    assert_eq!(events(&store, "message.committed").len(), 1);
}

#[test]
fn ringing_invitations_and_group_records_are_skipped() {
    let (_temporary, store, core) = fixture();
    let now = u32::try_from(chrono::Utc::now().timestamp()).unwrap();
    let invite = "<voipinvitemsg><roomid>1</roomid><invitetype>0</invitetype></voipinvitemsg>";
    core.apply_sync_command(
        "one",
        &call_command("peer", OWN, invite, 730, now, None),
        "ringing",
        "live",
    )
    .unwrap();
    let room = "1234@chatroom";
    let body = format!("member:\n{}", bubble(1, 1, "Not answered", 0));
    core.apply_sync_command(
        "one",
        &call_command(room, OWN, &body, 731, 600, None),
        "group",
        "live",
    )
    .unwrap();
    for receipt in ["ringing", "group"] {
        assert!(store.runtime("one", receipt).unwrap().is_some());
        assert!(store
            .runtime("one", &format!("skipped-control:{receipt}"))
            .unwrap()
            .is_some());
    }
    assert!(call_rows(&core, "peer").is_empty());
    assert!(call_rows(&core, room).is_empty());
    assert!(events(&store, "message.committed").is_empty());
}

#[test]
fn a_record_without_a_server_id_never_holds_the_batch() {
    let (_temporary, store, core) = fixture();
    // A bubble without field 12 is skipped as handled, as before.
    core.apply_sync_command(
        "one",
        &call_command("peer", OWN, &bubble(1, 1, "Not answered", 0), 0, 500, None),
        "no-sid",
        "live",
    )
    .unwrap();
    assert!(store.runtime("one", "no-sid").unwrap().is_some());
    assert!(store
        .runtime("one", "skipped-control:no-sid")
        .unwrap()
        .is_some());
    assert!(call_rows(&core, "peer").is_empty());
    // An expired legacy invitation never uses it: it is saved under its room.
    let invite =
        "<voipinvitemsg><roomid>55667788</roomid><invitetype>1</invitetype></voipinvitemsg>";
    core.apply_sync_command(
        "one",
        &call_command("peer", OWN, invite, 0, 1_000, None),
        "legacy-no-sid",
        "live",
    )
    .unwrap();
    let [row] = call_rows(&core, "peer").try_into().unwrap();
    assert_eq!(row.server_message_id.as_deref(), Some("55667788"));
}

#[test]
fn a_second_bubble_for_a_saved_call_is_not_saved() {
    let (_temporary, store, core) = fixture();
    // Two server bubbles for one call (same room and invite IDs) under
    // different server IDs, as a live missed call delivered them.
    let xml = bubble(1, 1, "Not answered", 1_800_000_700_000);
    for (receipt, sid) in [("first", 760), ("second", 761)] {
        core.apply_sync_command(
            "one",
            &call_command("peer", OWN, &xml, sid, 700, None),
            receipt,
            "live",
        )
        .unwrap();
        assert!(store.runtime("one", receipt).unwrap().is_some());
    }
    let [row] = call_rows(&core, "peer").try_into().unwrap();
    assert_eq!(row.server_message_id.as_deref(), Some("760"));
    assert_eq!(events(&store, "message.committed").len(), 1);
    assert_eq!(session(&core, "peer").unwrap().unread_count, Some(1));
    assert_eq!(
        core.sync_counts().get(&crate::SyncWork::ControlObserved {
            projection: crate::ControlProjection::NoLocalEffect,
            classification: "call_record_for_saved_call",
        }),
        Some(&1)
    );
    // Another call is saved.
    let other = bubble(1, 1, "Not answered", 1_800_000_800_000);
    core.apply_sync_command(
        "one",
        &call_command("peer", OWN, &other, 762, 800, None),
        "third",
        "live",
    )
    .unwrap();
    assert_eq!(call_rows(&core, "peer").len(), 2);
}

#[test]
fn a_pat_delete_restores_the_call_kind_to_the_chat_list() {
    // A text, then a call record, then a pat. Recalling the pat deletes its
    // row and moves the chat list back to the call record, whose summary is
    // read back from the saved row. The text's unread stays.
    let (_temporary, _store, core) = fixture();
    core.apply_sync_command(
        "one",
        &add(1, "peer", OWN, b"hello", 690, 90),
        "text",
        "live",
    )
    .unwrap();
    let xml = bubble(0, 0, "Duration 00:10", 100_000);
    core.apply_sync_command(
        "one",
        &call_command("peer", OWN, &xml, 740, 100, None),
        "call",
        "live",
    )
    .unwrap();
    // The pat's sysmsg in the layout `pat_tests.rs` uses, as an AddMsg of
    // type 10002.
    let pat = "<sysmsg type=\"pat\">\n<pat>\n  <fromusername>peer</fromusername>\n  <chatusername>synthetic_self</chatusername>\n  <pattedusername>synthetic_self</pattedusername>\n  <patsuffix><![CDATA[]]></patsuffix>\n  <patsuffixversion>0</patsuffixversion>\n\n\n\n\n  <template><![CDATA[\"${peer}\" tickled me]]></template>\n\n\n\n\n</pat>\n</sysmsg>";
    core.apply_sync_command(
        "one",
        &add(10002, "peer", OWN, pat.as_bytes(), 741, 101),
        "pat",
        "live",
    )
    .unwrap();
    assert_eq!(
        field(&session(&core, "peer").unwrap().raw_fields, "summary"),
        "\"peer\" tickled me"
    );
    let recall = add(
        10002,
        "peer",
        OWN,
        b"<sysmsg type=\"revokemsg\"><revokemsg><session>peer</session><newmsgid>741</newmsgid></revokemsg></sysmsg>",
        900,
        110,
    );
    core.apply_sync_command("one", &recall, "recall", "live")
        .unwrap();
    let thread = session(&core, "peer").unwrap();
    assert_eq!(field(&thread.raw_fields, "summary"), "Video Call");
    assert_eq!(field(&thread.raw_fields, "last_msg_type"), "50");
    assert_eq!(thread.unread_count, Some(1));
}

#[test]
fn a_retry_after_the_row_was_written_finishes_it_once() {
    let (_temporary, store, core) = fixture();
    let xml = bubble(1, 1, "Not answered", 1_800_000_500_000);
    let call = call_command("peer", OWN, &xml, 750, 500, None);
    core.apply_sync_command("one", &call, "retry", "live")
        .unwrap();
    // As if it stopped after writing the row: the receipt is gone, its
    // started phase is still there.
    store.clear_runtime("one", "retry").unwrap();
    assert!(store
        .runtime("one", "retry:message-started")
        .unwrap()
        .is_some());
    core.apply_sync_command("one", &call, "retry", "live")
        .unwrap();
    assert!(store.runtime("one", "retry").unwrap().is_some());
    assert_eq!(call_rows(&core, "peer").len(), 1);
    assert_eq!(events(&store, "message.committed").len(), 1);
    // It was finished as this receipt's own row, not dropped as a duplicate.
    assert!(!core
        .sync_counts()
        .keys()
        .any(|work| matches!(work, crate::SyncWork::ControlObserved { .. })));
    assert_eq!(session(&core, "peer").unwrap().unread_count, Some(1));
}

#[test]
fn a_record_from_a_profile_import_adds_no_unread() {
    let (_temporary, store, core) = fixture();
    let xml = bubble(1, 1, "Not answered", 1_800_000_600_000);
    core.apply_sync_command(
        "one",
        &call_command("peer", OWN, &xml, 760, 600, None),
        "imported",
        "profile_import",
    )
    .unwrap();
    assert_eq!(call_rows(&core, "peer").len(), 1);
    assert_eq!(session(&core, "peer").unwrap().unread_count, Some(0));
    assert_eq!(events(&store, "message.committed").len(), 1);
}
