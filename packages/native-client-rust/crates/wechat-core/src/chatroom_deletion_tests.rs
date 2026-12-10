use super::*;
use wechat_protocol::{
    contact_sync::ContactSyncBatch,
    protobuf as p,
    wire::{SyncBatch, SyncCommand},
};

// Hand-encoded from the documented `DelContact` protobuf layout (not produced
// by our own encoder):
//   {1: {1: "123456@chatroom"}, 2: 0, 3: 0}
const DEL_CHATROOM_WIRE: &[u8] = b"\x0a\x11\x0a\x0f123456@chatroom\x10\x00\x18\x00";
//   {1: {1: "null_flag_peer"}}
const DEL_NULL_FLAG_PEER_WIRE: &[u8] = b"\x0a\x10\x0a\x0enull_flag_peer";
const ROOM: &str = "123456@chatroom";

fn fixture() -> (tempfile::TempDir, Arc<Store>, Arc<Core>, String) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&dir.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store.clone(), None).unwrap();
    let mut state = crate::runtime::tests::state();
    let own = state.own_username.clone();
    state.database_password = vec![42; 32];
    state.auto_auth_key =
        p::message(&[p::bytes(1, &p::buffer(b"a")), p::bytes(2, &p::buffer(b"b"))]).unwrap();
    state.key_info = vec![4; 180];
    core.test_managed_profile("one", &state).unwrap();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    for name in [own.as_str(), "peer"] {
        wechat_profile::apply_contact_patch(
            &location,
            &keys,
            &wechat_profile::ContactProjection {
                username: name.into(),
                fields: RawFields::from([(
                    "nick_name".into(),
                    wechat_profile::SqlValue::Text(name.into()),
                )]),
            },
            &core.write_options("one", &format!("seed-{name}")).unwrap(),
        )
        .unwrap();
    }
    (dir, store, core, own)
}

fn seed_room_contact(
    core: &Core,
    room: &str,
    is_in_chat_room: Option<i64>,
    flag: Option<i64>,
    local_type: i64,
) {
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let mut fields = RawFields::from([
        (
            "nick_name".into(),
            wechat_profile::SqlValue::Text("Test Room".into()),
        ),
        (
            "remark".into(),
            wechat_profile::SqlValue::Text("Ops".into()),
        ),
        (
            "local_type".into(),
            wechat_profile::SqlValue::Integer(local_type.to_string()),
        ),
        (
            "delete_flag".into(),
            wechat_profile::SqlValue::Integer("0".into()),
        ),
        (
            "chat_room_notify".into(),
            wechat_profile::SqlValue::Integer("0".into()),
        ),
    ]);
    if let Some(flag) = flag {
        fields.insert(
            "flag".into(),
            wechat_profile::SqlValue::Integer(flag.to_string()),
        );
    }
    if let Some(in_room) = is_in_chat_room {
        fields.insert(
            "is_in_chat_room".into(),
            wechat_profile::SqlValue::Integer(in_room.to_string()),
        );
    }
    wechat_profile::apply_contact_patch(
        &location,
        &keys,
        &wechat_profile::ContactProjection {
            username: room.into(),
            fields,
        },
        &core.write_options("one", &format!("seed-{room}")).unwrap(),
    )
    .unwrap();
}

fn seed_chatroom_row(core: &Core, room: &str, members: &[&str]) {
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let opts = core
        .write_options("one", &format!("seed-group-{room}"))
        .unwrap();
    wechat_profile::apply_group_patch(
        &location,
        &keys,
        &wechat_profile::GroupProjection {
            username: room.into(),
            fields: RawFields::from([(
                "owner".into(),
                wechat_profile::SqlValue::Text("peer".into()),
            )]),
            detail_fields: Some(RawFields::from([
                (
                    "username_".into(),
                    wechat_profile::SqlValue::Text(room.into()),
                ),
                (
                    "announcement_".into(),
                    wechat_profile::SqlValue::Text("Keep me".into()),
                ),
            ])),
            members: members.iter().map(|m| (*m).to_owned()).collect(),
            complete_roster: false,
        },
        &opts,
    )
    .unwrap();
    wechat_profile::apply_native_roster_patch(
        &location,
        &keys,
        &wechat_profile::NativeRosterPatch {
            username: room.into(),
            members: members
                .iter()
                .map(|m| wechat_profile::NativeMemberPatch {
                    username: (*m).to_owned(),
                    display: wechat_profile::NativeFieldPatch::Keep,
                    flags: wechat_profile::NativeFieldPatch::Keep,
                    opaque: wechat_profile::NativeFieldPatch::Keep,
                })
                .collect(),
            complete_roster: true,
            administrator_ids: None,
        },
        &opts,
    )
    .unwrap();
}

