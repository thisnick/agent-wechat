//! WeCom contact sync through the daemon: CGI 810 in the message journal,
//! the CGI 15031 stream and its `sync_12` publication, command handling, and
//! queued lookups; also the contact drain's (CGI 8674) request scenes. Reply
//! bytes follow the shapes in the protocol crate's tests (hand-written there
//! from the Linux static report); values are made up.
use super::*;
use std::collections::VecDeque;
use std::sync::Mutex as StdMutex;
use wechat_protocol::{protobuf as p, wire::SyncCommand};

/// `{1: "abc@openim", 2: "Ann", 3: 1, 13: "v1", 14: "wx01", 16: "w01"}`.
const RECORD: &str = concat!(
    "0a0a616263406f70656e696d",
    "1203416e6e",
    "1801",
    "6a027631",
    "720477783031",
    "820103773031"
);
const USER: &str = "abc@openim";

fn unhex(value: &str) -> Vec<u8> {
    (0..value.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&value[at..at + 2], 16).unwrap())
        .collect()
}

fn record() -> Vec<u8> {
    unhex(RECORD)
}

fn key(pairs: &[(u64, u64)]) -> Vec<u8> {
    let mut fields = vec![p::uint(1, pairs.len() as u64)];
    for (k, v) in pairs {
        fields.push(p::bytes(
            2,
            &p::message(&[p::uint(1, *k), p::uint(2, *v)]).unwrap(),
        ));
    }
    p::message(&fields).unwrap()
}

fn ok() -> Vec<u8> {
    p::bytes(1, &p::uint(1, 0))
}

/// Answers WeCom requests in order and keeps what it was sent.
#[derive(Default)]
struct WeCom {
    replies: StdMutex<VecDeque<(u16, Vec<u8>)>>,
    sent: StdMutex<Vec<(u16, Vec<u8>)>>,
    /// Sign this account out while the next request is on its way.
    sign_out: StdMutex<Option<Arc<Core>>>,
}
impl WeCom {
    fn answer(replies: Vec<(u16, Vec<u8>)>) -> Arc<Self> {
        Arc::new(Self {
            replies: StdMutex::new(replies.into()),
            sent: StdMutex::default(),
            sign_out: StdMutex::default(),
        })
    }
    fn next(&self, cgi: u16, body: Vec<u8>) -> Result<Vec<u8>> {
        self.sent.lock().unwrap().push((cgi, body));
        if let Some(core) = self.sign_out.lock().unwrap().take() {
            core.logout_local("one")?;
        }
        let (expected, reply) = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected request");
        assert_eq!(expected, cgi);
        Ok(reply)
    }
}
impl crate::upstream::Upstream for WeCom {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn contact_rpc_raw(
        &self,
        _: &mut AccountState,
        request: &wechat_protocol::ContactRpc,
    ) -> Result<Vec<u8>> {
        self.next(request.cgi, request.body.clone())
    }
    fn lookup_openim_contact_raw(
        &self,
        _: &mut AccountState,
        username: &str,
        room: Option<&str>,
        ticket: Option<&str>,
    ) -> Result<Vec<u8>> {
        self.next(
            881,
            wechat_protocol::openim::request(username, room, ticket)?,
        )
    }
}
impl Drop for WeCom {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            assert!(
                self.replies.lock().unwrap().is_empty(),
                "replies left unasked"
            );
        }
    }
}

/// The contact-drain fixture (managed profile, connected account) with this
/// upstream in place.
fn fixture(upstream: Arc<WeCom>) -> (tempfile::TempDir, Arc<Store>, Arc<Core>, SessionFence) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&dir.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let mut core = Core::new(store.clone(), None).unwrap();
    let mut state = super::super::tests::state();
    state.database_password = vec![42; 32];
    state.auto_auth_key =
        p::message(&[p::bytes(1, &p::buffer(b"a")), p::bytes(2, &p::buffer(b"b"))]).unwrap();
    state.key_info = vec![4; 180];
    core.test_managed_profile("one", &state).unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
        .unwrap()
        .upstream = upstream;
    let fence = SessionFence {
        authorization: authorization(&state).unwrap(),
        logout_epoch: None,
    };
    (dir, store, core, fence)
}

fn set_sync_key(core: &Core, value: &[u8]) {
    core.store
        .put_runtime(
            "one",
            "received-cursor",
            &core.vault.seal("one", "received-cursor", value).unwrap(),
        )
        .unwrap();
}

