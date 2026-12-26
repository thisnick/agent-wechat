//! ClawBot messages through the daemon: storing and events, the stream's own
//! position, a page read twice, a refused page, the read notice, and which
//! sends and forwards the ClawBot service takes. Values are made up.
use super::*;
use std::collections::VecDeque;
use std::sync::Mutex as StdMutex;
use wechat_protocol::protobuf as p;

const BOT: &str = "bot@weclaw";
const OWN: &str = "synthetic_self";
/// The server ID the fake upstream gives a sent text.
const SENT_ID: u64 = 900;

/// The flag with which the fake upstream refuses contact requests.
const REFUSED: u32 = u32::MAX;

/// Answers ClawBot pages in order, keeping the positions it was sent, and
/// accepts texts and read notices. Every other request fails, as `Upstream` does by default.
struct Bot {
    pages: StdMutex<VecDeque<Result<BypSyncPage>>>,
    sent: StdMutex<Vec<Vec<u8>>>,
    texts: StdMutex<Vec<String>>,
    reads: StdMutex<Vec<(String, String, u32)>>,
    /// Contact requests and setting changes, by command number.
    contacts: StdMutex<Vec<u16>>,
    /// The flag of the chat's contact record.
    flag: std::sync::atomic::AtomicU32,
}
impl crate::upstream::Upstream for Bot {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn clawbot_sync(&self, _: &mut AccountState, position: &[u8]) -> Result<BypSyncPage> {
        self.sent.lock().unwrap().push(position.to_vec());
        self.pages
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected request")
    }
    fn contact_rpc_raw(
        &self,
        _: &mut AccountState,
        request: &wechat_protocol::ContactRpc,
    ) -> Result<Vec<u8>> {
        self.contacts.lock().unwrap().push(request.cgi);
        let flag = self.flag.load(Ordering::Relaxed);
        if flag == REFUSED {
            return Ok(p::bytes(1, &p::int32(1, -1)));
        }
        let ok = p::bytes(1, &p::uint(1, 0));
        if request.cgi != wechat_protocol::byp_contact::CONTACT_CGI {
            return Ok(ok);
        }
        let record = p::message(&[
            p::bytes(1, &p::bytes(1, BOT.as_bytes())),
            p::bytes(2, &p::bytes(1, b"Helper")),
            p::uint(7, u32::MAX.into()),
            p::uint(8, flag.into()),
        ])?;
        p::message(&[
            ok,
            p::bytes(2, &p::message(&[p::uint(1, 1), p::bytes(2, &record)])?),
        ])
    }
    fn notify_read(
        &self,
        _: &mut AccountState,
        read: &wechat_protocol::SessionReadNotification,
    ) -> Result<wechat_protocol::SessionReadReply> {
        self.reads.lock().unwrap().push((
            read.peer_username.clone(),
            read.last_message_server_id.clone(),
            read.last_message_create_time,
        ));
        Ok(wechat_protocol::SessionReadReply {
            service_code: 0,
            accepted: true,
        })
    }
    fn send_text(
        &self,
        _: &mut AccountState,
        thread: &str,
        text: &str,
        _: u32,
        _: u32,
    ) -> Result<wechat_protocol::TextSendResult> {
        assert_eq!(thread, BOT);
        self.texts.lock().unwrap().push(text.to_owned());
        Ok(wechat_protocol::TextSendResult {
            accepted: true,
            outer_code: 0,
            item_code: None,
            server_message_id: Some(SENT_ID.to_string()),
            returned_destination_matches: true,
            returned_client_id_matches: true,
        })
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    store: Arc<Store>,
    core: Arc<Core>,
    bot: Arc<Bot>,
    fence: SessionFence,
}

fn fixture(own: &str, pages: Vec<Result<BypSyncPage>>) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&dir.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let mut core = Core::new(store.clone(), None).unwrap();
    let mut state = super::super::tests::state();
    state.own_username = own.into();
    state.database_password = vec![42; 32];
    state.auto_auth_key =
        p::message(&[p::bytes(1, &p::buffer(b"a")), p::bytes(2, &p::buffer(b"b"))]).unwrap();
    state.key_info = vec![4; 180];
    core.test_managed_profile("one", &state).unwrap();
    let key = core
        .vault
        .seal("one", "received-cursor", &p::uint(1, 0))
        .unwrap();
    store.put_runtime("one", "received-cursor", &key).unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    let bot = Arc::new(Bot {
        pages: StdMutex::new(pages.into()),
        sent: StdMutex::default(),
        texts: StdMutex::default(),
        reads: StdMutex::default(),
        contacts: StdMutex::default(),
        flag: 1.into(),
    });
    Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
        .unwrap()
        .upstream = bot.clone();
    let fence = SessionFence {
        authorization: authorization(&state).unwrap(),
        logout_epoch: None,
    };
    Fixture {
        _dir: dir,
        store,
        core,
        bot,
        fence,
    }
}