fn contact_cursor(value: u64) -> Vec<u8> {
    p::bytes(
        1,
        &p::message(&[p::uint(1, 11), p::uint(2, value)]).unwrap(),
    )
}

fn message_cursor(value: u64) -> Vec<u8> {
    p::message(&[
        p::uint(1, 1),
        p::bytes(2, &p::message(&[p::uint(1, 2), p::uint(2, value)]).unwrap()),
    ])
    .unwrap()
}

fn del_chatroom_command() -> SyncCommand {
    SyncCommand {
        id: 4,
        payload: DEL_CHATROOM_WIRE.to_vec(),
    }
}

fn assert_runtime_clean(dir: &tempfile::TempDir) {
    let db = rusqlite::Connection::open(dir.path().join("data/accounts/one/agent/control.sqlite"))
        .unwrap();
    let audit = wechat_store::audit_runtime(&db).unwrap();
    assert_eq!(
        (
            audit.unknown_rows,
            audit.malformed_rows,
            audit.oversized_rows
        ),
        (0, 0, 0)
    );
}

#[test]
fn chatroom_delete_contact_applies_official_leave_writeback_with_hand_encoded_wire_bytes() {
    let (dir, store, core, own) = fixture();
    let initial_flag = 3 | 0x200 | 0x800;
    seed_room_contact(&core, ROOM, Some(1), Some(initial_flag), 3);
    seed_chatroom_row(&core, ROOM, &[own.as_str(), "peer"]);

    core.commit_sync_batch(
        "one",
        SyncBatch {
            code: 0,
            flags: 0,
            cursor: message_cursor(42),
            commands: vec![del_chatroom_command()],
            continuation: false,
        },
    )
    .unwrap();

    assert_eq!(store.pending_sync_count("one").unwrap(), 0);
    assert!(!store.pending_cursor_projection("one").unwrap());

    let reader = core.profile_reader("one").unwrap();
    let contact = reader.contact(ROOM).unwrap();
    assert_eq!(
        contact.raw_fields.get("is_in_chat_room"),
        Some(&wechat_profile::SqlValue::Integer("2".into()))
    );
    assert_eq!(
        contact.raw_fields.get("flag"),
        Some(&wechat_profile::SqlValue::Integer(
            (initial_flag & !1).to_string()
        ))
    );
    assert_eq!(
        contact.raw_fields.get("local_type"),
        Some(&wechat_profile::SqlValue::Integer("2".into()))
    );
    assert_eq!(
        contact.raw_fields.get("delete_flag"),
        Some(&wechat_profile::SqlValue::Integer("0".into()))
    );
    assert_eq!(contact.nickname.as_deref(), Some("Test Room"));
    assert_eq!(contact.remark.as_deref(), Some("Ops"));
    let members = reader
        .group_members(ROOM, &wechat_profile::ListQuery::default())
        .unwrap();
    assert_eq!(
        members
            .items
            .iter()
            .map(|m| m.username.as_str())
            .collect::<Vec<_>>(),
        ["peer"]
    );

    let events = store.events("one", 0, 100).unwrap();
    assert!(events.iter().any(|e| {
        e.kind == "contact.updated"
            && e.data["contactId"] == ROOM
            && e.data["relationship"] == "removed"
    }));
    assert!(events.iter().any(|e| {
        e.kind == "group.updated"
            && e.data["groupId"] == ROOM
            && e.data["source"] == "remote_sync"
            && e.data["profileProjection"] == "complete"
    }));
    assert_runtime_clean(&dir);
}

