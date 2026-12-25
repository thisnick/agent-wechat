//! Safety check results and template notices, in the envelope and with the
//! elements WeChat sent; the IDs, names and texts are made up.
use super::*;
use crate::runtime::sync_projection::encrypted_roundtrip::{add, state};

const ROOM: &str = "synthetic@chatroom";
const OWN: &str = "synthetic_self";

fn core() -> (tempfile::TempDir, Arc<Core>) {
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store, None).unwrap();
    core.test_managed_profile("one", &state()).unwrap();
    (temporary, core)
}

/// The control's sender is the group itself.
fn check(session: &str, message: u64, fold: u32, sid: u64) -> SyncCommand {
    let xml = format!(
        "{ROOM}:\n<sysmsg type=\"secmsg\"><secmsg><session>{session}</session>\
         <newmsgid>{message}</newmsgid><sec_msg_node><fold-reduce>{fold}</fold-reduce>\
         <block-range>0</block-range><risk-file-flag>0</risk-file-flag>\
         <risk-warning-url><![CDATA[]]></risk-warning-url></sec_msg_node></secmsg></sysmsg>"
    );
    add(10002, ROOM, OWN, xml.as_bytes(), sid, 101)
}

fn apply(core: &Core, command: &SyncCommand, receipt: &str) {
    core.apply_sync_command("one", command, receipt, "live")
        .unwrap();
    let handled = core.store.runtime("one", receipt).unwrap();
    assert_eq!(handled.as_deref(), Some(b"1".as_slice()));
}

fn text(sid: u64) -> SyncCommand {
    add(1, ROOM, OWN, b"peer:\nA shared link", sid, 100)
}

fn shown(core: &Core, server_id: &str) -> Value {
    let rows = core
        .profile_reader("one")
        .unwrap()
        .messages_by_server_id(ROOM, server_id, Some(OWN))
        .unwrap();
    assert_eq!(rows.len(), 1);
    core.message("one", &crate::message_id(&rows[0].id).unwrap())
        .unwrap()
}

fn updates(core: &Core) -> Vec<Value> {
    let events = core.store.events("one", 0, 100).unwrap();
    events
        .into_iter()
        .filter(|event| event.kind == "message.updated")
        .map(|event| event.data)
        .collect()
}

fn skipped(core: &Core, receipt: &str) -> bool {
    let key = format!("skipped-control:{receipt}");
    core.store.runtime("one", &key).unwrap().is_some()
}

#[test]
fn a_check_is_saved_with_its_message_and_announced_once() {
    let (_temp, core) = core();
    apply(&core, &text(900), "projected:batch:0");
    assert!(shown(&core, "900").get("security").is_none());
    assert_eq!(shown(&core, "900")["serverSequence"], 9);

    for _ in 0..2 {
        apply(&core, &check(ROOM, 900, 1, 901), "projected:batch:1");
    }
    let message = shown(&core, "900");
    assert_eq!(
        message["security"],
        json!({"foldReduce": 1, "blockRange": 0, "riskFileFlag": 0})
    );
    assert_eq!(message["body"], "A shared link");
    let updates = updates(&core);
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0]["change"], "security_checked");
    assert_eq!(updates[0]["messageId"], message["id"]);
    assert_eq!(updates[0]["direction"], "incoming");
    assert!(!skipped(&core, "projected:batch:1"));

    apply(&core, &check(ROOM, 900, 0, 902), "projected:batch:2");
    assert_eq!(shown(&core, "900")["security"]["foldReduce"], 0);

    // The message delivered again keeps its check.
    apply(&core, &text(900), "projected:batch:3");
    assert_eq!(shown(&core, "900")["security"]["foldReduce"], 0);
}

#[test]
fn a_check_that_arrives_first_waits_for_its_message() {
    let (_temp, core) = core();
    apply(&core, &check(ROOM, 900, 1, 901), "projected:batch:0");
    let waiting = waiting_key(ROOM, "900");
    assert!(core.store.runtime("one", &waiting).unwrap().is_some());

    apply(&core, &text(800), "projected:batch:1");
    assert!(shown(&core, "800").get("security").is_none());
    apply(&core, &text(900), "projected:batch:2");
    assert_eq!(shown(&core, "900")["security"]["foldReduce"], 1);
    assert!(core.store.runtime("one", &waiting).unwrap().is_none());
    // The message was announced with its check.
    assert!(updates(&core).is_empty());
}

