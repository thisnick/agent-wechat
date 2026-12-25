//! Message reminders over a scripted network.
use super::super::sync_projection::encrypted_roundtrip::{add, state};
use super::*;
use std::sync::Mutex;

type During = Box<dyn FnOnce() -> Result<()> + Send>;

/// Records what it was asked and answers as WeChat does.
#[derive(Default)]
struct ReminderUpstream {
    refuse: bool,
    /// Runs while a request is out, and may end it with an error.
    during: Mutex<Option<During>>,
    created: Mutex<Vec<MessageReminderInput>>,
    removed: Mutex<Vec<String>>,
}

impl ReminderUpstream {
    fn during(&self, step: impl FnOnce() -> Result<()> + Send + 'static) {
        *self.during.lock().unwrap() = Some(Box::new(step));
    }
    fn step(&self) -> Result<()> {
        let step = self.during.lock().unwrap().take();
        step.map_or(Ok(()), |step| step())
    }
    /// Base response code -2, or nothing.
    fn answer(&self) -> Result<()> {
        if self.refuse {
            return wechat_protocol::message_reminders::decode_remove_message_reminder(
                b"\x0a\x0b\x08\xfe\xff\xff\xff\xff\xff\xff\xff\xff\x01",
            );
        }
        Ok(())
    }
}

impl crate::upstream::Upstream for Arc<ReminderUpstream> {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn create_message_reminder(
        &self,
        _: &mut AccountState,
        input: &MessageReminderInput,
    ) -> Result<String> {
        self.created.lock().unwrap().push(input.clone());
        self.step()?;
        self.answer()?;
        Ok("7@nrid".into())
    }
    fn remove_message_reminder(&self, _: &mut AccountState, id: &str) -> Result<()> {
        self.removed.lock().unwrap().push(id.into());
        self.step()?;
        self.answer()
    }
    fn message_reminders(&self, _: &mut AccountState) -> Result<Vec<PendingMessageReminder>> {
        self.step()?;
        let reminder = |id: &str, remind_at| PendingMessageReminder {
            id: id.into(),
            chat: "peer".into(),
            chat_name: Some("Peer".into()),
            server_message_id: 18_000_000_000_000_000_001,
            text: "Hello".into(),
            remind_at,
            created_at: Some(1_799_999_988),
        };
        Ok(vec![
            reminder("later", 1_800_000_600),
            reminder("sooner", 1_800_000_000),
        ])
    }
}

fn fixture(refuse: bool) -> (tempfile::TempDir, Arc<Core>, Arc<ReminderUpstream>) {
    let upstream = Arc::new(ReminderUpstream {
        refuse,
        ..Default::default()
    });
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::with_upstream(store, None, Arc::new(upstream.clone())).unwrap();
    core.test_managed_profile("one", &state()).unwrap();
    (temporary, core, upstream)
}

fn receive(core: &Core, kind: u32, from: &str, content: &str, server: u64) -> String {
    let command = add(
        kind,
        from,
        "synthetic_self",
        content.as_bytes(),
        server,
        100,
    );
    core.apply_sync_command("one", &command, &format!("batch-{server}"), "live")
        .unwrap();
    saved(core, from, server)
}