fn sync_key(core: &Core) -> Vec<u8> {
    core.cursor("one").unwrap()
}

fn saved(core: &Core) -> Option<wechat_profile::OpenImContactDetails> {
    core.profile_reader_owned("one")
        .unwrap()
        .openim_details(USER)
        .unwrap()
}

fn labels_queued(core: &Core) -> usize {
    core.store
        .runtime_prefix("one", "openim-labels:", 10)
        .unwrap()
        .len()
}

#[tokio::test(flavor = "current_thread")]
async fn an_810_reply_saves_its_contacts_and_merges_the_shared_sync_key() {
    let item = p::message(&[p::uint(1, 400), p::bytes(2, &p::buffer(&record()))]).unwrap();
    let reply = p::message(&[
        ok(),
        p::bytes(
            2,
            &p::message(&[p::uint(1, 1), p::bytes(2, &item)]).unwrap(),
        ),
        p::uint(3, 1),
        p::bytes(4, &p::buffer(&key(&[(22, 9)]))),
    ])
    .unwrap();
    let upstream = WeCom::answer(vec![(810, reply)]);
    let (_dir, store, core, fence) = fixture(upstream.clone());
    set_sync_key(&core, &key(&[(1, 5), (22, 3)]));
    core.run_openim_sync("one", &fence, OpenImTrigger::Push)
        .await
        .unwrap();
    // One request, the continue flag not followed; the key merged by maximum.
    assert_eq!(upstream.sent.lock().unwrap().len(), 1);
    assert_eq!(
        wechat_protocol::wire::decode_cursor(&sync_key(&core)).unwrap(),
        vec![(1, 5), (22, 9)]
    );
    let details = saved(&core).expect("contact saved");
    assert_eq!(
        (details.local_type, details.antispam_ticket.as_str()),
        (5, "v1")
    );
    assert_eq!(labels_queued(&core), 1);
    assert_eq!(store.pending_sync_count("one").unwrap(), 0);
}

#[tokio::test(flavor = "current_thread")]
async fn a_rejected_810_reply_changes_nothing_and_is_kept() {
    let rejected = p::message(&[p::bytes(1, &p::int32(1, -1))]).unwrap();
    let (_dir, store, core, fence) = fixture(WeCom::answer(vec![(810, rejected)]));
    let before = key(&[(1, 5)]);
    set_sync_key(&core, &before);
    core.run_openim_sync("one", &fence, OpenImTrigger::Heartbeat)
        .await
        .unwrap();
    assert_eq!(sync_key(&core), before);
    assert!(store
        .runtime("one", "openim-sync-receipt")
        .unwrap()
        .is_some());
    assert!(saved(&core).is_none());
}

#[tokio::test(flavor = "current_thread")]
async fn the_15031_drain_follows_continue_flags_and_publishes_sync_12_after_applying() {
    let item = |id: u64, payload: &[u8]| {
        p::bytes(
            4,
            &p::message(&[p::uint(1, id), p::bytes(2, payload)]).unwrap(),
        )
    };
    let first = p::message(&[
        ok(),
        p::uint(2, 1),
        p::bytes(3, b"b1"),
        item(400, &record()),
    ])
    .unwrap();
    let last = p::message(&[
        ok(),
        p::uint(2, 0),
        p::bytes(3, b"b2"),
        item(402, &p::bytes(1, USER.as_bytes())),
    ])
    .unwrap();
    let upstream = WeCom::answer(vec![(15031, first), (15031, last)]);
    let (_dir, store, core, fence) = fixture(upstream.clone());
    set_sync_key(&core, &key(&[(1, 5)]));
    core.drain_openim_contact_sync(
        "one",
        &fence,
        ContactSyncScene::Login,
        0,
        OpenImTrigger::Login,
    )
    .await
    .unwrap();
    let sent = upstream.sent.lock().unwrap().clone();
    let scene = |body: &[u8]| p::scalar(&p::decode(body).unwrap(), 2).unwrap();
    assert_eq!((scene(&sent[0].1), scene(&sent[1].1)), (7, 4));
    // The second page carried the first page's buffer.
    assert_eq!(p::data(&p::decode(&sent[1].1).unwrap(), 4).unwrap(), b"b1");
    // Saved by the first page, deleted by the second.
    assert!(saved(&core).is_none());
    assert_eq!(store.pending_openim_sync_count("one").unwrap(), 0);
    assert_eq!(core.profile_openim_buffer("one").unwrap(), b"b2");
    assert!(store
        .runtime("one", "openim-cursor-publication")
        .unwrap()
        .is_none());
}