/// A check with only the element `node`.
fn partial(message: u64, node: &str, sid: u64) -> SyncCommand {
    let xml = format!(
        "{ROOM}:\n<sysmsg type=\"secmsg\"><secmsg><session>{ROOM}</session>\
         <newmsgid>{message}</newmsgid><sec_msg_node>{node}</sec_msg_node></secmsg></sysmsg>"
    );
    add(10002, ROOM, OWN, xml.as_bytes(), sid, 101)
}

#[test]
fn checks_that_arrive_first_are_merged_in_order() {
    let (_temp, core) = core();
    let first = partial(900, "<fold-reduce>1</fold-reduce>", 901);
    // Twice, as after a crash.
    apply(&core, &first, "projected:batch:0");
    apply(&core, &first, "projected:batch:0");
    let unfolded = partial(900, "<fold-reduce>0</fold-reduce>", 903);
    apply(&core, &unfolded, "projected:batch:3");
    // The same values as the first, but later.
    apply(&core, &first, "projected:batch:4");
    let second = partial(
        900,
        "<risk-file-flag>4</risk-file-flag><risk-warning-url>https://example.invalid/w</risk-warning-url>",
        902,
    );
    apply(&core, &second, "projected:batch:1");
    apply(&core, &text(900), "projected:batch:2");
    assert_eq!(
        shown(&core, "900")["security"],
        json!({
            "foldReduce": 1,
            "riskFileFlag": 4,
            "riskWarningUrl": "https://example.invalid/w"
        })
    );
}

#[test]
fn a_check_that_arrives_before_the_row_of_a_sent_message_is_saved_with_it() {
    let (_temp, core) = core();
    apply(&core, &check(ROOM, 900, 1, 901), "projected:batch:0");
    core.project_accepted_text("one", ROOM, "Sent text", 100, "900", "send")
        .unwrap();
    let message = shown(&core, "900");
    assert_eq!(message["security"]["foldReduce"], 1);
    // A message sent from here has no place in the sync.
    assert!(message.get("serverSequence").is_none());
    apply(&core, &check(ROOM, 900, 0, 902), "projected:batch:1");
    assert_eq!(updates(&core)[0]["direction"], "outgoing");
}

#[test]
fn a_check_of_a_row_that_cannot_take_it_finishes_without_holding_the_batch() {
    let (_temp, core) = core();
    apply(&core, &text(900), "projected:batch:0");
    let (location, _) = core.profile_location_keys("one").unwrap();
    let path = location.root().join("db_storage/message/message_0.db");
    let db = rusqlite::Connection::open(path).unwrap();
    let password = &state().database_password;
    let keyed = unsafe { rusqlite::ffi::sqlite3_key(db.handle(), password.as_ptr().cast(), 32) };
    assert_eq!(keyed, 0);
    db.execute_batch(
        "PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;",
    )
    .unwrap();
    let table = {
        use md5::{Digest, Md5};
        format!("Msg_{:x}", Md5::digest(ROOM.as_bytes()))
    };
    // A number where the check is.
    let changed = db
        .execute(
            &format!("UPDATE {table} SET packed_info_data=x'4001' WHERE server_id=900"),
            [],
        )
        .unwrap();
    assert_eq!(changed, 1);
    drop(db);
    apply(&core, &check(ROOM, 900, 1, 901), "projected:batch:1");
    assert!(updates(&core).is_empty());
}