/// ID of the saved message with this server ID.
fn saved(core: &Core, chat: &str, server: u64) -> String {
    core.messages("one", chat, Some(50), None).unwrap()["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["serverId"].as_str() == Some(&server.to_string()))
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn request(message_id: &str) -> MessageReminderRequest {
    MessageReminderRequest {
        message_id: message_id.into(),
        remind_at: "2100-01-01T08:00:00+08:00".into(),
    }
}

#[test]
fn a_reminder_is_more_than_five_minutes_ahead() {
    // 2027-01-15T08:00:30Z.
    let now = 1_800_000_030;
    assert_eq!(
        remind_time("2027-01-15T08:05:31Z", now).unwrap(),
        1_800_000_331
    );
    assert_eq!(
        remind_time("2027-01-15T16:06:00+08:00", now).unwrap(),
        1_800_000_360
    );
    for bad in [
        "2027-01-15T08:05:01Z",
        "2027-01-15T08:05:30Z",
        "2027-01-15T07:00:00Z",
        "2200-01-01T00:00:00Z",
        "2027-01-15 08:06",
        "",
    ] {
        let error = remind_time(bad, now).unwrap_err();
        assert!(codes::INVALID_REMINDER_TIME.is(&error), "{bad}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reminder_names_the_chat_and_the_message() {
    let (_dir, core, upstream) = fixture(false);
    let id = receive(&core, 1, "room@chatroom", "peer_member:\nHello all", 701);
    let reminder = core
        .add_message_reminder("one", &request(&id))
        .await
        .unwrap();
    assert_eq!(
        reminder,
        MessageReminder {
            id: "7@nrid".into(),
            thread_id: "room@chatroom".into(),
            thread_name: None,
            server_id: "701".into(),
            text: "Hello all".into(),
            remind_at: "2100-01-01T00:00:00Z".into(),
            created_at: None,
        }
    );
    assert_eq!(
        *upstream.created.lock().unwrap(),
        [MessageReminderInput {
            chat: "room@chatroom".into(),
            server_message_id: 701,
            text: "Hello all".into(),
            remind_at: 4_102_444_800,
        }]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_and_an_unsupported_message_have_their_own_codes() {
    let (_dir, core, upstream) = fixture(true);
    let refused = receive(&core, 1, "peer", "Hello", 711);
    let app = |subtype: u32| {
        format!("<msg><appmsg><title>x</title><type>{subtype}</type></appmsg></msg>")
    };
    let red_packet = receive(&core, 49, "peer", &app(2001), 712);
    let notice = receive(&core, 1, "notifymessage", "Reminder", 713);
    for (id, code) in [
        (&refused, codes::REMINDER_REFUSED),
        (&red_packet, codes::REMINDER_MESSAGE_UNSUPPORTED),
        (&notice, codes::REMINDER_MESSAGE_UNSUPPORTED),
    ] {
        let error = core.add_message_reminder("one", &request(id)).await;
        let error = error.unwrap_err();
        assert!(code.is_in(&error), "{code:?}");
        assert!(!codes::REMINDER_UNCERTAIN.is_in(&error), "{code:?}");
    }
    // Only the first was sent to WeChat, once.
    assert_eq!(upstream.created.lock().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reminders_are_listed_soonest_first_and_removed_by_id() {
    let (_dir, core, upstream) = fixture(false);
    let list = core.message_reminders("one").await.unwrap();
    let ids: Vec<_> = list.items.iter().map(|item| item.id.as_str()).collect();
    assert_eq!(ids, ["sooner", "later"]);
    assert_eq!(list.items[0].server_id, "18000000000000000001");
    assert_eq!(list.items[0].remind_at, "2027-01-15T08:00:00Z");
    assert_eq!(
        list.items[0].created_at.as_deref(),
        Some("2027-01-15T07:59:48Z")
    );
    let removed = core.remove_message_reminder("one", "7@nrid").await.unwrap();
    assert_eq!(removed.id, "7@nrid");
    for bad in ["", "a b", "a\n"] {
        let error = core.remove_message_reminder("one", bad).await.unwrap_err();
        assert!(codes::INVALID_REMINDER_ID.is(&error));
    }
    assert_eq!(*upstream.removed.lock().unwrap(), ["7@nrid"]);
}

/// A due reminder arrives as a template message in the service notifications
/// chat. Its real XML hasn't been captured; this one has the documented tags.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_due_reminder_is_a_readable_message() {
    let (_dir, core, _) = fixture(false);
    let xml = "<msg><appmsg><title>Reminder</title><des>Hello</des><type>5</type>\
        <mmreader><template_header><title>Reminder</title></template_header>\
        <template_detail/></mmreader></appmsg></msg>";
    let id = receive(&core, 49, "notifymessage", xml, 721);
    let message = core.message("one", &id).unwrap();
    assert_eq!(message["threadId"], "notifymessage");
    assert_eq!(message["link"]["title"], "Reminder", "{message}");
}

const TRANSFER: &str = "<msg><appmsg><title>Transfer</title><type>2000</type></appmsg></msg>";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_recalled_or_own_transfer_message_gets_no_reminder() {
    let (_dir, core, upstream) = fixture(false);
    let received = receive(&core, 49, "peer", TRANSFER, 731);
    core.add_message_reminder("one", &request(&received))
        .await
        .unwrap();
    upstream.created.lock().unwrap().clear();
    let own = add(49, "synthetic_self", "peer", TRANSFER.as_bytes(), 732, 101);
    core.apply_sync_command("one", &own, "batch-732", "live")
        .unwrap();
    let own = saved(&core, "peer", 732);
    let recalled = receive(&core, 1, "peer", "Taken back", 733);
    let notice = "<sysmsg type='revokemsg'><revokemsg><session>peer</session><msgid>1</msgid>\
        <newmsgid>733</newmsgid><replacemsg><![CDATA[Recalled]]></replacemsg>\
        <revoketime>0</revoketime></revokemsg></sysmsg>";
    let notice = add(10002, "peer", "synthetic_self", notice.as_bytes(), 734, 110);
    core.apply_sync_command("one", &notice, "batch-734", "live")
        .unwrap();
    // The recall is known, but the saved message still has its text.
    let marked = receive(&core, 1, "peer", "Being taken back", 735);
    core.store
        .record_recall("one", "peer", "735", Some(&marked), None, None, "sync")
        .unwrap();
    let missing = crate::message_id(&wechat_profile::SourceMessageId {
        local_id: "999".into(),
        ..crate::source_message_id(&received).unwrap()
    })
    .unwrap();
    for (id, code) in [
        (&own, codes::REMINDER_MESSAGE_UNSUPPORTED),
        (&recalled, codes::REMINDER_MESSAGE_UNSUPPORTED),
        (&marked, codes::REMINDER_MESSAGE_UNSUPPORTED),
        (&missing, codes::MESSAGE_NOT_FOUND),
    ] {
        let error = core.add_message_reminder("one", &request(id)).await;
        let error = error.unwrap_err();
        assert!(code.is_in(&error), "{code:?}: {error:#}");
    }
    assert!(upstream.created.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_removal_has_its_own_code() {
    let (_dir, core, _) = fixture(true);
    let error = core.remove_message_reminder("one", "7@nrid").await;
    assert!(codes::REMINDER_REFUSED.is_in(&error.unwrap_err()));
}

/// The reply WeChat gives on a session it no longer accepts: base code -13.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rejected_session_is_a_sign_in_problem() {
    let (_dir, core, upstream) = fixture(false);
    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    upstream.during(|| {
        wechat_protocol::message_reminders::decode_remove_message_reminder(
            b"\x0a\x0b\x08\xf3\xff\xff\xff\xff\xff\xff\xff\xff\x01",
        )
    });
    let error = core.message_reminders("one").await.unwrap_err();
    assert!(codes::AUTH_REQUIRED.is_in(&error), "{error:#}");
    assert!(!codes::REMINDER_REFUSED.is_in(&error));
    assert!(core.store.runtime("one", "logged-out").unwrap().is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sign_out_during_a_request_ends_it() {
    let interrupted = || anyhow::Error::new(wechat_protocol::AccountInterrupted::Stopped);
    // The request was cut off.
    let (_dir, core, upstream) = fixture(false);
    let signed_out = core.clone();
    upstream.during(move || {
        signed_out.logout_local("one")?;
        Err(interrupted())
    });
    let error = core.remove_message_reminder("one", "7@nrid").await;
    assert!(codes::AUTH_REQUIRED.is_in(&error.unwrap_err()));

    // WeChat answered. A list read for a session that ended is not returned.
    let (_dir, core, upstream) = fixture(false);
    let signed_out = core.clone();
    upstream.during(move || signed_out.logout_local("one"));
    let error = core.message_reminders("one").await.unwrap_err();
    assert!(codes::AUTH_REQUIRED.is_in(&error), "{error:#}");

    // A change that WeChat made is.
    let (_dir, core, upstream) = fixture(false);
    let signed_out = core.clone();
    upstream.during(move || signed_out.logout_local("one"));
    core.remove_message_reminder("one", "7@nrid").await.unwrap();

    // The daemon stopped.
    let (_dir, core, upstream) = fixture(false);
    let stopping = core.clone();
    upstream.during(move || {
        stopping.stopping.store(true, Ordering::Release);
        Err(interrupted())
    });
    let error = core.message_reminders("one").await.unwrap_err();
    assert!(codes::SERVICE_STOPPING.is_in(&error), "{error:#}");

    // The account was disconnected, which keeps it signed in.
    let (_dir, core, upstream) = fixture(false);
    let disconnected = core.clone();
    upstream.during(move || {
        disconnected.disconnect("one")?;
        Err(interrupted())
    });
    let error = core.message_reminders("one").await.unwrap_err();
    assert!(codes::SESSION_SUPERSEDED.is_in(&error), "{error:#}");
}

/// A code that says "send it again" would set a second reminder if WeChat had
/// already set this one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_reminder_with_an_unknown_outcome_is_not_called_repeatable() {
    for sent in [true, false] {
        let (_dir, core, upstream) = fixture(false);
        let id = receive(&core, 1, "peer", "Hello", 751);
        let disconnected = core.clone();
        upstream.during(move || {
            disconnected.disconnect("one")?;
            let error = anyhow::anyhow!("synthetic connection reset");
            Err(if sent {
                error
            } else {
                error.context(wechat_protocol::NativeRequestNotSubmitted)
            })
        });
        let error = core.add_message_reminder("one", &request(&id)).await;
        let error = error.unwrap_err();
        assert_eq!(codes::SESSION_SUPERSEDED.is_in(&error), !sent, "{error:#}");
        assert_eq!(codes::REMINDER_UNCERTAIN.is_in(&error), sent, "{error:#}");
    }
    // Asking for the list or removing a reminder again does no harm.
    let (_dir, core, upstream) = fixture(false);
    upstream.during(|| Err(anyhow::anyhow!("synthetic connection reset")));
    let error = core.remove_message_reminder("one", "7@nrid").await;
    assert!(!codes::REMINDER_UNCERTAIN.is_in(&error.unwrap_err()));
}

/// A request that failed says nothing about the credentials, so they aren't saved again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_request_leaves_the_saved_session_alone() {
    let (_dir, core, upstream) = fixture(false);
    let before = core.store.runtime("one", "account-state").unwrap();
    upstream.during(|| Err(anyhow::anyhow!("synthetic connection reset")));
    core.message_reminders("one").await.unwrap_err();
    assert_eq!(core.store.runtime("one", "account-state").unwrap(), before);
}

/// A long chat history is offered a reminder like a short one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_long_chat_history_gets_a_reminder() {
    let (_dir, core, _) = fixture(false);
    let item = format!(
        "<dataitem datatype=\"1\"><datadesc>{}</datadesc></dataitem>",
        "x".repeat(1024)
    );
    let xml = format!(
        "<msg><appmsg><title>Chat History</title><type>19</type><recorditem><![CDATA[\
        <recordinfo><title>Chat History</title><datalist count=\"300\">{}</datalist></recordinfo>\
        ]]></recorditem></appmsg></msg>",
        item.repeat(300)
    );
    assert!(xml.len() > 256 * 1024);
    let id = receive(&core, 49, "peer", &xml, 741);
    core.add_message_reminder("one", &request(&id))
        .await
        .unwrap();
}
