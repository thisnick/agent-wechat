use super::super::tests::fixture;
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::SeqCst};

const ROOM: &str = "synthetic@chatroom";

/// WeChat's current copy of the chat: a complete record with the primary
/// and secondary flags given. Counts exact lookups.
struct Snapshot {
    flag: AtomicU32,
    secondary: u32,
    lookups: AtomicUsize,
}
impl Snapshot {
    fn new(flag: u32, secondary: u32) -> Arc<Self> {
        Arc::new(Self {
            flag: flag.into(),
            secondary,
            lookups: 0.into(),
        })
    }
}
impl crate::upstream::Upstream for Snapshot {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn lookup_contacts_raw(&self, _: &mut AccountState, ids: &[String]) -> Result<Vec<u8>> {
        self.lookups.fetch_add(1, SeqCst);
        let mut fields = vec![
            p::bytes(1, &p::bytes(1, ids[0].as_bytes())),
            p::uint(7, u32::MAX.into()),
            p::uint(8, self.flag.load(SeqCst).into()),
            p::uint(82, u32::MAX.into()),
            p::uint(83, self.secondary.into()),
            p::bytes(123, b"preserve unknown"),
        ];
        for n in [2, 3, 4, 10, 11, 12] {
            fields.push(p::bytes(n, &p::bytes(1, b"")));
        }
        for n in [5, 9, 13, 14] {
            fields.push(p::uint(n, 0));
        }
        fields.push(p::bytes(6, &p::buffer(b"")));
        p::message(&[
            p::bytes(1, &p::int32(1, 0)),
            p::uint(2, 1),
            p::bytes(3, &p::message(&fields)?),
            p::uint(4, 0),
        ])
    }
}

fn use_upstream(core: &mut Arc<Core>, upstream: Arc<Snapshot>) {
    Arc::get_mut(&mut Arc::get_mut(core).unwrap().shared)
        .unwrap()
        .upstream = upstream;
}

fn oplog(code: i32) -> Vec<u8> {
    let result = p::message(&[p::uint(1, 1), p::bytes(2, &p::varint(code as i64 as u64))]);
    p::message(&[p::int32(1, 0), p::bytes(2, &result.unwrap())]).unwrap()
}

/// Save a contact row with these columns.
fn save(core: &Core, username: &str, columns: &[(&str, SqlValue)]) {
    let (location, keys) = core.profile_location_keys("one").unwrap();
    wechat_profile::apply_contact_patch(
        &location,
        &keys,
        &ContactProjection {
            username: username.into(),
            fields: columns
                .iter()
                .map(|(name, value)| ((*name).into(), value.clone()))
                .collect(),
        },
        &core.write_options("one", "fold-fixture").unwrap(),
    )
    .unwrap();
}

fn number(value: u32) -> SqlValue {
    SqlValue::Integer(value.to_string())
}

/// Give `username` a chat sorted at 100.
fn open_chat(core: &Core, username: &str) {
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let reader = core.profile_reader("one").unwrap();
    let table = reader
        .schemas()
        .iter()
        .flat_map(|schema| &schema.tables)
        .find(|table| table.name == "SessionTable")
        .unwrap();
    let mut session: RawFields = table
        .columns
        .iter()
        .filter(|column| column.name != "username")
        .map(|column| (column.name.clone(), SqlValue::Null))
        .collect();
    session.insert("last_timestamp".into(), SqlValue::Integer("100".into()));
    session.insert("sort_timestamp".into(), SqlValue::Integer("100".into()));
    let options = core.write_options("one", "chat-fixture").unwrap();
    wechat_profile::apply_session_projection(&location, &keys, username, &session, &options)
        .unwrap();
}

fn sort_time(core: &Core, username: &str) -> i64 {
    let threads = core
        .profile_reader_owned("one")
        .unwrap()
        .threads(&wechat_profile::ListQuery::default())
        .unwrap();
    let thread = threads.items.into_iter().find(|t| t.username == username);
    thread.unwrap().sort_timestamp.unwrap()
}

fn flag(core: &Core, username: &str) -> i64 {
    integer(
        &core.group_contact("one", username).unwrap().raw_fields,
        "flag",
    )
    .unwrap()
}

