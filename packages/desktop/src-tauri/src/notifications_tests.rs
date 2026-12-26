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
        reminder_server_id: None,
    };
    let focus = Focus {
        connection_id: "hub".into(),
        account_id: Some("one".into()),
        thread_id: Some("room".into()),
    };
    for thread in [json!({}), json!({"muted":null}), json!({"muted":true})] {
        assert!(muted_or_read(&thread, "room", None, &target, false));
    }
    assert!(muted_or_read(
        &json!({"muted":false}),
        "room",
        Some(&focus),
        &target,
        true
    ));
    assert!(!muted_or_read(
        &json!({"muted":false}),
        "room",
        Some(&focus),
        &target,
        false
    ));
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
            reminder_server_id: None,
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

#[test]
fn due_reminder_alerts_group_by_delivery_thread_and_use_reminder_request_id() {
    for delivery_thread in ["gh_245d55d57927", "notifymessage", "notification_messages"] {
        let target = Target {
            connection_id: "hub".into(),
            server_id: "server".into(),
            account_id: "me".into(),
            thread_id: "wxid_alice".into(),
            message_id: Some("msg-orig-42".into()),
            reminder_server_id: Some("9007199254740993".into()),
        };
        assert_eq!(
            target.request_id(),
            "hub|me|reminder|wxid_alice|9007199254740993"
        );
        // Reminder alerts group under the delivery thread so opening Alice's chat or
        // marking another Alice alert as read never clears a waiting reminder, while
        // opening the reminders/service chat clears it as before.
        assert_eq!(
            target.alert_thread_key(delivery_thread),
            thread_key("hub", "me", delivery_thread)
        );
        assert_ne!(
            target.alert_thread_key(delivery_thread),
            thread_key("hub", "me", "wxid_alice")
        );
    }

    // Ordinary chat alerts continue grouping under their own chat.
    let regular = notification_target("hub", "server", "me", "wxid_alice", "msg-1");
    assert_eq!(
        regular.alert_thread_key("wxid_alice"),
        thread_key("hub", "me", "wxid_alice")
    );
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

#[test]
fn service_notification_cards_use_structured_card_title_and_text_never_raw_xml() {
    let reminder_card = json!({
        "id": "msg-rem-1",
        "threadId": "notifymessage",
        "direction": "incoming",
        "type": 49,
        "appMessageType": 5,
        "serverId": "1800000000000000721",
        "body": "<msg><appmsg><title>WeChat Reminders</title><des>Submit Q4 travel receipts</des><type>5</type></appmsg></msg>",
        "link": {
            "title": "WeChat Reminders",
            "description": "Submit Q4 travel receipts\n before Friday [Smile]"
        }
    });
    let blank_thread = json!({
        "id": "notifymessage",
        "kind": "service",
        "displayName": "",
        "muted": false
    });
    assert_eq!(
        notification_heading(&blank_thread, &reminder_card, None),
        ("WeChat Reminders".into(), None)
    );
    assert_eq!(
        preview(&reminder_card),
        Some("Submit Q4 travel receipts before Friday 🙂".into())
    );
    // Quick reply is not offered for service notifications.
    assert!(notification_reply_server_id(&reminder_card).is_none());

    // Without a card description, never fall back to "Shared link" or raw XML.
    let title_only = json!({
        "threadId": "notifymessage",
        "direction": "incoming",
        "type": 49,
        "appMessageType": 5,
        "body": "<msg><appmsg><title>WeChat Reminders</title></appmsg></msg>",
        "link": { "title": "WeChat Reminders" }
    });
    assert_eq!(
        notification_heading(&blank_thread, &title_only, None),
        ("WeChat Reminders".into(), None)
    );
    assert_eq!(preview(&title_only), Some("New notification".into()));

    // Without structured link fields, fall back to safe localized labels and never raw XML.
    let unparsed = json!({
        "threadId": "notifymessage",
        "direction": "incoming",
        "type": 49,
        "appMessageType": 5,
        "body": "<msg><appmsg>raw xml</appmsg></msg>"
    });
    assert_eq!(
        notification_heading(&blank_thread, &unparsed, None),
        ("Service Notification".into(), None)
    );
    assert_eq!(preview(&unparsed), Some("New notification".into()));

    // Template notification summary (from #1493) supplies structured title, subtitle, and fields.
    let template_card = json!({
        "id": "msg-rem-2",
        "threadId": "notifymessage",
        "direction": "incoming",
        "type": 49,
        "appMessageType": 5,
        "body": "<msg><appmsg><mmreader>raw</mmreader></appmsg></msg>",
        "summary": {
            "kind": "template_notification",
            "title": "WeChat Reminders",
            "subtitle": "Reminder due",
            "fields": [
                { "label": "Message", "value": "Submit Q4 travel receipts" },
                { "label": "", "value": "Mei Chen" },
                { "label": "Due now", "value": "" }
            ]
        }
    });
    assert_eq!(
        notification_heading(&blank_thread, &template_card, None),
        ("WeChat Reminders".into(), None)
    );
    assert_eq!(
        preview(&template_card),
        Some("Reminder due · Message: Submit Q4 travel receipts · Mei Chen · Due now".into())
    );
    assert!(notification_reply_server_id(&template_card).is_none());

    // `link.sourceName` acts as body fallback when `description` is absent and it differs from `title`,
    // but does not duplicate `title` when identical.
    let with_source_name = json!({
        "threadId": "notifymessage",
        "direction": "incoming",
        "type": 49,
        "appMessageType": 5,
        "link": { "title": "WeChat Reminders", "sourceName": "Team Chat" }
    });
    assert_eq!(preview(&with_source_name), Some("Team Chat".into()));
    let same_source_name = json!({
        "threadId": "notifymessage",
        "direction": "incoming",
        "type": 49,
        "appMessageType": 5,
        "link": { "title": "WeChat Reminders", "sourceName": "WeChat Reminders" }
    });
    assert_eq!(preview(&same_source_name), Some("New notification".into()));

    // `template_notification` falls back to `accountName` when `title` is absent, and to
    // `link.description` / `"New notification"` when `fields` and `subtitle` are empty.
    let template_account_fallback = json!({
        "threadId": "notifymessage",
        "direction": "incoming",
        "type": 49,
        "appMessageType": 5,
        "summary": { "kind": "template_notification", "accountName": "WeChat Reminders", "fields": [] },
        "link": { "description": "Check flight check-in" }
    });
    assert_eq!(
        notification_heading(&blank_thread, &template_account_fallback, None),
        ("WeChat Reminders".into(), None)
    );
    assert_eq!(
        preview(&template_account_fallback),
        Some("Check flight check-in".into())
    );
    let template_empty = json!({
        "threadId": "notifymessage",
        "direction": "incoming",
        "type": 49,
        "appMessageType": 5,
        "summary": { "kind": "template_notification", "title": "WeChat Reminders" }
    });
    assert_eq!(preview(&template_empty), Some("New notification".into()));

    // Ordinary chats keep existing shared-link preview behavior unchanged.
    let ordinary_link = json!({
        "threadId": "alice",
        "direction": "incoming",
        "type": 49,
        "appMessageType": 5,
        "serverId": "9001",
        "link": { "title": "Docs", "description": "Guide" }
    });
    assert_eq!(preview(&ordinary_link), Some("Shared link".into()));
    assert_eq!(
        notification_reply_server_id(&ordinary_link).as_deref(),
        Some("9001")
    );
}

#[test]
fn live_reminder_card_shape_and_oa_summary_fallback_format_cleanly() {
    // Sanitized live due-reminder card shape from standalone native delivery (gh_245d55d57927, muted: null).
    let live_shape_card = json!({
        "id": "msg-rem-live-1",
        "accountId": "acct-1",
        "threadId": "gh_245d55d57927",
        "peerId": "gh_245d55d57927",
        "senderId": "gh_245d55d57927",
        "direction": "incoming",
        "type": 49,
        "appMessageType": 5,
        "serverId": "901563846497838539",
        "body": "[Link] WeChat Reminders\n聊天名称 \n提醒内容 Review launch checklist\n提醒时间 2026-12-25 11:06",
        "link": {
            "title": "WeChat Reminders",
            "description": "聊天名称 \n提醒内容 Review launch checklist\n提醒时间 2026-12-25 11:06",
            "sourceName": null,
            "url": null
        }
    });
    let live_thread = json!({
        "id": "gh_245d55d57927",
        "kind": "direct",
        "displayName": "提醒消息",
        "muted": null
    });
    assert_eq!(
        notification_heading(&live_thread, &live_shape_card, None),
        ("WeChat Reminders".into(), None)
    );
    assert_eq!(
        preview(&live_shape_card),
        Some("聊天名称 提醒内容 Review launch checklist 提醒时间 2026-12-25 11:06".into())
    );
    assert!(notification_reply_server_id(&live_shape_card).is_none());

    // Even when a newer daemon classifies the card with a URL-less official_account_articles
    // summary alongside `link`, the notification still uses the structured card title and text.
    let mut with_oa_summary = live_shape_card.clone();
    with_oa_summary["summary"] = json!({
        "kind": "official_account_articles",
        "accountName": "微信提醒",
        "items": [{ "index": 0, "title": "微信提醒", "digest": "聊天名称 \n提醒内容 Review launch checklist", "url": null, "articleReadable": false }]
    });
    assert_eq!(
        notification_heading(&live_thread, &with_oa_summary, None),
        ("WeChat Reminders".into(), None)
    );
    assert_eq!(
        preview(&with_oa_summary),
        Some("聊天名称 提醒内容 Review launch checklist 提醒时间 2026-12-25 11:06".into())
    );

    // Unparsed card in the reminders thread with blank displayName falls back to "Reminder", never raw XML.
    let unparsed_reminder = json!({
        "threadId": "gh_245d55d57927",
        "direction": "incoming",
        "type": 49,
        "appMessageType": 5,
        "body": "<msg><appmsg>raw xml</appmsg></msg>"
    });
    assert_eq!(
        notification_heading(
            &json!({"id": "gh_245d55d57927", "displayName": ""}),
            &unparsed_reminder,
            None
        ),
        ("Reminder".into(), None)
    );
    assert_eq!(preview(&unparsed_reminder), Some("New notification".into()));
}

#[test]
fn service_notification_mute_settings_dedupe_and_click_target_behave_safely() {
    let target = notification_target(
        "hub",
        "server-1",
        "acct-1",
        "gh_245d55d57927",
        "msg-rem-live-1",
    );
    assert_eq!(target.thread_id, "gh_245d55d57927");
    assert_eq!(target.message_id.as_deref(), Some("msg-rem-live-1"));

    let focus_same = Focus {
        connection_id: "hub".into(),
        account_id: Some("acct-1".into()),
        thread_id: Some("gh_245d55d57927".into()),
    };
    // Reminder thread allows muted: false and muted: null (normal standalone account state) when not focused.
    for muted in [json!(false), json!(null)] {
        assert!(!muted_or_read(
            &json!({"id": "gh_245d55d57927", "muted": muted}),
            "gh_245d55d57927",
            None,
            &target,
            false
        ));
    }
    assert!(!muted_or_read(
        &json!({"id": "gh_245d55d57927", "muted": null}),
        "gh_245d55d57927",
        Some(&focus_same),
        &target,
        false
    ));
    // Active focus or explicit muted: true still suppresses reminder notifications.
    assert!(muted_or_read(
        &json!({"id": "gh_245d55d57927", "muted": null}),
        "gh_245d55d57927",
        Some(&focus_same),
        &target,
        true
    ));
    assert!(muted_or_read(
        &json!({"id": "gh_245d55d57927", "muted": true}),
        "gh_245d55d57927",
        None,
        &target,
        false
    ));

    // Official-client clustered notifymessage behaves identically.
    let notify_target =
        notification_target("hub", "server-1", "acct-1", "notifymessage", "msg-rem-2");
    assert!(!muted_or_read(
        &json!({"id": "notifymessage", "muted": null}),
        "notifymessage",
        None,
        &notify_target,
        false
    ));
    assert!(muted_or_read(
        &json!({"id": "notifymessage", "muted": true}),
        "notifymessage",
        None,
        &notify_target,
        false
    ));

    // Other chats (including other official/service accounts) keep strict muted: false requirement.
    for other_id in ["alice", "room@chatroom", "gh_000000000001"] {
        let other_target = notification_target("hub", "server-1", "acct-1", other_id, "msg-other");
        assert!(muted_or_read(
            &json!({"id": other_id, "muted": null}),
            other_id,
            None,
            &other_target,
            false
        ));
        assert!(muted_or_read(
            &json!({"id": other_id, "muted": true}),
            other_id,
            None,
            &other_target,
            false
        ));
        assert!(!muted_or_read(
            &json!({"id": other_id, "muted": false}),
            other_id,
            None,
            &other_target,
            false
        ));
    }

    // Global and per-account notification settings still gate reminder alerts.
    let mut cfg = config::Config::default();
    assert!(cfg.notifications_for("server-1", "acct-1"));
    cfg.set_account_notifications("server-1", "acct-1", false)
        .unwrap();
    assert!(!cfg.notifications_for("server-1", "acct-1"));
    cfg.set_account_notifications("server-1", "acct-1", true)
        .unwrap();
    cfg.notifications_enabled = false;
    assert!(!cfg.notifications_for("server-1", "acct-1"));

    // Ledger ensures exactly one notification per due-reminder message ID.
    let temp = wechat_platform::private_tempdir("reminder-notify-").unwrap();
    let path = temp.path().join("state.json");
    let mut ledger = Ledger::default();
    assert!(ledger.claim(&path, "msg-rem-live-1", "10").unwrap());
    assert!(!ledger.claim(&path, "msg-rem-live-1", "11").unwrap());
    assert!(!Ledger::load(&path)
        .unwrap()
        .claim(&path, "msg-rem-live-1", "12")
        .unwrap());
}

#[test]
fn official_accounts_alert_for_notices_but_not_for_articles() {
    let message = |kind: u32, body: &str, summary: Value| json!({"threadId":"gh_000000000001","direction":"incoming","type":kind,"appMessageType":5,"body":body,"summary":summary});
    let articles = |publisher: &str, readable: bool| json!({"kind":"official_account_articles","accountId":publisher,"items":[{"index":0,"title":"Weekly news","articleReadable":readable}]});
    let own = articles("gh_000000000001", true);
    assert_eq!(preview(&message(49, "Weekly news", own)), None);
    // A notice in the same shape has no article to read.
    let notice = articles("gh_000000000001", false);
    assert_eq!(
        preview(&message(49, "", notice)).as_deref(),
        Some("Weekly news")
    );
    let mut untitled = articles("gh_000000000001", false);
    untitled["items"] = json!([{"title":""},{"title":"Second"}]);
    let untitled = preview(&message(49, "", untitled));
    assert_eq!(untitled.as_deref(), Some("Second"));
    // An older account, whose ID does not start with `gh_`.
    let older = |publisher: &str| json!({"threadId":"examplenews","direction":"incoming","type":49,"appMessageType":5,"summary":articles(publisher, true)});
    assert_eq!(preview(&older("examplenews")), None);
    // Articles of another account, passed on in a chat, still alert.
    let passed_on = preview(&older("gh_000000000001"));
    assert_eq!(passed_on.as_deref(), Some("Shared link"));

    // A payment receipt, titled with the account that sent it.
    let receipt = message(
        49,
        "[Notification] Payment received",
        json!({"kind":"template_notification","title":"Payment received","subtitle":"Amount 1.00\nStatus Done","accountName":"Example Pay","fields":[{"label":"Amount","value":"1.00"},{"label":"Status","value":"Done"}]}),
    );
    assert_eq!(
        preview(&receipt).as_deref(),
        Some("Payment received · Amount: 1.00 · Status: Done")
    );
    let thread = json!({"id":"gh_000000000001","displayName":"Example Pay"});
    assert_eq!(
        notification_heading(&thread, &receipt, None),
        ("Example Pay".into(), None)
    );
    let plain =
        json!({"kind":"template_notification","title":"Parcel","subtitle":"Out for delivery"});
    assert_eq!(
        preview(&message(49, "", plain)).as_deref(),
        Some("Parcel · Out for delivery")
    );
    let bare = message(49, "", json!({"kind":"template_notification"}));
    assert_eq!(preview(&bare).as_deref(), Some("New notification"));

    let text = message(1, "Your code is 1234", Value::Null);
    assert_eq!(preview(&text).as_deref(), Some("Your code is 1234"));
}

#[test]
fn due_reminder_cards_target_original_chat_and_message_and_keep_delivery_mute_and_focus_rules() {
    // 1. Due reminder with resolved local messageId targets the original chat and message.
    for delivery_thread in ["gh_245d55d57927", "notifymessage", "notification_messages"] {
        let card = json!({
            "id": "card-1",
            "threadId": delivery_thread,
            "direction": "incoming",
            "type": 49,
            "appMessageType": 5,
            "summary": {
                "kind": "template_notification",
                "title": "WeChat Reminders",
                "fields": [{ "label": "", "value": "Pick up keys" }, { "label": "", "value": "Alice" }]
            },
            "reminder": {
                "threadId": "wxid_alice",
                "serverId": "9007199254740993",
                "messageId": "msg-orig-42",
                "threadName": "Alice",
                "text": "Pick up keys"
            }
        });
        let target = notification_target_for_message(
            "hub",
            "server-1",
            "acct-1",
            delivery_thread,
            "card-1",
            &card,
        );
        assert_eq!(target.thread_id, "wxid_alice");
        assert_eq!(target.message_id.as_deref(), Some("msg-orig-42"));
        assert_eq!(
            target.reminder_server_id.as_deref(),
            Some("9007199254740993")
        );

        // Mute and active-focus checks still apply to the delivery thread:
        // - delivery thread with muted: null is NOT suppressed even though target is wxid_alice;
        // - having wxid_alice open and focused does NOT suppress the due reminder notification;
        // - having the delivery thread itself open and focused DOES suppress it.
        let delivery_row = json!({ "id": delivery_thread, "muted": null });
        let focus_original = Focus {
            connection_id: "hub".into(),
            account_id: Some("acct-1".into()),
            thread_id: Some("wxid_alice".into()),
        };
        let focus_delivery = Focus {
            connection_id: "hub".into(),
            account_id: Some("acct-1".into()),
            thread_id: Some(delivery_thread.into()),
        };
        assert!(!muted_or_read(
            &delivery_row,
            delivery_thread,
            Some(&focus_original),
            &target,
            true
        ));
        assert!(muted_or_read(
            &delivery_row,
            delivery_thread,
            Some(&focus_delivery),
            &target,
            true
        ));
        assert!(muted_or_read(
            &json!({ "id": delivery_thread, "muted": true }),
            delivery_thread,
            None,
            &target,
            false
        ));
    }

    // 2. Due reminder without local messageId still targets original chat + reminderServerId.
    let without_local_id = json!({
        "id": "card-2",
        "threadId": "gh_245d55d57927",
        "direction": "incoming",
        "type": 49,
        "appMessageType": 5,
        "reminder": {
            "threadId": "123456@chatroom",
            "serverId": "18446744073709551615"
        }
    });
    let target_no_msg = notification_target_for_message(
        "hub",
        "server-1",
        "acct-1",
        "gh_245d55d57927",
        "card-2",
        &without_local_id,
    );
    assert_eq!(target_no_msg.thread_id, "123456@chatroom");
    assert_eq!(target_no_msg.message_id, None);
    assert_eq!(
        target_no_msg.reminder_server_id.as_deref(),
        Some("18446744073709551615")
    );
}

#[test]
fn invalid_or_non_message_reminder_cards_fall_back_and_target_json_stays_compatible() {
    // 1. Favorite reminder (no `reminder`), recalled card, spoofed ordinary chat, self-reference,
    //    and malformed reminder payloads all fall back safely to the delivery thread/message.
    for (delivery_thread, card) in [
        (
            "gh_245d55d57927",
            json!({
                "id": "fav-card",
                "threadId": "gh_245d55d57927",
                "direction": "incoming",
                "type": 49,
                "appMessageType": 5
            }),
        ),
        (
            "gh_245d55d57927",
            json!({
                "id": "recalled-card",
                "threadId": "gh_245d55d57927",
                "direction": "incoming",
                "type": 49,
                "recall": {},
                "reminder": { "threadId": "wxid_alice", "serverId": "42", "messageId": "m-1" }
            }),
        ),
        (
            "wxid_spoof",
            json!({
                "id": "spoof-card",
                "threadId": "wxid_spoof",
                "direction": "incoming",
                "type": 49,
                "reminder": { "threadId": "wxid_victim", "serverId": "42", "messageId": "m-1" }
            }),
        ),
        (
            "gh_245d55d57927",
            json!({
                "id": "self-ref",
                "threadId": "gh_245d55d57927",
                "direction": "incoming",
                "type": 49,
                "reminder": { "threadId": "gh_245d55d57927", "serverId": "42" }
            }),
        ),
        (
            "gh_245d55d57927",
            json!({
                "id": "bad-svrid",
                "threadId": "gh_245d55d57927",
                "direction": "incoming",
                "type": 49,
                "reminder": { "threadId": "wxid_alice", "serverId": "00123" }
            }),
        ),
    ] {
        let fallback = notification_target_for_message(
            "hub",
            "server-1",
            "acct-1",
            delivery_thread,
            card["id"].as_str().unwrap(),
            &card,
        );
        assert_eq!(fallback.thread_id, delivery_thread);
        assert_eq!(fallback.message_id.as_deref(), card["id"].as_str());
        assert_eq!(fallback.reminder_server_id, None);
    }

    // 2. Target serialization stays backwards-compatible with legacy payloads without reminderServerId.
    let target_no_msg = Target {
        connection_id: "hub".into(),
        server_id: "server-1".into(),
        account_id: "acct-1".into(),
        thread_id: "123456@chatroom".into(),
        message_id: None,
        reminder_server_id: Some("18446744073709551615".into()),
    };
    let serialized_reminder = serde_json::to_value(&target_no_msg).unwrap();
    assert_eq!(
        serialized_reminder["reminderServerId"],
        json!("18446744073709551615")
    );
    assert!(serialized_reminder.get("messageId").is_none());
    let regular = notification_target("hub", "server-1", "acct-1", "wxid_alice", "m-9");
    assert!(serde_json::to_value(&regular)
        .unwrap()
        .get("reminderServerId")
        .is_none());
    let legacy: Target = serde_json::from_value(json!({
        "connectionId": "hub",
        "serverId": "server-1",
        "accountId": "acct-1",
        "threadId": "wxid_alice",
        "messageId": "m-9"
    }))
    .unwrap();
    assert_eq!(legacy.reminder_server_id, None);
}
