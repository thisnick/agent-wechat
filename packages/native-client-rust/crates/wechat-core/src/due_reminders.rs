//! Parsing WeChat due-reminder notification cards (`type = 49, subtype = 5`)
//! and resolving their target chat and message references.

use crate::links::text;
use crate::message_summary::{MessageSummary, TemplateNotificationField};
use crate::quotes::child;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use ts_rs::TS;
use wechat_profile::{Message, ProfileReader};

/// Built-in WeChat Reminders service account thread where standalone native
/// sessions receive due-reminder cards.
pub(crate) const REMINDERS_SERVICE_THREAD: &str = "gh_245d55d57927";
/// Service Notifications thread used by official clients when clustering
/// service notifications.
pub(crate) const SERVICE_NOTIFICATIONS_THREAD: &str = "notifymessage";
/// Alternate Service Notifications cluster identifier used in official profiles.
pub(crate) const SERVICE_NOTIFICATIONS_ALT_THREAD: &str = "notification_messages";

/// Target chat and message carried by a WeChat due-reminder notification card.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DueMessageReminder {
    /// ID of the chat the reminded message belongs to.
    pub thread_id: String,
    /// WeChat's server ID for the reminded message, as a decimal string.
    pub server_id: String,
    /// Local message ID of the reminded message when a single matching message is saved in
    /// `threadId`. Omitted when the message is not saved locally or cannot be matched uniquely.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub message_id: Option<String>,
    /// Display name of the chat carried on the reminder card, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thread_name: Option<String>,
    /// Reminder text carried on the card for the reminded message, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub text: Option<String>,
    /// Reminder display time carried on the card as formatted by WeChat (for example
    /// `YYYY-MM-DD HH:MM`), when present. Not an RFC 3339 timestamp.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub scheduled_time: Option<String>,
}

/// Parsed template summary and optional chat-message target of a due reminder.
pub(crate) struct ParsedDueReminder {
    pub(crate) summary: MessageSummary,
    pub(crate) target: Option<DueMessageReminder>,
}

/// Returns true only for the built-in reminders and service-notifications chats
/// where WeChat delivers due message reminders.
pub(crate) fn is_reminder_delivery_thread(peer: Option<&str>) -> bool {
    matches!(
        peer,
        Some(
            REMINDERS_SERVICE_THREAD
                | SERVICE_NOTIFICATIONS_THREAD
                | SERVICE_NOTIFICATIONS_ALT_THREAD
        )
    )
}

fn exact_server_id(raw: &str) -> Option<String> {
    let number = raw.parse::<u64>().ok()?;
    (number > 0 && number.to_string() == raw).then(|| raw.to_owned())
}