#[test]
fn unknown_and_malformed_commands_are_skipped_with_their_raw_bytes_kept() {
    let (_dir, store, core, _fence) = fixture(WeCom::answer(vec![]));
    let unknown = SyncCommand {
        id: 401,
        payload: b"keep me".to_vec(),
    };
    let malformed = SyncCommand {
        id: 400,
        payload: unhex("0a0a616263406f70656e696d1a0131"),
    };
    for (command, receipt) in [(&unknown, "openim-t:0"), (&malformed, "openim-t:1")] {
        core.apply_openim_command("one", command, receipt, "live")
            .unwrap();
        assert!(store.runtime("one", receipt).unwrap().is_some());
        assert!(store
            .runtime("one", &format!("skipped-control:{receipt}"))
            .unwrap()
            .is_some());
        let raw = store
            .runtime("one", &format!("sync-control:{receipt}"))
            .unwrap()
            .unwrap();
        let key = format!("sync-control:{receipt}");
        assert_eq!(
            *core.vault.open_record("one", &key, &raw).unwrap(),
            command.payload
        );
    }
    assert!(saved(&core).is_none());
}

#[test]
fn a_staged_page_left_by_a_stop_is_applied_before_its_buffer_is_published() {
    let (_dir, store, core, fence) = fixture(WeCom::answer(vec![]));
    let page = openim_sync::OpenImPage {
        commands: vec![SyncCommand {
            id: 400,
            payload: record(),
        }],
        raw: b"reply".to_vec(),
    };
    let plain = serde_json::to_vec(&page).unwrap();
    store
        .stage_openim_sync(
            "one",
            "openim-contact:left",
            &core
                .vault
                .seal("one", "apply:openim-contact:left", &plain)
                .unwrap(),
            &core
                .vault
                .seal("one", "openim-received-cursor", b"b9")
                .unwrap(),
        )
        .unwrap();
    // Nothing published while the page is pending.
    assert_eq!(store.pending_openim_sync_count("one").unwrap(), 1);
    // The next pass, as after a restart: apply, then publish.
    core.project_contact_pending("one").unwrap();
    core.publish_openim_checkpoint("one", contact_sync::ContactCheckpointGuard::Push(&fence))
        .unwrap();
    assert_eq!(saved(&core).unwrap().local_type, 5);
    assert_eq!(core.profile_openim_buffer("one").unwrap(), b"b9");
}

#[test]
fn a_refresh_command_queues_a_lookup_that_saves_the_current_record() {
    let reply = p::message(&[p::int32(1, 0), p::bytes(2, &record())]).unwrap();
    let upstream = WeCom::answer(vec![(881, reply)]);
    let (_dir, store, core, _fence) = fixture(upstream.clone());
    let refresh = SyncCommand {
        id: 404,
        payload: p::bytes(1, USER.as_bytes()),
    };
    core.apply_openim_command("one", &refresh, "openim-r:0", "live")
        .unwrap();
    assert!(saved(&core).is_none(), "acknowledged without a write");
    assert_eq!(
        store
            .runtime_prefix("one", "openim-refresh:", 10)
            .unwrap()
            .len(),
        1
    );
    core.refresh_contact_remarks("one", true, None).unwrap();
    assert_eq!(saved(&core).unwrap().local_type, 5);
    assert!(store
        .runtime_prefix("one", "openim-refresh:", 10)
        .unwrap()
        .is_empty());
    assert_eq!(labels_queued(&core), 1);
    // No room and no saved ticket for an unknown person: 881 with the name only.
    let sent = upstream.sent.lock().unwrap().clone();
    assert_eq!(
        sent[0].1,
        wechat_protocol::openim::request(USER, None, None).unwrap()
    );
}

#[test]
fn a_refresh_for_a_customer_service_id_queues_nothing() {
    let (_dir, store, core, _fence) = fixture(WeCom::answer(vec![]));
    let refresh = SyncCommand {
        id: 404,
        payload: p::bytes(1, b"desk@kefu.openim"),
    };
    core.apply_openim_command("one", &refresh, "openim-k:0", "live")
        .unwrap();
    assert!(store.runtime("one", "openim-k:0").unwrap().is_some());
    assert!(store
        .runtime_prefix("one", "openim-refresh:", 10)
        .unwrap()
        .is_empty());
}

