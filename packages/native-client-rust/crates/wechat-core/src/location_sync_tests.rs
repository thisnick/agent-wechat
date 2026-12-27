//! Incoming location messages in a sync batch: text a pin may hold, pins this build can't read,
//! and batches an earlier version left blocked by either.
use crate::{
    runtime::sync_projection::encrypted_roundtrip::{add, state},
    Core,
};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use wechat_protocol::{
    protobuf as p,
    wire::{SyncBatch, SyncCommand},
};
use wechat_store::Store;

const OWN: &str = "synthetic_self";
const GROUP: &str = "room@chatroom";
const LATER: &str = "Later ordinary text";

fn fixture() -> (tempfile::TempDir, Arc<Store>, Arc<Core>) {
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store.clone(), None).unwrap();
    core.test_managed_profile("one", &state()).unwrap();
    (temporary, store, core)
}

/// Written by hand from the attributes of pins phones send, not by our writer.
fn pin(name: &str, address: &str) -> String {
    format!(
        "<msg>\n\t<location x=\"12.5\" y=\"-45.25\" scale=\"15\" label=\"{address}\" \
         poiname=\"{name}\" maptype=\"0\" poiid=\"example-poi\"/>\n</msg>"
    )
}

/// Save a batch as received, before any of it is applied.
fn stage(core: &Core, store: &Store, id: &str, commands: Vec<SyncCommand>) {
    let batch = SyncBatch {
        code: 0,
        flags: 0,
        cursor: p::uint(1, 50),
        commands,
        continuation: false,
    };
    let batch_bytes = serde_json::to_vec(&batch).unwrap();
    let seal = |key: &str, bytes: &[u8]| core.vault.seal("one", key, bytes).unwrap();
    store
        .stage_sync(
            "one",
            id,
            &seal(&format!("apply:{id}"), &batch_bytes),
            &seal("received-cursor", &batch.cursor),
        )
        .unwrap();
}

fn committed(store: &Store) -> usize {
    let events = store.events("one", 0, 200).unwrap();
    events
        .iter()
        .filter(|event| event.kind == "message.committed")
        .count()
}