fn folded(core: &Core, username: &str) -> Value {
    core.catalog_item("one", "threads", username).unwrap()["folded"].clone()
}

/// The `ModContact` an opcode 2 request sent.
fn sent(rpc: &GroupRpc) -> Vec<p::Field> {
    snapshots::sent_mod_contact(rpc).unwrap()
}

fn fold(thread_id: &str, folded: bool) -> GroupMutation {
    GroupMutation::Fold {
        thread_id: thread_id.into(),
        folded,
    }
}

#[test]
fn a_direct_fold_needs_mute_unpins_and_saves_what_wechat_accepted() {
    let (_temp, mut core) = fixture();
    // A rebuilt row (field 10 present), pinned but not muted.
    let rebuilt = STANDARD.encode([0x50, 0xff, 0xff, 0xff, 0xff, 0x0f]);
    save(
        &core,
        "peer",
        &[
            ("flag", number(0x801)),
            ("extra_buffer", SqlValue::Blob(rebuilt)),
        ],
    );
    open_chat(&core, "peer");
    let upstream = Snapshot::new(0x801, 0x400);
    use_upstream(&mut core, upstream.clone());
    assert_eq!(folded(&core, "peer"), false);
    let refused = core
        .admit_group("one", fold("peer", true), "fold")
        .err()
        .unwrap();
    assert!(codes::FOLD_REQUIRES_MUTE.is(&refused));
    assert_eq!(upstream.lookups.load(SeqCst), 0);

    save(&core, "peer", &[("flag", number(0xa01))]);
    upstream.flag.store(0xa01, SeqCst);
    let (operation, created) = core.admit_group("one", fold("peer", true), "fold").unwrap();
    assert!(created);
    assert_eq!(operation.result["action"], "fold");
    assert_eq!(operation.result["folded"], true);
    assert!(operation.result["groupId"].is_null());
    let done = core
        .execute_group("one", &operation.id, |_, rpc| {
            let fields = sent(rpc);
            assert_eq!(p::scalar(&fields, 7).unwrap(), u64::from(u32::MAX));
            assert_eq!(p::scalar(&fields, 8).unwrap(), 0x201);
            assert_eq!(p::scalar(&fields, 82).unwrap(), u64::MAX);
            assert_eq!(p::scalar(&fields, 83).unwrap(), 0x480);
            assert_eq!(p::data(&fields, 123).unwrap(), b"preserve unknown");
            Ok(oplog(0))
        })
        .unwrap();
    assert_eq!(done.state, "succeeded");
    assert_eq!(done.result["profileProjection"], "complete");
    assert_eq!(flag(&core, "peer"), 0x201);
    assert_eq!(folded(&core, "peer"), true);
    assert_eq!(
        core.catalog_item("one", "threads", "peer").unwrap()["pinned"],
        false
    );
    // Unpinning moves the chat's sort time up from 100.
    assert!(sort_time(&core, "peer") > 100);
    assert!(core
        .store
        .events("one", 0, 100)
        .unwrap()
        .iter()
        .any(|event| event.kind == "thread.updated"));

    // Unfolding clears secondary 0x80 and primary 0x10000000; it needs no mute.
    save(&core, "peer", &[("flag", number(0x1000_0001))]);
    let upstream = Snapshot::new(0x1000_0001, 0x480);
    use_upstream(&mut core, upstream);
    let (operation, _) = core
        .admit_group("one", fold("peer", false), "unfold")
        .unwrap();
    let done = core
        .execute_group("one", &operation.id, |_, rpc| {
            let fields = sent(rpc);
            assert_eq!(p::scalar(&fields, 8).unwrap(), 0x1);
            assert_eq!(p::scalar(&fields, 83).unwrap(), 0x400);
            Ok(oplog(0))
        })
        .unwrap();
    assert_eq!(done.state, "succeeded");
    assert_eq!(flag(&core, "peer"), 0x1);
    assert_eq!(folded(&core, "peer"), false);
}

