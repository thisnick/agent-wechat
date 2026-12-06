//! Replays of upload notices and the files that replace them. Bodies are
//! synthetic, shaped like the official Linux client's 49/74 notice and 49/6
//! file from a lab capture; our own encoder writes neither form.
use super::*;
use crate::runtime::sync_projection::encrypted_roundtrip::{add, state};
use wechat_protocol::{protobuf as p, wire::SyncBatch};

const NOTICE_ID: u64 = 9001;
const FILE_ID: u64 = 9002;

fn notice_xml() -> String {
    "<msg>\n\t<appmsg appid=\"\" sdkver=\"0\">\n\t\t<title><![CDATA[report.pdf]]></title>\n\t\t\n\t\t    <type>74</type>\n\t\t\n\t\t<appattach>\n\t\t\t<totallen>31457280</totallen>\n\t\t\t<fileuploadtoken>v1_synthetic</fileuploadtoken>\n\t\t\t<status>0</status>\n\t\t</appattach>\n\t</appmsg>\n\t<fromusername>peer</fromusername>\n</msg>".into()
}

fn file_xml(notice: u64) -> String {
    format!("<?xml version=\"1.0\"?>\n<msg>\n\t<appmsg appid=\"wx0000000000000000\" sdkver=\"0\">\n\t\t<title>report.pdf</title>\n\t\t<type>6</type>\n\t\t<appattach>\n\t\t\t<totallen>31457280</totallen>\n\t\t\t<attachid>@cdn_synthetic_1</attachid>\n\t\t\t<fileext>pdf</fileext>\n\t\t\t<cdnattachurl>synthetic</cdnattachurl>\n\t\t\t<aeskey>00000000000000000000000000000000</aeskey>\n\t\t\t<encryver>0</encryver>\n\t\t\t<overwrite_newmsgid>{notice}</overwrite_newmsgid>\n\t\t\t<fileuploadtoken>v1_synthetic</fileuploadtoken>\n\t\t</appattach>\n\t</appmsg>\n\t<fromusername>peer</fromusername>\n</msg>\n")
}

fn notice() -> SyncCommand {
    add(
        49,
        "peer",
        "synthetic_self",
        notice_xml().as_bytes(),
        NOTICE_ID,
        1000,
    )
}

fn file() -> SyncCommand {
    add(
        49,
        "peer",
        "synthetic_self",
        file_xml(NOTICE_ID).as_bytes(),
        FILE_ID,
        1009,
    )
}

fn recall(target: u64) -> SyncCommand {
    let xml = format!("<sysmsg type='revokemsg'><revokemsg><session>peer</session><newmsgid>{target}</newmsgid><replacemsg>Fixture recall</replacemsg></revokemsg></sysmsg>");
    add(
        10002,
        "peer",
        "synthetic_self",
        xml.as_bytes(),
        9100 + target % 100,
        1010,
    )
}

fn fixture() -> (tempfile::TempDir, Arc<Core>) {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&directory.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store, None).unwrap();
    core.test_managed_profile("one", &state()).unwrap();
    (directory, core)
}

fn apply(core: &Core, command: &SyncCommand, receipt: &str) {
    core.apply_sync_command("one", command, &format!("projected:{receipt}"), "live")
        .unwrap();
}

/// Stage one sync batch and apply it as the daemon does.
fn apply_batch(core: &Core, id: &str, commands: Vec<SyncCommand>) {
    let key = p::message(&[p::uint(1, 1), p::uint(2, 1)]).unwrap();
    let batch = SyncBatch {
        code: 0,
        flags: 0,
        cursor: p::message(&[p::uint(1, 1), p::bytes(2, &key)]).unwrap(),
        continuation: false,
        commands,
    };
    let sealed = core
        .vault
        .seal(
            "one",
            &format!("apply:{id}"),
            &serde_json::to_vec(&batch).unwrap(),
        )
        .unwrap();
    let cursor = core
        .vault
        .seal("one", "received-cursor", &batch.cursor)
        .unwrap();
    core.store.stage_sync("one", id, &sealed, &cursor).unwrap();
    let result = core.recover_projection("one").unwrap();
    assert_eq!(result["pendingCommands"], 0, "{result}");
}

/// The chat's saved messages, newest first, with any recall tombstones.
fn messages(core: &Core, thread: &str) -> Vec<Value> {
    core.messages("one", thread, Some(50), None).unwrap()["items"]
        .as_array()
        .unwrap()
        .clone()
}

fn unread(core: &Core, thread: &str) -> i64 {
    let threads = core
        .profile_reader("one")
        .unwrap()
        .threads(&wechat_profile::ListQuery::default())
        .unwrap();
    threads
        .items
        .iter()
        .find(|item| item.username == thread)
        .and_then(|item| item.unread_count)
        .unwrap()
}

fn events(core: &Core, kind: &str) -> Vec<Value> {
    core.store
        .events("one", 0, 200)
        .unwrap()
        .into_iter()
        .filter(|event| event.kind == kind)
        .map(|event| event.data)
        .collect()
}