#[test]
fn an_unreadable_job_is_dropped_instead_of_blocking_the_queue() {
    let (_dir, store, core, _fence) = fixture(WeCom::answer(vec![]));
    let key = format!("openim-refresh:{}", "0".repeat(64));
    store.put_runtime("one", &key, b"not a sealed job").unwrap();
    core.refresh_contact_remarks("one", true, None).unwrap();
    assert!(store.runtime("one", &key).unwrap().is_none());
}

#[test]
fn a_label_fetch_that_left_the_label_out_is_not_repeated_on_every_read() {
    // The 453 reply carries no wording for w01.
    let (_dir, store, core, _fence) = fixture(WeCom::answer(vec![(453, ok())]));
    let contact = SyncCommand {
        id: 400,
        payload: record(),
    };
    core.apply_openim_command("one", &contact, "openim-l:0", "live")
        .unwrap();
    assert_eq!(labels_queued(&core), 1);
    core.refresh_contact_remarks("one", true, None).unwrap();
    assert_eq!(labels_queued(&core), 0);
    let metadata = wechat_profile::PeerOpenImMetadata {
        app_id: Some("wx01".into()),
        wording_id: Some("w01".into()),
        wordings: Vec::new(),
        applications: Vec::new(),
    };
    let reader = core.profile_reader_owned("one").unwrap();
    core.refresh_stale_openim_label("one", &reader, &metadata)
        .unwrap();
    assert_eq!(labels_queued(&core), 0, "fetched within 30 minutes");
    assert!(
        store
            .runtime_prefix("one", "openim-labels-fetched:", 10)
            .unwrap()
            .len()
            == 1
    );
}

#[test]
fn a_waiting_contact_journal_defers_the_wecom_publication() {
    let (_dir, store, core, fence) = fixture(WeCom::answer(vec![]));
    let page = openim_sync::OpenImPage {
        commands: Vec::new(),
        raw: b"reply".to_vec(),
    };
    let plain = serde_json::to_vec(&page).unwrap();
    store
        .stage_openim_sync(
            "one",
            "openim-contact:deferred",
            &core
                .vault
                .seal("one", "apply:openim-contact:deferred", &plain)
                .unwrap(),
            &core
                .vault
                .seal("one", "openim-received-cursor", b"b7")
                .unwrap(),
        )
        .unwrap();
    core.project_contact_pending("one").unwrap();
    // An interrupted contact publication: appending sync_12 now would make
    // its journal stale, so nothing is published or journaled.
    store
        .put_runtime("one", "contact-cursor-publication", b"waiting")
        .unwrap();
    core.publish_openim_checkpoint("one", contact_sync::ContactCheckpointGuard::Push(&fence))
        .unwrap();
    assert!(core.profile_openim_buffer("one").unwrap().is_empty());
    assert!(store
        .runtime("one", "openim-cursor-publication")
        .unwrap()
        .is_none());
    store
        .clear_runtime("one", "contact-cursor-publication")
        .unwrap();
    core.publish_openim_checkpoint("one", contact_sync::ContactCheckpointGuard::Push(&fence))
        .unwrap();
    assert_eq!(core.profile_openim_buffer("one").unwrap(), b"b7");
}

#[tokio::test(flavor = "current_thread")]
async fn the_contact_drain_echoes_the_notify_sequence_and_sends_0_at_login() {
    // ReliableSyncResponse pages, hand-written: {1: ok, 2: flag, 3: sync_11}.
    let page = |flag: u64, value: u64| {
        let cursor = p::bytes(
            1,
            &p::message(&[p::uint(1, 11), p::uint(2, value)]).unwrap(),
        );
        p::message(&[ok(), p::uint(2, flag), p::bytes(3, &cursor)]).unwrap()
    };
    let upstream = WeCom::answer(vec![
        (8674, page(1, 1)),
        (8674, page(0, 2)),
        (8674, page(0, 3)),
    ]);
    let (_dir, _store, core, fence) = fixture(upstream.clone());
    set_sync_key(&core, &key(&[(1, 5)]));
    core.drain_contact_sync("one", &fence, ContactSyncScene::Notified, 0x4000004)
        .await
        .unwrap();
    core.drain_contact_sync("one", &fence, ContactSyncScene::Login, 0)
        .await
        .unwrap();
    let sent = upstream.sent.lock().unwrap().clone();
    let request = |body: &[u8]| {
        let fields = p::decode(body).unwrap();
        (
            p::scalar(&fields, 2).unwrap(),
            p::scalar(&fields, 3).unwrap(),
        )
    };
    // A notice's sequence on scene 3, kept on the scene 4 page; 0 at login.
    let scenes: Vec<_> = sent.iter().map(|(_, body)| request(body)).collect();
    assert_eq!(scenes, [(3, 0x4000004), (4, 0x4000004), (7, 0)]);
}

