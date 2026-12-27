use super::*;
use crate::runtime::sync_projection::encrypted_roundtrip::{add, state};
use std::time::Duration;
use wechat_protocol::{protobuf as p, wire::SyncBatch};
use wechat_store::Store;

const OWN: &str = "synthetic_self";
const GROUP: &str = "room@chatroom";

fn fixture() -> (tempfile::TempDir, Arc<Store>, Arc<Core>) {
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store.clone(), None).unwrap();
    core.test_managed_profile("one", &state()).unwrap();
    (temporary, store, core)
}

fn recall_count(store: &Store) -> usize {
    store
        .events("one", 0, 200)
        .unwrap()
        .iter()
        .filter(|e| e.kind == "message.recalled")
        .count()
}

fn committed_count(store: &Store) -> usize {
    store
        .events("one", 0, 200)
        .unwrap()
        .iter()
        .filter(|e| e.kind == "message.committed")
        .count()
}

fn recall_xml_with_notice(session: &str, target_server: u64, notice: &str) -> String {
    format!(
        "<sysmsg type='revokemsg'><revokemsg><session>{session}</session>\
         <msgid>12</msgid><newmsgid>{target_server}</newmsgid>\
         <replacemsg><![CDATA[{notice}]]></replacemsg></revokemsg></sysmsg>"
    )
}

