use super::*;
use std::sync::Mutex;
use wechat_profile::{ContactProjection, ListQuery, RawFields, SqlValue};
use wechat_protocol::protobuf as p;
use wechat_protocol::wire::SyncCommand;

/// A made-up WeCom contact.
const ANN: &str = "ann@openim";

/// A CGI 806 server: answers with `code` and records each request. Any other
/// CGI fails the test, since an edit sends nothing else.
#[derive(Default)]
struct OplogServer {
    bodies: Mutex<Vec<Vec<u8>>>,
    code: i32,
}

impl crate::upstream::Upstream for OplogServer {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn contact_rpc_raw(&self, _: &mut AccountState, request: &ContactRpc) -> Result<Vec<u8>> {
        assert_eq!(request.cgi, 806, "an edit sends only CGI 806");
        self.bodies.lock().unwrap().push(request.body.clone());
        p::message(&[p::bytes(1, &p::int32(1, self.code))])
    }
}

/// Each request as (type, username, value), the value being the remark or
/// the 1/2 setting.
fn sent(server: &OplogServer) -> Vec<(u64, String, String)> {
    let text = |bytes: &[u8]| String::from_utf8(bytes.to_vec()).unwrap();
    let bodies = server.bodies.lock().unwrap();
    bodies
        .iter()
        .map(|body| {
            let outer = p::decode(body).unwrap();
            let inner = p::decode(p::data(&outer, 2).unwrap()).unwrap();
            let value = match p::data(&inner, 2) {
                Ok(remark) => text(remark),
                Err(_) => p::scalar(&inner, 2).map_or(String::new(), |v| v.to_string()),
            };
            (
                p::scalar(&outer, 1).unwrap(),
                text(p::data(&inner, 1).unwrap()),
                value,
            )
        })
        .collect()
}

/// Save a WeCom row as sync would: local type 5 for a saved contact.
fn save(core: &Core, username: &str, local_type: u32, flag: u32) {
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let fields = [
        ("local_type", SqlValue::Integer(local_type.to_string())),
        ("flag", SqlValue::Integer(flag.to_string())),
        ("remark", SqlValue::Text("Old".into())),
    ];
    wechat_profile::apply_contact_patch(
        &location,
        &keys,
        &ContactProjection {
            username: username.into(),
            fields: fields.into_iter().map(|(k, v)| (k.into(), v)).collect(),
        },
        &core.write_options("one", "wecom-edit-test").unwrap(),
    )
    .unwrap();
}

/// The groups fixture with `ANN` saved as a WeCom contact and a server
/// answering 806 with `code`.
fn fixture(code: i32) -> (tempfile::TempDir, Arc<Core>, Arc<OplogServer>) {
    let (temp, mut core) = super::super::super::groups::tests::fixture();
    let server = Arc::new(OplogServer {
        code,
        ..Default::default()
    });
    Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
        .unwrap()
        .upstream = server.clone();
    save(&core, ANN, 5, 1);
    (temp, core, server)
}

/// Give `username` a chat in the chat list, sorted at 100.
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
        .threads(&ListQuery::default())
        .unwrap();
    let thread = threads.items.into_iter().find(|t| t.username == username);
    thread.unwrap().sort_timestamp.unwrap()
}

fn remark(core: &Core) -> Option<String> {
    core.profile_reader_owned("one")
        .unwrap()
        .contact(ANN)
        .unwrap()
        .remark
}

/// The version an edit is checked against, as `GET /contacts` returns it.
fn version(core: &Core) -> String {
    let item = core.catalog_item("one", "contacts", ANN).unwrap();
    assert_eq!(item["privacyUnavailable"], "ordinary_contact_required");
    item["privacyVersion"].as_str().unwrap().to_owned()
}

/// Command 400 for `ANN` with these flags and remark.
fn sync(core: &Core, flag: u32, remark: &str, receipt: &str) {
    let payload = p::message(&[
        p::bytes(1, ANN.as_bytes()),
        p::uint(3, flag.into()),
        p::bytes(4, remark.as_bytes()),
    ])
    .unwrap();
    let command = SyncCommand { id: 400, payload };
    core.apply_openim_command("one", &command, receipt, "live")
        .unwrap();
}

/// Run an admitted operation as the account worker does.
async fn execute(core: &Arc<Core>, op: &Operation) {
    let guard = core.lock_account("one").await.unwrap();
    let worker = core.clone();
    let id = op.id.clone();
    tokio::task::spawn_blocking(move || {
        let mut permit = crate::account_network::AccountNetworkPermit {
            guard: Some(guard),
            runtime: tokio::runtime::Handle::current(),
        };
        worker.execute_contact("one", &id, &mut permit)
    })
    .await
    .unwrap()
    .unwrap();
}

