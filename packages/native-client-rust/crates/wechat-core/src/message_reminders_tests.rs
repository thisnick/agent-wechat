//! Message reminders over a scripted network.
use super::super::sync_projection::encrypted_roundtrip::{add, state};
use super::*;
use std::sync::Mutex;

/// Records what it was asked and answers as WeChat does.
#[derive(Default)]
struct ReminderUpstream {
    refuse: bool,
    created: Mutex<Vec<MessageReminderInput>>,
    removed: Mutex<Vec<String>>,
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
        if self.refuse {
            // Base response code -2.
            return wechat_protocol::message_reminders::decode_create_message_reminder(
                b"\x0a\x0b\x08\xfe\xff\xff\xff\xff\xff\xff\xff\xff\x01",
            );
        }
        Ok("7@nrid".into())
    }
    fn remove_message_reminder(&self, _: &mut AccountState, id: &str) -> Result<()> {
        self.removed.lock().unwrap().push(id.into());
        Ok(())
    }
    fn message_reminders(&self, _: &mut AccountState) -> Result<Vec<PendingMessageReminder>> {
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
    core.messages("one", from, Some(50), None).unwrap()["items"]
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
fn a_reminder_is_more_than_five_minutes_ahead_of_the_current_minute() {
    // 2027-01-15T08:00:30Z: the minute began at 08:00:00.
    let now = 1_800_000_030;
    assert_eq!(
        remind_time("2027-01-15T08:05:01Z", now).unwrap(),
        1_800_000_301
    );
    assert_eq!(
        remind_time("2027-01-15T16:06:00+08:00", now).unwrap(),
        1_800_000_360
    );
    for bad in [
        "2027-01-15T08:05:00Z",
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
        assert!(code.is_in(&error.unwrap_err()), "{code:?}");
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