fn skip_reason(core: &Core, receipt: &str) -> Option<String> {
    let label = core
        .store
        .runtime("one", &format!("skipped-control:projected:{receipt}"))
        .unwrap()?;
    let label: Value = serde_json::from_slice(&label).unwrap();
    label["reason"].as_str().map(str::to_owned)
}

#[test]
fn the_file_replaces_its_notice_under_the_same_message_id() {
    let (_directory, core) = fixture();
    apply(&core, &notice(), "up:0");
    let before = messages(&core, "peer");
    assert_eq!(before.len(), 1);
    let id = before[0]["id"].clone();
    assert_eq!(before[0]["appMessageType"], 74);
    assert_eq!(before[0]["body"], "[File uploading] report.pdf");
    assert_eq!(
        before[0]["summary"],
        json!({"kind":"file_upload","filename":"report.pdf","size":31457280})
    );
    assert_eq!(unread(&core, "peer"), 1);
    // The notice has no attachment yet.
    let pending = core.media_assets("one", id.as_str().unwrap()).unwrap_err();
    assert!(codes::FILE_UPLOAD_PENDING.is(&pending), "{pending:#}");

    apply(&core, &file(), "up:1");
    let after = messages(&core, "peer");
    assert_eq!(after.len(), 1, "{after:?}");
    assert_eq!(after[0]["id"], id);
    assert_eq!(after[0]["appMessageType"], 6);
    assert_eq!(after[0]["serverId"], FILE_ID.to_string());
    assert_eq!(after[0]["createdAt"], before[0]["createdAt"]);
    assert!(after[0]["summary"].is_null());
    // No second unread message and no second commit.
    assert_eq!(unread(&core, "peer"), 1);
    assert_eq!(events(&core, "message.committed").len(), 1);
    let updated = events(&core, "message.updated");
    assert_eq!(updated.len(), 1);
    assert_eq!(updated[0]["messageId"], id);
    assert_eq!(updated[0]["change"], "file_upload_completed");
    assert_eq!(updated[0]["direction"], "incoming");
    assert_eq!(updated[0]["origin"], "live");
    assert!(core
        .store
        .runtime("one", "projected:up:1")
        .unwrap()
        .is_some());

    // A replay of the same command finds the file in place and announces nothing new.
    apply(&core, &file(), "up:1");
    assert_eq!(messages(&core, "peer").len(), 1);
    assert_eq!(events(&core, "message.updated").len(), 1);
    // The file delivered again under another receipt keeps one row.
    apply(&core, &file(), "up:2");
    assert_eq!(messages(&core, "peer").len(), 1);
    assert_eq!(
        skip_reason(&core, "up:2").as_deref(),
        Some("message_already_in_profile")
    );
    assert_eq!(events(&core, "message.updated").len(), 1);
}

#[test]
fn a_file_without_its_notice_is_saved_and_the_late_notice_is_dropped() {
    let (_directory, core) = fixture();
    apply(&core, &file(), "late:0");
    apply(&core, &notice(), "late:1");
    let saved = messages(&core, "peer");
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0]["appMessageType"], 6);
    assert_eq!(saved[0]["serverId"], FILE_ID.to_string());
    assert_eq!(
        skip_reason(&core, "late:1").as_deref(),
        Some("file_upload_notice_superseded")
    );
    assert_eq!(events(&core, "message.committed").len(), 1);
    assert_eq!(unread(&core, "peer"), 1);
}

#[test]
fn a_notice_and_its_file_in_one_batch_keep_only_the_file() {
    for (name, commands) in [
        ("same", vec![notice(), file()]),
        ("reversed", vec![file(), notice()]),
    ] {
        let (_directory, core) = fixture();
        apply_batch(&core, name, commands);
        let saved = messages(&core, "peer");
        assert_eq!(saved.len(), 1, "{name}");
        assert_eq!(saved[0]["appMessageType"], 6, "{name}");
        // The file keeps its own time.
        assert_eq!(saved[0]["createdAt"], "1970-01-01T00:16:49+00:00", "{name}");
        let notice_receipt = if name == "same" {
            "same:0"
        } else {
            "reversed:1"
        };
        assert_eq!(
            skip_reason(&core, notice_receipt).as_deref(),
            Some("file_upload_notice_superseded"),
            "{name}"
        );
        assert_eq!(events(&core, "message.committed").len(), 1, "{name}");
        assert!(events(&core, "message.updated").is_empty(), "{name}");
    }
}

#[test]
fn a_file_naming_a_row_that_is_not_a_notice_is_dropped_with_its_bytes_kept() {
    let (_directory, core) = fixture();
    apply(
        &core,
        &add(1, "peer", "synthetic_self", b"Plain text", NOTICE_ID, 1000),
        "text:0",
    );
    apply(&core, &file(), "text:1");
    let saved = messages(&core, "peer");
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0]["body"], "Plain text");
    assert_eq!(
        skip_reason(&core, "text:1").as_deref(),
        Some("file_upload_target_not_notice")
    );
    assert!(core
        .store
        .runtime("one", "sync-control:projected:text:1")
        .unwrap()
        .is_some());
    assert_eq!(events(&core, "message.committed").len(), 1);
}