#[test]
fn chatroom_delete_contact_without_chat_room_row_updates_contact_cleanly() {
    let (_dir, store, core, _own) = fixture();
    seed_room_contact(&core, ROOM, Some(1), Some(3), 3);

    core.commit_sync_batch(
        "one",
        SyncBatch {
            code: 0,
            flags: 0,
            cursor: message_cursor(50),
            commands: vec![del_chatroom_command()],
            continuation: false,
        },
    )
    .unwrap();

    assert_eq!(store.pending_sync_count("one").unwrap(), 0);
    let contact = core.profile_reader("one").unwrap().contact(ROOM).unwrap();
    assert_eq!(
        contact.raw_fields.get("is_in_chat_room"),
        Some(&wechat_profile::SqlValue::Integer("2".into()))
    );
    assert_eq!(
        contact.raw_fields.get("flag"),
        Some(&wechat_profile::SqlValue::Integer("2".into()))
    );
    assert_eq!(
        contact.raw_fields.get("local_type"),
        Some(&wechat_profile::SqlValue::Integer("2".into()))
    );
}

#[test]
fn chatroom_delete_contact_is_noop_when_already_left() {
    let (_dir, store, core, _own) = fixture();
    seed_room_contact(&core, ROOM, Some(2), Some(3), 3);
    core.commit_sync_batch(
        "one",
        SyncBatch {
            code: 0,
            flags: 0,
            cursor: message_cursor(60),
            commands: vec![del_chatroom_command()],
            continuation: false,
        },
    )
    .unwrap();
    assert_eq!(store.pending_sync_count("one").unwrap(), 0);
    let contact = core.profile_reader("one").unwrap().contact(ROOM).unwrap();
    assert_eq!(
        contact.raw_fields.get("flag"),
        Some(&wechat_profile::SqlValue::Integer("3".into()))
    );
    assert_eq!(
        contact.raw_fields.get("local_type"),
        Some(&wechat_profile::SqlValue::Integer("3".into()))
    );
    assert!(store
        .events("one", 0, 100)
        .unwrap()
        .iter()
        .all(|e| e.kind != "contact.updated" && e.kind != "group.updated"));
    assert_eq!(
        core.sync_counts().get(&crate::SyncWork::ControlObserved {
            projection: crate::ControlProjection::NoChange,
            classification: "delete_contact_chatroom_inactive",
        }),
        Some(&1)
    );
}

