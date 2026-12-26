//! Marking a chat unread here, on another device, and clearing the mark.
use super::{UnreadAttempt, UNREAD_ATTEMPT};
use crate::moments_sync::tests::{login_state, OWN};
use crate::upstream::{Upstream, UpstreamKind};
use crate::{CatalogQuery, Core, ThreadUnreadMark, ThreadUnreadSyncState, ThreadUpdatedEvent};
use anyhow::Result;
use serde_json::Value;
use std::collections::{BTreeSet, VecDeque};
use std::sync::{Arc, Mutex};
use wechat_error::codes;
use wechat_profile::{RawFields, SqlValue};
use wechat_protocol::protobuf as p;
use wechat_protocol::wire::SyncCommand;
use wechat_protocol::{
    AccountState, Service, ServiceRejected, SessionMark, SessionMarkNotification,
    SessionReadNotification, SessionReadReply,
};
use wechat_store::runtime_keys::{runtime_kind, RuntimeLookup};
use wechat_store::{EventKind, Store};

/// One notification the daemon sent, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Sent {
    Mark(String, SessionMark),
    /// A read through the message with this server ID.
    Read(String),
}

#[derive(Default)]
struct MarkUpstream {
    sent: Mutex<Vec<Sent>>,
    ids: Mutex<BTreeSet<String>>,
    replies: Mutex<VecDeque<Result<SessionReadReply>>>,
}

impl MarkUpstream {
    fn reply(&self, sent: Sent, id: &str) -> Result<SessionReadReply> {
        let new = self.ids.lock().unwrap().insert(id.to_owned());
        assert!(new, "each notification has its own ID");
        self.sent.lock().unwrap().push(sent);
        self.replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Ok(SessionReadReply {
                service_code: 0,
                accepted: true,
            }))
    }
    fn take(&self) -> Vec<Sent> {
        std::mem::take(&mut self.sent.lock().unwrap())
    }
}

impl Upstream for MarkUpstream {
    fn kind(&self) -> UpstreamKind {
        UpstreamKind::Native
    }
    fn notify_session_mark(
        &self,
        _state: &mut AccountState,
        notification: &SessionMarkNotification,
    ) -> Result<SessionReadReply> {
        let peer = &notification.peer_username;
        assert!(notification.client_message_id.starts_with(peer.as_str()));
        self.reply(
            Sent::Mark(peer.clone(), notification.mark),
            &notification.client_message_id,
        )
    }
    fn notify_read(
        &self,
        _state: &mut AccountState,
        notification: &SessionReadNotification,
    ) -> Result<SessionReadReply> {
        self.reply(
            Sent::Read(notification.last_message_server_id.clone()),
            &notification.client_message_id,
        )
    }
}

struct Lab {
    _directory: tempfile::TempDir,
    core: Arc<Core>,
    upstream: Arc<MarkUpstream>,
}