#[test]
fn a_recall_before_the_file_removes_the_notice_and_keeps_one_recalled_row() {
    let (_directory, core) = fixture();
    apply(&core, &notice(), "recalled:0");
    let notice_id = messages(&core, "peer")[0]["id"].clone();
    apply(&core, &recall(FILE_ID), "recalled:1");
    apply(&core, &file(), "recalled:2");
    let saved = messages(&core, "peer");
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert!(saved[0]["recall"].is_object(), "{saved:?}");
    assert!(saved.iter().all(|message| message["appMessageType"] != 74));
    // Clients learn that the notice's message is gone.
    let updated = events(&core, "message.updated");
    assert_eq!(updated.len(), 1, "{updated:?}");
    assert_eq!(updated[0]["messageId"], notice_id);
    assert_eq!(updated[0]["change"], "file_upload_removed");
    // The same notice delivered again doesn't come back.
    apply(&core, &notice(), "recalled:3");
    assert_eq!(messages(&core, "peer").len(), 1);
    assert_eq!(
        skip_reason(&core, "recalled:3").as_deref(),
        Some("file_upload_notice_superseded")
    );
}

#[test]
fn a_notice_delivered_again_after_its_file_replaced_it_stays_dropped() {
    let (_directory, core) = fixture();
    apply(&core, &notice(), "again:0");
    apply(&core, &file(), "again:1");
    for receipt in ["again:2", "again:3"] {
        apply(&core, &notice(), receipt);
        assert_eq!(messages(&core, "peer").len(), 1, "{receipt}");
        assert_eq!(
            skip_reason(&core, receipt).as_deref(),
            Some("file_upload_notice_superseded")
        );
    }
    assert_eq!(unread(&core, "peer"), 1);
    assert_eq!(events(&core, "message.committed").len(), 1);
}

#[test]
fn another_senders_file_never_drops_a_notice_in_a_group() {
    let room = "room@chatroom";
    let from_a = format!("wxid_a:\n{}", notice_xml());
    let from_b = format!("wxid_b:\n{}", file_xml(NOTICE_ID));
    let notice = add(
        49,
        room,
        "synthetic_self",
        from_a.as_bytes(),
        NOTICE_ID,
        1000,
    );
    let file = add(49, room, "synthetic_self", from_b.as_bytes(), FILE_ID, 1009);
    // The file first, then the notice it names.
    let (_directory, core) = fixture();
    apply(&core, &file, "first:0");
    apply(&core, &notice, "first:1");
    assert_eq!(messages(&core, room).len(), 2);
    // Both in one batch.
    let (_directory, core) = fixture();
    apply_batch(&core, "batch", vec![notice.clone(), file.clone()]);
    assert_eq!(messages(&core, room).len(), 2);
    assert_eq!(skip_reason(&core, "batch:0"), None);
}

#[test]
fn a_recall_of_the_replaced_notice_reaches_the_file() {
    let (_directory, core) = fixture();
    apply(&core, &notice(), "redirect:0");
    apply(&core, &file(), "redirect:1");
    let id = messages(&core, "peer")[0]["id"].clone();
    apply(&core, &recall(NOTICE_ID), "redirect:2");
    let saved = messages(&core, "peer");
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0]["id"], id);
    assert!(saved[0]["recall"].is_object(), "{saved:?}");
    let recalled = events(&core, "message.recalled");
    assert!(
        recalled.iter().any(|event| event["messageId"] == id),
        "{recalled:?}"
    );
}

#[test]
fn only_the_notices_own_sender_replaces_it_in_a_group() {
    let (_directory, core) = fixture();
    let room = "room@chatroom";
    let from_a = format!("wxid_a:\n{}", notice_xml());
    let from_b = format!("wxid_b:\n{}", file_xml(NOTICE_ID));
    apply(
        &core,
        &add(
            49,
            room,
            "synthetic_self",
            from_a.as_bytes(),
            NOTICE_ID,
            1000,
        ),
        "group:0",
    );
    apply(
        &core,
        &add(49, room, "synthetic_self", from_b.as_bytes(), FILE_ID, 1009),
        "group:1",
    );
    let saved = messages(&core, room);
    assert_eq!(saved.len(), 2, "{saved:?}");
    assert!(events(&core, "message.updated").is_empty());
    // The notice's own sender does replace it.
    let from_a = format!("wxid_a:\n{}", file_xml(NOTICE_ID));
    let (_directory, core) = fixture();
    apply(
        &core,
        &add(
            49,
            room,
            "synthetic_self",
            format!("wxid_a:\n{}", notice_xml()).as_bytes(),
            NOTICE_ID,
            1000,
        ),
        "group:0",
    );
    apply(
        &core,
        &add(49, room, "synthetic_self", from_a.as_bytes(), FILE_ID, 1009),
        "group:1",
    );
    let saved = messages(&core, room);
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert_eq!(saved[0]["appMessageType"], 6);
    assert_eq!(saved[0]["senderId"], "wxid_a");
}