#[test]
fn chatroom_delete_contact_falls_back_to_roster_when_membership_flag_is_unset() {
    // is_in_chat_room == 0 with chat_room row lacking own -> no-op.
    let (_dir, store, core, _own) = fixture();
    seed_room_contact(&core, ROOM, Some(0), Some(3), 3);
    seed_chatroom_row(&core, ROOM, &["peer"]);
    core.commit_sync_batch(
        "one",
        SyncBatch {
            code: 0,
            flags: 0,
            cursor: message_cursor(61),
            commands: vec![del_chatroom_command()],
            continuation: false,
        },
    )
    .unwrap();
    assert_eq!(store.pending_sync_count("one").unwrap(), 0);
    let contact = core.profile_reader("one").unwrap().contact(ROOM).unwrap();
    assert_eq!(
        contact.raw_fields.get("is_in_chat_room"),
        Some(&wechat_profile::SqlValue::Integer("0".into()))
    );
    assert_eq!(
        contact.raw_fields.get("flag"),
        Some(&wechat_profile::SqlValue::Integer("3".into()))
    );

    // is_in_chat_room IS NULL with chat_room row containing own -> applies leave write.
    let (_dir, store, core, own) = fixture();
    seed_room_contact(&core, ROOM, None, Some(3), 3);
    seed_chatroom_row(&core, ROOM, &[own.as_str(), "peer"]);
    core.commit_sync_batch(
        "one",
        SyncBatch {
            code: 0,
            flags: 0,
            cursor: message_cursor(62),
            commands: vec![del_chatroom_command()],
            continuation: false,
        },
    )
    .unwrap();
    assert_eq!(store.pending_sync_count("one").unwrap(), 0);
    let reader = core.profile_reader("one").unwrap();
    let contact = reader.contact(ROOM).unwrap();
    assert_eq!(
        contact.raw_fields.get("is_in_chat_room"),
        Some(&wechat_profile::SqlValue::Integer("2".into()))
    );
    assert_eq!(
        contact.raw_fields.get("flag"),
        Some(&wechat_profile::SqlValue::Integer("2".into()))
    );
    let members = reader
        .group_members(ROOM, &wechat_profile::ListQuery::default())
        .unwrap();
    assert_eq!(
        members
            .items
            .iter()
            .map(|m| m.username.as_str())
            .collect::<Vec<_>>(),
        ["peer"]
    );

    // is_in_chat_room == 0 with no chat_room row -> treated as active and updated.
    let (_dir, store, core, _own) = fixture();
    seed_room_contact(&core, ROOM, Some(0), Some(3), 3);
    core.commit_sync_batch(
        "one",
        SyncBatch {
            code: 0,
            flags: 0,
            cursor: message_cursor(63),
            commands: vec![del_chatroom_command()],
            continuation: false,
        },
    )
    .unwrap();
    assert_eq!(store.pending_sync_count("one").unwrap(), 0);
    let contact = core.profile_reader("one").unwrap().contact(ROOM).unwrap();
    assert_eq!(
        contact.raw_fields.get("is_in_chat_room"),
        Some(&wechat_profile::SqlValue::Integer("2".into()))
    );

    // Absent @chatroom -> delete_contact_absent no-op.
    let (_dir, store, core, _own) = fixture();
    core.commit_sync_batch(
        "one",
        SyncBatch {
            code: 0,
            flags: 0,
            cursor: message_cursor(64),
            commands: vec![del_chatroom_command()],
            continuation: false,
        },
    )
    .unwrap();
    assert_eq!(store.pending_sync_count("one").unwrap(), 0);
    assert_eq!(
        core.sync_counts().get(&crate::SyncWork::ControlObserved {
            projection: crate::ControlProjection::NoChange,
            classification: "delete_contact_absent",
        }),
        Some(&1)
    );
}

fn seed_pre_upgrade_blocked_batches(core: &Core, store: &Store, own: &str) {
    seed_room_contact(core, ROOM, Some(1), Some(3), 3);
    seed_chatroom_row(core, ROOM, &[own, "peer"]);

    let contact_batch = ContactSyncBatch {
        cursor: contact_cursor(10),
        continuation: vec![0],
        commands: vec![del_chatroom_command()],
        raw: vec![10],
    };
    let contact_raw = serde_json::to_vec(&contact_batch).unwrap();
    let contact_id = "contact:pre-upgrade-blocked";
    store
        .stage_contact_sync(
            "one",
            contact_id,
            &core
                .vault
                .seal("one", &format!("apply:{contact_id}"), &contact_raw)
                .unwrap(),
            &core
                .vault
                .seal("one", "contact-received-cursor", &contact_batch.cursor)
                .unwrap(),
        )
        .unwrap();
    store.block_sync("one", contact_id).unwrap();

    let message_batch = SyncBatch {
        code: 0,
        flags: 0,
        cursor: message_cursor(99),
        commands: vec![del_chatroom_command()],
        continuation: false,
    };
    let message_raw = serde_json::to_vec(&message_batch).unwrap();
    let message_id = "message:pre-upgrade-blocked";
    store
        .stage_sync(
            "one",
            message_id,
            &core
                .vault
                .seal("one", &format!("apply:{message_id}"), &message_raw)
                .unwrap(),
            &core
                .vault
                .seal("one", "received-cursor", &message_batch.cursor)
                .unwrap(),
        )
        .unwrap();
    store.block_sync("one", message_id).unwrap();

    assert_eq!(store.pending_sync_count("one").unwrap(), 2);
    assert_eq!(store.blocked_sync_count("one").unwrap(), 2);
    assert_eq!(store.pending_contact_sync_count("one").unwrap(), 1);
    assert!(store.pending_cursor_projection("one").unwrap());
}

