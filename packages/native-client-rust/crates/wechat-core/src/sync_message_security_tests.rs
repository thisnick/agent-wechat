//! Safety check results (`<sysmsg type="secmsg">`). Includes an anonymized
//! sample from a real WeChat group (shared link folded with `fold-reduce=1`)
//! with synthetic chat and message IDs.
use super::*;
use crate::runtime::sync_projection::encrypted_roundtrip::{add, state};

const ROOM: &str = "ROOM@chatroom";
const OWN: &str = "synthetic_self";
const SAMPLE_MSG_ID: u64 = 1234567890123456789;

/// Anonymized real-world `secmsg` sample (not produced by our own encoder),
/// with synthetic room and message IDs.
const REAL_FOLDED_LINK_SAMPLE: &str = "\
ROOM@chatroom:
<sysmsg type=\"secmsg\">
  <secmsg>
    <session>ROOM@chatroom</session>
    <newmsgid>1234567890123456789</newmsgid>
    <sec_msg_node>
      <sfn>0</sfn>
      <fd></fd>
      <show-h5></show-h5>
      <clip-len>0</clip-len>
      <share-tip-wording><![CDATA[]]></share-tip-wording>
      <share-tip-url><![CDATA[]]></share-tip-url>
      <fold-reduce><![CDATA[1]]></fold-reduce>
      <block-range>0</block-range>
      <media-to-emoji>0</media-to-emoji>
      <bubble-type>0</bubble-type>
      <preview-type>0</preview-type>
      <url-click-type>0</url-click-type>
      <sec-ctrl-flag>0</sec-ctrl-flag>
      <fr-type></fr-type>
      <risk-file-flag>0</risk-file-flag>
      <risk-file-md5-list><![CDATA[]]></risk-file-md5-list>
      <risk-warning-url><![CDATA[]]></risk-warning-url>
      <unread-media-expired>0</unread-media-expired>
    </sec_msg_node>
  </secmsg>
</sysmsg>";

fn core() -> (tempfile::TempDir, Arc<Core>) {
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store, None).unwrap();
    core.test_managed_profile("one", &state()).unwrap();
    (temporary, core)
}

/// The control's sender is the group itself.
fn check(session: &str, message: u64, fold: i32, sid: u64) -> SyncCommand {
    let xml = format!(
        "{ROOM}:\n<sysmsg type=\"secmsg\"><secmsg><session>{session}</session>\
         <newmsgid>{message}</newmsgid><sec_msg_node><fold-reduce>{fold}</fold-reduce>\
         <block-range>0</block-range><risk-file-flag>0</risk-file-flag>\
         <risk-warning-url><![CDATA[]]></risk-warning-url></sec_msg_node></secmsg></sysmsg>"
    );
    add(10002, ROOM, OWN, xml.as_bytes(), sid, 101)
}

