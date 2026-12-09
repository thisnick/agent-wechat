use super::*;
use std::sync::Mutex;
use wechat_profile::{ContactProjection, SqlValue};
use wechat_protocol::protobuf as p;
use wechat_protocol::wire::SyncCommand;

/// A made-up WeCom contact.
const ANN: &str = "ann@openim";

/// A CGI 806 server: answers each request with the next code, or loses the
/// reply for `None`, and records each request. With `store`, its first reply
/// also changes the account's validated credential generation, as a
/// re-login on another worker would.
#[derive(Default)]
struct OplogServer {
    bodies: Mutex<Vec<Vec<u8>>>,
    codes: Mutex<Vec<Option<i32>>>,
    store: Mutex<Option<Arc<wechat_store::Store>>>,
}

impl crate::upstream::Upstream for OplogServer {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn contact_rpc_raw(&self, _: &mut AccountState, request: &ContactRpc) -> Result<Vec<u8>> {
        assert_eq!(request.cgi, 806, "a fold sends only CGI 806");
        self.bodies.lock().unwrap().push(request.body.clone());
        if let Some(store) = self.store.lock().unwrap().take() {
            store.put_runtime("one", "validated-generation", b"another worker")?;
        }
        match self.codes.lock().unwrap().remove(0) {
            Some(code) => p::message(&[p::bytes(1, &p::int32(1, code))]),
            None => bail!("response lost"),
        }
    }
}

impl OplogServer {
    fn answer(&self, codes: &[Option<i32>]) {
        *self.codes.lock().unwrap() = codes.to_vec();
        self.bodies.lock().unwrap().clear();
    }
    fn bodies(&self) -> Vec<Vec<u8>> {
        self.bodies.lock().unwrap().clone()
    }
}

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
        .collect()
}

/// CGI 806 bodies for `ANN`, written out by hand: `{1: type, 2: {1:
/// "ann@openim", 2: setting}}` with 1 for on and 2 for off.
fn fold_on() -> Vec<u8> {
    bytes("0811120e0a0a616e6e406f70656e696d1001")
}
fn fold_off() -> Vec<u8> {
    bytes("0811120e0a0a616e6e406f70656e696d1002")
}
fn unpin() -> Vec<u8> {
    bytes("0801120e0a0a616e6e406f70656e696d1002")
}

/// Save `ANN` as a WeCom contact with these flags.
fn save(core: &Core, flag: u32) {
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let fields = [
        ("local_type", SqlValue::Integer("5".into())),
        ("flag", SqlValue::Integer(flag.to_string())),
    ];
    wechat_profile::apply_contact_patch(
        &location,
        &keys,
        &ContactProjection {
            username: ANN.into(),
            fields: fields.into_iter().map(|(k, v)| (k.into(), v)).collect(),
        },
        &core.write_options("one", "wecom-fold-test").unwrap(),
    )
    .unwrap();
}

fn fixture() -> (tempfile::TempDir, Arc<Core>, Arc<OplogServer>) {
    let (temp, mut core) = super::super::super::groups::tests::fixture();
    let server = Arc::new(OplogServer::default());
    Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
        .unwrap()
        .upstream = server.clone();
    (temp, core, server)
}

/// Give `ANN` a chat in the chat list, which pinning needs.
fn open_chat(core: &Core) {
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let reader = core.profile_reader("one").unwrap();
    let table = reader
        .schemas()
        .iter()
        .flat_map(|schema| &schema.tables)
        .find(|table| table.name == "SessionTable")
        .unwrap();
    let mut session: wechat_profile::RawFields = table
        .columns
        .iter()
        .filter(|column| column.name != "username")
        .map(|column| (column.name.clone(), SqlValue::Null))
        .collect();
    session.insert("sort_timestamp".into(), SqlValue::Integer("100".into()));
    let options = core.write_options("one", "chat-fixture").unwrap();
    wechat_profile::apply_session_projection(&location, &keys, ANN, &session, &options).unwrap();
}

/// Command 400 for `ANN` with these flags and extension flag.
fn sync(core: &Core, flag: u32, ext_flag: u32, receipt: &str) {
    let payload = p::message(&[
        p::bytes(1, ANN.as_bytes()),
        p::uint(3, flag.into()),
        p::uint(21, ext_flag.into()),
    ])
    .unwrap();
    let command = SyncCommand { id: 400, payload };
    core.apply_openim_command("one", &command, receipt, "live")
        .unwrap();
}