#[test]
fn already_blocked_contact_and_message_batches_clear_and_publish_both_checkpoints_on_recover() {
    let (_dir, store, core, own) = fixture();
    seed_pre_upgrade_blocked_batches(&core, &store, &own);

    let result = core.recover_projection("one").unwrap();
    assert_eq!(result["pendingBatches"], 0);
    assert_eq!(result["heldBatches"].as_array().unwrap().len(), 0);
    assert_eq!(store.pending_sync_count("one").unwrap(), 0);
    assert_eq!(store.blocked_sync_count("one").unwrap(), 0);
    assert_eq!(store.pending_contact_sync_count("one").unwrap(), 0);
    assert!(!store.pending_cursor_projection("one").unwrap());
    assert!(store
        .runtime("one", "contact-projected-cursor")
        .unwrap()
        .is_some());
    assert!(store.runtime("one", "projected-cursor").unwrap().is_some());
    assert_eq!(
        core.profile_contact_cursor("one").unwrap(),
        contact_cursor(10)
    );

    let contact = core.profile_reader("one").unwrap().contact(ROOM).unwrap();
    assert_eq!(
        contact.raw_fields.get("is_in_chat_room"),
        Some(&wechat_profile::SqlValue::Integer("2".into()))
    );
    assert_eq!(
        contact.raw_fields.get("flag"),
        Some(&wechat_profile::SqlValue::Integer("2".into()))
    );
    assert_eq!(
        contact.raw_fields.get("local_type"),
        Some(&wechat_profile::SqlValue::Integer("2".into()))
    );
}

#[tokio::test]
async fn already_blocked_batches_clear_and_publish_both_checkpoints_on_startup_retry() {
    let (_dir, store, core, own) = fixture();
    seed_pre_upgrade_blocked_batches(&core, &store, &own);

    // Intentionally leave `desired` unset (offline startup before push connects)
    // to confirm startup recovery publishes both checkpoints without a live push fence.
    core.retry_blocked_projection("one").await;

    assert_eq!(store.pending_sync_count("one").unwrap(), 0);
    assert_eq!(store.blocked_sync_count("one").unwrap(), 0);
    assert_eq!(store.pending_contact_sync_count("one").unwrap(), 0);
    assert!(!store.pending_cursor_projection("one").unwrap());
    assert!(store
        .runtime("one", "contact-projected-cursor")
        .unwrap()
        .is_some());
    assert!(store.runtime("one", "projected-cursor").unwrap().is_some());
    assert_eq!(
        core.profile_contact_cursor("one").unwrap(),
        contact_cursor(10)
    );
}