impl Lab {
    /// A signed-in account with one received message from `peer`.
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&directory.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let upstream = Arc::new(MarkUpstream::default());
        let core = Core::with_upstream(store.clone(), None, upstream.clone()).unwrap();
        core.test_managed_profile("one", &login_state()).unwrap();
        store.put_runtime("one", "desired", b"connected").unwrap();
        store
            .mark_validated_if_active("one", &core.ownership_generation)
            .unwrap();
        let lab = Self {
            _directory: directory,
            core,
            upstream,
        };
        lab.receive(1, "peer", OWN, b"hello", 71, 1_000);
        // The first view opens the databases, which creates their WAL files and
        // so changes the profile generation in every read-state version.
        lab.row("peer");
        lab
    }

    fn receive(&self, kind: u64, from: &str, to: &str, content: &[u8], server: u64, time: u64) {
        let command = SyncCommand {
            id: 5,
            payload: p::message(&[
                p::uint(1, server),
                p::bytes(2, &p::bytes(1, from.as_bytes())),
                p::bytes(3, &p::bytes(1, to.as_bytes())),
                p::uint(4, kind),
                p::bytes(5, &p::bytes(1, content)),
                p::uint(6, 0),
                p::uint(7, 0),
                p::bytes(8, &p::buffer(b"")),
                p::uint(9, time),
                p::bytes(10, b"<msgsource/>"),
                p::uint(12, server),
                p::uint(13, server),
            ])
            .unwrap(),
        };
        self.core
            .apply_sync_command(
                "one",
                &command,
                &format!("projected:batch-{server}:1"),
                "live",
            )
            .unwrap();
    }

    /// Add a session row without messages, as an emptied chat has.
    fn empty_chat(&self, thread: &str) {
        self.chat_without_messages(thread, 0);
    }

    fn chat_without_messages(&self, thread: &str, unread: i64) {
        let options = self.core.write_options("one", "empty-chat").unwrap();
        let (location, keys) = self.core.profile_location_keys("one").unwrap();
        let reader = self.core.profile_reader_owned("one").unwrap();
        let mut session: RawFields = reader
            .schemas()
            .iter()
            .flat_map(|schema| &schema.tables)
            .find(|table| table.name == "SessionTable")
            .unwrap()
            .columns
            .iter()
            .filter(|column| column.name != "username")
            .map(|column| (column.name.clone(), SqlValue::Null))
            .collect();
        session.insert("unread_count".into(), SqlValue::Integer(unread.to_string()));
        session.insert("last_timestamp".into(), SqlValue::Integer("900".into()));
        drop(reader);
        wechat_profile::apply_session_projection(&location, &keys, thread, &session, &options)
            .unwrap();
    }

    fn row(&self, thread: &str) -> Value {
        let detail = self.core.catalog_item("one", "threads", thread).unwrap();
        let page = self
            .core
            .catalog_page("one", "threads", None, &CatalogQuery::default())
            .unwrap();
        let listed = page["items"].as_array().unwrap();
        let listed = listed.iter().find(|row| row["id"] == thread).unwrap();
        for field in ["unreadCount", "markedUnread", "badgeCount"] {
            assert_eq!(listed[field], detail[field]);
        }
        detail
    }

    /// The chat's unread count, mark and badge, as the list and detail show them.
    fn unread(&self, thread: &str) -> (i64, bool, i64) {
        let row = self.row(thread);
        (
            row["unreadCount"].as_i64().unwrap_or(0),
            row["markedUnread"].as_bool().unwrap(),
            row["badgeCount"].as_i64().unwrap_or(0),
        )
    }

    async fn mark(&self, thread: &str) -> Result<ThreadUnreadMark> {
        self.core.mark_thread_unread("one", thread).await
    }

    async fn read(&self, thread: &str) -> Value {
        let row = self.row(thread);
        let version = row["readStateVersion"].as_str().unwrap();
        self.core
            .mark_thread_read("one", thread, version)
            .await
            .unwrap()
    }

    /// The receipts of reads that were already sent.
    fn read_receipts(&self) -> usize {
        let store = &self.core.store;
        let receipts = store.runtime_prefix("one", "thread-read-notification:", 9);
        receipts.unwrap().len()
    }

    fn mark_events(&self) -> Vec<ThreadUpdatedEvent> {
        self.core
            .store
            .events("one", 0, 200)
            .unwrap()
            .into_iter()
            .filter(|event| event.kind == EventKind::ThreadUpdated.as_str())
            .map(|event| serde_json::from_value::<ThreadUpdatedEvent>(event.data).unwrap())
            .filter(|event| event.marked_unread.is_some())
            .collect()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_read_chat_can_be_marked_unread_and_each_later_read_is_sent() {
    let lab = Lab::new();
    assert_eq!(lab.unread("peer"), (1, false, 1));
    lab.read("peer").await;
    assert_eq!(lab.unread("peer"), (0, false, 0));
    assert_eq!(lab.upstream.take(), [Sent::Read("71".into())]);

    for _ in 0..2 {
        let marked = lab.mark("peer").await.unwrap();
        assert_eq!(marked.remote_sync, ThreadUnreadSyncState::Accepted);
        assert_eq!(marked.service_code, Some(0));
        assert_eq!(
            marked.read_state_version,
            lab.row("peer")["readStateVersion"]
        );
        assert_eq!(lab.unread("peer"), (0, true, 1));
        // The last message is the one already reported read; the other devices
        // still hear that the mark is gone.
        let read = lab.read("peer").await;
        assert_eq!(read["phoneNotification"]["state"], "accepted");
        assert_eq!(lab.unread("peer"), (0, false, 0));
        assert_eq!(
            lab.upstream.take(),
            [
                Sent::Mark("peer".into(), SessionMark::Unread),
                Sent::Read("71".into())
            ]
        );
    }
    // Without a mark, the same read is still sent only once.
    lab.read("peer").await;
    assert_eq!(lab.upstream.take(), []);
    let events = lab.mark_events();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].marked_unread, Some(true));
    assert_eq!(events[0].source, None);
}