/// Run an admitted operation as the account worker does, holding it for
/// review when the worker stops with an error.
async fn execute(core: &Arc<Core>, op: &Operation) {
    let guard = core.lock_account("one").await.unwrap();
    let worker = core.clone();
    let id = op.id.clone();
    let result = tokio::task::spawn_blocking(move || {
        let mut permit = crate::account_network::AccountNetworkPermit {
            guard: Some(guard),
            runtime: tokio::runtime::Handle::current(),
        };
        worker.execute_contact("one", &id, &mut permit)
    })
    .await
    .unwrap();
    if result.is_err() {
        core.hold_contact("one", &op.id, None).unwrap();
    }
}

fn fold(on: bool) -> ContactMutation {
    ContactMutation::SetContactFlag {
        username: ANN.into(),
        flag: ContactFlag::Fold,
        on,
        expected_version: None,
    }
}

async fn run(core: &Arc<Core>, on: bool, key: &str) -> Operation {
    let (op, _) = core.admit_contact("one", fold(on), key).unwrap();
    execute(core, &op).await;
    reload(core, &op)
}

fn reload(core: &Core, op: &Operation) -> Operation {
    core.store
        .contact_mutation("one", &op.id)
        .unwrap()
        .operation
}

fn folded(core: &Core) -> Option<bool> {
    let reader = core.profile_reader_owned("one").unwrap();
    reader.thread_folded(&[ANN.into()]).unwrap()[ANN]
}

#[tokio::test]
async fn a_fold_needs_mute_is_one_request_and_finishes_when_sync_shows_it() {
    let (_temp, core, server) = fixture();
    save(&core, 0x1);
    let refused = core.admit_contact("one", fold(true), "unmuted").err();
    assert!(codes::FOLD_REQUIRES_MUTE.is(&refused.unwrap()));

    save(&core, 0x201);
    server.answer(&[Some(0)]);
    let op = run(&core, true, "fold").await;
    assert_eq!(server.bodies(), [fold_on()]);
    assert_eq!(op.kind, "contact_mutation");
    assert_eq!(
        (&op.result["action"], &op.result["targetId"]),
        (&json!("fold"), &json!(ANN))
    );
    assert_eq!(op.state, "succeeded");
    assert_eq!(op.result["profileProjection"], "awaiting_contact_sync");
    assert!(op.result.get("unpinned").is_none());
    assert_eq!(folded(&core), Some(false));
    sync(&core, 0x201, 0x80, "sync-fold");
    assert_eq!(reload(&core, &op).result["profileProjection"], "complete");
    assert_eq!(folded(&core), Some(true));

    // A fold already in place sends nothing; unfolding sends 2.
    server.answer(&[]);
    let again = run(&core, true, "fold-again").await;
    assert_eq!(again.state, "succeeded");
    assert_eq!(again.result["changed"], false);
    assert!(server.bodies().is_empty());
    server.answer(&[Some(0)]);
    let unfold = run(&core, false, "unfold").await;
    assert_eq!(server.bodies(), [fold_off()]);
    assert_eq!(unfold.result["profileProjection"], "awaiting_contact_sync");
}

#[tokio::test]
async fn a_mute_accepted_but_not_yet_synced_lets_the_chat_fold() {
    let (_temp, core, server) = fixture();
    save(&core, 0x1);
    server.answer(&[Some(0), Some(0)]);
    let mute = ContactMutation::SetContactFlag {
        username: ANN.into(),
        flag: ContactFlag::Mute,
        on: true,
        expected_version: None,
    };
    let (op, _) = core.admit_contact("one", mute, "mute").unwrap();
    execute(&core, &op).await;
    assert_eq!(
        reload(&core, &op).result["profileProjection"],
        "awaiting_contact_sync"
    );
    // The saved row still says unmuted, but the accepted mute counts.
    let fold = run(&core, true, "fold-after-mute").await;
    assert_eq!(fold.state, "succeeded");
    assert_eq!(server.bodies().last(), Some(&fold_on()));
}