fn valid_thread_id(raw: &str) -> bool {
    !raw.is_empty() && raw.len() <= 256 && !raw.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn single_line_text(node: roxmltree::Node<'_, '_>, tag: &str, max: usize) -> Option<String> {
    text(node, tag, max).filter(|s| !s.chars().any(char::is_control))
}

fn positive_u64_tag(node: roxmltree::Node<'_, '_>, tag: &str) -> bool {
    text(node, tag, 32)
        .as_deref()
        .and_then(|v| v.parse::<u64>().ok())
        .is_some_and(|n| n > 0)
}

fn has_schedule_marker(node: roxmltree::Node<'_, '_>) -> bool {
    [
        "schedule_remindsubtype",
        "schedule_messvrid",
        "schedule_favid",
    ]
    .into_iter()
    .any(|tag| positive_u64_tag(node, tag))
        || text(node, "schedule_username", 256).is_some()
        || text(node, "schedule_time", 64).is_some()
        || text(node, "schedule_content", 8192).is_some()
}

/// Returns true when the node carries a non-zero, duplicated, nested, or
/// malformed `<schedule_favid>` tag so non-message reminders fail closed.
fn is_favorite_reminder(node: roxmltree::Node<'_, '_>) -> bool {
    let mut matches = node.children().filter(|n| {
        n.is_element()
            && n.tag_name().name() == "schedule_favid"
            && n.tag_name().namespace().is_none()
    });
    let Some(first) = matches.next() else {
        return false;
    };
    if matches.next().is_some() {
        return true;
    }
    match crate::quotes::leaf(first) {
        Some(raw) => {
            let trimmed = raw.trim();
            !(trimmed.is_empty() || trimmed == "0")
        }
        None => true,
    }
}

fn is_detail_schedule_node(node: roxmltree::Node<'_, '_>, expected_tag: &str) -> bool {
    node.is_element()
        && node.tag_name().name() == expected_tag
        && node.tag_name().namespace().is_none()
        && text(node, "schedule_showall", 16).as_deref() != Some("1")
        && has_schedule_marker(node)
}

fn schedule_node<'a, 'input>(
    reader: roxmltree::Node<'a, 'input>,
) -> Option<roxmltree::Node<'a, 'input>> {
    if let Some(opitems) = child(reader, "template_detail").and_then(|d| child(d, "opitems")) {
        if let Some(opitem) = opitems
            .children()
            .find(|n| is_detail_schedule_node(*n, "opitem"))
        {
            return Some(opitem);
        }
    }
    child(reader, "category")?
        .children()
        .find(|n| is_detail_schedule_node(*n, "item"))
}

/// Parse a WeChat due-reminder card from an `<mmreader>` subtype-5 app message.
/// Returns `None` for ordinary Official Account article pushes and other
/// template cards that carry no reminder schedule fields.
pub(crate) fn parse_due_reminder(
    app: roxmltree::Node<'_, '_>,
    reader: roxmltree::Node<'_, '_>,
) -> Option<ParsedDueReminder> {
    let schedule = schedule_node(reader)?;
    let header = child(reader, "template_header");
    let publisher = child(reader, "publisher");
    let title = header
        .and_then(|h| text(h, "title", 4096))
        .or_else(|| header.and_then(|h| text(h, "display_name", 4096)))
        .or_else(|| text(app, "title", 4096));
    let account_name = publisher
        .and_then(|p| text(p, "nickname", 1024))
        .or_else(|| header.and_then(|h| text(h, "display_name", 1024)))
        .or_else(|| text(app, "sourcedisplayname", 1024));
    let reminder_text = text(schedule, "schedule_content", 8192);
    let thread_name = single_line_text(schedule, "schedule_nickname", 1024);
    let scheduled_time = single_line_text(schedule, "schedule_time", 64);

    let mut fields = Vec::new();
    for value in [
        reminder_text.as_ref(),
        thread_name.as_ref(),
        scheduled_time.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        fields.push(TemplateNotificationField {
            label: String::new(),
            value: value.clone(),
        });
    }
    let subtitle = if fields.is_empty() {
        text(app, "des", 8192).filter(|d| Some(d.as_str()) != title.as_deref())
    } else {
        None
    };
    let url = text(app, "url", 8192)
        .filter(|s| wechat_protocol::media::validate_shared_link_url(s).is_ok());

    let is_favorite = is_favorite_reminder(schedule);
    let target = if is_favorite {
        None
    } else {
        let thread_id = text(schedule, "schedule_username", 256).filter(|s| valid_thread_id(s));
        let server_id = text(schedule, "schedule_messvrid", 32)
            .as_deref()
            .and_then(exact_server_id);
        match (thread_id, server_id) {
            (Some(thread_id), Some(server_id)) => Some(DueMessageReminder {
                thread_id,
                server_id,
                message_id: None,
                thread_name,
                text: reminder_text,
                scheduled_time,
            }),
            _ => None,
        }
    };

    Some(ParsedDueReminder {
        summary: MessageSummary::TemplateNotification {
            title,
            subtitle,
            account_name,
            fields,
            url,
        },
        target,
    })
}

/// Extract the validated due-reminder target from a subtype-5 app message, if present.
pub(crate) fn extract_target(
    app: roxmltree::Node<'_, '_>,
    subtype: i32,
) -> Option<DueMessageReminder> {
    if subtype != crate::app_subtypes::LINK {
        return None;
    }
    let reader = child(app, "mmreader")?;
    parse_due_reminder(app, reader).and_then(|parsed| parsed.target)
}

/// Returns true when the reminder target may be exposed for this message row.
pub(crate) fn allows_reminder_target(
    thread: Option<&str>,
    outgoing: Option<bool>,
    server_message_id: Option<&str>,
    reminder: &DueMessageReminder,
) -> bool {
    is_reminder_delivery_thread(thread)
        && outgoing != Some(true)
        && !(thread == Some(reminder.thread_id.as_str())
            && server_message_id == Some(reminder.server_id.as_str()))
}

fn reminder_target(msg: &Message) -> Option<(String, String)> {
    if msg.message_type != crate::app_subtypes::MESSAGE_TYPE
        || !is_reminder_delivery_thread(msg.peer.as_deref())
        || msg.outgoing == Some(true)
    {
        return None;
    }
    let target = crate::quotes::message_app(msg)?.reminder?;
    if !allows_reminder_target(
        msg.peer.as_deref(),
        msg.outgoing,
        msg.server_message_id.as_deref(),
        &target,
    ) {
        return None;
    }
    Some((target.thread_id, target.server_id))
}

/// Batch-resolve local `messageId`s for due-reminder cards in `messages`.
/// Only messages delivered on built-in reminders/service-notifications chats
/// trigger lookups; missing, ambiguous, or unreadable targets stay omitted.
pub(crate) fn resolve_message_ids(
    messages: &[Message],
    own: Option<&str>,
    reader: &ProfileReader,
) -> BTreeMap<usize, String> {
    let refs: Vec<(usize, (String, String))> = messages
        .iter()
        .enumerate()
        .filter_map(|(i, msg)| Some((i, reminder_target(msg)?)))
        .collect();
    if refs.is_empty() {
        return BTreeMap::new();
    }
    let targets: Vec<(String, String)> = refs
        .iter()
        .map(|(_, target)| target.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut matches: BTreeMap<(String, String), Option<String>> = BTreeMap::new();
    for chunk in targets.chunks(200) {
        let mut batch: BTreeMap<(String, String), Option<String>> = BTreeMap::new();
        let result = reader.visit_messages_by_server_ids::<anyhow::Error>(chunk, own, |original| {
            let (Some(thread), Some(server)) = (original.peer, original.server_message_id) else {
                return Ok(());
            };
            let encoded = crate::message_id(&original.id)?;
            // A second row with the same `(thread, server_id)` is ambiguous.
            batch
                .entry((thread, server))
                .and_modify(|entry| *entry = None)
                .or_insert(Some(encoded));
            Ok(())
        });
        if result.is_ok() {
            matches.extend(batch);
        }
    }
    refs.into_iter()
        .filter_map(|(index, target)| {
            let message_id = matches.get(&target)?.as_ref()?;
            Some((index, message_id.clone()))
        })
        .collect()
}

/// Attach a resolved `messageId` onto a normalized message's `reminder` object,
/// unless the message itself was recalled.
pub(crate) fn attach_message_id(mut row: Value, message_id: Option<String>) -> Value {
    if let Some(message_id) = message_id {
        if row.get("recall").is_none() {
            if let Some(reminder) = row.get_mut("reminder").and_then(Value::as_object_mut) {
                reminder.insert("messageId".into(), Value::String(message_id));
            }
        }
    }
    row
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quotes::app_message;

    // Modeled on a WeChat due-reminder notification card (not produced by our
    // own encoder), with synthetic placeholder identifiers and text.
    const DUE_REMINDER_XML: &str = r#"<msg>
  <appmsg appid="" sdkver="0">
    <title><![CDATA[WeChat Reminders]]></title>
    <des><![CDATA[聊天名称 
提醒内容 Pick up keys
提醒时间 2026-12-25 19:06]]></des>
    <action/>
    <type>5</type>
    <showtype>1</showtype>
    <soundtype>0</soundtype>
    <url/>
    <mmreader>
      <category type="0" count="1">
        <name><![CDATA[WeChat Reminders]]></name>
        <topnew>
          <digest><![CDATA[聊天名称 
提醒内容 Pick up keys
提醒时间 2026-12-25 19:06]]></digest>
        </topnew>
        <item>
          <itemshowtype>4</itemshowtype>
          <title><![CDATA[微信提醒]]></title>
          <url>essentialURL</url>
          <pub_time>2026-12-25 19:06</pub_time>
          <digest><![CDATA[聊天名称 
提醒内容 Pick up keys
提醒时间 2026-12-25 19:06]]></digest>
          <sources><source><name><![CDATA[微信提醒]]></name></source></sources>
          <schedule_showall>0</schedule_showall>
          <schedule_remindsubtype><![CDATA[1]]></schedule_remindsubtype>
          <schedule_username><![CDATA[wxid_peer_example]]></schedule_username>
          <schedule_messvrid><![CDATA[9007199254740993]]></schedule_messvrid>
          <schedule_sourceid><![CDATA[]]></schedule_sourceid>
          <schedule_content><![CDATA[Pick up keys]]></schedule_content>
          <schedule_time><![CDATA[2026-12-25 19:06]]></schedule_time>
          <schedule_nickname><![CDATA[Alice]]></schedule_nickname>
          <schedule_headimg><![CDATA[https://example.invalid/head.jpg]]></schedule_headimg>
          <schedule_favid><![CDATA[0]]></schedule_favid>
          <schedule_favlocalid><![CDATA[]]></schedule_favlocalid>
          <schedule_contentdesc><![CDATA[]]></schedule_contentdesc>
          <template_op_type>2</template_op_type>
        </item>
      </category>
      <publisher><nickname><![CDATA[微信提醒]]></nickname></publisher>
      <hide_head><![CDATA[1]]></hide_head>
      <template_header>
        <display_name><![CDATA[WeChat Reminders]]></display_name>
        <icon_url><![CDATA[https://example.invalid/icon.png]]></icon_url>
      </template_header>
      <template_detail>
        <template_show_type>1</template_show_type>
        <opitems>
          <opitem>
            <word><![CDATA[Details]]></word>
            <schedule_showall>0</schedule_showall>
            <schedule_remindsubtype><![CDATA[1]]></schedule_remindsubtype>
            <schedule_username><![CDATA[wxid_peer_example]]></schedule_username>
            <schedule_messvrid><![CDATA[9007199254740993]]></schedule_messvrid>
            <schedule_content><![CDATA[Pick up keys]]></schedule_content>
            <schedule_time><![CDATA[2026-12-25 19:06]]></schedule_time>
            <schedule_nickname><![CDATA[Alice]]></schedule_nickname>
            <schedule_headimg><![CDATA[https://example.invalid/head.jpg]]></schedule_headimg>
            <schedule_favid><![CDATA[0]]></schedule_favid>
            <op_type>2</op_type>
          </opitem>
          <opitem>
            <word><![CDATA[All Reminders]]></word>
            <schedule_showall>1</schedule_showall>
            <op_type>2</op_type>
          </opitem>
          <show_type>1</show_type>
        </opitems>
        <template_ext></template_ext>
      </template_detail>
    </mmreader>
  </appmsg>
</msg>"#;

    #[test]
    fn parses_live_shaped_due_reminder_as_template_notification_with_target() {
        let parsed = app_message(DUE_REMINDER_XML).expect("parsed due reminder");
        let Some(MessageSummary::TemplateNotification {
            title,
            subtitle,
            account_name,
            fields,
            url,
        }) = parsed.summary.as_ref()
        else {
            panic!("expected TemplateNotification, got {:?}", parsed.summary);
        };
        assert_eq!(title.as_deref(), Some("WeChat Reminders"));
        assert_eq!(subtitle, &None);
        assert_eq!(account_name.as_deref(), Some("微信提醒"));
        assert_eq!(url, &None);
        assert_eq!(
            fields,
            &vec![
                TemplateNotificationField {
                    label: String::new(),
                    value: "Pick up keys".into(),
                },
                TemplateNotificationField {
                    label: String::new(),
                    value: "Alice".into(),
                },
                TemplateNotificationField {
                    label: String::new(),
                    value: "2026-12-25 19:06".into(),
                },
            ]
        );
        assert_eq!(
            parsed.text.as_deref(),
            Some("[Notification] WeChat Reminders\nPick up keys\nAlice\n2026-12-25 19:06")
        );
        assert_eq!(
            parsed.summary.as_ref().unwrap().fallback_thread_text(),
            "[Notification] WeChat Reminders"
        );
        let bounded = parsed
            .summary
            .as_ref()
            .unwrap()
            .bounded_for_thread_preview();
        let MessageSummary::TemplateNotification {
            fields: preview_fields,
            ..
        } = bounded
        else {
            panic!("expected bounded TemplateNotification");
        };
        assert_eq!(preview_fields.len(), 2);
        assert_eq!(preview_fields[0].value, "Pick up keys");
        assert_eq!(preview_fields[1].value, "Alice");

        assert_eq!(
            parsed.reminder,
            Some(DueMessageReminder {
                thread_id: "wxid_peer_example".into(),
                server_id: "9007199254740993".into(),
                message_id: None,
                thread_name: Some("Alice".into()),
                text: Some("Pick up keys".into()),
                scheduled_time: Some("2026-12-25 19:06".into()),
            })
        );
    }

    #[test]
    fn parses_category_item_fallback_and_group_chat_target() {
        let xml = r#"<msg><appmsg>
            <title>WeChat Reminders</title>
            <des>Fallback description</des>
            <type>5</type>
            <mmreader>
                <category type="0" count="1">
                    <item>
                        <title>微信提醒</title>
                        <url>essentialURL</url>
                        <schedule_showall>0</schedule_showall>
                        <schedule_remindsubtype>1</schedule_remindsubtype>
                        <schedule_username>123456@chatroom</schedule_username>
                        <schedule_messvrid>424242</schedule_messvrid>
                        <schedule_content>Review notes</schedule_content>
                        <schedule_time>2026-12-25 20:00</schedule_time>
                        <schedule_nickname>Team Room</schedule_nickname>
                        <schedule_favid>0</schedule_favid>
                    </item>
                </category>
                <publisher><nickname>微信提醒</nickname></publisher>
                <template_header><display_name>WeChat Reminders</display_name></template_header>
                <template_detail><opitems><opitem><schedule_showall>1</schedule_showall></opitem></opitems></template_detail>
            </mmreader>
        </appmsg></msg>"#;
        let parsed = app_message(xml).expect("parsed category fallback");
        assert!(matches!(
            parsed.summary,
            Some(MessageSummary::TemplateNotification { .. })
        ));
        let reminder = parsed.reminder.expect("group reminder target");
        assert_eq!(reminder.thread_id, "123456@chatroom");
        assert_eq!(reminder.server_id, "424242");
        assert_eq!(reminder.thread_name.as_deref(), Some("Team Room"));
        assert_eq!(reminder.text.as_deref(), Some("Review notes"));
    }

    #[test]
    fn favorite_and_malformed_reminders_keep_template_summary_without_target() {
        let fav_xml = DUE_REMINDER_XML.replace(
            "<schedule_favid><![CDATA[0]]></schedule_favid>",
            "<schedule_favid><![CDATA[77]]></schedule_favid>",
        );
        let fav = app_message(&fav_xml).expect("parsed favorite reminder");
        assert!(matches!(
            fav.summary,
            Some(MessageSummary::TemplateNotification { .. })
        ));
        assert_eq!(fav.reminder, None);

        for bad in [
            DUE_REMINDER_XML.replace("9007199254740993", "0"),
            DUE_REMINDER_XML.replace("9007199254740993", "00123"),
            DUE_REMINDER_XML.replace("9007199254740993", "not-a-number"),
            DUE_REMINDER_XML.replace("wxid_peer_example", "bad peer id"),
            DUE_REMINDER_XML.replace("wxid_peer_example", ""),
        ] {
            let parsed = app_message(&bad).expect("parsed bad target");
            assert!(matches!(
                parsed.summary,
                Some(MessageSummary::TemplateNotification { .. })
            ));
            assert_eq!(parsed.reminder, None);
        }

        // When schedule text/nickname/time are all empty, subtitle falls back to `<des>`.
        let empty_fields = r#"<msg><appmsg>
            <title>WeChat Reminders</title>
            <des>Fallback detail</des>
            <type>5</type>
            <mmreader>
                <template_header><display_name>WeChat Reminders</display_name></template_header>
                <template_detail><opitems><opitem>
                    <schedule_showall>0</schedule_showall>
                    <schedule_remindsubtype>1</schedule_remindsubtype>
                </opitem></opitems></template_detail>
            </mmreader>
        </appmsg></msg>"#;
        let parsed = app_message(empty_fields).expect("parsed minimal reminder");
        let Some(MessageSummary::TemplateNotification {
            subtitle, fields, ..
        }) = parsed.summary
        else {
            panic!("expected TemplateNotification");
        };
        assert!(fields.is_empty());
        assert_eq!(subtitle.as_deref(), Some("Fallback detail"));
        assert_eq!(parsed.reminder, None);

        // Duplicated or nested `<schedule_favid>` fails closed (omits target).
        for malformed_fav in [
            DUE_REMINDER_XML.replace(
                "<schedule_favid><![CDATA[0]]></schedule_favid>",
                "<schedule_favid>0</schedule_favid><schedule_favid>0</schedule_favid>",
            ),
            DUE_REMINDER_XML.replace(
                "<schedule_favid><![CDATA[0]]></schedule_favid>",
                "<schedule_favid><nested/>0</schedule_favid>",
            ),
        ] {
            let parsed = app_message(&malformed_fav).expect("parsed malformed favid");
            assert!(matches!(
                parsed.summary,
                Some(MessageSummary::TemplateNotification { .. })
            ));
            assert_eq!(parsed.reminder, None);
        }
    }

    #[test]
    fn zero_default_schedule_tags_do_not_hijack_templates_articles_or_later_opitems() {
        // Regular `<line_content>` template card with zero-default schedule tags keeps its fields.
        let template_xml = r#"<msg><appmsg>
            <title>Payment receipt</title>
            <type>5</type>
            <mmreader>
                <template_header><title>Payment receipt</title></template_header>
                <template_detail>
                    <line_content>
                        <lines><line><key><word>Amount</word></key><value><word>$9.00</word></value></line></lines>
                    </line_content>
                    <opitems><opitem>
                        <schedule_remindsubtype>0</schedule_remindsubtype>
                        <schedule_messvrid>0</schedule_messvrid>
                        <schedule_favid>0</schedule_favid>
                    </opitem></opitems>
                </template_detail>
            </mmreader>
        </appmsg></msg>"#;
        let parsed = app_message(template_xml).expect("parsed template");
        let Some(MessageSummary::TemplateNotification { fields, .. }) = parsed.summary else {
            panic!("expected TemplateNotification");
        };
        assert_eq!(fields.len(), 1);
        assert_eq!(fields[0].label, "Amount");
        assert_eq!(fields[0].value, "$9.00");
        assert_eq!(parsed.reminder, None);

        // Official Account article push with zero-default schedule tags stays OfficialAccountArticles.
        let article_xml = r#"<msg><appmsg>
            <title>Lead Story</title>
            <type>5</type>
            <url>https://mp.weixin.qq.com/s?__biz=a&amp;mid=1&amp;idx=1&amp;sn=s1</url>
            <mmreader>
                <category count="1">
                    <item>
                        <title>Lead Story</title>
                        <url>https://mp.weixin.qq.com/s?__biz=a&amp;mid=1&amp;idx=1&amp;sn=s1</url>
                        <schedule_remindsubtype>0</schedule_remindsubtype>
                        <schedule_messvrid>0</schedule_messvrid>
                        <schedule_favid>0</schedule_favid>
                    </item>
                </category>
            </mmreader>
        </appmsg></msg>"#;
        let parsed = app_message(article_xml).expect("parsed article push");
        assert!(matches!(
            parsed.summary,
            Some(MessageSummary::OfficialAccountArticles { .. })
        ));
        assert_eq!(parsed.reminder, None);

        // Earlier `<schedule_showall>1</schedule_showall>` and zero-default `<opitem>` do not
        // shadow a subsequent detail `<opitem>`.
        let ordered_opitems = r#"<msg><appmsg>
            <title>WeChat Reminders</title>
            <type>5</type>
            <mmreader>
                <template_header><display_name>WeChat Reminders</display_name></template_header>
                <template_detail><opitems>
                    <opitem><schedule_showall>1</schedule_showall><schedule_remindsubtype>1</schedule_remindsubtype></opitem>
                    <opitem><schedule_showall>0</schedule_showall><schedule_favid>0</schedule_favid><schedule_messvrid>0</schedule_messvrid></opitem>
                    <opitem>
                        <schedule_showall>0</schedule_showall>
                        <schedule_remindsubtype>1</schedule_remindsubtype>
                        <schedule_username>wxid_later</schedule_username>
                        <schedule_messvrid>12345</schedule_messvrid>
                        <schedule_content>Line one&#10;Line two</schedule_content>
                        <schedule_nickname>Bad&#10;Name</schedule_nickname>
                        <schedule_time>2026-12-25&#9;19:06</schedule_time>
                        <schedule_favid>0</schedule_favid>
                    </opitem>
                </opitems></template_detail>
            </mmreader>
        </appmsg></msg>"#;
        let parsed = app_message(ordered_opitems).expect("parsed ordered opitems");
        let reminder = parsed.reminder.expect("detail opitem matched");
        assert_eq!(reminder.thread_id, "wxid_later");
        assert_eq!(reminder.server_id, "12345");
        assert_eq!(reminder.text.as_deref(), Some("Line one\nLine two"));
        assert_eq!(reminder.thread_name, None);
        assert_eq!(reminder.scheduled_time, None);

        // Non-newline/tab control characters (such as XML-legal U+007F inside CDATA) are rejected in `schedule_content`.
        let ctrl_content = DUE_REMINDER_XML.replace("Pick up keys", "Bad\u{007f}text");
        let parsed = app_message(&ctrl_content).expect("parsed control content");
        assert_eq!(parsed.reminder.unwrap().text, None);
    }
}