/// A reply that carries a refusal itself, inside an accepted envelope.
fn refused(service_code: i32) -> anyhow::Result<SessionReadReply> {
    Ok(SessionReadReply {
        service_code,
        accepted: false,
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repeating_a_mark_notifies_again_and_a_new_message_adds_to_it() {
    let lab = Lab::new();
    lab.read("peer").await;
    lab.upstream.take();
    lab.upstream
        .replies
        .lock()
        .unwrap()
        .extend([Err(anyhow::anyhow!("lost reply")), refused(-2)]);
    let failed = lab.mark("peer").await.unwrap();
    assert_eq!(failed.remote_sync, ThreadUnreadSyncState::Failed);
    assert_eq!(failed.service_code, None);
    assert_eq!(lab.unread("peer"), (0, true, 1));
    let rejected = lab.mark("peer").await.unwrap();
    assert_eq!(rejected.remote_sync, ThreadUnreadSyncState::Rejected);
    assert_eq!(rejected.service_code, Some(-2));
    assert_eq!(lab.upstream.take().len(), 2);
    // Every accepted request is announced, so a retry replaces a lost event.
    assert_eq!(lab.mark_events().len(), 2);
    lab.receive(1, "peer", OWN, b"again", 72, 1_100);
    assert_eq!(lab.unread("peer"), (1, true, 2));
    lab.read("peer").await;
    assert_eq!(lab.unread("peer"), (0, false, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unsettled_read_of_a_marked_chat_never_reports_the_earlier_receipt() {
    let lab = Lab::new();
    let state = |read: &Value| read["phoneNotification"]["state"].clone();
    assert_eq!(state(&lab.read("peer").await), "accepted");
    lab.mark("peer").await.unwrap();
    lab.upstream.take();
    // The reply to the second read is lost. Asking again says so and sends nothing.
    let lost = Err(anyhow::anyhow!("lost reply"));
    lab.upstream.replies.lock().unwrap().push_back(lost);
    assert_eq!(state(&lab.read("peer").await), "needs_review");
    assert_eq!(state(&lab.read("peer").await), "needs_review");
    assert_eq!(lab.upstream.take(), [Sent::Read("71".into())]);

    // The daemon stops once the profile is read, before the notification: these
    // are the steps `mark_thread_read` has taken by then.
    lab.mark("peer").await.unwrap();
    lab.upstream.take();
    assert_eq!(lab.read_receipts(), 0);
    let version = lab.row("peer")["readStateVersion"].clone();
    lab.core
        .project_thread_read("one", "peer", 1_000, version.as_str().unwrap())
        .unwrap();
    assert_eq!(lab.unread("peer"), (0, false, 0));
    assert_eq!(state(&lab.read("peer").await), "accepted");
    assert_eq!(lab.upstream.take(), [Sent::Read("71".into())]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reading_a_marked_chat_without_a_usable_message_clears_its_count_too() {
    let lab = Lab::new();
    lab.chat_without_messages("counted", 3);
    lab.mark("counted").await.unwrap();
    assert_eq!(lab.unread("counted"), (3, true, 3));
    lab.read("counted").await;
    assert_eq!(lab.unread("counted"), (0, false, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_empty_chat_is_marked_and_read_without_naming_a_message() {
    let lab = Lab::new();
    lab.empty_chat("quiet");
    lab.mark("quiet").await.unwrap();
    let row = lab.row("quiet");
    assert_eq!(row["markedUnread"], true);
    let stale = lab.core.mark_thread_read("one", "quiet", "stale").await;
    assert!(codes::READ_STATE_CONFLICT.is_in(&stale.unwrap_err()));
    let read = lab.read("quiet").await;
    assert_eq!(read["phoneNotification"]["state"], "accepted");
    assert_eq!(read["version"], lab.row("quiet")["readStateVersion"]);
    assert_eq!(lab.row("quiet")["markedUnread"], false);
    assert_eq!(
        lab.upstream.take(),
        [
            Sent::Mark("quiet".into(), SessionMark::Unread),
            Sent::Mark("quiet".into(), SessionMark::Read)
        ]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unknown_and_unsupported_chats_are_refused_before_anything_changes() {
    let lab = Lab::new();
    let unknown = lab.mark("nobody").await.unwrap_err();
    assert!(codes::NOT_FOUND.is_in(&unknown));
    for thread in [
        OWN,
        "gh_synthetic",
        "brandsessionholder",
        "notifymessage",
        "synthetic@app",
        "synthetic@kefu.openim",
    ] {
        lab.empty_chat(thread);
        let refused = lab.mark(thread).await.unwrap_err();
        assert!(codes::ORDINARY_THREAD_REQUIRED.is_in(&refused), "{thread}");
        assert_eq!(lab.row(thread)["markedUnread"], false);
    }
    for thread in [
        "filehelper",
        "room@chatroom",
        "synthetic@openim",
        "synthetic@weclaw",
    ] {
        lab.empty_chat(thread);
        lab.mark(thread).await.unwrap();
    }
    assert_eq!(lab.upstream.take().len(), 4);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_devices_mark_and_read_are_applied_once_and_not_sent_back() {
    let lab = Lab::new();
    lab.read("peer").await;
    lab.upstream.take();
    let unread = REMOTE_UNREAD;
    for _ in 0..2 {
        lab.receive(51, OWN, "peer", unread, 80, 1_200);
    }
    assert_eq!(lab.unread("peer"), (0, true, 1));
    let events = lab.mark_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].source.as_deref(), Some("remote_sync"));
    assert_eq!(events[0].origin.as_deref(), Some("live"));
    // Reading the chat here tells the other device, though this last message was
    // already reported read. Then the other device marks it again.
    lab.read("peer").await;
    assert_eq!(lab.unread("peer"), (0, false, 0));
    assert_eq!(lab.upstream.take(), [Sent::Read("71".into())]);
    lab.receive(51, OWN, "peer", unread, 84, 1_250);
    assert_eq!(lab.unread("peer"), (0, true, 1));
    // The other device clears the mark by opening, leaving or reading the chat.
    for (server, operation) in [(85, 2), (87, 5), (89, 1)] {
        lab.receive(51, OWN, "peer", unread, server, 1_260);
        assert_eq!(lab.unread("peer"), (0, true, 1), "{operation}");
        let read = format!(
            r#"<msg><op id="{operation}"><username>peer</username><name>lastMessage</name><arg>{{"messageSvrId":"71","MsgCreateTime":"1000"}}</arg></op></msg>"#
        );
        lab.receive(51, OWN, "peer", read.as_bytes(), server + 1, 1_300);
        assert_eq!(lab.unread("peer"), (0, false, 0), "{operation}");
    }
    let marks = lab.mark_events().len();
    // A chat without a session row gets none, and the notice is finished.
    lab.receive(51, OWN, "nobody", unread, 82, 1_400);
    assert!(lab.core.catalog_item("one", "threads", "nobody").is_err());
    assert_eq!(lab.mark_events().len(), marks);
    assert_eq!(lab.upstream.take(), []);
    let skipped = |lab: &Lab| {
        let rows = lab.core.store.runtime_prefix("one", "skipped-control:", 9);
        rows.unwrap().len()
    };
    // Opening and leaving also keep the parts of their notices that have no
    // effect here; the unread marks leave nothing over.
    let kept = skipped(&lab);
    // A form that is not established is kept as a skipped control.
    let other = br#"<msg><op id="13"><username>someone</username></op></msg>"#;
    lab.receive(51, OWN, "peer", other, 83, 1_500);
    assert_eq!(lab.unread("peer"), (0, false, 0));
    assert_eq!(skipped(&lab), kept + 1);
}

const REMOTE_UNREAD: &[u8] = br#"<msg><op id='13'><name>lastMessage</name><arg>{"messageSvrId":"1234567890123456789","MsgCreateTime":"1700000000000"}</arg></op></msg>"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_empty_chat_stays_marked_until_its_read_is_answered() {
    let lab = Lab::new();
    lab.empty_chat("quiet");
    lab.mark("quiet").await.unwrap();
    let lost = Err(anyhow::anyhow!("lost reply"));
    let refuse = |code| Err(ServiceRejected::new(Service::NativeEnvelope, code).into());
    lab.upstream.replies.lock().unwrap().extend([
        lost,
        refuse(ServiceRejected::SESSION_REJECTED),
        refused(ServiceRejected::SESSION_REJECTED),
        refuse(-2),
    ]);
    let version = lab.row("quiet")["readStateVersion"].clone();
    let read = lab.read("quiet").await;
    assert_eq!(read["phoneNotification"]["state"], "needs_review");
    assert_eq!(read["phoneNotification"]["retryable"], true);
    assert_eq!(read["version"], version);
    assert_eq!(lab.row("quiet")["markedUnread"], true);
    // A lapsed session refuses every request, so this is no answer either,
    // whether the envelope or the reply in it says so.
    for _ in 0..2 {
        let read = lab.read("quiet").await;
        assert_eq!(read["phoneNotification"]["state"], "needs_review");
        assert_eq!(read["phoneNotification"]["serviceCode"], -13);
        assert_eq!(lab.row("quiet")["markedUnread"], true);
    }
    // A rejection is an answer: asking again would not change it.
    let read = lab.read("quiet").await;
    assert_eq!(read["phoneNotification"]["state"], "rejected");
    assert_eq!(read["phoneNotification"]["serviceCode"], -2);
    assert_eq!(read["phoneNotification"]["retryable"], false);
    assert_eq!(lab.row("quiet")["markedUnread"], false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interrupted_read_is_finished_before_a_newer_mark() {
    let lab = Lab::new();
    let store = &lab.core.store;
    for remote in [false, true] {
        // The daemon stopped after recording the read and before applying it.
        let row = lab.row("peer");
        let intent = serde_json::json!({
            "threadReadTime": 1_000,
            "expectedVersion": row["readStateVersion"],
        });
        let counter = store.read_version("one", "peer").unwrap();
        store.begin_read("one", "peer", &counter, &intent).unwrap();
        assert_eq!(store.pending_read_intents("one").unwrap().len(), 1);
        if remote {
            lab.receive(51, OWN, "peer", REMOTE_UNREAD, 90, 1_200);
        } else {
            lab.mark("peer").await.unwrap();
        }
        // Nothing is left for recovery to replay over the mark.
        assert!(store.pending_read_intents("one").unwrap().is_empty());
        assert_eq!(lab.unread("peer"), (0, true, 1), "remote: {remote}");
        lab.read("peer").await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repeating_an_interrupted_remote_mark_never_undoes_a_later_read() {
    let lab = Lab::new();
    lab.read("peer").await;
    let store = &lab.core.store;
    // The first attempt stopped before its receipt was saved.
    let interrupted = |server: u64| {
        let version = store.read_version("one", "peer").unwrap();
        let key = format!("{UNREAD_ATTEMPT}projected:batch-{server}:1");
        let attempt = UnreadAttempt {
            thread: "peer".into(),
            read_version: version,
            superseded: false,
        };
        store
            .put_runtime("one", &key, &serde_json::to_vec(&attempt).unwrap())
            .unwrap();
    };
    interrupted(90);
    lab.receive(51, OWN, "peer", REMOTE_UNREAD, 90, 1_200);
    assert_eq!(lab.unread("peer"), (0, true, 1));
    let events = lab.mark_events().len();
    interrupted(91);
    lab.read("peer").await;
    lab.receive(51, OWN, "peer", REMOTE_UNREAD, 91, 1_200);
    assert_eq!(lab.unread("peer"), (0, false, 0));
    assert_eq!(lab.mark_events().len(), events);
    // Finished marks leave no attempt behind, and retention knows both notes.
    let attempts = store.runtime_prefix("one", UNREAD_ATTEMPT, 9).unwrap();
    assert!(attempts.is_empty());
    for note in ["event:remote-thread-unread:", UNREAD_ATTEMPT] {
        let key = format!("{note}projected:batch-90:1");
        assert!(matches!(runtime_kind(&key), RuntimeLookup::Kind(_)));
    }
    let receipt = store.runtime("one", "projected:batch-91:1").unwrap();
    assert!(receipt.is_some());
    // A read on another device is newer than a mark still waiting, too, by
    // reading, opening or leaving the chat.
    for (server, operation) in [(92, 1), (94, 2), (96, 5)] {
        lab.receive(51, OWN, "peer", REMOTE_UNREAD, server + 100, 1_200);
        interrupted(server);
        let read = format!(
            r#"<msg><op id="{operation}"><username>peer</username><name>lastMessage</name><arg>{{"messageSvrId":"71","MsgCreateTime":"1000"}}</arg></op></msg>"#
        );
        lab.receive(51, OWN, "peer", read.as_bytes(), server + 1, 1_300);
        lab.receive(51, OWN, "peer", REMOTE_UNREAD, server, 1_200);
        assert_eq!(lab.unread("peer"), (0, false, 0), "{operation}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_read_is_sent_again_after_a_late_remote_read_but_not_for_a_stale_request() {
    let lab = Lab::new();
    lab.read("peer").await;
    lab.receive(51, OWN, "peer", REMOTE_UNREAD, 90, 1_200);
    // A request for an older view changes nothing, the receipt included.
    let stale = lab.core.mark_thread_read("one", "peer", "stale").await;
    assert!(codes::READ_STATE_CONFLICT.is_in(&stale.unwrap_err()));
    assert_eq!(lab.read_receipts(), 1);
    assert_eq!(lab.unread("peer"), (0, true, 1));
    // Another device's earlier read arrives after the chat is marked here. The
    // mark is gone, but the other devices were told of it and need the read.
    lab.mark("peer").await.unwrap();
    let read = br#"<msg><op id="1"><username>peer</username><name>lastMessage</name><arg>{"messageSvrId":"71","MsgCreateTime":"1000"}</arg></op></msg>"#;
    lab.receive(51, OWN, "peer", read, 91, 1_300);
    assert_eq!(lab.unread("peer"), (0, false, 0));
    lab.upstream.take();
    lab.read("peer").await;
    assert_eq!(lab.upstream.take(), [Sent::Read("71".into())]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opening_a_marked_chat_whose_last_entry_has_no_server_id_clears_it() {
    let lab = Lab::new();
    lab.read("peer").await;
    let read = |operation: u32| {
        format!(
            r#"<msg><op id="{operation}"><username>peer</username><name>lastMessage</name><arg>{{"messageSvrId":"0","MsgCreateTime":"1700000000123"}}</arg></op></msg>"#
        )
    };
    for (server, operation, time) in [(90, 2, 1_300), (100, 5, 1_500)] {
        let read = read(operation);
        lab.receive(51, OWN, "peer", REMOTE_UNREAD, server, time - 100);
        assert_eq!(lab.unread("peer"), (0, true, 1));
        lab.receive(51, OWN, "peer", read.as_bytes(), server + 1, time);
        assert_eq!(lab.unread("peer"), (0, false, 0), "{operation}");
        // A message sent after that read is processed before it: the notice's
        // own time decides, so the message stays unread.
        lab.receive(1, "peer", OWN, b"later", server + 2, time + 50);
        lab.receive(51, OWN, "peer", read.as_bytes(), server + 3, time);
        assert_eq!(lab.unread("peer"), (1, false, 1), "{operation}");
        lab.read("peer").await;
        // A mark set here before an older read arrives is removed by it, as in
        // the official client, which keeps no time for a mark. The other
        // devices were told of the mark, so the next read is still sent.
        lab.mark("peer").await.unwrap();
        lab.receive(51, OWN, "peer", read.as_bytes(), server + 4, time);
        assert_eq!(lab.unread("peer"), (0, false, 0), "{operation}");
        lab.upstream.take();
        lab.read("peer").await;
        assert_eq!(lab.upstream.take(), [Sent::Read((server + 2).to_string())]);
    }
}