#[test]
fn unmuting_a_folded_direct_chat_unfolds_it_in_the_same_write() {
    let (_temp, mut core) = fixture();
    // Muted and folded: field 37 = 0x480.
    let folded_row = STANDARD.encode([0xa8, 0x02, 0x80, 0x09]);
    save(
        &core,
        "peer",
        &[
            ("flag", number(0x201)),
            ("extra_buffer", SqlValue::Blob(folded_row)),
        ],
    );
    open_chat(&core, "peer");
    assert_eq!(folded(&core, "peer"), true);
    use_upstream(&mut core, Snapshot::new(0x201, 0x480));
    let unmute = GroupMutation::Mute {
        thread_id: "peer".into(),
        muted: false,
    };
    let (operation, _) = core.admit_group("one", unmute, "unmute").unwrap();
    let done = core
        .execute_group("one", &operation.id, |_, rpc| {
            let fields = sent(rpc);
            assert_eq!(p::scalar(&fields, 8).unwrap(), 0x1);
            assert_eq!(p::scalar(&fields, 82).unwrap(), u64::MAX);
            assert_eq!(p::scalar(&fields, 83).unwrap(), 0x400);
            Ok(oplog(0))
        })
        .unwrap();
    assert_eq!(done.state, "succeeded");
    assert_eq!(flag(&core, "peer"), 0x1);
    assert_eq!(folded(&core, "peer"), false);
}

#[test]
fn a_lost_or_refused_fold_saves_nothing_and_is_never_sent_twice() {
    let (_temp, mut core) = fixture();
    save(&core, "peer", &[("flag", number(0x201))]);
    use_upstream(&mut core, Snapshot::new(0x201, 0));
    let (lost, _) = core.admit_group("one", fold("peer", true), "lost").unwrap();
    let done = core
        .execute_group("one", &lost.id, |_, _| bail!("response lost"))
        .unwrap();
    // A fold sets a value, so a lost reply is a retryable failure.
    assert_eq!(done.state, "failed");
    assert_eq!(done.result["retryable"], true);
    core.execute_group("one", &lost.id, |_, _| panic!("never sent twice"))
        .unwrap();
    let (refused, _) = core
        .admit_group("one", fold("peer", true), "refused")
        .unwrap();
    let done = core
        .execute_group("one", &refused.id, |_, _| Ok(oplog(-1)))
        .unwrap();
    assert_eq!(done.state, "failed");
    assert_eq!(done.result["remoteOutcome"], "rejected");
    assert_eq!(flag(&core, "peer"), 0x201);
}

fn joined_group(core: &Core, flag: u32) {
    save(
        core,
        ROOM,
        &[
            ("local_type", number(2)),
            ("flag", number(flag)),
            ("delete_flag", number(0)),
            ("is_in_chat_room", number(1)),
            ("chat_room_notify", number(0)),
        ],
    );
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let mut group = RawFields::new();
    group.insert("owner".into(), SqlValue::Text("synthetic_self".into()));
    let room = GroupProjection {
        username: ROOM.into(),
        fields: group,
        detail_fields: None,
        members: vec![],
        complete_roster: false,
    };
    let options = core.write_options("one", "room-fixture").unwrap();
    wechat_profile::apply_group_patch(&location, &keys, &room, &options).unwrap();
    open_chat(core, ROOM);
}

fn extra_buffer(core: &Core) -> SqlValue {
    core.group_contact("one", ROOM).unwrap().raw_fields["extra_buffer"].clone()
}

/// Opcode 74 for `ROOM`: `{1: {1: room}, 2: folded}`.
fn msg_box(rpc: &GroupRpc) -> u64 {
    assert_eq!((rpc.cgi, rpc.opcode), (681, Some(74)));
    let outer = p::decode(&rpc.body).unwrap();
    let list = p::decode(p::data(&outer, 1).unwrap()).unwrap();
    let item = p::decode(p::data(&list, 2).unwrap()).unwrap();
    let payload = p::decode(&p::unbuffer(p::data(&item, 2).unwrap()).unwrap()).unwrap();
    let room = p::decode(p::data(&payload, 1).unwrap()).unwrap();
    assert_eq!(p::data(&room, 1).unwrap(), ROOM.as_bytes());
    p::scalar(&payload, 2).unwrap()
}