#[tokio::test]
async fn a_pinned_chat_is_unpinned_only_after_wechat_accepts_the_fold() {
    let (_temp, core, server) = fixture();
    save(&core, 0xa01);
    server.answer(&[Some(0), Some(0)]);
    let op = run(&core, true, "fold-pinned").await;
    assert_eq!(server.bodies(), [fold_on(), unpin()]);
    assert_eq!(op.state, "succeeded");
    assert_eq!(op.result["unpinned"], true);
    assert_eq!(op.result["profileProjection"], "awaiting_contact_sync");
    assert_eq!(core.store.contact_mutation("one", &op.id).unwrap().step, 1);

    // A refused fold sends no unpin.
    server.answer(&[Some(-1)]);
    let refused = run(&core, true, "fold-refused").await;
    assert_eq!(server.bodies(), [fold_on()]);
    assert_eq!(refused.state, "failed");
    assert_eq!(refused.result["remoteOutcome"], "rejected");

    // A refused unpin leaves the accepted fold for sync to show.
    server.answer(&[Some(0), Some(-1)]);
    let partial = run(&core, true, "unpin-refused").await;
    assert_eq!(server.bodies(), [fold_on(), unpin()]);
    assert_eq!(partial.state, "failed");
    assert_eq!(partial.result["remoteOutcome"], "partial");
    assert_eq!(partial.result["code"], "wecom_unpin_rejected");
    assert_eq!(partial.result["profileProjection"], "awaiting_contact_sync");
    sync(&core, 0xa01, 0x80, "sync-partial");
    let settled = reload(&core, &partial);
    assert_eq!(settled.state, "failed");
    assert_eq!(settled.result["profileProjection"], "complete");
}

#[tokio::test]
async fn a_lost_unpin_reply_stops_for_review_and_repair_never_sends() {
    let (_temp, core, server) = fixture();
    save(&core, 0xa01);
    server.answer(&[Some(0), None]);
    let op = run(&core, true, "unpin-lost").await;
    assert_eq!(server.bodies(), [fold_on(), unpin()]);
    assert_eq!(op.state, "needs_review");
    // Repair reads the kept replies only: the unpin's never came, so the
    // operation stays for review and nothing is sent again.
    server.answer(&[]);
    core.repair_contact_mutations("one").unwrap();
    assert!(server.bodies().is_empty());
    assert_eq!(reload(&core, &op).state, "needs_review");
    core.store.recover_contact_mutations("one").unwrap();
    core.repair_contact_mutations("one").unwrap();
    assert!(server.bodies().is_empty());
}

#[tokio::test]
async fn a_failure_after_the_accepted_fold_but_before_the_unpin_is_held_for_review() {
    let (_temp, core, server) = fixture();
    save(&core, 0xa01);
    server.answer(&[Some(0)]);
    *server.store.lock().unwrap() = Some(core.store.clone());
    // The credential generation changes while the fold is in flight: the
    // fold's reply is kept, and step 1 can't begin.
    let op = run(&core, true, "fold-then-relogin").await;
    assert_eq!(server.bodies(), [fold_on()]);
    assert_eq!(op.state, "needs_review");
    assert_eq!(core.store.contact_mutation("one", &op.id).unwrap().step, 1);
    server.answer(&[]);
    core.repair_contact_mutations("one").unwrap();
    assert!(server.bodies().is_empty());
    assert_eq!(reload(&core, &op).state, "needs_review");
}

#[tokio::test]
async fn a_pin_still_awaiting_sync_is_unpinned_by_a_fold_and_superseded() {
    let (_temp, core, server) = fixture();
    save(&core, 0x201);
    open_chat(&core);
    let pin = ContactMutation::SetContactFlag {
        username: ANN.into(),
        flag: ContactFlag::Pin,
        on: true,
        expected_version: None,
    };
    server.answer(&[Some(0)]);
    let (pinned, _) = core.admit_contact("one", pin, "pin").unwrap();
    execute(&core, &pinned).await;
    assert_eq!(
        reload(&core, &pinned).result["profileProjection"],
        "awaiting_contact_sync"
    );
    // The saved row isn't pinned yet, but WeChat is: the fold unpins it.
    server.answer(&[Some(0), Some(0)]);
    let op = run(&core, true, "fold").await;
    assert_eq!(server.bodies(), [fold_on(), unpin()]);
    assert_eq!(op.state, "succeeded");
    assert_eq!(
        reload(&core, &pinned).result["profileProjection"],
        "superseded"
    );
}