/// Admit and run an operation, returning it as stored.
async fn run(core: &Arc<Core>, action: ContactMutation, key: &str) -> Operation {
    let (op, _) = core.admit_contact("one", action, key).unwrap();
    execute(core, &op).await;
    reload(core, &op)
}

fn reload(core: &Core, op: &Operation) -> Operation {
    core.store
        .contact_mutation("one", &op.id)
        .unwrap()
        .operation
}

fn refused(core: &Core, action: ContactMutation) -> anyhow::Error {
    match core.admit_contact("one", action, "refused") {
        Ok(_) => panic!("admission is refused"),
        Err(error) => error,
    }
}

fn flag(on: bool, setting: ContactFlag) -> ContactMutation {
    ContactMutation::SetContactFlag {
        username: ANN.into(),
        flag: setting,
        on,
        expected_version: None,
    }
}

#[tokio::test]
async fn a_remark_is_sent_once_and_finishes_when_sync_shows_it() {
    let (_temp, core, server) = fixture(0);
    let set = |remark: Option<&str>, expected_version: String| ContactMutation::UpdateRemark {
        username: ANN.into(),
        remark: remark.map(Into::into),
        expected_version,
    };
    let error = refused(&core, set(Some("New"), "stale".into()));
    assert!(codes::STALE_CONTACT_PRIVACY.is_in(&error));

    let op = run(&core, set(Some("New"), version(&core)), "remark").await;
    assert_eq!(sent(&server), [(3, ANN.into(), "New".into())]);
    assert_eq!(op.state, "succeeded");
    assert_eq!(op.result["remoteOutcome"], "accepted");
    assert_eq!(op.result["profileProjection"], "awaiting_contact_sync");
    // As on Linux, nothing is written locally before sync.
    assert_eq!(remark(&core).as_deref(), Some("Old"));
    sync(&core, 1, "New", "openim-remark:0");
    assert_eq!(reload(&core, &op).result["profileProjection"], "complete");
    assert_eq!(remark(&core).as_deref(), Some("New"));

    // The saved remark already matches: nothing is sent.
    let same = run(&core, set(Some("New"), version(&core)), "same").await;
    assert_eq!(same.state, "succeeded");
    assert_eq!(same.result["changed"], false);
    assert_eq!(same.result["profileProjection"], "complete");
    // Clearing sends an empty remark.
    run(&core, set(None, version(&core)), "clear").await;
    assert_eq!(sent(&server)[1], (3, ANN.into(), String::new()));
}

#[tokio::test]
async fn sync_before_the_operation_is_published_still_finishes_it() {
    let (_temp, core, server) = fixture(0);
    open_chat(&core, ANN);
    let action = flag(true, ContactFlag::Mute);
    let (op, _) = core.admit_contact("one", action, "early").unwrap();
    // Sync saves the change while the operation is still running.
    sync(&core, 0x201, "Old", "openim-early:0");
    execute(&core, &op).await;
    assert_eq!(sent(&server).len(), 1);
    assert_eq!(reload(&core, &op).result["profileProjection"], "complete");
}

#[tokio::test]
async fn pin_and_mute_send_806_and_finish_when_sync_shows_the_bit() {
    let (_temp, core, server) = fixture(0);
    let error = refused(&core, flag(true, ContactFlag::Pin));
    assert!(codes::THREAD_SESSION_UNAVAILABLE.is_in(&error));
    open_chat(&core, ANN);

    let pin = run(&core, flag(true, ContactFlag::Pin), "pin").await;
    assert_eq!(sent(&server), [(1, ANN.into(), "1".into())]);
    // The thread routes' clients see the chat they changed.
    assert_eq!(
        (&pin.result["action"], &pin.result["targetId"]),
        (&json!("pin"), &json!(ANN))
    );
    assert_eq!(pin.result["profileProjection"], "awaiting_contact_sync");
    sync(&core, 0x801, "Old", "openim-pin:0");
    assert_eq!(reload(&core, &pin).result["profileProjection"], "complete");
    // Linux moves a newly pinned chat to now in the chat list.
    assert!(sort_time(&core, ANN) > 100);
    let thread = core.catalog_item("one", "threads", ANN).unwrap();
    assert_eq!(
        (&thread["pinned"], &thread["muted"]),
        (&json!(true), &json!(false))
    );
    let events = core.store.events("one", 0, 100).unwrap();
    assert!(events.iter().any(|event| event.kind == "thread.updated"));

    let mute = run(&core, flag(true, ContactFlag::Mute), "mute").await;
    assert_eq!(sent(&server)[1], (5, ANN.into(), "1".into()));
    // A record without the mute bit leaves the operation waiting.
    sync(&core, 0x801, "Old", "openim-mute:0");
    assert_eq!(
        reload(&core, &mute).result["profileProjection"],
        "awaiting_contact_sync"
    );
    sync(&core, 0xa01, "Old", "openim-mute:1");
    assert_eq!(reload(&core, &mute).result["profileProjection"], "complete");
    assert_eq!(
        core.catalog_item("one", "threads", ANN).unwrap()["muted"],
        true
    );

    // Already pinned: nothing is sent. Unpinning sends 2.
    let again = run(&core, flag(true, ContactFlag::Pin), "pin-again").await;
    assert_eq!(again.result["changed"], false);
    run(&core, flag(false, ContactFlag::Pin), "unpin").await;
    assert_eq!(sent(&server)[2..], [(1, ANN.into(), "2".into())]);
}