fn message(kind: u64, from: &str, to: &str, body: &str, sid: u64, time: u64) -> Vec<u8> {
    p::message(&[
        p::uint(1, sid),
        p::bytes(2, &p::bytes(1, from.as_bytes())),
        p::bytes(3, &p::bytes(1, to.as_bytes())),
        p::uint(4, kind),
        p::bytes(5, &p::bytes(1, body.as_bytes())),
        p::uint(6, 3),
        p::uint(7, 0),
        p::bytes(8, &p::buffer(b"")),
        p::uint(9, time),
        p::uint(12, sid),
        p::uint(13, sid),
    ])
    .unwrap()
}

fn page(position: u8, more: bool, messages: Vec<Vec<u8>>) -> Result<BypSyncPage> {
    Ok(BypSyncPage {
        position: vec![position],
        more,
        messages,
        skipped: Vec::new(),
    })
}

fn question() -> Vec<u8> {
    message(1, OWN, BOT, "hello", 11, 1_700_000_000)
}

fn answer() -> Vec<u8> {
    let body = "<msg><appmsg appid=\"\" sdkver=\"0\"><title>Hi, I got it</title>\
        <type>1</type></appmsg></msg>";
    message(49, BOT, OWN, body, 12, 1_700_000_005)
}

fn texts(core: &Core) -> Vec<Value> {
    core.messages("one", BOT, None, None).unwrap()["items"]
        .as_array()
        .unwrap()
        .clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn messages_are_stored_once_and_the_position_moves_on() {
    let typing = message(
        10002,
        BOT,
        OWN,
        "<sysmsg type=\"onlinestatus\"/>",
        13,
        1_700_000_004,
    );
    let f = fixture(
        OWN,
        vec![
            page(1, true, vec![question(), typing]),
            page(2, false, vec![answer()]),
            // A page read again after an interruption.
            page(2, false, vec![question(), answer()]),
        ],
    );
    let before = f.core.cursor("one").unwrap();
    f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    assert_eq!(texts(&f.core).len(), 2);
    f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    assert_eq!(texts(&f.core).len(), 2);
    assert_eq!(*f.bot.sent.lock().unwrap(), [vec![], vec![1], vec![2]]);
    assert_eq!(f.core.cursor("one").unwrap(), before);
    assert_eq!(f.store.pending_sync_count("one").unwrap(), 0);
}

/// Where the committed messages came from, oldest first.
fn origins(store: &Store) -> Vec<Value> {
    let events = store.events("one", 0, 100).unwrap().into_iter();
    events
        .filter(|event| event.kind == "message.committed")
        .map(|event| event.data["origin"].clone())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn messages_are_live_only_once_the_stream_was_read_to_its_end() {
    let later = message(1, BOT, OWN, "later", 13, 1_700_000_009);
    let f = fixture(
        OWN,
        vec![
            page(1, true, vec![question()]),
            page(2, false, vec![answer()]),
            page(3, false, vec![later]),
        ],
    );
    f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    assert_eq!(origins(&f.store), ["catchup", "catchup"]);
    f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    assert_eq!(origins(&f.store), ["catchup", "catchup", "live"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_reads_what_it_missed_as_catch_up() {
    let f = fixture(OWN, vec![page(1, false, vec![question()])]);
    f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    assert!(f.store.runtime("one", CAUGHT_UP).unwrap().is_some());
    // Without a wish to connect, the workers ask WeChat for nothing.
    f.store.clear_runtime("one", "desired").unwrap();
    f.core.start_workers().unwrap();
    assert!(f.store.runtime("one", CAUGHT_UP).unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_item_that_is_no_message_is_kept_and_holds_nothing_up() {
    let mut first = page(1, false, vec![question()]).unwrap();
    first.skipped = vec![p::uint(2, 2), vec![0xff]];
    let f = fixture(OWN, vec![Ok(first), page(2, false, vec![answer()])]);
    for _ in 0..2 {
        f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    }
    assert_eq!(texts(&f.core).len(), 2);
    assert_eq!(f.store.pending_sync_count("one").unwrap(), 0);
    for kept in ["sync-control:", "skipped-control:"] {
        let records = f.store.runtime_prefix("one", kept, 10).unwrap();
        assert_eq!(records.len(), 2, "{kept}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_reply_is_kept_whole() {
    let text = "字".repeat(20_000);
    let body = format!("<msg><appmsg><title>{text}</title><type>1</type></appmsg></msg>");
    let reply = message(49, BOT, OWN, &body, 12, 1_700_000_005);
    let f = fixture(OWN, vec![page(1, false, vec![reply])]);
    f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    assert!(texts(&f.core)[0]["body"] == text.as_str());
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_asked_before_the_first_message_sync() {
    let f = fixture(OWN, Vec::new());
    let empty = f.core.vault.seal("one", "received-cursor", b"").unwrap();
    f.store
        .put_runtime("one", "received-cursor", &empty)
        .unwrap();
    f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    assert!(f.bot.sent.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_page_changes_nothing() {
    let f = fixture(OWN, vec![Err(anyhow::anyhow!("refused"))]);
    assert!(f.core.run_clawbot_sync("one", &f.fence).await.is_err());
    assert!(f.store.runtime("one", POSITION).unwrap().is_none());
    assert_eq!(f.bot.sent.lock().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_sync_is_tried_again_soon_and_then_with_a_heartbeat() {
    let refused = || Err(anyhow::anyhow!("refused"));
    let last = page(1, false, vec![question()]);
    let f = fixture(OWN, vec![refused(), refused(), refused(), last]);
    let asked = || f.bot.sent.lock().unwrap().len();
    let retry = |now| f.core.retry_clawbot_sync("one", &f.fence, now);
    // Nothing failed yet, so a heartbeat asks for nothing.
    retry(None).await.unwrap();
    assert_eq!(asked(), 0);
    let due = Instant::now() + RETRY_AFTER;
    let notice = f.core.clawbot_sync_with("one", &f.fence, Retry::Soon(due));
    notice.await.unwrap();
    retry(Some(due - RETRY_AFTER)).await.unwrap();
    assert_eq!(asked(), 1);
    // Tried once after the wait, then only with a heartbeat.
    retry(Some(due)).await.unwrap();
    assert_eq!(asked(), 2);
    retry(Some(due + RETRY_AFTER)).await.unwrap();
    assert_eq!(asked(), 2);
    retry(None).await.unwrap();
    assert_eq!(asked(), 3);
    retry(None).await.unwrap();
    assert_eq!(texts(&f.core).len(), 1);
    // Made up for, so nothing more is asked.
    retry(None).await.unwrap();
    assert_eq!(asked(), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn pages_past_the_limit_are_read_with_the_next_heartbeat() {
    let limit = u8::try_from(PAGE_LIMIT).unwrap();
    let mut pages: Vec<_> = (1..=limit).map(|at| page(at, true, Vec::new())).collect();
    pages.push(page(limit + 1, false, vec![question()]));
    let f = fixture(OWN, pages);
    let notice = f.core.clawbot_sync_with("one", &f.fence, Retry::Heartbeat);
    notice.await.unwrap();
    assert_eq!(f.bot.sent.lock().unwrap().len(), PAGE_LIMIT);
    for _ in 0..2 {
        let heartbeat = f.core.retry_clawbot_sync("one", &f.fence, None);
        heartbeat.await.unwrap();
    }
    assert_eq!(texts(&f.core).len(), 1);
    assert_eq!(f.bot.sent.lock().unwrap().len(), PAGE_LIMIT + 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_contact_record_is_not_asked_for_with_each_heartbeat() {
    let f = fixture(OWN, vec![page(1, false, vec![question()])]);
    f.bot.flag.store(REFUSED, Ordering::Relaxed);
    let notice = f.core.clawbot_sync_with("one", &f.fence, Retry::Heartbeat);
    notice.await.unwrap();
    let heartbeat = f.core.retry_clawbot_sync("one", &f.fence, None);
    heartbeat.await.unwrap();
    assert_eq!(f.bot.contacts.lock().unwrap().len(), 1);
    assert_eq!(row(&f.core)["muted"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rejected_session_ends_the_push_session() {
    use wechat_protocol::{is_session_rejected, Service, ServiceRejected};
    let rejected = ServiceRejected::new(Service::ClawBot, ServiceRejected::SESSION_REJECTED);
    let f = fixture(OWN, vec![Err(rejected.into())]);
    let run = f.core.clawbot_sync_with("one", &f.fence, Retry::Heartbeat);
    assert!(is_session_rejected(&run.await.unwrap_err()));
}

#[tokio::test(flavor = "multi_thread")]
async fn reading_a_clawbot_chat_tells_the_other_devices_once() {
    let f = fixture(OWN, vec![page(1, false, vec![question(), answer()])]);
    f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    for _ in 0..2 {
        let reader = f.core.profile_reader_owned("one").unwrap();
        let version = f
            .core
            .read_state_version("one", BOT, reader.generation())
            .unwrap();
        drop(reader);
        let read = f.core.mark_thread_read("one", BOT, &version).await.unwrap();
        assert_eq!(read["phoneReceiptSent"], true);
    }
    let read = (BOT.to_owned(), "12".to_owned(), 1_700_000_005);
    assert_eq!(*f.bot.reads.lock().unwrap(), [read]);
}

#[tokio::test(flavor = "multi_thread")]
async fn text_goes_to_a_clawbot_chat_once_and_its_echo_is_not_added() {
    let echo = message(1, OWN, BOT, "hello", SENT_ID, 1_700_000_000);
    let f = fixture(OWN, vec![page(1, false, vec![echo])]);
    let intent = f.core.send_text("one", "key", BOT, "hello").await.unwrap();
    for _ in 0..200 {
        if f.store.send("one", &intent.id).unwrap().state == "accepted" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(f.store.send("one", &intent.id).unwrap().state, "accepted");
    f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    assert_eq!(texts(&f.core).len(), 1);
    assert_eq!(*f.bot.texts.lock().unwrap(), ["hello"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_quote_to_a_clawbot_chat_is_refused_before_it_is_queued() {
    let f = fixture(OWN, Vec::new());
    let quote = crate::QuoteSendReference {
        message_id: None,
        server_id: Some("11".into()),
        partial: None,
    };
    let options = SendOptions {
        quote: Some(quote),
        ..Default::default()
    };
    let error = f
        .core
        .queue_message_send("one", "key", BOT, "no", options)
        .await
        .unwrap_err();
    assert!(codes::CLAWBOT_SEND_UNSUPPORTED.is_in(&error), "{error:#}");
    assert!(f.store.send_by_key("one", "key").is_err());
}

/// Forward the messages with these server IDs to the ClawBot chat.
async fn forward(f: &Fixture, key: &str, mode: &str, ids: &[&str]) -> Result<Operation> {
    let ids: Vec<Value> = texts(&f.core)
        .into_iter()
        .filter(|message| ids.contains(&message["serverId"].as_str().unwrap()))
        .map(|message| message["id"].clone())
        .collect();
    let request = json!({"destination": BOT, "messageIds": ids, "mode": mode});
    let request = serde_json::from_value(request).unwrap();
    f.core.forwards("one").forward(key, request, true).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_text_is_forwarded_to_a_clawbot_chat() {
    let f = fixture(OWN, vec![page(1, false, vec![question()])]);
    f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    forward(&f, "key", "separate", &["11"]).await.unwrap();
    for _ in 0..200 {
        if !f.bot.texts.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(*f.bot.texts.lock().unwrap(), ["hello"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repeated_forward_is_the_first_one_even_after_a_recall() {
    let text = message(1, BOT, OWN, "hi", 12, 1_700_000_005);
    let recall = "<sysmsg type='revokemsg'><revokemsg><session>bot@weclaw</session>\
        <msgid>12</msgid><newmsgid>12</newmsgid><replacemsg>Recalled</replacemsg></revokemsg></sysmsg>";
    let recall = message(10002, BOT, OWN, recall, 13, 1_700_000_006);
    let pages = vec![page(1, false, vec![text]), page(2, false, vec![recall])];
    let f = fixture(OWN, pages);
    f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    let id = texts(&f.core)[0]["id"].clone();
    let request = json!({"destination": BOT, "messageIds": [id], "mode": "separate"});
    let request: crate::MessageForwardRequest = serde_json::from_value(request).unwrap();
    let forwards = f.core.forwards("one");
    let first = forwards.forward("key", request.clone(), true);
    let first = first.await.unwrap();
    f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    let again = forwards.forward("key", request.clone(), true);
    assert_eq!(again.await.unwrap().id, first.id);
    let other = forwards.forward("other", request, true).await.unwrap_err();
    assert!(codes::MESSAGE_RECALLED.is_in(&other), "{other:#}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_forward_the_clawbot_service_would_not_take_whole_sends_nothing() {
    let link = "<msg><appmsg appid=\"\" sdkver=\"0\"><title>News</title><type>5</type>\
        <url>https://example.invalid/</url></appmsg></msg>";
    let link = message(49, BOT, OWN, link, 14, 1_700_000_006);
    let location = "<msg><location x=\"1\" y=\"2\" scale=\"16\" label=\"A\" poiname=\"B\"/></msg>";
    let location = message(48, BOT, OWN, location, 15, 1_700_000_007);
    let file = |id, bytes: usize| {
        let body = format!(
            "<msg><appmsg><title>a.zip</title><type>6</type>\
            <appattach><totallen>{bytes}</totallen></appattach></appmsg></msg>"
        );
        message(49, BOT, OWN, &body, id, 1_700_000_008)
    };
    let limit = crate::media_types::MAX_ORDINARY_SOURCE_BYTES;
    let received = vec![question(), link, location, file(16, limit + 1)];
    let f = fixture(OWN, vec![page(1, false, received)]);
    f.core.run_clawbot_sync("one", &f.fence).await.unwrap();
    for (key, mode, ids) in [
        ("combined", "combine", &["11"][..]),
        ("link", "separate", &["11", "14"]),
        ("location", "separate", &["11", "15"]),
        ("large file", "separate", &["11", "16"]),
    ] {
        let error = forward(&f, key, mode, ids).await.unwrap_err();
        assert!(
            codes::CLAWBOT_SEND_UNSUPPORTED.is(&error),
            "{key}: {error:#}"
        );
    }
    assert!(f.bot.texts.lock().unwrap().is_empty());
}

/// The chat's row as the thread list gives it.
fn row(core: &Core) -> Value {
    let query = wechat_profile::ListQuery::default();
    core.threads("one", &query).unwrap()["items"][0].clone()
}

/// Change a setting of the chat through the thread routes and wait for its
/// operation to end.
async fn change(f: &Fixture, key: &str, action: wechat_protocol::GroupMutation) -> Operation {
    let started = f.core.mutate_group("one", action, key).await.unwrap();
    for _ in 0..200 {
        let now = f.store.operation("one", &started.id).unwrap();
        if !matches!(now.state.as_str(), "queued" | "running") {
            return now;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("the operation did not end");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chat_gets_its_name_pin_and_mute_from_its_contact_record() {
    // A record need not call the chat a friend (flag bit 1).
    for (flag, pinned, muted) in [(0x801, true, false), (0x200, false, true)] {
        let f = fixture(OWN, vec![page(1, false, vec![question()])]);
        f.bot.flag.store(flag, Ordering::Relaxed);
        f.core
            .clawbot_sync_with("one", &f.fence, Retry::Heartbeat)
            .await
            .unwrap();
        let saved = row(&f.core);
        assert_eq!(saved["displayName"], "Helper");
        assert_eq!(
            (&saved["pinned"], &saved["muted"]),
            (&json!(pinned), &json!(muted))
        );
        // Read once for a new chat, then only when asked.
        let missing = f.core.refresh_clawbot_contacts("one", &f.fence, true);
        missing.await.unwrap();
        assert_eq!(f.bot.contacts.lock().unwrap().len(), 1);
        f.bot.flag.store(0, Ordering::Relaxed);
        let all = f.core.refresh_clawbot_contacts("one", &f.fence, false);
        all.await.unwrap();
        let saved = row(&f.core);
        assert_eq!(
            (&saved["pinned"], &saved["muted"]),
            (&json!(false), &json!(false))
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clawbot_chat_is_pinned_and_muted_through_its_own_service() {
    use wechat_protocol::byp_contact::{CONTACT_CGI, OPLOG_CGI};
    use wechat_protocol::GroupMutation;
    for flag in [0, 1] {
        let f = fixture(OWN, vec![page(1, false, vec![question()])]);
        f.bot.flag.store(flag, Ordering::Relaxed);
        f.core
            .clawbot_sync_with("one", &f.fence, Retry::Heartbeat)
            .await
            .unwrap();
        let pin = |pinned| GroupMutation::Pin {
            thread_id: BOT.into(),
            pinned,
        };
        let mute = GroupMutation::Mute {
            thread_id: BOT.into(),
            muted: true,
        };
        for (key, action) in [("pin", pin(true)), ("mute", mute), ("again", pin(true))] {
            let done = change(&f, key, action).await;
            assert_eq!(done.state, "succeeded", "{key}: {}", done.result);
            assert_eq!(done.result["profileProjection"], "complete");
        }
        let saved = row(&f.core);
        assert_eq!(
            (&saved["pinned"], &saved["muted"]),
            (&json!(true), &json!(true))
        );
        // Pinning a pinned chat sends nothing.
        let sent = [CONTACT_CGI, OPLOG_CGI, OPLOG_CGI];
        assert_eq!(*f.bot.contacts.lock().unwrap(), sent);
        change(&f, "unpin", pin(false)).await;
        assert_eq!(row(&f.core)["pinned"], false);
        let fold = GroupMutation::Fold {
            thread_id: BOT.into(),
            folded: true,
        };
        let refused = f.core.mutate_group("one", fold, "fold").await.unwrap_err();
        assert!(codes::ORDINARY_THREAD_REQUIRED.is_in(&refused));
    }
}
