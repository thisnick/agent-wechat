//! Pats end to end: received through sync as the official 49/62 row, the chat
//! list without unread, a duplicate echo, recall deleting the row, and sending
//! through CGI 849 with our own row stored from the reply.
use super::sync_projection::encrypted_roundtrip::{add, state};
use super::*;
use wechat_profile::{ListQuery, MessageQuery, SqlValue};
use wechat_protocol::{
    protobuf as p,
    wire::{AddMessage, SyncCommand},
};

const OWN: &str = "synthetic_self";

// The pat system message in the layout of the captured official reply (see
// `pats_tests.rs`), with synthetic identities.
fn sysmsg(from: &str, chat: &str, patted: &str, template: &str) -> String {
    format!(
        "<sysmsg type=\"pat\">\n<pat>\n  <fromusername>{from}</fromusername>\n  <chatusername>{chat}</chatusername>\n  <pattedusername>{patted}</pattedusername>\n  <patsuffix><![CDATA[]]></patsuffix>\n  <patsuffixversion>0</patsuffixversion>\n\n\n\n\n  <template><![CDATA[{template}]]></template>\n\n\n\n\n</pat>\n</sysmsg>"
    )
}

// An AddMsg of type 10002 with the fields an official pat carries: Status 3,
// a MsgSource and MsgSeq.
fn pat_command(from: &str, to: &str, body: &str, sid: u64, time: u32) -> SyncCommand {
    SyncCommand {
        id: 5,
        payload: p::message(&[
            p::uint(1, 1),
            p::bytes(2, &p::bytes(1, from.as_bytes())),
            p::bytes(3, &p::bytes(1, to.as_bytes())),
            p::uint(4, 10002),
            p::bytes(5, &p::bytes(1, body.as_bytes())),
            p::uint(6, 3),
            p::uint(7, 0),
            p::bytes(8, &p::buffer(b"")),
            p::uint(9, time.into()),
            p::bytes(10, b"<msgsource><tmp_node/></msgsource>"),
            p::uint(12, sid),
            p::uint(13, 9),
        ])
        .unwrap(),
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

fn rows(core: &Core, thread: &str) -> Vec<wechat_profile::Message> {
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
}

fn pat_rows(core: &Core, thread: &str) -> Vec<wechat_profile::Message> {
    rows(core, thread)
        .into_iter()
        .filter(crate::pats::is_pat)
        .collect()
}

fn session(core: &Core, thread: &str) -> wechat_profile::Thread {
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
        .unwrap()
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
fn received_direct_pat_is_the_official_row_and_never_unread() {
    let (_temporary, store, core) = fixture();
    let text = add(1, "peer", OWN, b"hello", 400, 100);
    core.apply_sync_command("one", &text, "text", "live")
        .unwrap();
    assert_eq!(session(&core, "peer").unread_count, Some(1));
    let xml = sysmsg("peer", OWN, OWN, "\"${peer}\" tickled me");
    let pat = pat_command("peer", OWN, &xml, 500, 101);
    core.apply_sync_command("one", &pat, "pat", "live").unwrap();

    let [row] = pat_rows(&core, "peer").try_into().unwrap();
    let fields = &row.raw_fields;
    assert_eq!(row.local_type, "266287972401");
    assert_eq!(row.server_message_id.as_deref(), Some("500"));
    assert_eq!(row.sender.as_deref(), Some("peer"));
    for (name, value) in [
        ("sort_seq", "101000"),
        ("create_time", "101"),
        ("status", "3"),
        ("server_seq", "9"),
        ("origin_source", "0"),
        ("upload_status", "0"),
        ("download_status", "0"),
        ("WCDB_CT_message_content", "4"),
        ("WCDB_CT_source", "0"),
    ] {
        assert_eq!(field(fields, name), value, "{name}");
    }
    assert_eq!(
        row.source.text.as_deref(),
        Some("<msgsource><tmp_node/></msgsource>")
    );
    let info = crate::pats::parse_sysmsg(&xml).unwrap();
    let expected = crate::pats::content_document("\"peer\" tickled me", &info);
    assert_eq!(row.content.text.as_deref(), Some(expected.as_str()));
    assert!(expected
        .starts_with("<msg><appmsg appid=\"\" sdkver=\"0\"><title>\"peer\" tickled me</title>"));

    // The chat list shows the sentence; unread stays at the text's 1.
    let thread = session(&core, "peer");
    assert_eq!(thread.unread_count, Some(1));
    assert_eq!(field(&thread.raw_fields, "summary"), "\"peer\" tickled me");
    assert_eq!(field(&thread.raw_fields, "last_msg_sub_type"), "62");
    assert_eq!(
        field(&thread.raw_fields, "unread_first_pat_msg_local_id"),
        row.id.local_id
    );

    let message = api_message(&core, &row);
    assert_eq!(message["type"], 49);
    assert_eq!(message["appMessageType"], 62);
    assert_eq!(message["senderId"], "peer");
    assert_eq!(message["direction"], "incoming");
    assert_eq!(message["body"], "\"peer\" tickled me");
    assert_eq!(
        message["summary"],
        json!({"kind":"pat","fromId":"peer","pattedId":OWN,"targetsSelf":true,"template":"\"${peer}\" tickled me"})
    );
    assert_eq!(events(&store, "message.committed").len(), 2);

    // The same pat again (an echo or a replay under another receipt) changes
    // nothing and is not announced again.
    core.apply_sync_command("one", &pat, "pat-again", "live")
        .unwrap();
    assert_eq!(pat_rows(&core, "peer").len(), 1);
    assert_eq!(events(&store, "message.committed").len(), 2);
    assert!(store.runtime("one", "pat-again").unwrap().is_some());
}

#[test]
fn received_group_pats_have_no_sender_and_own_pats_are_outgoing() {
    let (_temporary, _store, core) = fixture();
    let room = "1234@chatroom";
    let text = add(1, room, OWN, b"member:\nhello", 600, 200);
    core.apply_sync_command("one", &text, "group-text", "live")
        .unwrap();
    let body = format!(
        "member:\n{}",
        sysmsg("member", room, OWN, "\"${member}\" 拍了拍我")
    );
    core.apply_sync_command(
        "one",
        &pat_command(room, OWN, &body, 601, 201),
        "group-pat",
        "live",
    )
    .unwrap();
    let own = sysmsg(OWN, room, "member", "我拍了拍 \"${member}\"");
    core.apply_sync_command(
        "one",
        &pat_command(OWN, room, &own, 602, 202),
        "own-pat",
        "live",
    )
    .unwrap();
    let pats = pat_rows(&core, room);
    assert_eq!(pats.len(), 2);
    let received = pats.iter().find(|row| row.create_time == 201).unwrap();
    assert_eq!(received.sender.as_deref(), Some(""));
    let message = api_message(&core, received);
    assert!(message["senderId"].is_null());
    assert_eq!(message["direction"], "incoming");
    assert_eq!(message["body"], "\"member\" 拍了拍我");
    assert_eq!(message["summary"]["fromId"], "member");
    assert_eq!(message["summary"]["targetsSelf"], true);
    let sent = pats.iter().find(|row| row.create_time == 202).unwrap();
    let message = api_message(&core, sent);
    assert_eq!(message["senderId"], OWN);
    assert_eq!(message["direction"], "outgoing");
    assert_eq!(message["summary"]["targetsSelf"], false);
    assert_eq!(session(&core, room).unread_count, Some(1));
}

#[test]
fn recalled_pat_row_is_deleted_and_the_chat_list_moves_back() {
    let (_temporary, store, core) = fixture();
    core.apply_sync_command(
        "one",
        &add(1, "peer", OWN, b"hello", 400, 100),
        "text",
        "live",
    )
    .unwrap();
    let xml = sysmsg("peer", OWN, OWN, "\"${peer}\" tickled me");
    core.apply_sync_command(
        "one",
        &pat_command("peer", OWN, &xml, 500, 101),
        "pat",
        "live",
    )
    .unwrap();
    let recall = add(
        10002,
        "peer",
        OWN,
        b"<sysmsg type=\"revokemsg\"><revokemsg><session>peer</session><msgid>2</msgid><newmsgid>500</newmsgid><replacemsg><![CDATA[\"peer\" recalled a message]]></replacemsg></revokemsg></sysmsg>",
        900,
        110,
    );
    for receipt in ["recall", "recall-again"] {
        core.apply_sync_command("one", &recall, receipt, "live")
            .unwrap();
    }
    let remaining = rows(&core, "peer");
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].message_type, 1);
    let recalled = events(&store, "message.recalled");
    assert_eq!(recalled.len(), 1);
    assert_eq!(recalled[0]["removed"], true);
    assert_eq!(recalled[0]["serverId"], "500");
    let thread = session(&core, "peer");
    assert_eq!(field(&thread.raw_fields, "summary"), "hello");
    assert_eq!(field(&thread.raw_fields, "last_msg_sub_type"), "0");
    assert_eq!(
        field(&thread.raw_fields, "last_msg_locald_id"),
        remaining[0].id.local_id
    );
    assert_eq!(
        field(&thread.raw_fields, "unread_first_pat_msg_local_id"),
        "0"
    );
    assert_eq!(thread.unread_count, Some(1));
}

#[test]
fn recalling_an_older_pat_keeps_the_newer_chat_list_message() {
    let (_temporary, store, core) = fixture();
    let xml = sysmsg("peer", OWN, OWN, "\"${peer}\" tickled me");
    core.apply_sync_command(
        "one",
        &pat_command("peer", OWN, &xml, 500, 101),
        "pat",
        "live",
    )
    .unwrap();
    core.apply_sync_command(
        "one",
        &add(1, "peer", OWN, b"newer text", 501, 102),
        "text",
        "live",
    )
    .unwrap();
    let recall = add(
        10002,
        "peer",
        OWN,
        b"<sysmsg type=\"revokemsg\"><revokemsg><session>peer</session><newmsgid>500</newmsgid></revokemsg></sysmsg>",
        900,
        110,
    );
    core.apply_sync_command("one", &recall, "recall", "live")
        .unwrap();
    assert!(pat_rows(&core, "peer").is_empty());
    let thread = session(&core, "peer");
    assert_eq!(field(&thread.raw_fields, "summary"), "newer text");
    assert_eq!(
        field(&thread.raw_fields, "unread_first_pat_msg_local_id"),
        "0"
    );
    assert_eq!(events(&store, "message.recalled")[0]["removed"], true);
}

struct PatUpstream {
    sent: Mutex<Vec<(String, String, String)>>,
}

impl crate::upstream::Upstream for PatUpstream {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn send_pat(
        &self,
        _: &mut AccountState,
        chat: &str,
        patted: &str,
        client_id: &str,
    ) -> Result<wechat_protocol::pat::SendPatResponse> {
        self.sent
            .lock()
            .unwrap()
            .push((chat.into(), patted.into(), client_id.into()));
        Ok(wechat_protocol::pat::SendPatResponse {
            service_code: 0,
            accepted: true,
            sysmsg: sysmsg(OWN, chat, patted, &format!("I tickled ${{{patted}}}")),
            server_message_id: Some("8000000000000000001".into()),
        })
    }
}

fn sending_fixture() -> (tempfile::TempDir, Arc<Store>, Arc<Core>, Arc<PatUpstream>) {
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    let upstream = Arc::new(PatUpstream {
        sent: Mutex::new(vec![]),
    });
    let core = Core::with_upstream(store.clone(), None, upstream.clone()).unwrap();
    core.create_account("one").unwrap();
    let mut accepted = state();
    accepted.database_password = vec![7; 32];
    accepted.key_info = vec![8; 32];
    accepted.auto_auth_key = p::message(&[
        p::bytes(1, &p::buffer(&[1; 16])),
        p::bytes(2, &p::buffer(&[2; 16])),
    ])
    .unwrap();
    core.test_managed_profile("one", &accepted).unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    (temporary, store, core, upstream)
}

fn pat_request(user: &str) -> crate::PatSendRequest {
    crate::PatSendRequest::Pat {
        thread_id: "peer".into(),
        user_id: user.into(),
        reference_message_id: None,
    }
}

// The queued send also starts a worker, which this current-thread runtime
// only runs once the test yields; the test submits first, so the worker finds
// the send already done.
#[tokio::test(flavor = "current_thread")]
async fn sent_pat_is_stored_from_the_reply_and_its_echo_is_dropped() {
    let (_temporary, store, core, upstream) = sending_fixture();
    assert_eq!(
        core.send_pat("one", "no-reference", pat_request("peer"))
            .await
            .unwrap_err()
            .to_string(),
        "pat_reference_unavailable"
    );
    core.apply_sync_command(
        "one",
        &add(1, "peer", OWN, b"hello", 700, 300),
        "text",
        "live",
    )
    .unwrap();
    let anchor = rows(&core, "peer").remove(0);
    let intent = core
        .send_pat("one", "pat-key", pat_request("peer"))
        .await
        .unwrap();
    core.perform_send("one", &intent.id).await.unwrap();
    let replay = core
        .send_pat("one", "pat-key", pat_request("peer"))
        .await
        .unwrap();
    assert_eq!(replay.id, intent.id);
    assert!(core
        .send_pat("one", "pat-key", pat_request(OWN))
        .await
        .unwrap_err()
        .to_string()
        .contains("idempotency_conflict"));
    {
        let sent = upstream.sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        let (chat, patted, client_id) = &sent[0];
        assert_eq!((chat.as_str(), patted.as_str()), ("peer", "peer"));
        let prefix = format!("peer_300_{}_", anchor.id.local_id);
        assert!(client_id.starts_with(&prefix), "{client_id}");
        assert!(client_id[prefix.len()..].parse::<u64>().is_ok());
    }
    let receipt = store.send("one", &intent.id).unwrap();
    assert_eq!(receipt.state, "accepted");
    assert_eq!(receipt.server_id.as_deref(), Some("8000000000000000001"));
    let [row] = pat_rows(&core, "peer").try_into().unwrap();
    assert_eq!(
        receipt.local_message_id.as_deref(),
        Some(crate::message_id(&row.id).unwrap().as_str())
    );
    assert_eq!(row.sender.as_deref(), Some(OWN));
    assert_eq!(field(&row.raw_fields, "status"), "4");
    assert_eq!(field(&row.raw_fields, "server_seq"), "0");
    assert_eq!(row.source.text.as_deref().unwrap_or_default(), "");
    let message = api_message(&core, &row);
    assert_eq!(message["direction"], "outgoing");
    assert_eq!(message["body"], "I tickled peer");
    assert_eq!(message["summary"]["fromId"], OWN);
    assert_eq!(message["summary"]["pattedId"], "peer");
    assert!(events(&store, "message.committed")
        .iter()
        .any(|data| data["origin"] == "local_send" && data["threadId"] == "peer"));

    // A later echo with the same server ID is dropped.
    let echo = sysmsg(OWN, "peer", "peer", "I tickled ${peer}");
    core.apply_sync_command(
        "one",
        &pat_command(OWN, "peer", &echo, 8_000_000_000_000_000_001, 301),
        "echo",
        "live",
    )
    .unwrap();
    assert_eq!(pat_rows(&core, "peer").len(), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn own_pat_recall_is_refused_after_120_seconds() {
    let (_temporary, _store, core, _upstream) = sending_fixture();
    let own = sysmsg(OWN, "peer", "peer", "I tickled ${peer}");
    core.apply_sync_command(
        "one",
        &pat_command(OWN, "peer", &own, 650, 202),
        "own-pat",
        "live",
    )
    .unwrap();
    let [row] = pat_rows(&core, "peer").try_into().unwrap();
    let id = crate::message_id(&row.id).unwrap();
    let operation = core
        .recall_message("one", &id, "650", "late-recall")
        .await
        .unwrap();
    assert_eq!(operation.state, "failed");
    assert_eq!(operation.result["status"], "not_eligible");
    assert_eq!(pat_rows(&core, "peer").len(), 1);
}

// A recall marker bound to a row that is now another message (an upload notice its file
// replaced keeps its row) is left to the ordinary recall: the row and the chat list stay as
// they are, and nothing fails. So is a marker naming a row that is gone but that the chat list
// doesn't name as a pat.
#[test]
fn a_recall_bound_to_a_surviving_non_pat_row_is_left_to_the_ordinary_recall() {
    let (_temporary, _store, core) = fixture();
    core.apply_sync_command(
        "one",
        &add(1, "peer", OWN, b"hello", 400, 100),
        "text",
        "live",
    )
    .unwrap();
    let [row] = rows(&core, "peer").try_into().unwrap();
    let chat_list = |core: &Core| {
        let fields = session(core, "peer").raw_fields;
        (
            field(&fields, "summary"),
            field(&fields, "last_msg_locald_id"),
        )
    };
    let before = chat_list(&core);
    let marker = wechat_store::RecallMarker {
        thread_id: "peer".into(),
        // The server ID the recall named, which no stored row has.
        server_id: "999".into(),
        message_id: Some(crate::message_id(&row.id).unwrap()),
        source_created_at: Some(100),
        observed_at: "2026-12-05T00:00:00Z".into(),
        recalled_at: Some(101),
        origin: "live".into(),
        projection_state: "pending".into(),
    };
    assert!(!core
        .project_pat_recall("one", &marker, "recall-receipt")
        .unwrap());
    assert_eq!(rows(&core, "peer").len(), 1);
    assert_eq!(chat_list(&core), before);

    let gone = wechat_profile::SourceMessageId {
        local_id: "9999".into(),
        ..row.id.clone()
    };
    let marker = wechat_store::RecallMarker {
        message_id: Some(crate::message_id(&gone).unwrap()),
        ..marker
    };
    assert!(!core
        .project_pat_recall("one", &marker, "recall-receipt-2")
        .unwrap());
    assert_eq!(rows(&core, "peer").len(), 1);
    assert_eq!(chat_list(&core), before);
}

// Patting a group member is allowed in `@im.chatroom` groups as in `@chatroom` ones: with no
// saved message of theirs the request gets as far as the reference lookup. A direct chat still
// refuses a third account.
#[tokio::test(flavor = "current_thread")]
async fn members_of_both_group_forms_can_be_patted() {
    let (_temporary, _store, core, upstream) = sending_fixture();
    let request = |thread: &str| crate::PatSendRequest::Pat {
        thread_id: thread.into(),
        user_id: "wxid_member".into(),
        reference_message_id: None,
    };
    for thread in ["1234@chatroom", "1234@im.chatroom"] {
        let error = core
            .send_pat("one", &format!("pat-{thread}"), request(thread))
            .await
            .unwrap_err();
        assert!(
            codes::PAT_REFERENCE_UNAVAILABLE.is(&error),
            "{thread}: {error:#}"
        );
    }
    let error = core
        .send_pat("one", "pat-direct", request("peer"))
        .await
        .unwrap_err();
    assert!(codes::INVALID_PAT_REQUEST.is(&error), "{error:#}");
    assert!(upstream.sent.lock().unwrap().is_empty());
}

fn rename(core: &Core, username: &str, label: &str) {
    let (location, keys) = core.profile_location_keys("one").unwrap();
    wechat_profile::apply_contact_patch(
        &location,
        &keys,
        &wechat_profile::ContactProjection {
            username: username.into(),
            fields: [("remark".into(), SqlValue::Text(label.into()))]
                .into_iter()
                .collect(),
        },
        &core.write_options("one", "rename-fixture").unwrap(),
    )
    .unwrap();
}

fn content(row: &wechat_profile::Message) -> String {
    row.content.text.clone().unwrap_or_default()
}

// A pat retried after its row was written but before it finished (the same command and
// receipt again) keeps that row, even when a name in its sentence changed in between.
#[test]
fn a_retried_pat_keeps_its_row_when_a_name_changed() {
    let (_temporary, _store, core) = fixture();
    core.apply_sync_command(
        "one",
        &add(1, "peer", OWN, b"hello", 400, 100),
        "text",
        "live",
    )
    .unwrap();
    rename(&core, "peer", "Mei");
    let xml = sysmsg("peer", OWN, OWN, "\"${peer}\" tickled me");
    let message = AddMessage {
        from: "peer".into(),
        to: OWN.into(),
        peer: "peer".into(),
        sender_id: Some("peer".into()),
        outgoing: false,
        server_message_id: Some("500".into()),
        numbered1: 1,
        message_type: 10002,
        content: xml.as_bytes().to_vec(),
        content_text: Some(xml.clone()),
        numbered6: 3,
        numbered7: 0,
        inline_data: vec![],
        created_at: 101,
        msgsource: Some(b"<msgsource><tmp_node/></msgsource>".to_vec()),
        opaque11: None,
        numbered13: Some(9),
        server_sequence: Some(9),
        raw: vec![],
    };
    let pat = crate::pats::incoming_pat(&message, OWN).unwrap();
    core.apply_incoming_pat("one", "pat-receipt", "live", &message, &pat)
        .unwrap();
    let [row] = pat_rows(&core, "peer").try_into().unwrap();
    assert!(content(&row).contains("Mei"), "{}", content(&row));
    rename(&core, "peer", "Mei Lin");
    core.apply_incoming_pat("one", "pat-receipt", "live", &message, &pat)
        .unwrap();
    let [again] = pat_rows(&core, "peer").try_into().unwrap();
    assert_eq!(again.id, row.id);
    assert_eq!(content(&again), content(&row));
}

// The same on the send side: projecting our own pat again after a name in its sentence
// changed keeps the row written from the reply.
#[tokio::test(flavor = "current_thread")]
async fn a_retried_own_pat_projection_keeps_its_row_when_a_name_changed() {
    let (_temporary, _store, core, _upstream) = sending_fixture();
    core.apply_sync_command(
        "one",
        &add(1, "peer", OWN, b"hello", 700, 300),
        "text",
        "live",
    )
    .unwrap();
    rename(&core, "peer", "Mei");
    let intent = core
        .send_pat("one", "pat-key", pat_request("peer"))
        .await
        .unwrap();
    core.perform_send("one", &intent.id).await.unwrap();
    let [row] = pat_rows(&core, "peer").try_into().unwrap();
    assert!(content(&row).contains("Mei"), "{}", content(&row));
    rename(&core, "peer", "Mei Lin");
    core.project_message_send("one", &intent.id).unwrap();
    let [again] = pat_rows(&core, "peer").try_into().unwrap();
    assert_eq!(again.id, row.id);
    assert_eq!(content(&again), content(&row));
}

// A pat recall that stopped after its delete moved the chat list back, but before the
// summary was restored and the chat announced, is finished by the retry: the summary comes
// back and `thread.updated` is written once.
#[test]
fn a_retried_pat_recall_finishes_the_chat_list_and_announces_it_once() {
    let (_temporary, store, core) = fixture();
    core.apply_sync_command(
        "one",
        &add(1, "peer", OWN, b"hello", 400, 100),
        "text",
        "live",
    )
    .unwrap();
    let xml = sysmsg("peer", OWN, OWN, "\"${peer}\" tickled me");
    core.apply_sync_command(
        "one",
        &pat_command("peer", OWN, &xml, 500, 101),
        "pat",
        "live",
    )
    .unwrap();
    let [pat] = pat_rows(&core, "peer").try_into().unwrap();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    wechat_profile::delete_projected_message(
        &location,
        &keys,
        &pat.id,
        wechat_profile::PAT_LOCAL_TYPE,
        &core.write_options("one", "first-attempt").unwrap(),
    )
    .unwrap();
    assert_eq!(field(&session(&core, "peer").raw_fields, "summary"), "");
    let marker = wechat_store::RecallMarker {
        thread_id: "peer".into(),
        server_id: "500".into(),
        message_id: Some(crate::message_id(&pat.id).unwrap()),
        source_created_at: Some(101),
        observed_at: "2026-12-05T00:00:00Z".into(),
        recalled_at: Some(102),
        origin: "live".into(),
        projection_state: "pending".into(),
    };
    let announced = |store: &Store| {
        events(store, "thread.updated")
            .iter()
            .filter(|data| data["source"] == "pat_recall")
            .count()
    };
    for _ in 0..2 {
        assert!(!core
            .project_pat_recall("one", &marker, "recall-receipt")
            .unwrap());
        assert_eq!(
            field(&session(&core, "peer").raw_fields, "summary"),
            "hello"
        );
        assert_eq!(announced(&store), 1);
    }
}