#[test]
fn a_check_of_a_note_still_being_recorded_is_not_announced_before_it() {
    let (_temp, core) = core();
    let now = u32::try_from(chrono::Utc::now().timestamp()).unwrap();
    let voice = |end: u8| {
        let xml = format!(
            "peer:\n<msg><voicemsg endflag=\"{end}\" length=\"12\" voicelength=\"1000\" \
             voiceformat=\"4\" clientmsgid=\"synthetic\" fromusername=\"peer\"/></msg>"
        );
        add(34, ROOM, OWN, xml.as_bytes(), 900, now)
    };
    apply(&core, &voice(0), "projected:batch:0");
    apply(&core, &check(ROOM, 900, 1, 901), "projected:batch:1");
    assert!(core.store.events("one", 0, 100).unwrap().is_empty());
    assert_eq!(shown(&core, "900")["security"]["foldReduce"], 1);
}

#[test]
fn a_check_for_another_chat_or_of_a_recalled_message_changes_nothing() {
    let (_temp, core) = core();
    apply(&core, &text(900), "projected:batch:0");
    apply(
        &core,
        &check("other@chatroom", 900, 1, 901),
        "projected:batch:1",
    );
    assert!(skipped(&core, "projected:batch:1"));
    assert!(shown(&core, "900").get("security").is_none());

    core.apply_confirmed_recall("one", ROOM, "900", None, "live", "recall")
        .unwrap();
    apply(&core, &check(ROOM, 900, 1, 902), "projected:batch:2");
    assert!(shown(&core, "900").get("security").is_none());
    assert!(updates(&core).is_empty());
}

#[test]
fn a_template_notice_is_stored_as_a_system_message_without_unread() {
    let (_temp, core) = core();
    let xml = "<sysmsg type=\"sysmsgtemplate\"><sysmsgtemplate>\
        <content_template type=\"tmpl_type_profile\"><plain><![CDATA[]]></plain>\
        <template><![CDATA[\"$username$\"修改群名为“$remark$”]]></template><link_list>\
        <link name=\"username\" type=\"link_profile\"><memberlist><member>\
        <username>peer</username><nickname><![CDATA[Peer]]></nickname></member></memberlist></link>\
        <link name=\"remark\" type=\"link_plain\"><plain><![CDATA[Book club]]></plain></link>\
        </link_list></content_template></sysmsgtemplate></sysmsg>";
    let command = add(
        10002,
        ROOM,
        OWN,
        format!("{ROOM}:\n{xml}").as_bytes(),
        910,
        300,
    );
    for _ in 0..2 {
        apply(&core, &command, "projected:batch:0");
    }
    assert!(!skipped(&core, "projected:batch:0"));
    let message = shown(&core, "910");
    let sentence = "\"Peer\"修改群名为“Book club”";
    assert_eq!(message["type"], 10000);
    assert_eq!(message["body"], sentence);
    assert!(message["senderId"].is_null());

    let reader = core.profile_reader("one").unwrap();
    let rows = reader
        .messages_by_server_id(ROOM, "910", Some(OWN))
        .unwrap();
    assert_eq!(rows[0].content.text.as_deref(), Some(xml));
    let threads = reader
        .threads(&wechat_profile::ListQuery {
            search: Some(ROOM.into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(threads.items[0].unread_count, Some(0));
    assert_eq!(
        threads.items[0].raw_fields.get("summary"),
        Some(&SqlValue::Text(sentence.into()))
    );
}

#[test]
fn only_a_recall_from_a_member_holds_its_batch() {
    let recall = |from: &str, to: &str, sender: &str| {
        let xml = format!("{sender}:\n<sysmsg type=\"revokemsg\"><revokemsg/></sysmsg>");
        add(10002, from, to, xml.as_bytes(), 920, 300)
    };
    let (_temp, core) = core();
    for (index, command) in [
        recall(ROOM, OWN, ROOM),
        recall(OWN, ROOM, ROOM),
        recall(OWN, ROOM, "peer"),
    ]
    .iter()
    .enumerate()
    {
        let receipt = format!("projected:batch:{index}");
        apply(&core, command, &receipt);
        assert!(skipped(&core, &receipt));
    }
    for room in [ROOM, "synthetic@im.chatroom"] {
        core.apply_sync_command("one", &recall(room, OWN, "peer"), "held", "live")
            .unwrap_err();
        assert!(!skipped(&core, "held"), "{room}");
    }
}