#[test]
fn chatroom_delete_contact_handles_null_and_non_member_ext_buffer_and_stub_rows() {
    let (_dir, _store, core, _own) = fixture();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let opts = core.write_options("one", "seed-sql-only").unwrap();
    // Case 1: ext_buffer is NULL and chatroom_member has only peer -> no-op.
    seed_room_contact(&core, ROOM, Some(0), Some(3), 3);
    wechat_profile::apply_group_patch(
        &location,
        &keys,
        &wechat_profile::GroupProjection {
            username: ROOM.into(),
            fields: RawFields::new(),
            detail_fields: None,
            members: vec!["peer".into()],
            complete_roster: false,
        },
        &opts,
    )
    .unwrap();
    core.commit_sync_batch(
        "one",
        SyncBatch {
            code: 0,
            flags: 0,
            cursor: message_cursor(80),
            commands: vec![del_chatroom_command()],
            continuation: false,
        },
    )
    .unwrap();
    assert_eq!(
        core.profile_reader("one")
            .unwrap()
            .contact(ROOM)
            .unwrap()
            .raw_fields
            .get("is_in_chat_room"),
        Some(&wechat_profile::SqlValue::Integer("0".into()))
    );

    // Case 2: non-member-only ext_buffer falls back to chatroom_member (own present -> applies).
    let (_dir, store, core, own2) = fixture();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let opts = core.write_options("one", "seed-non-member-ext").unwrap();
    seed_room_contact(&core, ROOM, Some(0), Some(3), 3);
    wechat_profile::apply_group_patch(
        &location,
        &keys,
        &wechat_profile::GroupProjection {
            username: ROOM.into(),
            fields: RawFields::from([(
                "ext_buffer".into(),
                wechat_profile::SqlValue::Blob(STANDARD.encode([0x2au8, 0x03, 9, 8, 7])),
            )]),
            detail_fields: None,
            members: vec![own2.clone(), "peer".into()],
            complete_roster: false,
        },
        &opts,
    )
    .unwrap();
    core.commit_sync_batch(
        "one",
        SyncBatch {
            code: 0,
            flags: 0,
            cursor: message_cursor(81),
            commands: vec![del_chatroom_command()],
            continuation: false,
        },
    )
    .unwrap();
    assert_eq!(store.pending_sync_count("one").unwrap(), 0);
    assert_eq!(
        core.profile_reader("one")
            .unwrap()
            .contact(ROOM)
            .unwrap()
            .raw_fields
            .get("is_in_chat_room"),
        Some(&wechat_profile::SqlValue::Integer("2".into()))
    );

    // Case 3: unhydrated catalog stub (ext_buffer NULL, 0 chatroom_member rows) -> applies.
    let (_dir, _store, core, _own) = fixture();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let opts = core.write_options("one", "seed-stub").unwrap();
    seed_room_contact(&core, ROOM, Some(0), Some(3), 3);
    wechat_profile::apply_group_patch(
        &location,
        &keys,
        &wechat_profile::GroupProjection {
            username: ROOM.into(),
            fields: RawFields::new(),
            detail_fields: None,
            members: vec![],
            complete_roster: false,
        },
        &opts,
    )
    .unwrap();
    core.commit_sync_batch(
        "one",
        SyncBatch {
            code: 0,
            flags: 0,
            cursor: message_cursor(82),
            commands: vec![del_chatroom_command()],
            continuation: false,
        },
    )
    .unwrap();
    assert_eq!(
        core.profile_reader("one")
            .unwrap()
            .contact(ROOM)
            .unwrap()
            .raw_fields
            .get("is_in_chat_room"),
        Some(&wechat_profile::SqlValue::Integer("2".into()))
    );
}

#[test]
fn chatroom_delete_crash_after_profile_write_still_emits_events_and_revision_on_replay() {
    let (dir, store, core, _own) = fixture();
    // Simulate a crash right after `apply_native_group_edit` committed
    // `is_in_chat_room = 2`, before `mark_group_revision`, events, or `receipt`.
    seed_room_contact(&core, ROOM, Some(2), Some(2), 2);
    seed_chatroom_row(&core, ROOM, &["peer"]);
    let receipt = "projected:crash-batch:0";
    store
        .put_runtime("one", &format!("{receipt}:chatroom-leave"), b"1")
        .unwrap();
    let command = del_chatroom_command();
    let step = SyncStep {
        account: "one",
        command: &command,
        receipt,
        origin: "catchup",
    };
    assert!(core.apply_received_chatroom_removal(step, ROOM).unwrap());
    assert!(store.runtime("one", receipt).unwrap().is_some());
    assert!(!store
        .runtime_prefix("one", "group-revision:", 10)
        .unwrap()
        .is_empty());
    let events = store.events("one", 0, 100).unwrap();
    assert!(events
        .iter()
        .any(|e| e.kind == "contact.updated" && e.data["contactId"] == ROOM));
    assert!(events
        .iter()
        .any(|e| e.kind == "group.updated" && e.data["groupId"] == ROOM));
    assert_runtime_clean(&dir);
}