#[tokio::test]
async fn a_later_edit_of_the_same_setting_supersedes_one_still_waiting() {
    let (_temp, core, server) = fixture(0);
    let set = |remark: &str, core: &Core| ContactMutation::UpdateRemark {
        username: ANN.into(),
        remark: Some(remark.into()),
        expected_version: version(core),
    };
    let first = run(&core, set("New", &core), "first").await;
    assert_eq!(first.result["profileProjection"], "awaiting_contact_sync");
    // The saved remark is still "Old", but an edit is waiting: going back to
    // "Old" is sent rather than skipped, and replaces the first edit.
    let second = run(&core, set("Old", &core), "second").await;
    assert_eq!(sent(&server)[1], (3, ANN.into(), "Old".into()));
    assert_eq!(
        reload(&core, &first).result["profileProjection"],
        "superseded"
    );
    // The saved row already shows "Old", so the second edit is done.
    assert_eq!(second.result["profileProjection"], "complete");
    sync(&core, 1, "Old", "openim-second:0");
    assert_eq!(
        reload(&core, &first).result["profileProjection"],
        "superseded"
    );

    // "A" then "B" before sync: sync brings only "B", which finishes the second.
    let a = run(&core, set("A", &core), "a").await;
    let b = run(&core, set("B", &core), "b").await;
    assert_eq!(reload(&core, &a).result["profileProjection"], "superseded");
    assert_eq!(b.result["profileProjection"], "awaiting_contact_sync");
    sync(&core, 1, "B", "openim-b:0");
    assert_eq!(reload(&core, &b).result["profileProjection"], "complete");
}

#[test]
fn a_restart_after_the_contact_write_still_moves_the_pinned_chat() {
    let (_temp, core, _server) = fixture(0);
    open_chat(&core, ANN);
    // Command 400 staged its pin change (at time 500) and wrote the row,
    // then the daemon stopped before the chat-list write.
    let staged = serde_json::to_vec(&(0x800_u32, 500_u32)).unwrap();
    core.store
        .put_runtime("one", "openim-flag-change:openim-restart:0", &staged)
        .unwrap();
    save(&core, ANN, 5, 0x801);
    // The command is applied again on restart.
    sync(&core, 0x801, "Old", "openim-restart:0");
    assert_eq!(sort_time(&core, ANN), 500);
    let events = core.store.events("one", 0, 100).unwrap();
    assert!(events.iter().any(|event| event.kind == "thread.updated"));
    let key = "openim-flag-change:openim-restart:0";
    assert!(core.store.runtime("one", key).unwrap().is_none());
}

#[tokio::test]
async fn removal_sends_806_and_finishes_when_command_402_deletes_the_row() {
    let (_temp, core, server) = fixture(0);
    let op = run(
        &core,
        ContactMutation::RemoveContact {
            username: ANN.into(),
        },
        "remove",
    )
    .await;
    assert_eq!(sent(&server), [(4, ANN.into(), String::new())]);
    assert_eq!(op.result["profileProjection"], "awaiting_contact_sync");
    let command = SyncCommand {
        id: 402,
        payload: p::message(&[p::bytes(1, ANN.as_bytes())]).unwrap(),
    };
    core.apply_openim_command("one", &command, "openim-remove:0", "live")
        .unwrap();
    let op = reload(&core, &op);
    assert_eq!(op.result["profileProjection"], "complete");
    assert_eq!(op.result["relationship"], "removed");
}

