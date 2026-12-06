use super::*;
use serde_json::json;

fn preview(message: &Value) -> Option<String> {
    preview_in(message, "en")
}
#[test]
fn sound_is_optional_and_bursts_do_not_repeat_it() {
    let now = Instant::now();
    let mut last = None;
    assert!(!sound_due(&mut last, false, now));
    assert!(last.is_none());
    assert!(sound_due(&mut last, true, now));
    assert!(!sound_due(
        &mut last,
        true,
        now + Duration::from_millis(2999)
    ));
    assert!(!sound_due(&mut last, false, now + Duration::from_secs(3)));
    assert!(sound_due(&mut last, true, now + Duration::from_secs(3)));
}
#[test]
fn stream_frames_survive_chunk_boundaries_and_comments() {
    let mut parser = Frames::default();
    assert!(parser
        .push(b": keepalive\r\ndata: {\"cursor\":\"")
        .unwrap()
        .is_empty());
    assert_eq!(
        parser.push(b"4\"}\r\n\r\n").unwrap(),
        vec![json!({"cursor":"4"})]
    );
    assert!(parser.push(&vec![b'x'; 1024 * 1024 + 1]).is_err());
}
#[test]
fn unknown_mute_and_focused_chat_are_suppressed_but_hidden_chat_is_not() {
    let target = Target {
        connection_id: "hub".into(),
        server_id: "server".into(),
        account_id: "one".into(),
        thread_id: "room".into(),
        message_id: None,
    };
    let focus = Focus {
        connection_id: "hub".into(),
        account_id: Some("one".into()),
        thread_id: Some("room".into()),
    };
    for thread in [json!({}), json!({"muted":null}), json!({"muted":true})] {
        assert!(muted_or_read(&thread, None, &target, false));
    }
    assert!(muted_or_read(
        &json!({"muted":false}),
        Some(&focus),
        &target,
        true
    ));
    assert!(!muted_or_read(
        &json!({"muted":false}),
        Some(&focus),
        &target,
        false
    ));
}
#[test]
fn call_alerts_are_suppressed_when_window_is_focused_or_account_muted() {
    assert!(!should_post_call_alert(true, true));
    assert!(!should_post_call_alert(false, false));
    assert!(!should_post_call_alert(false, true));
    assert!(should_post_call_alert(true, false));
}
#[test]
fn call_observer_backoff_retries_with_bounded_delay() {
    assert_eq!(call_observer_reject_backoff(401), Duration::from_secs(30));
    assert_eq!(call_observer_reject_backoff(403), Duration::from_secs(30));
    assert_eq!(call_observer_reject_backoff(404), Duration::from_secs(60));
    assert_eq!(call_observer_reject_backoff(501), Duration::from_secs(60));
    assert_eq!(call_observer_reject_backoff(503), Duration::from_secs(5));
    assert_eq!(
        next_no_capability_backoff(Duration::from_secs(15)),
        Duration::from_secs(30)
    );
    assert_eq!(
        next_no_capability_backoff(Duration::from_secs(30)),
        Duration::from_secs(60)
    );
    assert_eq!(
        next_no_capability_backoff(Duration::from_secs(60)),
        Duration::from_secs(60)
    );
}
#[tokio::test]
async fn sounding_call_alerts_sync_watch_channel_and_clear_on_focus_race() {
    let notifications = Notifications::default();
    let mut rx = notifications.subscribe_sounding_calls();
    assert!(rx.borrow().is_empty());

    // Focus gained before storing rejects the alert and never publishes a sounding ID.
    let stored = store_call_alert_with_duration(
        &notifications,
        "acct-1".into(),
        "call-1".into(),
        true,
        Duration::from_millis(25),
        crate::notification_sound::ActiveCallAlert::dummy_for_test(),
        || true,
    )
    .await;
    assert!(!stored);
    assert!(rx.borrow().is_empty());

    // Unfocused silent alert is stored but must not suppress the in-app ringtone.
    let stored = store_call_alert_with_duration(
        &notifications,
        "acct-1".into(),
        "call-1".into(),
        false,
        Duration::from_millis(25),
        crate::notification_sound::ActiveCallAlert::dummy_for_test(),
        || false,
    )
    .await;
    assert!(stored);
    assert!(rx.borrow().is_empty());

    // Unfocused sounding alert publishes the call ID, then clears sounding after the
    // one-shot OS clip finishes so the looping in-app ringtone takes over while the
    // visual OS notification remains tracked for dismissal.
    let stored = store_call_alert_with_duration(
        &notifications,
        "acct-1".into(),
        "call-2".into(),
        true,
        Duration::from_millis(25),
        crate::notification_sound::ActiveCallAlert::dummy_for_test(),
        || false,
    )
    .await;
    assert!(stored);
    assert_eq!(
        rx.borrow_and_update().get("acct-1").map(String::as_str),
        Some("call-2")
    );

    tokio::time::timeout(Duration::from_secs(1), rx.changed())
        .await
        .expect("sounding timer should fire")
        .expect("watch sender alive");
    assert!(rx.borrow().is_empty());
    assert!(
        notifications
            .active_call_alerts
            .lock()
            .await
            .contains_key("acct-1"),
        "visual alert handle must remain tracked after one-shot sound finishes"
    );
}
#[test]
fn conference_tracker_seeds_initial_invitations_and_deduplicates_by_revision() {
    use wechat_call_contracts::call_types::CallConferenceInvitation;
    let inv1 = CallConferenceInvitation {
        invitation_id: "inv-1".into(),
        revision: 1,
        group_id: "room@chatroom".into(),
        caller_id: "alice".into(),
    };
    let inv2 = CallConferenceInvitation {
        invitation_id: "inv-2".into(),
        revision: 1,
        group_id: "room2@chatroom".into(),
        caller_id: "bob".into(),
    };
    let inv2_rev2 = CallConferenceInvitation {
        revision: 2,
        ..inv2.clone()
    };
    let mut tracker = ConferenceTracker::default();
    tracker.seed(std::slice::from_ref(&inv1));
    // Initial invitation is not alerted again.
    assert!(tracker.take_fresh(std::slice::from_ref(&inv1)).is_empty());
    // Fresh invitation alerts once.
    assert_eq!(tracker.take_fresh(&[inv1.clone(), inv2.clone()]).len(), 1);
    assert!(tracker.take_fresh(&[inv1.clone(), inv2.clone()]).is_empty());
    // A bumped revision is treated as fresh.
    assert_eq!(tracker.take_fresh(&[inv1, inv2_rev2]).len(), 1);
}
#[cfg(target_os = "macos")]
#[test]
fn mac_payload_deserializes_both_legacy_messages_and_call_actions() {
    let legacy = json!({
        "target": {
            "connectionId": "local",
            "serverId": "srv-1",
            "accountId": "acct-1",
            "threadId": "alice",
            "messageId": "msg-1"
        },
        "serverId": "wx-msg-9"
    });
    assert!(matches!(
        serde_json::from_value::<MacPayload>(legacy).unwrap(),
        MacPayload::Message(p) if p.server_id.as_deref() == Some("wx-msg-9")
    ));
    let call = json!({
        "connectionId": "local",
        "serverId": "srv-1",
        "accountId": "acct-1",
        "peerId": "alice",
        "callId": "call-7",
        "revision": 2,
        "callType": "video",
        "action": "open"
    });
    assert!(matches!(
        serde_json::from_value::<MacPayload>(call).unwrap(),
        MacPayload::Call(c) if c.call_id == "call-7" && c.revision == 2
    ));
}
#[test]
fn face_aliases_are_displayed_before_notification_truncation() {
    for (kind, subtype) in [(1, Value::Null), (49, json!(57))] {
        let raw = "[Smile]".repeat(181);
        let message = json!({
            "type": kind, "appMessageType": subtype,
            "body": raw, "direction": "incoming"
        });
        assert_eq!(preview(&message), Some("🙂".repeat(180)));
        assert_eq!(message["body"], raw);
    }
    assert_eq!(
        preview(&json!({"type":1,"body":"Hello [微笑] [future face] ❤️", "direction":"incoming"})),
        Some("Hello 🙂 [future face] ❤️".into())
    );
}
#[test]
fn previews_never_show_protocol_xml_recalled_content_or_outgoing_messages() {
    assert_eq!(
        preview(&json!({"type":49,"body":"<msg>private</msg>","direction":"incoming"})),
        Some("Attachment".into())
    );
    assert!(preview(&json!({"type":10002,"body":"<sysmsg/>","direction":"incoming"})).is_none());
    let pat = json!({"type":49,"appMessageType":62,"summary":{"kind":"pat"},"body":"\"A\" tickled me","direction":"incoming"});
    assert!(preview(&pat).is_none());
    assert!(
        preview(&json!({"type":1,"body":"secret","direction":"incoming","recall":{}})).is_none()
    );
    assert!(preview(&json!({"type":1,"body":"secret","direction":"outgoing"})).is_none());
}
#[test]
fn quoted_reply_previews_show_the_comment_instead_of_an_attachment_or_the_quote() {
    for quote in [
        Value::Null,
        json!({"embeddedText":"Original quoted message"}),
    ] {
        assert_eq!(
            preview(
                &json!({"type":49,"appMessageType":57,"body":"Yes,\n that works",
                    "quote":quote,"direction":"incoming"})
            ),
            Some("Yes, that works".into())
        );
    }
    // Older hubs may include the quote without an application subtype.
    assert_eq!(
        preview(&json!({"type":49,"body":"My reply","quote":{"type":1},"direction":"incoming"})),
        Some("My reply".into())
    );
    for body in [Value::Null, json!(""), json!(" \n ")] {
        assert_eq!(
            preview(&json!({"type":49,"appMessageType":57,"body":body,"direction":"incoming"})),
            Some("Reply".into())
        );
    }
    assert_eq!(
        preview(
            &json!({"type":49,"appMessageType":57,"body":"😀".repeat(200),"direction":"incoming"})
        )
        .unwrap()
        .chars()
        .count(),
        180
    );
}
#[test]
fn groups_use_sender_title_and_group_subtitle_while_direct_titles_stay_unchanged() {
    let message = json!({"threadId":"room@chatroom","senderId":"alice"});
    assert_eq!(
        notification_heading(
            &json!({"kind":"group","displayName":"Team"}),
            &message,
            Some("Alice")
        ),
        ("Alice".into(), Some("Team".into()))
    );
    assert_eq!(
        notification_heading(&json!({"displayName":"Team"}), &message, None),
        ("Member".into(), Some("Team".into()))
    );
    assert_eq!(
        notification_heading(
            &json!({"kind":"direct","displayName":"Alice"}),
            &json!({"threadId":"alice"}),
            Some("Alice")
        ),
        ("Alice".into(), None)
    );
    assert_eq!(
        notification_heading(
            &json!({"kind":"group","displayName":"😀".repeat(200)}),
            &message,
            Some("Alice")
        )
        .1
        .unwrap()
        .chars()
        .count(),
        100
    );
}
#[test]
fn sender_names_only_match_the_message_author_and_are_safe_for_previews() {
    let message = json!({"senderId":"alice"});
    let thread = json!({
        "lastMessage":{"senderId":"bob","senderName":"Bob"},
        "avatarMembers":[{"id":"alice","displayName":"Alice"}]
    });
    assert_eq!(cached_sender(&thread, &message).as_deref(), Some("Alice"));
    assert!(cached_sender(
        &json!({"lastMessage":{"senderId":"bob","senderName":"Bob"}}),
        &message
    )
    .is_none());
    assert_eq!(
        cached_sender(
            &json!({"lastMessage":{"senderId":"alice","senderName":" Alice\n\t Example\u{0000} "}}),
            &message
        )
        .as_deref(),
        Some("Alice Example")
    );
    assert!(sender_label(&json!("alice"), "alice").is_none());
    assert!(sender_label(&json!("\n\t"), "alice").is_none());
    assert_eq!(
        sender_label(&json!("😀".repeat(100)), "alice")
            .unwrap()
            .chars()
            .count(),
        60
    );
}
#[test]
fn durable_claims_never_repeat() {
    let temp = wechat_platform::private_tempdir("notifications-").unwrap();
    let path = temp.path().join("state.json");
    let mut ledger = Ledger::default();
    assert!(ledger.claim(&path, "message", "7").unwrap());
    assert!(!Ledger::load(&path)
        .unwrap()
        .claim(&path, "message", "8")
        .unwrap());
    assert!(wechat_platform::private_path(&path).unwrap());
}
#[test]
fn live_events_exclude_history_local_sends_and_old_replays() {
    let mut event = json!({"kind":"message.committed","data":{"origin":"live","direction":"incoming"},"createdAt":chrono::Utc::now().to_rfc3339()});
    assert!(live(&event));
    event["data"]["origin"] = json!("catchup");
    assert!(!live(&event));
    event["data"]["origin"] = json!("live");
    event["data"]["direction"] = json!("outgoing");
    assert!(!live(&event));
    event["data"]["direction"] = json!("incoming");
    event["createdAt"] = json!("2020-01-01T00:00:00Z");
    assert!(!live(&event));
}