#[test]
fn contact_only_blocked_batch_recovers_without_duplicate_message_checkpoint_write() {
    let (_dir, store, core, own) = fixture();
    seed_room_contact(&core, ROOM, Some(1), Some(3), 3);
    seed_chatroom_row(&core, ROOM, &[own.as_str(), "peer"]);
    // First project a normal message batch so the message cursor is already published.
    core.commit_sync_batch(
        "one",
        SyncBatch {
            code: 0,
            flags: 0,
            cursor: message_cursor(10),
            commands: vec![],
            continuation: false,
        },
    )
    .unwrap();
    assert!(!store.pending_cursor_projection("one").unwrap());
    let sync_before = core
        .sync_counts()
        .get(&crate::SyncWork::ProfileCheckpoint)
        .copied()
        .unwrap_or(0);

    let contact_batch = ContactSyncBatch {
        cursor: contact_cursor(25),
        continuation: vec![0],
        commands: vec![del_chatroom_command()],
        raw: vec![25],
    };
    let contact_raw = serde_json::to_vec(&contact_batch).unwrap();
    let contact_id = "contact:only-blocked";
    store
        .stage_contact_sync(
            "one",
            contact_id,
            &core
                .vault
                .seal("one", &format!("apply:{contact_id}"), &contact_raw)
                .unwrap(),
            &core
                .vault
                .seal("one", "contact-received-cursor", &contact_batch.cursor)
                .unwrap(),
        )
        .unwrap();
    store.block_sync("one", contact_id).unwrap();
    assert!(store.pending_cursor_projection("one").unwrap());

    let result = core.recover_projection("one").unwrap();
    assert_eq!(result["pendingBatches"], 0);
    assert!(!store.pending_cursor_projection("one").unwrap());
    assert_eq!(
        core.profile_contact_cursor("one").unwrap(),
        contact_cursor(25)
    );
    // Because the contact checkpoint published before `publish_profile_checkpoint`,
    // the already-projected message cursor did not re-append to `sync_key`.
    let sync_after = core
        .sync_counts()
        .get(&crate::SyncWork::ProfileCheckpoint)
        .copied()
        .unwrap_or(0);
    assert_eq!(sync_after, sync_before);
}

#[test]
fn online_recovery_respects_logout_fence_for_contact_checkpoint() {
    let (_dir, store, core, own) = fixture();
    seed_pre_upgrade_blocked_batches(&core, &store, &own);
    let fence = core.session_fence("one").unwrap();
    store
        .finish_sync("one", "contact:pre-upgrade-blocked")
        .unwrap();
    // Mark account logged out before the guarded MMKV append runs.
    store.put_runtime("one", "logged-out", b"1").unwrap();
    assert!(core
        .publish_contact_checkpoint_inner(
            "one",
            contact_sync::ContactCheckpointGuard::Session(&fence),
        )
        .is_err());
    assert!(store
        .runtime("one", "contact-projected-cursor")
        .unwrap()
        .is_none());
}

#[test]
fn direct_contact_delete_treats_sql_null_flag_as_zero() {
    let (_dir, store, core, _own) = fixture();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    // Minimal contact row inserted without a `flag` column (as `apply_message_command` does).
    wechat_profile::apply_contact_patch(
        &location,
        &keys,
        &wechat_profile::ContactProjection {
            username: "null_flag_peer".into(),
            fields: RawFields::new(),
        },
        &core.write_options("one", "seed-null-flag").unwrap(),
    )
    .unwrap();

    core.commit_sync_batch(
        "one",
        SyncBatch {
            code: 0,
            flags: 0,
            cursor: message_cursor(70),
            commands: vec![SyncCommand {
                id: 4,
                payload: DEL_NULL_FLAG_PEER_WIRE.to_vec(),
            }],
            continuation: false,
        },
    )
    .unwrap();

    assert_eq!(store.pending_sync_count("one").unwrap(), 0);
    let contact = core
        .profile_reader("one")
        .unwrap()
        .contact("null_flag_peer")
        .unwrap();
    assert_eq!(
        contact.raw_fields.get("flag"),
        Some(&wechat_profile::SqlValue::Integer("0".into()))
    );
    assert_eq!(
        contact.raw_fields.get("local_type"),
        Some(&wechat_profile::SqlValue::Integer("3".into()))
    );
}