/// A push connection the contact drain never uses.
struct UnusedPush;
impl crate::upstream::PushConnection for UnusedPush {
    fn sync(
        &mut self,
        _: &mut AccountState,
        _: &[u8],
        _: u32,
    ) -> Result<wechat_protocol::wire::SyncBatch> {
        anyhow::bail!("unexpected sync")
    }
    fn heartbeat(
        &mut self,
        _: &mut AccountState,
        _: &[u8],
    ) -> Result<wechat_protocol::wire::Heartbeat> {
        anyhow::bail!("unexpected heartbeat")
    }
    fn poll(
        &mut self,
        _: std::time::Duration,
    ) -> Result<Option<wechat_protocol::push::Notification>> {
        anyhow::bail!("unexpected poll")
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_failed_notified_contact_drain_is_recorded_and_the_push_session_goes_on() {
    // A rejected 8674 reply, {1: {1: 1}}.
    let rejected = p::bytes(1, &p::uint(1, 1));
    let upstream = WeCom::answer(vec![(8674, rejected)]);
    let (_dir, store, core, fence) = fixture(upstream);
    set_sync_key(&core, &key(&[(1, 5)]));
    let notice = wechat_protocol::push::Notification {
        command: 356,
        selector: 0,
    };
    assert!(notice.is_contact_notice());
    core.on_push_notice("one", Box::new(UnusedPush), &fence, notice)
        .await
        .unwrap();
    // Counted, not logged as an event.
    let failed = core
        .sync_counts()
        .get(&crate::SyncWork::ContactSyncFailed)
        .copied();
    assert_eq!(failed, Some(1));
    assert!(!store
        .events("one", 0, 200)
        .unwrap()
        .iter()
        .any(|e| e.kind == "contacts.sync"));
}

#[tokio::test(flavor = "current_thread")]
async fn a_contact_sync_at_sign_in_goes_on_when_its_position_cannot_be_saved() {
    // The save fails before or after it was journaled, here or by a version
    // that didn't record the received position. The next sync or recovery then
    // saves both positions.
    for (journal, recover) in [
        (None, false),
        (None, true),
        (Some(("contact", "current")), false),
        (Some(("contact", "older version")), true),
        (Some(("openim", "current")), true),
        (Some(("openim", "older version")), false),
    ] {
        contact_sync_with_a_failing_save(journal, recover).await;
    }
}

async fn contact_sync_with_a_failing_save(journal: Option<(&str, &str)>, recover: bool) {
    let position = |value: u64| {
        let entry = p::message(&[p::uint(1, 11), p::uint(2, value)]).unwrap();
        p::bytes(1, &entry)
    };
    let contacts =
        |value| p::message(&[ok(), p::uint(2, 0), p::bytes(3, &position(value))]).unwrap();
    let wecom = |buffer: &[u8]| p::message(&[ok(), p::uint(2, 0), p::bytes(3, buffer)]).unwrap();
    let upstream = WeCom::answer(vec![
        (8674, contacts(1)),
        (15031, wecom(b"b1")),
        (8674, contacts(2)),
        (15031, wecom(b"b2")),
        (8674, contacts(3)),
    ]);
    let (_dir, store, core, fence) = fixture(upstream.clone());
    set_sync_key(&core, &key(&[(1, 5)]));
    let login = || core.drain_contact_sync("one", &fence, ContactSyncScene::Login, 0);
    let wecom_login = || {
        let trigger = OpenImTrigger::Login;
        core.drain_openim_contact_sync("one", &fence, ContactSyncScene::Login, 0, trigger)
    };
    login().await.unwrap();
    wecom_login().await.unwrap();
    assert_eq!(core.profile_contact_cursor("one").unwrap(), position(1));
    let (_, identity, store_path) = core.contact_store("one").unwrap();
    let path = store_path.with_extension("crc");
    let healthy = std::fs::read(&path).unwrap();
    if let Some((stream, version)) = journal {
        let cursor = match stream {
            "contact" => position(9),
            _ => b"b9".to_vec(),
        };
        let put = |key: &str, plain: &[u8]| {
            let sealed = core.vault.seal("one", key, plain).unwrap();
            store.put_runtime("one", key, &sealed).unwrap();
            sealed
        };
        let received = put(&format!("{stream}-received-cursor"), &cursor);
        let journal = contact_sync::Publication {
            username: identity.username.clone(),
            data: std::fs::read(&store_path).unwrap(),
            metadata: healthy.clone(),
            cursor,
            received: match version {
                "current" => received,
                _ => Vec::new(),
            },
            rewrite: false,
        };
        let plain = serde_json::to_vec(&journal).unwrap();
        put(&format!("{stream}-cursor-publication"), &plain);
    }
    // Damage the store both positions are kept in: every save is refused.
    let mut damaged = healthy.clone();
    damaged[0] ^= 1;
    std::fs::write(&path, &damaged).unwrap();
    store.clear_runtime("one", "contact-sync-ready").unwrap();
    login().await.unwrap();
    let ready = store.runtime("one", "contact-sync-ready").unwrap();
    assert!(ready.is_some(), "the contact sync didn't finish");
    wecom_login().await.unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), damaged);
    let failed = crate::SyncWork::ProfileCheckpointFailed;
    // A waiting WeCom save holds the contact save back, so only it fails.
    let wecom_waits = journal.is_some_and(|(stream, _)| stream == "openim");
    assert!(core.sync_counts()[&failed] >= if wecom_waits { 1 } else { 2 });
    // Nothing is lost: once the store can be written, both newest positions
    // are saved.
    std::fs::write(&path, &healthy).unwrap();
    if recover {
        core.recover_projection("one").unwrap();
    } else {
        let guard = contact_sync::ContactCheckpointGuard::Push(&fence);
        if wecom_waits {
            core.publish_openim_checkpoint("one", guard).unwrap();
        }
        core.publish_contact_checkpoint("one", &fence).unwrap();
        core.publish_openim_checkpoint("one", guard).unwrap();
    }
    assert_eq!(core.profile_contact_cursor("one").unwrap(), position(2));
    assert_eq!(core.profile_openim_buffer("one").unwrap(), b"b2");
    assert!(!store.pending_cursor_projection("one").unwrap());
    login().await.unwrap();
    assert_eq!(core.profile_contact_cursor("one").unwrap(), position(3));
    assert!(upstream.replies.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn a_contact_sync_stops_when_its_session_ended_during_a_failed_save() {
    let (_dir, _store, core, fence) = fixture(WeCom::answer(vec![]));
    let failed = Err(anyhow::anyhow!("synthetic"));
    core.logout_local("one").unwrap();
    let ended = core
        .contact_position_saved("one", &fence, failed)
        .unwrap_err();
    // The WeCom drain, whose other failures don't end the push session, stops
    // it too.
    assert!(core.openim_outcome("one", Err(ended)).is_err());
}

#[tokio::test(flavor = "current_thread")]
async fn a_contact_sync_stops_when_the_profile_belongs_to_another_account() {
    let (_dir, _store, core, fence) = fixture(WeCom::answer(vec![]));
    let saved = |error: anyhow::Error| core.contact_position_saved("one", &fence, Err(error));
    let mismatch = codes::CONTACT_PUBLICATION_IDENTITY_OR_GENERATION_MISMATCH;
    assert!(saved(anyhow::anyhow!(mismatch)).is_err());
    assert!(saved(wechat_profile::ProfileError::AccountMismatch.into()).is_err());
    assert!(saved(anyhow::anyhow!("synthetic")).is_ok());
}

#[test]
fn a_group_lookup_answered_after_a_sign_out_saves_nothing() {
    for signs_out in [false, true] {
        // Written by hand: {1: {1: 0}, 2: {1: "g@im.chatroom", 9: 2}}.
        let reply = unhex("0a02080012110a0d6740696d2e63686174726f6f6d4802");
        let upstream = WeCom::answer(vec![(407, reply)]);
        let (_dir, _store, core, _fence) = fixture(upstream.clone());
        let refresh = SyncCommand {
            id: 404,
            payload: p::bytes(1, b"g@im.chatroom"),
        };
        core.apply_openim_command("one", &refresh, "openim-g:0", "live")
            .unwrap();
        if signs_out {
            *upstream.sign_out.lock().unwrap() = Some(core.clone());
        }
        let ran = core.refresh_contact_remarks("one", true, None);
        assert_eq!(upstream.sent.lock().unwrap().len(), 1, "it was asked");
        let saved = core
            .profile_reader_owned("one")
            .unwrap()
            .contact("g@im.chatroom");
        assert_eq!(saved.is_ok(), !signs_out, "{ran:?}");
    }
}