#[cfg(target_os = "macos")]
fn quoted(server_id: Option<&str>, message_id: Option<&str>) -> Payload {
    Payload {
        target: Target {
            connection_id: "hub".into(),
            server_id: "server".into(),
            account_id: "me".into(),
            thread_id: "team@chatroom".into(),
            message_id: message_id.map(Into::into),
        },
        server_id: server_id.map(Into::into),
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_reply_quotes_the_alerted_message_once() {
    let payload = quoted(Some("7302551184426"), Some("m-1"));
    assert!(payload.quotable());
    let (key, body) = reply_request("hub|me|m-1", &payload, "  On my way \n").unwrap();
    assert_eq!(
        body,
        json!({
            "threadId": "team@chatroom",
            "text": "On my way",
            "quote": { "messageId": "m-1", "serverId": "7302551184426" },
        })
    );
    // Same alert, same key: a retried request cannot send twice.
    assert_eq!(
        key,
        reply_request("hub|me|m-1", &payload, "Other").unwrap().0
    );
    assert_ne!(
        key,
        reply_request("hub|me|m-2", &payload, "On my way")
            .unwrap()
            .0
    );
    assert!(key.len() <= 200 && key.bytes().all(|b| b.is_ascii_graphic()));
}

#[cfg(target_os = "macos")]
#[test]
fn reply_needs_a_quotable_message_and_some_text() {
    assert!(!quoted(None, Some("m-1")).quotable());
    assert!(!quoted(Some("73"), None).quotable());
    assert!(reply_request("id", &quoted(None, Some("m-1")), "Hi").is_none());
    assert!(reply_request("id", &quoted(Some("73"), None), "Hi").is_none());
    assert!(reply_request("id", &quoted(Some("73"), Some("m-1")), " \n ").is_none());
}

#[cfg(target_os = "macos")]
#[test]
fn alerts_group_by_chat_and_are_identified_by_message() {
    let payload = quoted(Some("73"), Some("m-1"));
    assert_eq!(payload.target.thread_key(), "hub|me|team@chatroom");
    assert_eq!(payload.target.request_id(), "hub|me|m-1");
    assert_eq!(
        thread_key("hub", "me", "team@chatroom"),
        payload.target.thread_key(),
        "the read chat clears the same group its alerts were posted in"
    );
    let json = serde_json::to_string(&payload).unwrap();
    let back: Payload = serde_json::from_str(&json).unwrap();
    assert_eq!(back.server_id.as_deref(), Some("73"));
    assert_eq!(back.target.request_id(), "hub|me|m-1");
}

#[cfg(target_os = "macos")]
#[test]
fn mark_read_waits_for_newer_incoming_messages_to_be_seen() {
    let page = |items: Value| json!({ "items": items });
    let m = |id: &str, direction: &str| json!({ "id": id, "direction": direction });
    // Only our own reply came after the alerted message: safe to mark read.
    let replied = page(json!([
        m("r", "outgoing"),
        m("a", "incoming"),
        m("z", "incoming")
    ]));
    assert_eq!(newer_incoming(&replied, "a"), Some(false));
    // Someone wrote again after the alert: the user hasn't seen it.
    let newer = page(json!([
        m("b", "incoming"),
        m("r", "outgoing"),
        m("a", "incoming")
    ]));
    assert_eq!(newer_incoming(&newer, "a"), Some(true));
    // The alerted message isn't on the page: unknown, so not safe.
    assert_eq!(
        newer_incoming(&page(json!([m("b", "incoming")])), "a"),
        None
    );
    assert_eq!(newer_incoming(&json!({}), "a"), None);
}