#[tokio::test]
async fn a_synced_record_without_the_friend_bit_also_finishes_a_removal() {
    let (_temp, core, _server) = fixture(0);
    let remove = ContactMutation::RemoveContact {
        username: ANN.into(),
    };
    let op = run(&core, remove, "remove-400").await;
    assert_eq!(op.result["profileProjection"], "awaiting_contact_sync");
    sync(&core, 0, "", "openim-remove-400:0");
    let op = reload(&core, &op);
    assert_eq!(op.result["profileProjection"], "complete");
    assert_eq!(op.result["relationship"], "removed");
}

#[tokio::test]
async fn a_refused_edit_fails_with_its_code() {
    let (_temp, core, _server) = fixture(-1);
    let op = run(
        &core,
        ContactMutation::RemoveContact {
            username: ANN.into(),
        },
        "refused",
    )
    .await;
    assert_eq!(op.state, "failed");
    assert_eq!(op.result["remoteOutcome"], "rejected");
    assert_eq!(op.result["serviceCode"], -1);
}

#[test]
fn only_saved_wecom_contacts_are_sent_a_removal_and_labels_are_refused() {
    let (_temp, core, server) = fixture(0);
    let labels = ContactMutation::SetLabels {
        username: ANN.into(),
        label_ids: vec![1],
        expected_version: version(&core),
    };
    assert!(codes::WECOM_LABELS_UNSUPPORTED.is_in(&refused(&core, labels)));
    // Someone met in a group (local type 6), or already removed, isn't a
    // contact: removing them again succeeds without sending anything.
    save(&core, "met@openim", 6, 0);
    for username in ["met@openim", "gone@openim"] {
        let remove = ContactMutation::RemoveContact {
            username: username.into(),
        };
        let (op, _) = core.admit_contact("one", remove, username).unwrap();
        let record = core.store.contact_mutation("one", &op.id).unwrap();
        assert!(core.load_contact_attempt(&record).unwrap().0.rpc.is_none());
    }
    let desk = ContactMutation::RemoveContact {
        username: "desk@kefu.openim".into(),
    };
    assert!(core.admit_contact("one", desk, "desk").is_err());
    assert!(sent(&server).is_empty());
}

#[test]
fn the_thread_routes_pin_and_mute_wecom_chats_as_contact_edits() {
    use wechat_protocol::GroupMutation;
    let pin = GroupMutation::Pin {
        thread_id: ANN.into(),
        pinned: true,
    };
    assert!(matches!(
        contact_chat_setting(&pin),
        Some(ContactMutation::SetContactFlag {
            flag: ContactFlag::Pin,
            on: true,
            ..
        })
    ));
    let mute = GroupMutation::Mute {
        thread_id: ANN.into(),
        muted: false,
    };
    assert!(matches!(
        contact_chat_setting(&mute),
        Some(ContactMutation::SetContactFlag {
            flag: ContactFlag::Mute,
            on: false,
            ..
        })
    ));
    let ordinary = GroupMutation::Pin {
        thread_id: "peer".into(),
        pinned: true,
    };
    assert!(contact_chat_setting(&ordinary).is_none());
}

#[tokio::test]
async fn star_and_block_send_806_and_finish_when_sync_shows_the_bit() {
    let (_temp, core, server) = fixture(0);
    let mark = |core: &Core, flag, on| ContactMutation::SetContactFlag {
        username: ANN.into(),
        flag,
        on,
        expected_version: Some(version(core)),
    };
    let star = run(&core, mark(&core, ContactFlag::Star, true), "star").await;
    assert_eq!(sent(&server), [(6, ANN.into(), "1".into())]);
    assert_eq!(star.result["action"], "star");
    assert_eq!(star.result["profileProjection"], "awaiting_contact_sync");
    sync(&core, 0x41, "Old", "openim-star:0");
    assert_eq!(reload(&core, &star).result["profileProjection"], "complete");
    let contact = core.catalog_item("one", "contacts", ANN).unwrap();
    assert_eq!(
        (&contact["starred"], &contact["blocked"]),
        (&json!(true), &json!(false))
    );

    let block = run(&core, mark(&core, ContactFlag::Block, true), "block").await;
    assert_eq!(sent(&server)[1], (2, ANN.into(), "1".into()));
    sync(&core, 0x49, "Old", "openim-block:0");
    assert_eq!(
        reload(&core, &block).result["profileProjection"],
        "complete"
    );
    // Already starred: nothing is sent.
    let again = run(&core, mark(&core, ContactFlag::Star, true), "star-again").await;
    assert_eq!(again.result["changed"], false);
    assert_eq!(sent(&server).len(), 2);
}