/// A check with only the element `node`.
fn partial(message: u64, node: &str, sid: u64) -> SyncCommand {
    let xml = format!(
        "{ROOM}:\n<sysmsg type=\"secmsg\"><secmsg><session>{ROOM}</session>\
         <newmsgid>{message}</newmsgid><sec_msg_node>{node}</sec_msg_node></secmsg></sysmsg>"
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

fn link_card(sid: u64) -> SyncCommand {
    let xml = "peer:\n<msg><appmsg><title>Shared video</title><des>Clip</des>\
               <type>5</type><url>https://example.invalid/clip</url></appmsg></msg>";
    add(49, ROOM, OWN, xml.as_bytes(), sid, 100)
}

fn saved_row(core: &Core, peer: &str, server_id: &str) -> wechat_profile::Message {
    let rows = core
        .profile_reader("one")
        .unwrap()
        .messages_by_server_id(peer, server_id, Some(OWN))
        .unwrap();
    assert_eq!(rows.len(), 1);
    rows.into_iter().next().unwrap()
}

fn shown_in(core: &Core, peer: &str, server_id: &str) -> Value {
    let row = saved_row(core, peer, server_id);
    core.message("one", &crate::message_id(&row.id).unwrap())
        .unwrap()
}

fn shown(core: &Core, server_id: &str) -> Value {
    shown_in(core, ROOM, server_id)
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
fn real_anonymized_sample_applies_before_and_after_link_message() {
    let sample_cmd = add(
        10002,
        ROOM,
        OWN,
        REAL_FOLDED_LINK_SAMPLE.as_bytes(),
        SAMPLE_MSG_ID + 1,
        101,
    );
    let sample_id = SAMPLE_MSG_ID.to_string();

    // Case 1: link message arrives first, then the real sample arrives.
    let (_temp1, core1) = core();
    apply(&core1, &link_card(SAMPLE_MSG_ID), "projected:batch:0");
    assert!(shown(&core1, &sample_id).get("security").is_none());

    apply(&core1, &sample_cmd, "projected:batch:1");
    assert!(!skipped(&core1, "projected:batch:1"));

    let row = saved_row(&core1, ROOM, &sample_id);
    let stored = row.saved_security().expect("stored MessageSecurity");
    assert_eq!(stored.bubble_type, Some(0));
    assert_eq!(stored.preview_type, Some(0));
    assert_eq!(stored.fr_type, Some(0));
    assert_eq!(stored.risk_file_flag, Some(0));
    assert_eq!(stored.risk_file_md5_list.as_deref(), Some(""));
    assert_eq!(stored.risk_warning_url.as_deref(), Some(""));
    assert_eq!(stored.fold_reduce, Some(1));
    assert_eq!(stored.block_range, Some(0));
    assert_eq!(stored.unread_media_expired, Some(0));

    let api = shown(&core1, &sample_id);
    assert_eq!(
        api["security"],
        json!({"foldReduce": 1, "blockRange": 0, "riskFileFlag": 0})
    );
    let evs = updates(&core1);
    assert_eq!(evs.len(), 1);
    assert_eq!(evs[0]["change"], "security_checked");
    assert_eq!(evs[0]["messageId"], api["id"]);
    assert_eq!(evs[0]["direction"], "incoming");

    // Case 2: real sample arrives before the link message.
    let (_temp2, core2) = core();
    apply(&core2, &sample_cmd, "projected:batch:0");
    assert!(core2
        .waiting_security_memory()
        .contains("one", ROOM, &sample_id));
    apply(&core2, &link_card(SAMPLE_MSG_ID), "projected:batch:1");
    assert!(!core2
        .waiting_security_memory()
        .contains("one", ROOM, &sample_id));
    assert_eq!(
        shown(&core2, &sample_id)["security"],
        json!({"foldReduce": 1, "blockRange": 0, "riskFileFlag": 0})
    );
    assert!(updates(&core2).is_empty());
}

#[test]
fn a_check_is_saved_with_its_message_and_announced_only_when_visible_result_changes() {
    let (_temp, core) = core();
    apply(&core, &text(900), "projected:batch:0");
    assert!(shown(&core, "900").get("security").is_none());

    for _ in 0..2 {
        apply(&core, &check(ROOM, 900, 1, 901), "projected:batch:1");
    }
    // A second delivery with a new receipt and identical values emits no duplicate event.
    apply(&core, &check(ROOM, 900, 1, 902), "projected:batch:2");
    let message = shown(&core, "900");
    assert_eq!(
        message["security"],
        json!({"foldReduce": 1, "blockRange": 0, "riskFileFlag": 0})
    );
    assert_eq!(message["body"], "A shared link");
    assert_eq!(updates(&core).len(), 1);

    // Changing only a field not exposed in the API writes it to the profile without
    // emitting an empty `message.updated` event.
    apply(
        &core,
        &partial(900, "<bubble-type>2</bubble-type>", 903),
        "projected:batch:3",
    );
    assert_eq!(
        saved_row(&core, ROOM, "900")
            .saved_security()
            .unwrap()
            .bubble_type,
        Some(2)
    );
    assert_eq!(updates(&core).len(), 1);

    // Setting and then clearing `risk-warning-url` via empty CDATA updates both times.
    apply(
        &core,
        &partial(
            900,
            "<risk-warning-url><![CDATA[https://example.invalid/w]]></risk-warning-url>",
            904,
        ),
        "projected:batch:4",
    );
    assert_eq!(
        shown(&core, "900")["security"]["riskWarningUrl"],
        "https://example.invalid/w"
    );
    assert_eq!(updates(&core).len(), 2);
    apply(
        &core,
        &partial(
            900,
            "<risk-warning-url><![CDATA[]]></risk-warning-url>",
            905,
        ),
        "projected:batch:5",
    );
    assert!(shown(&core, "900")["security"]
        .get("riskWarningUrl")
        .is_none());
    assert_eq!(updates(&core).len(), 3);

    // Changing `fold-reduce` back to 0 updates the visible result and emits once.
    apply(&core, &check(ROOM, 900, 0, 906), "projected:batch:6");
    assert_eq!(shown(&core, "900")["security"]["foldReduce"], 0);
    assert_eq!(updates(&core).len(), 4);

    // The message delivered again keeps its check.
    apply(&core, &text(900), "projected:batch:7");
    assert_eq!(shown(&core, "900")["security"]["foldReduce"], 0);
}

#[test]
fn replay_after_profile_write_before_event_commit_still_announces_once() {
    let (_temp, core) = core();
    apply(&core, &text(900), "projected:batch:0");
    let source = saved_row(&core, ROOM, "900").id;
    let receipt = "projected:batch:1";
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", receipt).unwrap();

    // Simulate a crash after writing the stage marker and profile column,
    // before appending `message.updated` and the final receipt.
    core.store
        .put_runtime("one", &stage_key(receipt), b"1")
        .unwrap();
    let mut sec = MessageSecurity::default();
    sec.fold_reduce = Some(1);
    sec.block_range = Some(0);
    sec.risk_file_flag = Some(0);
    sec.risk_warning_url = Some(String::new());
    assert!(wechat_profile::apply_message_security(
        &location, &keys, ROOM, &source, &sec, &options
    )
    .unwrap());
    assert!(updates(&core).is_empty());

    // Replaying the same receipt announces the update once and clears the stage marker.
    apply(&core, &check(ROOM, 900, 1, 901), receipt);
    assert_eq!(updates(&core).len(), 1);
    assert_eq!(updates(&core)[0]["change"], "security_checked");
    assert!(core
        .store
        .runtime("one", &stage_key(receipt))
        .unwrap()
        .is_none());
}

#[test]
fn parse_validates_session_newmsgid_and_fields() {
    let good_empty_session = "<sysmsg type=\"secmsg\"><secmsg><session></session>\
        <newmsgid>950</newmsgid><sec_msg_node><fold-reduce>1</fold-reduce></sec_msg_node>\
        </secmsg></sysmsg>";
    let parsed = parse(good_empty_session, "direct_peer").unwrap();
    assert_eq!(parsed.thread, "direct_peer");
    assert_eq!(parsed.security.fold_reduce, Some(1));

    for bad in [
        // Zero newmsgid.
        "<sysmsg type=\"secmsg\"><secmsg><newmsgid>0</newmsgid>\
         <sec_msg_node><fold-reduce>1</fold-reduce></sec_msg_node></secmsg></sysmsg>",
        // Only unknown/ignored elements inside sec_msg_node.
        "<sysmsg type=\"secmsg\"><secmsg><newmsgid>950</newmsgid>\
         <sec_msg_node><sfn>0</sfn><clip-len>0</clip-len></sec_msg_node></secmsg></sysmsg>",
        // Duplicate <session> must not fall back to outer peer.
        "<sysmsg type=\"secmsg\"><secmsg><session>direct_peer</session>\
         <session>other</session><newmsgid>950</newmsgid>\
         <sec_msg_node><fold-reduce>1</fold-reduce></sec_msg_node></secmsg></sysmsg>",
        // Nested element inside <session> must not fall back to outer peer.
        "<sysmsg type=\"secmsg\"><secmsg><session><x/></session><newmsgid>950</newmsgid>\
         <sec_msg_node><fold-reduce>1</fold-reduce></sec_msg_node></secmsg></sysmsg>",
    ] {
        assert!(parse(bad, "direct_peer").is_none(), "{bad}");
    }
}

#[test]
fn direct_chat_check_without_session_targets_outer_peer() {
    let (_temp, core) = core();
    apply(
        &core,
        &add(1, "direct_peer", OWN, b"Check this", 950, 100),
        "projected:batch:0",
    );
    let xml = "<sysmsg type=\"secmsg\"><secmsg><newmsgid>950</newmsgid>\
               <sec_msg_node><fold-reduce>1</fold-reduce></sec_msg_node></secmsg></sysmsg>";
    apply(
        &core,
        &add(10002, "direct_peer", OWN, xml.as_bytes(), 951, 101),
        "projected:batch:1",
    );
    assert_eq!(
        shown_in(&core, "direct_peer", "950")["security"],
        json!({"foldReduce": 1})
    );
}

#[test]
fn checks_that_arrive_first_merge_all_disjoint_fields_and_evict_bounded_entries() {
    let (_temp, core) = core();
    // Send a risk check first, then more than 8 fold-reduce toggles: earlier disjoint
    // fields must survive field-wise merging.
    apply(
        &core,
        &partial(
            900,
            "<risk-file-flag>4</risk-file-flag><risk-warning-url>https://example.invalid/w</risk-warning-url>",
            901,
        ),
        "projected:batch:0",
    );
    for i in 0..10 {
        let fold = i % 2;
        apply(
            &core,
            &partial(900, &format!("<fold-reduce>{fold}</fold-reduce>"), 910 + i),
            &format!("projected:batch:toggle:{i}"),
        );
    }
    apply(&core, &text(900), "projected:batch:msg");
    assert_eq!(
        shown(&core, "900")["security"],
        json!({
            "foldReduce": 1,
            "riskFileFlag": 4,
            "riskWarningUrl": "https://example.invalid/w"
        })
    );

    // Waiting checks live in memory only, respect the global cap, and drop on reset.
    {
        let mut waiting = core.waiting_security_memory();
        let mut s = MessageSecurity::default();
        s.fold_reduce = Some(1);
        for id in 0..=(MAX_WAITING_MESSAGES as u64) {
            waiting.push("one", ROOM, &id.to_string(), &s);
        }
        assert!(!waiting.contains("one", ROOM, "0"));
        assert!(waiting.contains("one", ROOM, &MAX_WAITING_MESSAGES.to_string()));
    }
    core.clear_ephemeral_account_caches("one");
    assert!(!core.waiting_security_memory().contains(
        "one",
        ROOM,
        &MAX_WAITING_MESSAGES.to_string()
    ));
}

#[test]
fn waiting_check_applies_to_completed_file_upload_notice() {
    let (_temp, core) = core();
    let notice_xml = "peer:\n<msg><appmsg><title>report.pdf</title><type>74</type>\
        <appattach><totallen>2048</totallen></appattach></appmsg></msg>";
    apply(
        &core,
        &add(49, ROOM, OWN, notice_xml.as_bytes(), 800, 100),
        "projected:batch:0",
    );
    // Security check for the final file arrives before the file completes upload.
    apply(&core, &check(ROOM, 801, 1, 802), "projected:batch:1");
    assert!(core.waiting_security_memory().contains("one", ROOM, "801"));

    let file_xml = "peer:\n<msg><appmsg><title>report.pdf</title><type>6</type>\
        <appattach><totallen>2048</totallen><attachid>att1</attachid>\
        <overwrite_newmsgid>800</overwrite_newmsgid></appattach></appmsg></msg>";
    apply(
        &core,
        &add(49, ROOM, OWN, file_xml.as_bytes(), 801, 101),
        "projected:batch:2",
    );
    assert!(!core.waiting_security_memory().contains("one", ROOM, "801"));
    assert_eq!(shown(&core, "801")["security"]["foldReduce"], 1);
}

#[test]
fn a_check_that_arrives_before_the_row_of_a_sent_message_is_saved_with_it() {
    let (_temp, core) = core();
    apply(&core, &check(ROOM, 900, 1, 901), "projected:batch:0");
    core.project_accepted_text("one", ROOM, "Sent text", 100, "900", "send")
        .unwrap();
    let message = shown(&core, "900");
    assert_eq!(message["security"]["foldReduce"], 1);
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
    assert!(core
        .store
        .runtime("one", &stage_key("projected:batch:1"))
        .unwrap()
        .is_none());
}

#[test]
fn a_check_of_a_note_still_being_recorded_is_not_announced_before_it() {
    let (_temp, core) = core();
    // Use an already-elapsed `settle_after` (past timestamp) to also verify that
    // an expired-but-unsettled voice stub still holds back `message.updated`.
    let voice = |end: u8, ts: u32| {
        let xml = format!(
            "peer:\n<msg><voicemsg endflag=\"{end}\" length=\"12\" voicelength=\"1000\" \
             voiceformat=\"4\" clientmsgid=\"synthetic\" fromusername=\"peer\"/></msg>"
        );
        add(34, ROOM, OWN, xml.as_bytes(), 900, ts)
    };
    apply(&core, &voice(0, 100), "projected:batch:0");
    apply(&core, &check(ROOM, 900, 1, 901), "projected:batch:1");
    assert!(core.store.events("one", 0, 100).unwrap().is_empty());
    assert_eq!(shown(&core, "900")["security"]["foldReduce"], 1);
}

#[test]
fn a_check_for_another_chat_or_recalled_message_is_ignored_and_recall_strips_field() {
    let (_temp, core) = core();
    apply(&core, &text(900), "projected:batch:0");
    apply(
        &core,
        &check("other@chatroom", 900, 1, 901),
        "projected:batch:1",
    );
    assert!(skipped(&core, "projected:batch:1"));
    assert!(shown(&core, "900").get("security").is_none());

    // Apply a check, then recall: recall removes field 8 from packed_info_data and API.
    apply(&core, &check(ROOM, 900, 1, 902), "projected:batch:2");
    assert_eq!(shown(&core, "900")["security"]["foldReduce"], 1);
    assert_eq!(updates(&core).len(), 1);

    core.apply_confirmed_recall("one", ROOM, "900", None, "live", "recall")
        .unwrap();
    assert!(saved_row(&core, ROOM, "900").saved_security().is_none());
    assert!(shown(&core, "900").get("security").is_none());

    // A later check on the recalled message leaves it untouched and emits no update.
    apply(&core, &check(ROOM, 900, 1, 903), "projected:batch:3");
    assert!(saved_row(&core, ROOM, "900").saved_security().is_none());
    assert!(shown(&core, "900").get("security").is_none());
    assert_eq!(updates(&core).len(), 1);

    // A waiting check for a message that arrives already recalled is discarded.
    apply(&core, &check(ROOM, 999, 1, 998), "projected:batch:4");
    assert!(core.waiting_security_memory().contains("one", ROOM, "999"));
    core.apply_confirmed_recall("one", ROOM, "999", None, "live", "recall-early")
        .unwrap();
    apply(&core, &text(999), "projected:batch:5");
    assert!(!core.waiting_security_memory().contains("one", ROOM, "999"));
    assert!(saved_row(&core, ROOM, "999").saved_security().is_none());
}

fn open_encrypted_db(path: &std::path::Path) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(path).unwrap();
    let password = &state().database_password;
    let keyed = unsafe { rusqlite::ffi::sqlite3_key(db.handle(), password.as_ptr().cast(), 32) };
    assert_eq!(keyed, 0);
    db.execute_batch(
        "PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;",
    )
    .unwrap();
    db
}

#[test]
fn altered_message_resource_db_updates_message_without_blocking_sync_or_waiting() {
    let (_temp, core) = core();
    let (location, _) = core.profile_location_keys("one").unwrap();
    let res_path = location
        .root()
        .join("db_storage/message/message_resource.db");

    // Normal sync path: save a link message first, then alter message_resource.db with an
    // unknown column and a matching row so any write attempt would be immediately visible.
    apply(&core, &link_card(900), "projected:batch:0");
    let local_id: i64 = saved_row(&core, ROOM, "900").id.local_id.parse().unwrap();
    {
        let res = open_encrypted_db(&res_path);
        res.execute_batch("ALTER TABLE MessageResourceInfo ADD COLUMN extra_col INTEGER;")
            .unwrap();
        res.execute("INSERT INTO ChatName2Id(user_name) VALUES(?1)", [ROOM])
            .unwrap();
        let chat_id = res.last_insert_rowid();
        res.execute(
            "INSERT INTO MessageResourceInfo(chat_id,sender_id,message_local_type,\
             message_create_time,message_local_id,message_svr_id,message_origin_source,packed_info) \
             VALUES(?1,1,21474836529,100,?2,900,0,X'')",
            rusqlite::params![chat_id, local_id],
        )
        .unwrap();
        res.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .unwrap();
    }
    let res_before = std::fs::read(&res_path).unwrap();

    // Sync path: secmsg updates the message row, emits message.updated, and leaves the unknown DB untouched.
    apply(&core, &check(ROOM, 900, 1, 901), "projected:batch:1");
    assert_eq!(shown(&core, "900")["security"]["foldReduce"], 1);
    assert_eq!(updates(&core).len(), 1);
    assert_eq!(std::fs::read(&res_path).unwrap(), res_before);

    // Waiting path (apply_waiting_security): secmsg arrives before its message.
    apply(&core, &check(ROOM, 910, 1, 911), "projected:batch:2");
    assert!(core.waiting_security_memory().contains("one", ROOM, "910"));
    apply(&core, &link_card(910), "projected:batch:3");
    assert!(!core.waiting_security_memory().contains("one", ROOM, "910"));
    assert_eq!(shown(&core, "910")["security"]["foldReduce"], 1);
    assert_eq!(updates(&core).len(), 1);
    assert_eq!(std::fs::read(&res_path).unwrap(), res_before);
}

#[test]
fn duplicate_message_resource_db_updates_message_without_blocking_sync_or_waiting() {
    let (_temp, core) = core();
    let (location, _) = core.profile_location_keys("one").unwrap();
    let first_res = location
        .root()
        .join("db_storage/message/message_resource.db");
    let second_dir = location.root().join("db_storage/message_resource");
    std::fs::create_dir_all(&second_dir).unwrap();
    let second_res = second_dir.join("message_resource.db");

    apply(&core, &link_card(900), "projected:batch:0");
    let local_id: i64 = saved_row(&core, ROOM, "900").id.local_id.parse().unwrap();
    {
        let res = open_encrypted_db(&first_res);
        res.execute("INSERT INTO ChatName2Id(user_name) VALUES(?1)", [ROOM])
            .unwrap();
        let chat_id = res.last_insert_rowid();
        res.execute(
            "INSERT INTO MessageResourceInfo(chat_id,sender_id,message_local_type,\
             message_create_time,message_local_id,message_svr_id,message_origin_source,packed_info) \
             VALUES(?1,1,21474836529,100,?2,900,0,X'')",
            rusqlite::params![chat_id, local_id],
        )
        .unwrap();
        res.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .unwrap();
    }
    std::fs::copy(&first_res, &second_res).unwrap();
    let records = core.profile_records("one").unwrap();
    let keys_path = records.keys.as_ref().unwrap();
    let mut keys = wechat_profile::KeyFile::load(keys_path).unwrap();
    let mut dup_key = keys
        .databases
        .get("message/message_resource.db")
        .unwrap()
        .clone();
    dup_key.relative_path = "message_resource/message_resource.db".into();
    keys.databases
        .insert(dup_key.relative_path.clone(), dup_key);
    std::fs::remove_file(keys_path).unwrap();
    keys.write_new(keys_path).unwrap();
    core.clear_ephemeral_account_caches("one");
    let first_before = std::fs::read(&first_res).unwrap();
    let second_before = std::fs::read(&second_res).unwrap();

    // Sync path: secmsg updates the message row without touching either duplicate DB.
    apply(&core, &check(ROOM, 900, 1, 901), "projected:batch:1");
    assert_eq!(shown(&core, "900")["security"]["foldReduce"], 1);
    assert_eq!(updates(&core).len(), 1);
    assert_eq!(std::fs::read(&first_res).unwrap(), first_before);
    assert_eq!(std::fs::read(&second_res).unwrap(), second_before);

    // Waiting path (apply_waiting_security): secmsg arrives before its message.
    apply(&core, &check(ROOM, 910, 1, 911), "projected:batch:2");
    assert!(core.waiting_security_memory().contains("one", ROOM, "910"));
    apply(&core, &link_card(910), "projected:batch:3");
    assert!(!core.waiting_security_memory().contains("one", ROOM, "910"));
    assert_eq!(shown(&core, "910")["security"]["foldReduce"], 1);
    assert_eq!(updates(&core).len(), 1);
    assert_eq!(std::fs::read(&first_res).unwrap(), first_before);
    assert_eq!(std::fs::read(&second_res).unwrap(), second_before);
}

#[test]
fn damaged_message_resource_db_page_updates_message_without_blocking_sync_or_waiting() {
    let (_temp, core) = core();
    let (location, _) = core.profile_location_keys("one").unwrap();
    let res_path = location
        .root()
        .join("db_storage/message/message_resource.db");

    apply(&core, &link_card(900), "projected:batch:0");
    let local_id: i64 = saved_row(&core, ROOM, "900").id.local_id.parse().unwrap();
    let pages: Vec<usize> = {
        let res = open_encrypted_db(&res_path);
        res.execute("INSERT INTO ChatName2Id(user_name) VALUES(?1)", [ROOM])
            .unwrap();
        let chat_id = res.last_insert_rowid();
        res.execute(
            "INSERT INTO MessageResourceInfo(chat_id,sender_id,message_local_type,\
             message_create_time,message_local_id,message_svr_id,message_origin_source,packed_info) \
             VALUES(?1,1,21474836529,100,?2,900,0,X'')",
            rusqlite::params![chat_id, local_id],
        )
        .unwrap();
        let pages: Vec<usize> = res
            .prepare(
                "SELECT rootpage FROM sqlite_master \
                 WHERE name IN ('MessageResourceInfo','MessageResourceInfo_CCL_INDEX','MessageResourceInfo_CS_INDEX')",
            )
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        res.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .unwrap();
        pages
    };
    assert_eq!(pages.len(), 3);
    let mut raw = std::fs::read(&res_path).unwrap();
    // Flip bytes inside MessageResourceInfo's encrypted table and index pages (all > page 1).
    for page in pages {
        assert!(page > 1);
        raw[(page - 1) * 4096 + 64] ^= 0xff;
    }
    std::fs::write(&res_path, &raw).unwrap();

    // Confirm page 1 (schema) still opens cleanly while querying MessageResourceInfo hits corruption.
    {
        let check_db = open_encrypted_db(&res_path);
        let err = check_db
            .query_row(
                "SELECT message_id,packed_info FROM MessageResourceInfo \
                 WHERE chat_id=1 AND message_create_time=100 AND message_local_id=?1 AND message_svr_id=900",
                [local_id],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_err();
        assert!(
            matches!(
                err.sqlite_error_code(),
                Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase)
            ),
            "unexpected error: {err:?}"
        );
    }

    // Sync path: secmsg updates the message row without holding the batch or writing the damaged DB.
    apply(&core, &check(ROOM, 900, 1, 901), "projected:batch:1");
    assert_eq!(shown(&core, "900")["security"]["foldReduce"], 1);
    assert_eq!(updates(&core).len(), 1);
    assert_eq!(std::fs::read(&res_path).unwrap(), raw);

    // Waiting path (apply_waiting_security): secmsg arrives before its message.
    apply(&core, &check(ROOM, 910, 1, 911), "projected:batch:2");
    assert!(core.waiting_security_memory().contains("one", ROOM, "910"));
    apply(&core, &link_card(910), "projected:batch:3");
    assert!(!core.waiting_security_memory().contains("one", ROOM, "910"));
    assert_eq!(shown(&core, "910")["security"]["foldReduce"], 1);
    assert_eq!(updates(&core).len(), 1);
    assert_eq!(std::fs::read(&res_path).unwrap(), raw);
}