fn shown(core: &Core, thread: &str, server_id: &str) -> Value {
    let page = core.messages("one", thread, Some(50), None).unwrap();
    page["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["serverId"] == server_id)
        .unwrap_or_else(|| panic!("message {server_id} was not saved"))
        .clone()
}

fn stored_content(core: &Core, message: &Value) -> String {
    let source = crate::source_message_id(message["id"].as_str().unwrap()).unwrap();
    let reader = core.profile_reader("one").unwrap();
    let row = reader.message(&source, Some(OWN)).unwrap();
    assert_eq!(row.local_type, "48");
    row.content.text.unwrap()
}

fn assert_nothing_held(store: &Store) {
    assert_eq!(store.pending_sync_count("one").unwrap(), 0);
    assert_eq!(store.blocked_sync_count("one").unwrap(), 0);
    assert!(!store.pending_cursor_projection("one").unwrap());
    assert!(store.runtime("one", "projected-cursor").unwrap().is_some());
}

fn assert_unreadable(core: &Core, thread: &str, server_id: &str, content: &str) {
    let message = shown(core, thread, server_id);
    assert_eq!(message["type"], 48);
    assert!(message["location"].is_null() && message["body"].is_null());
    assert_eq!(stored_content(core, &message), content);
}

#[test]
fn place_text_keeps_every_character_xml_allows() {
    // As written in the message, and as read from it.
    let cases = [
        ("\u{7f}", "\u{7f}"),
        ("\u{80}", "\u{80}"),
        ("\u{85}", "\u{85}"),
        ("\u{9f}", "\u{9f}"),
        ("&#x7F;", "\u{7f}"),
        ("&#9;", "\t"),
        ("&#10;", "\n"),
        ("&#13;&#10;", "\r\n"),
        // XML reads a line break typed into an attribute as a space.
        ("\n", " "),
    ];
    for thread in ["peer", GROUP] {
        let (_temporary, store, core) = fixture();
        let mut commands = Vec::new();
        let mut contents = Vec::new();
        for (index, (written, _)) in cases.iter().enumerate() {
            let xml = pin(&format!("Example{written}park"), &format!("1{written}Main"));
            let content = if thread == GROUP {
                format!("member:\n{xml}")
            } else {
                xml
            };
            let number = index as u32;
            commands.push(add(
                48,
                thread,
                OWN,
                content.as_bytes(),
                u64::from(40 + number),
                100 + number,
            ));
            contents.push(content);
        }
        stage(&core, &store, "places", commands);
        let result = core.recover_projection("one").unwrap();
        assert_eq!(result["pendingCommands"], 0, "{result}");
        assert_nothing_held(&store);
        assert_eq!(committed(&store), cases.len());
        for (index, (_, read)) in cases.iter().enumerate() {
            let message = shown(&core, thread, &(40 + index).to_string());
            let place = &message["location"];
            assert_eq!(place["name"], format!("Example{read}park"));
            assert_eq!(place["address"], format!("1{read}Main"));
            assert_eq!(place["latitude"], 12.5);
            assert_eq!(place["poiId"], "example-poi");
            assert_eq!(stored_content(&core, &message), contents[index]);
        }
    }
}

#[test]
fn an_unreadable_location_is_saved_as_received_and_shown_without_details() {
    let good = pin("Example park", "1 Main");
    let unreadable = [
        good.replace("12.5", "NaN"),
        good.replace("12.5", "91"),
        good.replace("x=\"12.5\" ", ""),
        good.replace("example-poi", "example\u{7f}poi"),
        // Characters XML 1.0 doesn't allow, so the whole text isn't XML.
        good.replace("park", "&#1;park"),
        good.replace("park", "\u{1}park"),
        good.replace("park", "\u{ffff}park"),
        "<msg><unknownshape/></msg>".into(),
        "not xml".into(),
        String::new(),
    ];
    let (_temporary, store, core) = fixture();
    let mut commands = Vec::new();
    for (index, content) in unreadable.iter().enumerate() {
        let number = index as u32;
        commands.push(add(
            48,
            "peer",
            OWN,
            content.as_bytes(),
            u64::from(40 + number),
            100 + number,
        ));
    }
    let in_group = format!("member:\n{}", unreadable[0]);
    commands.push(add(48, GROUP, OWN, in_group.as_bytes(), 60, 120));
    // Sent from the account's own phone.
    commands.push(add(48, OWN, "peer", unreadable[0].as_bytes(), 61, 121));
    commands.push(add(1, "peer", OWN, LATER.as_bytes(), 62, 122));
    let saved = commands.len();
    let repeated = commands[0].clone();
    stage(&core, &store, "unreadable", commands);
    let result = core.recover_projection("one").unwrap();
    assert_eq!(result["pendingCommands"], 0, "{result}");
    assert_nothing_held(&store);
    assert_eq!(committed(&store), saved);
    for (index, content) in unreadable.iter().enumerate() {
        assert_unreadable(&core, "peer", &(40 + index).to_string(), content);
    }
    assert_unreadable(&core, GROUP, "60", &in_group);
    assert_eq!(shown(&core, GROUP, "60")["senderId"], "member");
    assert_unreadable(&core, "peer", "61", &unreadable[0]);
    assert_eq!(shown(&core, "peer", "61")["direction"], "outgoing");
    assert_eq!(shown(&core, "peer", "62")["body"], LATER);

    // The same message delivered again is the message already saved.
    stage(&core, &store, "again", vec![repeated]);
    core.recover_projection("one").unwrap();
    assert_nothing_held(&store);
    assert_eq!(committed(&store), saved);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_batch_blocked_by_a_location_recovers_on_restart() {
    let (temporary, store, core) = fixture();
    let multiline = pin("Example&#10;park", "1\u{7f}Main");
    let invalid = "<msg><location x='NaN' y='1'/></msg>";
    // What an earlier version left behind: it applied the text on either side of the locations
    // and a whole later batch, and kept this batch as blocked.
    let commands = vec![
        add(1, "peer", OWN, b"Earlier text", 41, 101),
        add(48, "peer", OWN, multiline.as_bytes(), 42, 102),
        add(48, "peer", OWN, invalid.as_bytes(), 43, 103),
        add(1, "peer", OWN, LATER.as_bytes(), 44, 104),
    ];
    for index in [0, 3] {
        let receipt = format!("projected:held:{index}");
        core.apply_sync_command("one", &commands[index], &receipt, "live")
            .unwrap();
    }
    stage(&core, &store, "held", commands);
    store.block_sync("one", "held").unwrap();
    let next = add(1, "peer", OWN, b"Next batch", 45, 105);
    core.apply_sync_command("one", &next, "projected:next:0", "live")
        .unwrap();
    stage(&core, &store, "next", vec![next]);
    store.finish_sync("one", "next").unwrap();
    assert_eq!(store.blocked_sync_count("one").unwrap(), 1);
    assert!(store.pending_cursor_projection("one").unwrap());
    assert_eq!(committed(&store), 3);

    drop(core);
    drop(store);
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    let core = Core::new(store.clone(), None).unwrap();
    core.configure_profile_format_key(&[9; 16]).unwrap();
    // The task the daemon starts with; it retries blocked batches once.
    core.spawn_media_storage_maintenance().unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    // The saved position is published after the last batch finishes.
    while store.pending_sync_count("one").unwrap() > 0
        || store.pending_cursor_projection("one").unwrap()
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the blocked batch did not recover on startup"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    core.shutdown();
    assert_nothing_held(&store);
    assert_eq!(committed(&store), 5);
    let message = shown(&core, "peer", "42");
    assert_eq!(message["location"]["name"], "Example\npark");
    assert_eq!(message["location"]["address"], "1\u{7f}Main");
    assert_eq!(stored_content(&core, &message), multiline);
    assert_unreadable(&core, "peer", "43", invalid);
    assert_eq!(shown(&core, "peer", "45")["body"], "Next batch");
}

#[test]
fn a_received_place_with_line_breaks_can_be_quoted() {
    let (_temporary, _store, core) = fixture();
    let content = pin("Example&#10;park", "1&#9;Main");
    let command = add(48, "peer", OWN, content.as_bytes(), 42, 100);
    core.apply_sync_command("one", &command, "quoted", "live")
        .unwrap();
    let target = crate::QuoteSendReference {
        message_id: Some(shown(&core, "peer", "42")["id"].as_str().unwrap().into()),
        server_id: Some("42".into()),
        partial: None,
    };
    let resolved = core
        .resolve_quote("one", "peer", "Meet here", &target, OWN)
        .unwrap();
    assert!(resolved.xml.contains("Meet here"));
}