#[test]
fn a_group_fold_is_opcode_74_and_a_pinned_group_is_also_unpinned() {
    let (_temp, mut core) = fixture();
    joined_group(&core, 0x2);
    let upstream = Snapshot::new(0x802, 0x400);
    use_upstream(&mut core, upstream.clone());
    // Not pinned: opcode 74 alone, with no lookup.
    let (operation, _) = core.admit_group("one", fold(ROOM, true), "fold").unwrap();
    assert_eq!(operation.result["groupId"], ROOM);
    let done = core
        .execute_group("one", &operation.id, |_, rpc| {
            assert_eq!(msg_box(rpc), 1);
            Ok(oplog(0))
        })
        .unwrap();
    assert_eq!(done.state, "succeeded");
    assert_eq!(upstream.lookups.load(SeqCst), 0);
    assert_eq!(flag(&core, ROOM), 0x1000_0002);
    assert_eq!(folded(&core, ROOM), true);
    assert_eq!(sort_time(&core, ROOM), 100);
    let (operation, _) = core
        .admit_group("one", fold(ROOM, false), "unfold")
        .unwrap();
    let done = core
        .execute_group("one", &operation.id, |_, rpc| {
            assert_eq!(msg_box(rpc), 0);
            Ok(oplog(0))
        })
        .unwrap();
    assert_eq!(done.state, "succeeded");
    assert_eq!(flag(&core, ROOM), 0x2);
    assert_eq!(folded(&core, ROOM), false);
    // A group's unfold changes only the flag: no extra_buffer is written.
    assert_eq!(extra_buffer(&core), SqlValue::Null);

    // Pinned: opcode 74, then a full-contact write that unpins. Opcode 74
    // alone sets only the fold bit: a refused unpin leaves the chat pinned
    // and its sort time where it was.
    save(&core, ROOM, &[("flag", number(0x802))]);
    let (refused, _) = core
        .admit_group("one", fold(ROOM, true), "fold-pinned-refused")
        .unwrap();
    let done = core
        .execute_group("one", &refused.id, |_, rpc| {
            Ok(oplog(if rpc.opcode == Some(74) { 0 } else { -1 }))
        })
        .unwrap();
    assert_eq!(done.state, "failed");
    assert_eq!(flag(&core, ROOM), 0x1000_0802);
    assert_eq!(sort_time(&core, ROOM), 100);
    let (operation, _) = core
        .admit_group("one", fold(ROOM, true), "fold-pinned")
        .unwrap();
    let mut steps = Vec::new();
    let done = core
        .execute_group("one", &operation.id, |_, rpc| {
            steps.push(rpc.opcode);
            if rpc.opcode == Some(74) {
                assert_eq!(msg_box(rpc), 1);
            } else {
                let fields = sent(rpc);
                assert_eq!(p::scalar(&fields, 8).unwrap(), 0x1000_0002);
                assert_eq!(p::scalar(&fields, 83).unwrap(), 0x400);
            }
            Ok(oplog(0))
        })
        .unwrap();
    assert_eq!(steps, [Some(74), Some(2)]);
    assert_eq!(done.state, "succeeded");
    assert_eq!(upstream.lookups.load(SeqCst), 2);
    assert_eq!(flag(&core, ROOM), 0x1000_0002);
    assert!(sort_time(&core, ROOM) > 100);

    // An extra_buffer that isn't protobuf is left as it is, and the unfold
    // WeChat accepted is still saved.
    let unreadable = SqlValue::Blob(STANDARD.encode([0xff, 0xff]));
    save(&core, ROOM, &[("extra_buffer", unreadable.clone())]);
    let (operation, _) = core
        .admit_group("one", fold(ROOM, false), "unfold-unreadable")
        .unwrap();
    let done = core
        .execute_group("one", &operation.id, |_, _| Ok(oplog(0)))
        .unwrap();
    assert_eq!(done.state, "succeeded");
    assert_eq!(done.result["profileProjection"], "complete");
    assert_eq!(flag(&core, ROOM), 0x2);
    assert_eq!(extra_buffer(&core), unreadable);
}