fn assert_recalled_without_original(
    core: &Core,
    thread: &str,
    id: &str,
    original_body: &str,
    expected_notice: &str,
    expect_session_summary: bool,
) {
    let shown = core.message("one", id).unwrap();
    assert_eq!(shown["body"], RECALLED_BODY);
    assert_eq!(shown["type"], 10000);
    assert_eq!(shown["recall"]["replacementText"], expected_notice);
    assert!(
        !shown.to_string().contains(original_body),
        "single-message read still exposed original text: {shown}"
    );

    let listed = core.messages("one", thread, Some(50), None).unwrap();
    let items = listed["items"].as_array().unwrap();
    let found = items.iter().find(|item| item["id"] == id).unwrap();
    assert_eq!(found["body"], RECALLED_BODY);
    assert_eq!(found["recall"]["replacementText"], expected_notice);
    assert!(
        !listed.to_string().contains(original_body),
        "message list still exposed original text: {listed}"
    );

    let search = core
        .catalog_page(
            "one",
            "messages",
            Some(thread),
            &crate::CatalogQuery {
                limit: Some(20),
                search: Some("OriginalSecret".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(
        !search.to_string().contains(original_body),
        "message search still exposed original text: {search}"
    );

    let source = crate::source_message_id(id).unwrap();
    let reader = core.profile_reader("one").unwrap();
    let raw = reader.message(&source, Some(OWN)).unwrap();
    assert_eq!(raw.local_type, "10000");
    let xml = raw.content.text.as_deref().unwrap();
    assert!(!xml.contains(original_body));
    let doc = roxmltree::Document::parse(xml).unwrap();
    let content = doc
        .descendants()
        .find(|n| n.has_tag_name("content"))
        .unwrap();
    assert_eq!(content.text(), Some(expected_notice));

    if expect_session_summary {
        let session = reader
            .threads(&wechat_profile::ListQuery::default())
            .unwrap()
            .items
            .into_iter()
            .find(|row| row.username == thread)
            .unwrap();
        assert_eq!(
            session.raw_fields.get("summary"),
            Some(&wechat_profile::SqlValue::Text(expected_notice.into()))
        );
    }
}

#[test]
fn recall_notice_accepts_del_and_c1_controls_in_direct_and_group_chats() {
    let cases = [
        (
            "direct-del",
            "peer",
            false,
            "\"\u{7f}Ann\" recalled a message",
        ),
        (
            "direct-double-del",
            "peer",
            false,
            "\"\u{7f}\u{7f}Ann\" recalled a message",
        ),
        (
            "direct-nel",
            "peer",
            false,
            "\"\u{85}Ann\" recalled a message",
        ),
        (
            "direct-apc",
            "peer",
            false,
            "\"\u{9f}Ann\" recalled a message",
        ),
        ("group-del", GROUP, true, "\"\u{7f}Ann\" recalled a message"),
        (
            "group-double-del",
            GROUP,
            true,
            "\"\u{7f}\u{7f}Ann\" recalled a message",
        ),
        ("group-nel", GROUP, true, "\"\u{85}Ann\" recalled a message"),
        ("group-apc", GROUP, true, "\"\u{9f}Ann\" recalled a message"),
        (
            "group-unenveloped-del",
            GROUP,
            false,
            "\"\u{7f}Ann\" recalled a message",
        ),
    ];

    for (label, thread, group_envelope, expected_notice) in cases {
        let (_temporary, store, core) = fixture();
        let original_body = format!("OriginalSecret body for {label}");
        let wire_original = if thread == GROUP {
            format!("member:\n{original_body}")
        } else {
            original_body.clone()
        };
        core.apply_sync_command(
            "one",
            &add(1, thread, OWN, wire_original.as_bytes(), 123, 100),
            &format!("{label}-original"),
            "live",
        )
        .unwrap();
        let before = core.messages("one", thread, Some(50), None).unwrap()["items"][0].clone();
        let id = before["id"].as_str().unwrap().to_owned();
        assert_eq!(before["body"], original_body);

        let xml = recall_xml_with_notice(thread, 123, expected_notice);
        let wire_recall = if group_envelope {
            format!("member:\n{xml}")
        } else {
            xml
        };
        core.apply_sync_command(
            "one",
            &add(10002, thread, OWN, wire_recall.as_bytes(), 999, 110),
            &format!("{label}-recall"),
            "live",
        )
        .unwrap();

        assert_eq!(recall_count(&store), 1, "{label}");
        assert_recalled_without_original(&core, thread, &id, &original_body, expected_notice, true);
    }
}

#[test]
fn recall_notice_still_refuses_non_xml_1_0_controls_and_keeps_strict_id_checks() {
    let (_temporary, store, core) = fixture();
    core.apply_sync_command(
        "one",
        &add(1, "peer", OWN, b"OriginalSecret kept", 123, 100),
        "orig",
        "live",
    )
    .unwrap();
    let id = core.messages("one", "peer", Some(50), None).unwrap()["items"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();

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
        let notice = format!("\"{ch}Ann\" recalled a message");
        assert!(
            valid_notice(&notice),
            "valid_notice should accept U+{:04X}",
            ch as u32
        );
    }

    for bad in [
        '\u{0000}', '\u{0001}', '\u{0008}', '\u{000b}', '\u{000c}', '\u{000e}', '\u{001f}',
        '\u{fffe}', '\u{ffff}',
    ] {
        let notice = format!("\"{bad}Ann\" recalled a message");
        assert!(
            !valid_notice(&notice),
            "valid_notice should refuse U+{:04X}",
            bad as u32
        );
        let err = core
            .apply_confirmed_recall_with_notice(
                "one",
                "peer",
                "123",
                None,
                Some(&notice),
                "live",
                "bad-notice",
            )
            .unwrap_err();
        assert!(
            codes::UNSUPPORTED_RECALL_NOTICE.is_in(&err),
            "expected unsupported_recall_notice for U+{:04X}, got {err:#}",
            bad as u32
        );
    }
    assert!(store.recall_marker("one", "peer", "123").unwrap().is_none());
    assert_eq!(recall_count(&store), 0);
    assert_eq!(
        core.message("one", &id).unwrap()["body"],
        "OriginalSecret kept"
    );

    // Strict checks on group envelope sender IDs and `<session>` thread IDs remain unchanged.
    for ctrl in ['\u{007f}', '\u{0085}', '\u{009f}'] {
        let xml = recall_xml_with_notice(GROUP, 123, "Ann recalled a message");
        let bad_sender = format!("member{ctrl}:\n{xml}");
        let cmd = add(10002, GROUP, OWN, bad_sender.as_bytes(), 999, 110);
        let msg = wechat_protocol::wire::decode_add_message(&cmd.payload, OWN).unwrap();
        assert!(
            incoming_recall(&msg, OWN).unwrap().is_none(),
            "sender ID with U+{:04X} must be refused",
            ctrl as u32
        );

        let bad_thread = format!("peer{ctrl}");
        let xml_bad_session = recall_xml_with_notice(&bad_thread, 123, "Ann recalled a message");
        let cmd = add(
            10002,
            &bad_thread,
            OWN,
            xml_bad_session.as_bytes(),
            999,
            110,
        );
        let msg = wechat_protocol::wire::decode_add_message(&cmd.payload, OWN).unwrap();
        let err = incoming_recall(&msg, OWN).err().unwrap();
        assert!(
            codes::UNSUPPORTED_RECALL_CONTROL.is_in(&err),
            "thread ID with U+{:04X} must be refused, got {err:#}",
            ctrl as u32
        );
    }
}

fn seed_blocked_recall_state(
    core: &Core,
    store: &Store,
) -> (String, String, &'static str, &'static str) {
    let group_notice = "\"\u{7f}\u{7f}Ann\" recalled a message";
    let direct_notice = "\"\u{85}Bob\" & \"\u{9f}Cara\" recalled a message";

    core.apply_sync_command(
        "one",
        &add(
            1,
            GROUP,
            OWN,
            b"member:\nOriginalSecret group text",
            123,
            100,
        ),
        "seed-group-original",
        "live",
    )
    .unwrap();
    core.apply_sync_command(
        "one",
        &add(1, "peer", OWN, b"OriginalSecret direct text", 124, 101),
        "seed-direct-original",
        "live",
    )
    .unwrap();
    let already_applied = add(1, "peer", OWN, b"Already applied in batch", 125, 102);
    core.apply_sync_command(
        "one",
        &already_applied,
        "projected:blocked-recall:0",
        "live",
    )
    .unwrap();

    let group_id = core.messages("one", GROUP, Some(50), None).unwrap()["items"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let direct_id = core.messages("one", "peer", Some(50), None).unwrap()["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["serverId"] == "124")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Store the exact state a pre-upgrade daemon left when the recall failed with
    // `unsupported_recall_notice`: command 0 already applied, commands 1 and 2 unapplied,
    // and the batch marked `blocked` while a later batch finished syncing.
    let group_recall_xml = format!(
        "member:\n{}",
        recall_xml_with_notice(GROUP, 123, group_notice)
    );
    let direct_recall_xml = recall_xml_with_notice("peer", 124, direct_notice);
    let blocked_batch = SyncBatch {
        code: 0,
        flags: 0,
        cursor: p::uint(1, 50),
        commands: vec![
            already_applied,
            add(10002, GROUP, OWN, group_recall_xml.as_bytes(), 991, 110),
            add(10002, "peer", OWN, direct_recall_xml.as_bytes(), 992, 111),
        ],
        continuation: false,
    };
    store
        .stage_sync(
            "one",
            "blocked-recall",
            &core
                .vault
                .seal(
                    "one",
                    "apply:blocked-recall",
                    &serde_json::to_vec(&blocked_batch).unwrap(),
                )
                .unwrap(),
            &core
                .vault
                .seal("one", "received-cursor", &blocked_batch.cursor)
                .unwrap(),
        )
        .unwrap();
    store.block_sync("one", "blocked-recall").unwrap();

    // Simulate later messages continuing to sync after the blocked batch.
    let later_cmd = add(1, "peer", OWN, b"Later synced message", 126, 120);
    let later_batch = SyncBatch {
        code: 0,
        flags: 0,
        cursor: p::uint(1, 60),
        commands: vec![later_cmd.clone()],
        continuation: false,
    };
    store
        .stage_sync(
            "one",
            "later-synced",
            &core
                .vault
                .seal(
                    "one",
                    "apply:later-synced",
                    &serde_json::to_vec(&later_batch).unwrap(),
                )
                .unwrap(),
            &core
                .vault
                .seal("one", "received-cursor", &later_batch.cursor)
                .unwrap(),
        )
        .unwrap();
    core.apply_sync_command("one", &later_cmd, "projected:later-synced:0", "live")
        .unwrap();
    store.finish_sync("one", "later-synced").unwrap();

    assert_eq!(store.blocked_sync_count("one").unwrap(), 1);
    assert!(store.pending_cursor_projection("one").unwrap());
    assert_eq!(recall_count(store), 0);
    assert_eq!(
        core.message("one", &group_id).unwrap()["body"],
        "OriginalSecret group text"
    );
    assert_eq!(
        core.message("one", &direct_id).unwrap()["body"],
        "OriginalSecret direct text"
    );

    (group_id, direct_id, group_notice, direct_notice)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn already_blocked_recall_batch_recovers_automatically_on_restart() {
    let (temporary, store, core) = fixture();
    let (group_id, direct_id, group_notice, direct_notice) =
        seed_blocked_recall_state(&core, &store);
    let commits_before_restart = committed_count(&store);

    // Simulate stopping the old daemon and starting a fresh upgraded process on the same data dir.
    drop(core);
    drop(store);
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    let core = Core::new(store.clone(), None).unwrap();
    core.configure_profile_format_key(&[9; 16]).unwrap();

    // `Core::start_workers` runs `spawn_media_storage_maintenance`, which runs
    // `retry_blocked_projection` once per account at startup.
    core.spawn_media_storage_maintenance().unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    // The saved position is published after the last batch finishes.
    while store.blocked_sync_count("one").unwrap() > 0
        || store.pending_sync_count("one").unwrap() > 0
        || store.pending_cursor_projection("one").unwrap()
    {
        assert!(
            std::time::Instant::now() < deadline,
            "blocked recall batch did not recover on startup"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    core.shutdown();

    assert_eq!(store.blocked_sync_count("one").unwrap(), 0);
    assert_eq!(store.pending_sync_count("one").unwrap(), 0);
    assert!(!store.pending_cursor_projection("one").unwrap());
    assert!(store.runtime("one", "projected-cursor").unwrap().is_some());
    assert_eq!(recall_count(&store), 2);
    assert_eq!(committed_count(&store), commits_before_restart);

    assert_recalled_without_original(
        &core,
        GROUP,
        &group_id,
        "OriginalSecret group text",
        group_notice,
        true,
    );
    assert_recalled_without_original(
        &core,
        "peer",
        &direct_id,
        "OriginalSecret direct text",
        direct_notice,
        false,
    );
    let peer_items = core.messages("one", "peer", Some(50), None).unwrap()["items"]
        .as_array()
        .unwrap()
        .clone();
    assert!(peer_items
        .iter()
        .any(|item| item["serverId"] == "126" && item["body"] == "Later synced message"));
}

#[test]
fn already_blocked_recall_batch_recovers_via_offline_recover_projection() {
    let (temporary, store, core) = fixture();
    let (group_id, direct_id, group_notice, direct_notice) =
        seed_blocked_recall_state(&core, &store);

    drop(core);
    drop(store);
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    let core = Core::new(store.clone(), None).unwrap();
    core.configure_profile_format_key(&[9; 16]).unwrap();

    let result = core.recover_projection("one").unwrap();
    assert_eq!(result["pendingBatches"], 0);
    assert_eq!(result["heldBatches"].as_array().unwrap().len(), 0);
    assert_eq!(store.blocked_sync_count("one").unwrap(), 0);
    assert!(!store.pending_cursor_projection("one").unwrap());
    assert_eq!(recall_count(&store), 2);

    assert_recalled_without_original(
        &core,
        GROUP,
        &group_id,
        "OriginalSecret group text",
        group_notice,
        true,
    );
    assert_recalled_without_original(
        &core,
        "peer",
        &direct_id,
        "OriginalSecret direct text",
        direct_notice,
        false,
    );
}

#[test]
fn outgoing_quote_of_reply_with_del_in_title_still_resolves() {
    let (_temporary, _store, core) = fixture();
    let reply_xml = "<msg><appmsg><type>57</type><title>Hi \u{7f}Ann</title>\
                     <refermsg><type>1</type><svrid>10</svrid><content>Base</content></refermsg>\
                     </appmsg></msg>";
    core.apply_sync_command(
        "one",
        &add(49, "peer", OWN, reply_xml.as_bytes(), 200, 100),
        "quote-source",
        "live",
    )
    .unwrap();
    let id = core.messages("one", "peer", Some(10), None).unwrap()["items"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let target = crate::QuoteSendReference {
        message_id: Some(id),
        server_id: Some("200".into()),
        partial: None,
    };
    let resolved = core
        .resolve_quote("one", "peer", "Follow-up", &target, OWN)
        .unwrap();
    assert!(resolved.xml.contains("Follow-up"));
}