#[test]
fn chat_lists_filter_on_fold_and_hide_the_fold_holder() {
    let (_temp, core) = fixture();
    joined_group(&core, 0x1000_0002);
    open_chat(&core, "peer");
    open_chat(&core, crate::thread_summaries::FOLD_HOLDER);
    let ids = |folded: Option<bool>| {
        let query = crate::CatalogQuery {
            folded,
            ..Default::default()
        };
        thread_ids(&core, &query)
    };
    assert_eq!(ids(None), ["peer", ROOM]);
    assert_eq!(ids(Some(true)), [ROOM]);
    // "peer" has no field 37 and was never rebuilt: unknown counts as unfolded.
    assert!(folded(&core, "peer").is_null());
    assert_eq!(ids(Some(false)), ["peer"]);
    assert!(core
        .catalog_item("one", "threads", crate::thread_summaries::FOLD_HOLDER)
        .is_err());
    let contacts = crate::CatalogQuery {
        folded: Some(true),
        ..Default::default()
    };
    assert!(core
        .catalog_page("one", "contacts", None, &contacts)
        .is_err());
}

#[test]
fn a_synced_message_in_a_folded_chat_writes_the_holder_row_lists_still_hide() {
    use super::super::super::sync_projection::encrypted_roundtrip::{add, state};
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&directory.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store, None).unwrap();
    core.test_managed_profile("one", &state()).unwrap();
    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    // A saved contact whose chat is folded: field 37 = 0x80 in a rebuilt row.
    let folded = STANDARD.encode([0x50, 0xff, 0xff, 0xff, 0xff, 0x0f, 0xa8, 0x02, 0x80, 0x01]);
    let columns = [
        ("local_type", number(1)),
        ("flag", number(1)),
        ("delete_flag", number(0)),
        ("extra_buffer", SqlValue::Blob(folded)),
    ];
    save(&core, "peer", &columns);
    let batch = |value: u64, sid: u64| {
        let key = p::message(&[p::uint(1, 1), p::uint(2, value)]).unwrap();
        wechat_protocol::wire::SyncBatch {
            code: 0,
            flags: 0,
            cursor: p::message(&[p::uint(1, 1), p::bytes(2, &key)]).unwrap(),
            continuation: false,
            commands: vec![add(
                1,
                "peer",
                "synthetic_self",
                b"Folded text",
                sid,
                sid as u32,
            )],
        }
    };
    core.commit_sync_batch("one", batch(1, 100), "fixture", "fixture")
        .unwrap();
    core.commit_sync_batch("one", batch(2, 101), "fixture", "fixture")
        .unwrap();
    let threads = core
        .profile_reader_owned("one")
        .unwrap()
        .threads(&wechat_profile::ListQuery::default())
        .unwrap();
    let holder = threads
        .items
        .iter()
        .find(|thread| thread.username == crate::thread_summaries::FOLD_HOLDER)
        .expect("the holder row");
    assert_eq!(holder.last_timestamp, Some(101));
    assert_eq!(holder.hidden, Some(false));
    let sender = &holder.raw_fields["last_msg_sender"];
    assert_eq!(sender, &SqlValue::Text("peer".into()));
    let peer = threads
        .items
        .iter()
        .find(|thread| thread.username == "peer");
    assert_eq!(holder.unread_count, peer.unwrap().unread_count);
    let all = crate::CatalogQuery::default();
    assert_eq!(thread_ids(&core, &all), ["peer"]);
}

/// The chat IDs on one page of `GET /threads`, read through the fields of
/// the threads page the test needs (the API's contract types live in
/// `wechat-api`, which depends on this crate).
fn thread_ids(core: &Core, query: &crate::CatalogQuery) -> Vec<String> {
    #[derive(Deserialize)]
    struct Page {
        items: Vec<Item>,
    }
    #[derive(Deserialize)]
    struct Item {
        id: String,
    }
    let page = core.catalog_page("one", "threads", None, query).unwrap();
    let page: Page = serde_json::from_value(page).unwrap();
    page.items.into_iter().map(|item| item.id).collect()
}
