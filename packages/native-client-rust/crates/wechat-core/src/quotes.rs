//! Quote references never grant lookup in another conversation. Embedded image
//! metadata uses the same validated, server-owned transfer path as ordinary media.
use serde_json::{json, Value};

pub(crate) struct AppMessage {
    pub subtype: i32,
    pub title: Option<String>,
    pub text: Option<String>,
    pub summary: Option<crate::MessageSummary>,
    pub reminder: Option<crate::DueMessageReminder>,
    pub reference: Option<(String, i32)>,
    pub reference_is_group: bool,
    pub embedded: Option<String>,
    pub sender_id: Option<String>,
    pub sender_name: Option<String>,
    pub link: Option<crate::links::ParsedLink>,
    pub sticker: Option<crate::stickers::SharedSticker>,
    pub partial: Option<wechat_protocol::quote_send::PartialQuoteText>,
    pub raw_announcement_text: Option<String>,
}

pub(crate) fn child<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
    name: &str,
) -> Option<roxmltree::Node<'a, 'input>> {
    let mut matches = node
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == name);
    let first = matches.next()?;
    (matches.next().is_none() && first.tag_name().namespace().is_none()).then_some(first)
}
pub(crate) fn leaf(node: roxmltree::Node<'_, '_>) -> Option<String> {
    if node.children().any(|n| n.is_element()) {
        return None;
    }
    Some(
        node.children()
            .filter(|n| n.is_text())
            .filter_map(|n| n.text())
            .collect(),
    )
}

/// A small readable view of the supported attribute-only shared-contact form.
pub(crate) fn contact_card_text(content: &str) -> Option<String> {
    crate::message_summary::parse_basic_contact_card(content).map(|summary| summary.fallback_body())
}

fn forwarded_summary(app: roxmltree::Node<'_, '_>) -> Option<String> {
    fn summary(record: roxmltree::Node<'_, '_>) -> Option<String> {
        if record.tag_name().name() != "recordinfo" || record.tag_name().namespace().is_some() {
            return None;
        }
        let values: Vec<_> = ["title", "desc"]
            .into_iter()
            .filter_map(|name| child(record, name).and_then(leaf))
            .filter(|value| {
                !value.trim().is_empty() && value.len() <= 16384 && !value.contains('\0')
            })
            .collect();
        let text = values.join("\n");
        (!text.is_empty() && text.len() <= 16384).then_some(text)
    }
    if let Some(title) = crate::links::text(app, "title", 16384) {
        return Some(title);
    }
    let record = child(app, "recorditem")?;
    if let Some(record) = child(record, "recordinfo") {
        return summary(record).or_else(|| crate::links::text(app, "des", 16384));
    }
    let xml = leaf(record)?;
    if xml.len() > 128 * 1024
        || xml.to_ascii_uppercase().contains("<!DOCTYPE")
        || xml.to_ascii_uppercase().contains("<!ENTITY")
    {
        return None;
    }
    let doc = roxmltree::Document::parse_with_options(
        &xml,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 4096,
            ..Default::default()
        },
    )
    .ok()?;
    if doc
        .descendants()
        .any(|n| n.ancestors().take(34).count() > 32)
    {
        return None;
    }
    summary(doc.root_element()).or_else(|| crate::links::text(app, "des", 16384))
}
pub(crate) fn app_message(content: &str) -> Option<AppMessage> {
    app_message_with_context(content, None, None, false)
}

pub(crate) fn app_message_with_context(
    content: &str,
    own: Option<&str>,
    outgoing: Option<bool>,
    is_group: bool,
) -> Option<AppMessage> {
    if content.len() > 256 * 1024
        || content.to_ascii_uppercase().contains("<!DOCTYPE")
        || content.to_ascii_uppercase().contains("<!ENTITY")
    {
        return None;
    }
    let content = content.trim_start();
    let doc = roxmltree::Document::parse_with_options(
        content,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 4096,
            ..Default::default()
        },
    )
    .ok()?;
    if doc.descendants().count() > 4096
        || doc
            .descendants()
            .any(|n| n.ancestors().take(34).count() > 32)
    {
        return None;
    }
    let root = doc.root_element();
    if root.tag_name().name() != "msg" || root.tag_name().namespace().is_some() {
        return None;
    }
    let app = child(root, "appmsg")?;
    let subtype = leaf(child(app, "type")?)?.trim().parse::<i32>().ok()?;
    if subtype <= 0 {
        return None;
    }
    let title_limit = match subtype {
        // The title is the whole text, which has no limit of its own in a text message either.
        crate::app_subtypes::TEXT => content.len(),
        // A Group Note's title holds its whole list, so it may be much longer than other titles.
        crate::group_notes::SUBTYPE => crate::group_notes::MAX_TITLE_BYTES,
        _ => 16384,
    };
    let title = child(app, "title")
        .and_then(leaf)
        .filter(|s| s.len() <= title_limit && !s.contains('\0'));
    let summary = crate::message_summary::parse_app_notice_summary(app, subtype, title.as_deref())
        .or_else(|| {
            crate::message_summary::parse_extended_app_summary(
                content,
                app,
                subtype,
                title.as_deref(),
                own,
                outgoing,
                is_group,
            )
        })
        .or_else(|| crate::pats::summary(app, subtype, own));
    let text = match subtype {
        // A Group Note's text is its title, whether or not its note data parses.
        1 | 57 | crate::group_notes::SUBTYPE | crate::pats::PAT_APP_SUBTYPE => title.clone(),
        19 => forwarded_summary(app),
        _ => summary.as_ref().map(|item| item.fallback_body()),
    };
    let reference = (|| {
        let reference = child(app, "refermsg")?;
        let id = leaf(child(reference, "svrid")?)?;
        let id = id.trim();
        let number = id.parse::<u64>().ok()?;
        if number == 0 || number.to_string() != id {
            return None;
        }
        let kind = leaf(child(reference, "type")?)?
            .trim()
            .parse::<i32>()
            .ok()?;
        if kind <= 0 {
            return None;
        }
        Some((id.into(), kind))
    })();
    let reference_is_group = child(app, "refermsg")
        .and_then(|r| child(r, "fromusr").and_then(leaf))
        .is_some_and(|from| from.ends_with("@chatroom") || from.ends_with("@im.chatroom"));
    Some(AppMessage {
        subtype,
        link: crate::links::parse(content, app, subtype),
        sticker: crate::stickers::parse(app, subtype),
        title,
        text,
        summary,
        reminder: crate::due_reminders::extract_target(app, subtype),
        reference,
        reference_is_group,
        embedded: child(app, "refermsg")
            .and_then(|r| child(r, "content"))
            .and_then(leaf)
            .filter(|s| s.len() <= 128 * 1024 && !s.contains('\0')),
        sender_id: child(app, "refermsg")
            .and_then(|r| {
                let from = child(r, "fromusr").and_then(leaf)?;
                if from.ends_with("@chatroom") || from.ends_with("@im.chatroom") {
                    child(r, "chatusr").and_then(leaf)
                } else {
                    Some(from)
                }
            })
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 256
                    && !s.chars().any(|c| c.is_control() || c.is_whitespace())
            }),
        sender_name: child(app, "refermsg")
            .and_then(|r| crate::links::text(r, "displayname", 4096))
            .filter(|s| !s.chars().any(char::is_control)),
        partial: child(app, "refermsg")
            .and_then(|r| child(r, "partialtext"))
            .and_then(|node| {
                wechat_protocol::quote_send::PartialQuoteText::parse_xml(&content[node.range()])
            }),
        raw_announcement_text: (subtype == 87)
            .then(|| {
                child(app, "textannouncement")
                    .and_then(leaf)
                    .filter(|s| !s.is_empty() && s.len() <= 16384 && !s.contains('\0'))
            })
            .flatten(),
    })
}

/// Canonical plain text of a stored message against which WeChat computes `<partialtext>`.
pub(crate) fn canonical_partial_quote_text(msg: &wechat_profile::Message) -> Option<String> {
    let raw = msg.content.text.as_deref()?;
    if raw.len() > 128 * 1024 || raw.contains('\0') {
        return None;
    }
    let stripped = if msg.outgoing == Some(true) {
        raw
    } else {
        crate::message_summary::strip_group_sender_prefix(
            msg.peer.as_deref(),
            msg.sender.as_deref(),
            raw,
        )
    };
    if msg.message_type == 1 {
        return (!stripped.is_empty()).then(|| stripped.to_owned());
    }
    if msg.message_type != 49 {
        return None;
    }
    let app = message_app(msg)?;
    match app.subtype {
        1 | crate::group_notes::SUBTYPE => app.text,
        57 => app.title,
        87 => app.raw_announcement_text,
        _ => None,
    }
    .filter(|s| !s.is_empty())
}

fn canonical_embedded_text<'a>(
    kind: i32,
    app: &'a AppMessage,
    card: Option<&'a AppMessage>,
) -> Option<&'a str> {
    if kind == 1 {
        return app.embedded.as_deref().filter(|s| !s.is_empty());
    }
    if kind != 49 {
        return None;
    }
    let card = card?;
    match card.subtype {
        1 | crate::group_notes::SUBTYPE => card.text.as_deref(),
        57 => card.title.as_deref(),
        87 => card.raw_announcement_text.as_deref(),
        _ => None,
    }
    .filter(|s| !s.is_empty())
}

fn embedded_content(app: &AppMessage) -> Option<&str> {
    let content = app.embedded.as_deref()?;
    Some(
        app.sender_id
            .as_ref()
            .and_then(|sender| content.strip_prefix(&format!("{sender}:\n")))
            .unwrap_or(content),
    )
}

fn embedded_image_content(app: &AppMessage) -> Option<&str> {
    if app.subtype != 57 || app.reference.as_ref()?.1 != 3 {
        return None;
    }
    let content = embedded_content(app)?;
    let doc = roxmltree::Document::parse_with_options(
        content,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 4096,
            ..Default::default()
        },
    )
    .ok()?;
    let root = doc.root_element();
    if root.tag_name().name() != "msg"
        || root.tag_name().namespace().is_some()
        || child(root, "img").is_none()
    {
        return None;
    }
    Some(content)
}

pub(crate) fn quoted_image_content(msg: &wechat_profile::Message) -> Option<String> {
    embedded_image_content(&message_app(msg)?).map(str::to_owned)
}

pub(crate) fn quoted_link(app: &AppMessage) -> Option<crate::links::ParsedLink> {
    if app.subtype != 57 || app.reference.as_ref()?.1 != 49 {
        return None;
    }
    app_message(embedded_content(app)?)?.link
}

pub(crate) fn quoted_sticker_content(msg: &wechat_profile::Message) -> Option<(i32, String)> {
    let app = message_app(msg)?;
    if app.subtype != 57 {
        return None;
    }
    let kind = app.reference.as_ref()?.1;
    let content = embedded_content(&app)?;
    let valid = match kind {
        47 => crate::stickers::is_ordinary_or_tp(content),
        49 => app_message(content)?.sticker.is_some(),
        _ => false,
    };
    valid.then(|| (kind, content.into()))
}

/// Public quote content is derived only from the received parent payload.
/// Original rows may supply recall evidence, never replacement quote content.
pub(crate) fn embedded_quote(app: &AppMessage, own: Option<&str>) -> Option<Value> {
    if app.subtype != 57 {
        return None;
    }
    let (server, kind) = app.reference.as_ref()?;
    let outgoing = app
        .sender_id
        .as_deref()
        .zip(own)
        .map(|(sender, own)| sender == own);
    let card = (*kind == 49)
        .then(|| {
            app_message_with_context(
                embedded_content(app)?,
                own,
                outgoing,
                app.reference_is_group,
            )
        })
        .flatten();
    let non_app_summary = embedded_content(app)
        .and_then(|content| crate::message_summary::parse_quoted_non_app_summary(*kind, content));
    let app_summary = card
        .as_ref()
        .and_then(|card| (card.subtype != 17).then(|| card.summary.clone()).flatten());
    let embedded_summary = non_app_summary.or(app_summary);
    // A quoted Group Note shows its stored text, as the original message does.
    let note_text = card
        .as_ref()
        .filter(|card| card.subtype == crate::group_notes::SUBTYPE)
        .and_then(|card| card.text.clone());
    let text = if let Some(text) = note_text {
        Some(text)
    } else if let Some(summary) = &embedded_summary {
        Some(summary.fallback_body())
    } else if *kind == 48 {
        embedded_content(app)
            .and_then(crate::locations::parse)
            .map(|location| location.body())
    } else if *kind == 1 {
        app.embedded.clone()
    } else {
        card.as_ref().and_then(|card| match card.subtype {
            1 => card.text.clone(),
            3..=5 | 51 => card.link.as_ref().map(|link| link.body()),
            s if crate::music_cards::is_music_video(s) => {
                card.link.as_ref().map(|link| link.body())
            }
            6 | 57 => card.title.clone(),
            19 => card.text.clone(),
            _ => None,
        })
    }
    .filter(|s| !s.is_empty() && s.len() <= 16384);
    let image = embedded_image_content(app).is_some();
    let sticker = (*kind == 47
        && embedded_content(app).is_some_and(crate::stickers::is_ordinary_or_tp))
        || card.as_ref().is_some_and(|c| c.sticker.is_some());
    let supported = matches!(*kind, 1 | 3 | 47 | 48)
        || crate::message_summary::is_supported_quoted_contact_card_type(*kind)
        || embedded_summary.is_some()
        || sticker
        || card.as_ref().is_some_and(|c| {
            matches!(c.subtype, 1 | 3..=5 | 19 | 51 | 57 | 74 | 87)
                || crate::music_cards::is_music_video(c.subtype)
                || crate::message_summary::is_supported_extended_quoted_app_subtype(c.subtype)
        });
    let resolved_partial = supported
        .then(|| {
            let partial = app.partial.as_ref()?;
            let resolved = canonical_embedded_text(*kind, app, card.as_ref())
                .and_then(|t| partial.resolve(t))?;
            (resolved.text.len() <= 16384).then_some((
                resolved.text.to_owned(),
                resolved.truncated_before,
                resolved.truncated_after,
            ))
        })
        .flatten();
    let state = if !supported {
        "unsupported"
    } else if text.is_some()
        || embedded_summary.is_some()
        || image
        || sticker
        || resolved_partial.is_some()
    {
        "embedded"
    } else {
        "missing"
    };
    let mut quote = json!({"serverId":server,"type":kind,"state":state,
        "senderId":app.sender_id,"direction":outgoing
            .map(|out| if out { "outgoing" } else { "incoming" }),
        "appMessageType":card.as_ref().map(|c| c.subtype),
        "embeddedText":text,"embeddedImage":image});
    if let Some(name) = &app.sender_name {
        quote["senderName"] = json!(name);
    }
    if sticker {
        quote["embeddedSticker"] = json!(true);
    }
    if let Some(link) = card.as_ref().and_then(|c| c.link.as_ref()) {
        quote["embeddedLink"] = json!(&link.card);
    }
    if let Some(summary) = &embedded_summary {
        quote["embeddedSummary"] = json!(summary);
    }
    if let Some((partial_text, truncated_before, truncated_after)) = resolved_partial {
        quote["partial"] = json!({
            "text": partial_text,
            "truncatedBefore": truncated_before,
            "truncatedAfter": truncated_after,
        });
    }
    Some(quote)
}

pub(crate) fn message_app(msg: &wechat_profile::Message) -> Option<AppMessage> {
    message_app_for(msg, None)
}

pub(crate) fn message_app_for(
    msg: &wechat_profile::Message,
    own: Option<&str>,
) -> Option<AppMessage> {
    if msg.message_type != 49 {
        return None;
    }
    let is_group = msg
        .peer
        .as_deref()
        .is_some_and(|s| s.ends_with("@chatroom") || s.ends_with("@im.chatroom"));
    let text = crate::message_summary::strip_group_sender_prefix(
        msg.peer.as_deref(),
        msg.sender.as_deref(),
        msg.content.text.as_deref()?,
    );
    let parsed = app_message_with_context(text, own, msg.outgoing, is_group)?;
    let stored = msg.local_type.parse::<u64>().ok()? >> 32;
    (stored == 0 || stored == parsed.subtype as u64).then_some(parsed)
}

/// The chat history a Combine and Forward message (49/19), or a subtype-40 stub for one, carries.
/// The stored subtype, when known, must agree with the XML.
pub(crate) fn forwarded_message(
    msg: &wechat_profile::Message,
) -> Option<crate::chat_history::Forwarded> {
    let content = forwarded_content(msg)?;
    let stored = msg.local_type.parse::<u64>().ok()? >> 32;
    let forwarded = crate::chat_history::read(content)?;
    (stored == 0 || stored == u64::try_from(forwarded.subtype).ok()?).then_some(forwarded)
}

/// An application message's XML without a group sender prefix, for reading a chat history.
pub(crate) fn forwarded_content(msg: &wechat_profile::Message) -> Option<&str> {
    if msg.message_type != 49 {
        return None;
    }
    let content = msg.content.text.as_deref()?;
    Some(
        if msg
            .peer
            .as_deref()
            .is_some_and(|s| s.ends_with("@chatroom") || s.ends_with("@im.chatroom"))
        {
            msg.sender
                .as_ref()
                .and_then(|sender| content.strip_prefix(&format!("{sender}:\n")))
                .unwrap_or(content)
        } else {
            content
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Core;
    const LINK: &str = "<msg><appmsg><type>5</type><title><![CDATA[Article <title>]]></title><des>A &amp; B</des><url>https://example.com/article?a=1&amp;b=2</url><appattach><cdnattachurl>private-transport</cdnattachurl></appattach></appmsg></msg>";

    #[test]
    fn quoted_sender_name_uses_only_the_received_display_name() {
        for (from, member, expected_sender) in [
            (
                "room@chatroom",
                "<chatusr>123456@openim</chatusr>",
                "123456@openim",
            ),
            (
                "wecom_room@im.chatroom",
                "<chatusr>123456@openim</chatusr>",
                "123456@openim",
            ),
            ("direct_sender", "", "direct_sender"),
        ] {
            let app = app_message(&format!("<msg><appmsg><type>57</type><title>Reply</title><refermsg><type>1</type><svrid>123</svrid><fromusr>{from}</fromusr>{member}<displayname><![CDATA[ Example & <member> ]]></displayname><content>Quoted excerpt</content></refermsg></appmsg></msg>")).unwrap();
            let quote = embedded_quote(&app, Some(expected_sender)).unwrap();
            assert_eq!(quote["senderName"], "Example & <member>");
            assert_eq!(quote["senderId"], expected_sender);
            assert_eq!(quote["direction"], "outgoing");
            assert_eq!(quote["embeddedText"], "Quoted excerpt");
        }
    }

    #[test]
    fn missing_or_invalid_quoted_sender_names_do_not_replace_identity_or_content() {
        for name in [
            "".to_string(),
            "<displayname/>".to_string(),
            "<displayname>  </displayname>".to_string(),
            "<displayname>One</displayname><displayname>Two</displayname>".to_string(),
            "<displayname><nested>One</nested></displayname>".to_string(),
            "<x:displayname xmlns:x='foreign'>One</x:displayname>".to_string(),
            "<displayname>One&#x7f;Two</displayname>".to_string(),
            "<displayname>One\nTwo</displayname>".to_string(),
            format!("<displayname>{}</displayname>", "x".repeat(4097)),
        ] {
            let app = app_message(&format!("<msg><appmsg><type>57</type><title>Reply</title><refermsg><type>1</type><svrid>123</svrid><fromusr>sender</fromusr>{name}<content>Quoted excerpt</content></refermsg></appmsg></msg>")).unwrap();
            let quote = embedded_quote(&app, Some("another_sender")).unwrap();
            assert!(quote.get("senderName").is_none());
            assert_eq!(quote["senderId"], "sender");
            assert_eq!(quote["direction"], "incoming");
            assert_eq!(quote["embeddedText"], "Quoted excerpt");
        }
    }

    #[test]
    fn forwarded_summary_uses_outer_description_when_nested_record_has_only_private_items() {
        let content = "<msg><appmsg><type>19</type><title/><des>Outer summary only</des><recorditem><recordinfo><datalist><dataitem><datadesc>Private nested text</datadesc></dataitem></datalist></recordinfo></recorditem></appmsg></msg>";
        let app = app_message(content).unwrap();
        assert_eq!(app.text.as_deref(), Some("Outer summary only"));
        let escaped = content
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let parent = app_message(&format!("<msg><appmsg><type>57</type><title>Reply</title><refermsg><type>49</type><svrid>123</svrid><content>{escaped}</content></refermsg></appmsg></msg>")).unwrap();
        let quote = embedded_quote(&parent, None).unwrap();
        assert_eq!(quote["state"], "embedded");
        assert_eq!(quote["embeddedText"], "Outer summary only");
        assert!(!quote["embeddedText"].as_str().unwrap().contains("Private"));
    }

    #[test]
    fn a_quoted_music_video_card_is_embedded_like_a_link_card() {
        let content = "<msg><appmsg appid=\"\" sdkver=\"0\"><title>Sample MV</title><des>Sample singer</des><type>76</type><url>https://example.com/mv</url></appmsg></msg>";
        let escaped = content
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let parent = app_message(&format!("<msg><appmsg><type>57</type><title>Reply</title><refermsg><type>49</type><svrid>123</svrid><content>{escaped}</content></refermsg></appmsg></msg>")).unwrap();
        let quote = embedded_quote(&parent, None).unwrap();
        assert_eq!(quote["state"], "embedded");
        assert_eq!(quote["appMessageType"], 76);
        assert!(quote["embeddedText"]
            .as_str()
            .unwrap()
            .contains("Sample MV"));
        assert_eq!(quote["embeddedLink"]["title"], "Sample MV");
    }

    #[test]
    fn shared_contact_and_location_quotes_use_only_validated_embedded_fields() {
        let contact =
            "<msg username='shared_user' nickname='Shared &amp; contact' unknown='kept'/>";
        assert_eq!(
            contact_card_text(contact).as_deref(),
            Some("[Shared contact]\nShared & contact")
        );
        assert_eq!(
            contact_card_text("<msg username='shared_user'/>").as_deref(),
            Some("[Shared contact]\nshared_user")
        );
        for malformed in [
            "<msg/>",
            "<msg username='two words'/>",
            "<msg username='user' xmlns='foreign'/>",
            "<msg username='user'><appmsg/></msg>",
            "<!DOCTYPE msg><msg username='user'/>",
        ] {
            assert!(contact_card_text(malformed).is_none());
        }
        for (kind, content, excerpt) in [
            (42, contact, "[Shared contact]\nShared & contact"),
            (
                48,
                "<msg><location x='12.5' y='-45.25' poiname='Example park'/></msg>",
                "Example park",
            ),
        ] {
            let escaped = content
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            let parent = app_message(&format!("<msg><appmsg><type>57</type><title>Reply</title><refermsg><type>{kind}</type><svrid>123</svrid><content>{escaped}</content></refermsg></appmsg></msg>")).unwrap();
            let quote = embedded_quote(&parent, None).unwrap();
            assert_eq!(quote["state"], "embedded");
            assert!(quote["embeddedText"].as_str().unwrap().contains(excerpt));
            assert!(!quote["embeddedText"].as_str().unwrap().contains("<msg"));
            if kind == 42 {
                assert_eq!(quote["embeddedSummary"]["kind"], "contact_card");
                assert_eq!(quote["embeddedSummary"]["nickname"], "Shared & contact");
            }
        }
    }

    #[test]
    fn upload_notice_and_announcement_use_plain_fields_and_embedded_quotes() {
        for (subtype, xml, expected) in [
            (74, "<msg><appmsg><type>74</type><title>report.pdf</title><appattach><status>0</status><fileuploadtoken>private-token</fileuploadtoken></appattach></appmsg></msg>", "[File uploading] report.pdf"),
            (87, "<msg><appmsg><type>87</type><announcement><![CDATA[<script>private editor document</script>]]></announcement><textannouncement>Group &amp; announcement</textannouncement><xmlpuretext>1</xmlpuretext></appmsg></msg>", "[Group announcement]\nGroup & announcement"),
        ] {
            let app = app_message(xml).unwrap();
            assert_eq!(app.text.as_deref(), Some(expected));
            assert!(app.link.is_none());
            let content = xml.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
            let parent = app_message(&format!("<msg><appmsg><type>57</type><title>Comment</title><refermsg><type>49</type><svrid>42</svrid><content>{content}</content></refermsg></appmsg></msg>")).unwrap();
            let quote = embedded_quote(&parent, None).unwrap();
            assert_eq!(quote["appMessageType"], subtype);
            assert_eq!(quote["state"], "embedded");
            assert_eq!(quote["embeddedText"], expected);
            assert_eq!(
                quote["embeddedSummary"]["kind"],
                if subtype == 74 {
                    "file_upload"
                } else {
                    "group_announcement"
                }
            );
            assert!(!quote.to_string().contains("private-"));
        }
        for field in [
            "<textannouncement>one</textannouncement><textannouncement>two</textannouncement>"
                .into(),
            "<textannouncement><b>nested</b></textannouncement>".into(),
            format!("<textannouncement>{}</textannouncement>", "x".repeat(16385)),
            "<announcement>HTML only has no plain fallback</announcement>".into(),
        ] {
            assert!(app_message(&format!(
                "<msg><appmsg><type>87</type>{field}</appmsg></msg>"
            ))
            .unwrap()
            .text
            .is_none());
        }
    }

    #[test]
    #[expect(clippy::too_many_lines)]
    fn quotes_use_embedded_content_even_when_an_original_is_stored() {
        use md5::Digest;
        use std::sync::Arc;
        let temp = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let profile = temp.path().join("fixture");
        let password = [42u8; 32];
        let (_, keys, _) = wechat_profile::initialize_profile(&profile, &password).unwrap();
        let db =
            rusqlite::Connection::open(profile.join("db_storage/message/message_0.db")).unwrap();
        assert_eq!(
            unsafe { rusqlite::ffi::sqlite3_key(db.handle(), password.as_ptr().cast(), 32) },
            0
        );
        db.execute_batch("PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000; INSERT INTO Name2Id(rowid,user_name,is_session)VALUES(1,'room@chatroom',1),(2,'other',1),(3,'sender',0);").unwrap();
        let table = format!("Msg_{:x}", md5::Md5::digest(b"room@chatroom"));
        let other = format!("Msg_{:x}", md5::Md5::digest(b"other"));
        for table in [&table, &other] {
            db.execute_batch(&format!("CREATE TABLE {table}(local_id INTEGER PRIMARY KEY,server_id INTEGER,local_type INTEGER,create_time INTEGER,real_sender_id INTEGER,message_content TEXT,source TEXT,WCDB_CT_message_content INTEGER,WCDB_CT_source INTEGER)")).unwrap();
        }
        db.execute_batch(&format!("INSERT INTO {table} VALUES(1,-1,1,1,3,'sender:'||char(10)||'original stored text','',0,0),(2,2,3,2,3,'private image transport','',0,0); INSERT INTO {other} VALUES(1,999,1,1,3,'foreign must not leak','',0,0)")).unwrap();
        for (index, server, kind) in [
            (10, "18446744073709551615", 1),
            (11, "2", 3),
            (12, "999", 1),
            (13, "0", 1),
            (14, "2", 1),
            (15, "2", 49),
        ] {
            let xml = format!("sender:\n<msg><appmsg><type>57</type><title>current comment</title><refermsg><type>{kind}</type><svrid>{server}</svrid><chatusr>other</chatusr><fromusr>foreign</fromusr><content>forged embedded text</content></refermsg></appmsg></msg>");
            db.execute(&format!("INSERT INTO {table} VALUES(?1,?1,?2,?1,3,?3,'<msgsource><quote><atuserlist>self</atuserlist></quote></msgsource>',0,0)"), rusqlite::params![index, (57i64 << 32) | 49, xml]).unwrap();
        }
        let embedded = "<msg><appmsg><type>57</type><title>current image comment</title><refermsg><type>3</type><svrid>998</svrid><fromusr>room@chatroom</fromusr><chatusr>sender</chatusr><content><![CDATA[sender:\n<msg><img aeskey='01010101010101010101010101010101' cdnmidimgurl='synthetic-cdn-id' length='123'/></msg>]]></content></refermsg></appmsg></msg>";
        db.execute(
            &format!("INSERT INTO {table} VALUES(16,16,?1,16,3,?2,'',0,0)"),
            rusqlite::params![(57i64 << 32) | 49, embedded],
        )
        .unwrap();
        db.execute(
            &format!("INSERT INTO {table} VALUES(17,17,?1,17,3,?2,'',0,0)"),
            rusqlite::params![
                (19i64 << 32) | 49,
                include_str!("../tests/fixtures/merged-forward.xml")
            ],
        )
        .unwrap();
        let insert_app = |local: i64, subtype: i64, content: &str| {
            db.execute(
                &format!("INSERT INTO {table} VALUES(?1,?1,?2,?1,3,?3,'',0,0)"),
                rusqlite::params![local, (subtype << 32) | 49, content],
            )
            .unwrap();
        };
        insert_app(18, 5, &format!("sender:\n{LINK}"));
        for (local, server, content) in [
            (19, 18, LINK.replace("Article <title>", "Quoted excerpt")),
            (20, 997, format!("sender:\n{LINK}")),
            (
                23,
                996,
                "<msg><appmsg><type>6</type><title>file</title></appmsg></msg>".to_owned(),
            ),
        ] {
            let escaped = content
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            insert_app(local, 57, &format!("<msg><appmsg><type>57</type><title>Explain this link</title><refermsg><type>49</type><svrid>{server}</svrid><fromusr>room@chatroom</fromusr><chatusr>sender</chatusr><content>{escaped}</content></refermsg></appmsg></msg>"));
        }
        insert_app(25, 57, "<msg><appmsg><type>57</type><title>Plain URL</title><refermsg><type>1</type><svrid>995</svrid><fromusr>sender</fromusr><content>https://example.com/?a=1&amp;b=2</content></refermsg></appmsg></msg>");
        let sticker = include_str!("../tests/fixtures/shared-sticker.xml");
        insert_app(26, 8, &format!("sender:\n{sticker}"));
        for (local, server, kind, embedded) in [
            (27, 991, 49, sticker.to_owned()),
            (28, 992, 47, "<msg><emoji md5='0123456789abcdef0123456789abcdef' len='42' cdnurl='https://snsvideo.c2c.wechat.com/synthetic-sticker'/></msg>".into()),
            (29, 993, 49, include_str!("../tests/fixtures/shared-link.xml").replace("<type>5", "<type>4")),
        ] {
            let embedded = embedded.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
            insert_app(local, 57, &format!("<msg><appmsg><type>57</type><title>Comment</title><refermsg><type>{kind}</type><svrid>{server}</svrid><fromusr>sender</fromusr><content>{embedded}</content></refermsg></appmsg></msg>"));
        }
        for (index, kind, subtype, content) in [
            (0, 34, 0, "<msg><voicemsg voiceformat='4'/></msg>"),
            (1, 43, 0, "<msg><videomsg playlength='3'/></msg>"),
            (
                2,
                49,
                5,
                "<msg><appmsg><type>5</type><title>Link</title></appmsg></msg>",
            ),
            (
                3,
                49,
                6,
                "<msg><appmsg><type>6</type><title>File</title></appmsg></msg>",
            ),
            (
                4,
                49,
                57,
                "<msg><appmsg><type>57</type><title>Reply</title></appmsg></msg>",
            ),
        ] {
            let original_id = 30 + index;
            let server = 300 + index;
            db.execute(
                &format!("INSERT INTO {table} VALUES(?1,?2,?3,30,3,?4,'',0,0)"),
                rusqlite::params![
                    original_id,
                    server,
                    (subtype << 32) | i64::from(kind),
                    format!("sender:\n{content}")
                ],
            )
            .unwrap();
            let xml = format!("<msg><appmsg><type>57</type><title>Quote</title><refermsg><type>{kind}</type><svrid>{server}</svrid></refermsg></appmsg></msg>");
            db.execute(
                &format!("INSERT INTO {table} VALUES(?1,?1,?2,60,3,?3,'',0,0)"),
                rusqlite::params![60 + index, (57i64 << 32) | 49, xml],
            )
            .unwrap();
        }
        drop(db);
        let store = Arc::new(wechat_store::Store::open(&temp.path().join("data")).unwrap());
        store.attach("a", &profile, true).unwrap();
        let key_path = temp.path().join("keys.json");
        keys.write_new(&key_path).unwrap();
        store.set_keys_file("a", &key_path).unwrap();
        let core = Core::new(store, None).unwrap();
        core.create_account("b").unwrap();
        let id = |local: i32| {
            crate::message_id(&wechat_profile::SourceMessageId {
                database: "message/message_0.db".into(),
                table: table.clone(),
                local_id: local.to_string(),
            })
            .unwrap()
        };
        let parent = core.message("a", &id(10)).unwrap();
        assert_eq!(parent["body"], "current comment");
        assert_eq!(parent["appMessageType"], 57);
        assert_eq!(parent["quote"]["serverId"], u64::MAX.to_string());
        assert_eq!(parent["mentions"]["self"], Value::Null);
        let original = &parent["quote"];
        assert_eq!(original["state"], "embedded");
        assert_eq!(original["embeddedText"], "forged embedded text");
        assert!(original.get("id").is_none());
        assert!(!original.to_string().contains("original stored text"));
        assert_eq!(
            core.message("a", &id(11)).unwrap()["quote"]["state"],
            "missing"
        );
        for (local, state) in [
            (12, Some("embedded")),
            (13, None),
            (14, Some("embedded")),
            (15, Some("unsupported")),
            (23, Some("unsupported")),
        ] {
            let result = core.message("a", &id(local)).unwrap();
            assert_eq!(result["quote"]["state"].as_str(), state);
            if state.is_none() {
                assert!(result["quote"].is_null());
            }
        }
        for index in 0..5 {
            let resolved = core.message("a", &id(60 + index)).unwrap()["quote"].clone();
            assert_eq!(resolved["state"], "unsupported");
            assert!(resolved["embeddedText"].is_null());
            assert!(!resolved.to_string().contains("<msg>"));
        }
        let embedded = core.message("a", &id(16)).unwrap()["quote"].clone();
        assert_eq!(embedded["state"], "embedded");
        assert_eq!(embedded["embeddedImage"], true);
        assert!(!embedded.to_string().contains("synthetic-cdn-id"));
        let assets = core.media_assets("a", &id(16)).unwrap();
        assert_eq!(assets.len(), 1);
        assert_eq!(assets[0].message_id.as_deref(), Some(id(16).as_str()));
        assert_eq!(assets[0].official_writeback, "unsupported");
        assert!(!serde_json::to_string(&assets)
            .unwrap()
            .contains("0101010101010101"));
        let forwarded = core.message("a", &id(17)).unwrap();
        assert_eq!(forwarded["appMessageType"], 19);
        assert!(forwarded["body"]
            .as_str()
            .unwrap()
            .contains("[Chat History]"));
        let link = core.message("a", &id(18)).unwrap();
        assert_eq!(link["appMessageType"], 5);
        assert_eq!(
            link["body"],
            "[Link] Article <title>\nA & B\nhttps://example.com/article?a=1&b=2"
        );
        let stored_link = core.message("a", &id(19)).unwrap()["quote"].clone();
        assert_eq!(stored_link["state"], "embedded");
        assert!(stored_link.get("id").is_none());
        assert!(stored_link["embeddedText"]
            .as_str()
            .unwrap()
            .contains("Quoted excerpt"));
        assert!(!stored_link["embeddedText"]
            .as_str()
            .unwrap()
            .contains("Article <title>"));
        let embedded_link = core.message("a", &id(20)).unwrap()["quote"].clone();
        assert_eq!(embedded_link["state"], "embedded");
        assert_eq!(embedded_link["embeddedText"], link["body"]);
        assert_eq!(embedded_link["senderId"], "sender");
        assert_eq!(embedded_link["embeddedImage"], false);
        assert!(!embedded_link.to_string().contains("private-transport"));
        assert_eq!(embedded_link["embeddedLink"]["title"], "Article <title>");
        for local in [26, 27, 28, 29] {
            let value = core.message("a", &id(local)).unwrap();
            if local != 26 {
                assert_eq!(value["quote"]["state"], "embedded");
                if local != 29 {
                    assert_eq!(value["quote"]["embeddedSticker"], true);
                }
            }
            if local == 29 {
                assert_eq!(value["quote"]["appMessageType"], 4);
                assert_eq!(value["quote"]["embeddedLink"]["title"], "Title & preview");
            }
            let assets = core.media_assets("a", &id(local)).unwrap();
            assert!(!assets.is_empty());
            for asset in &assets {
                assert_eq!(asset.message_id.as_deref(), Some(id(local).as_str()));
                assert_eq!(asset.official_writeback, "unsupported");
                assert!(core.media_asset("b", &asset.id).is_err());
            }
            let public = format!("{value}{}", serde_json::to_string(&assets).unwrap());
            assert!(!public.contains("snsvideo.c2c.wechat.com"));
            assert!(!public.contains("synthetic-sticker-thumbnail"));
            assert!(!public.contains("01010101010101010101010101010101"));
        }
        for (server, local) in [("991", 27), ("992", 28), ("993", 29)] {
            core.store
                .record_recall("a", "room@chatroom", server, None, None, None, "live")
                .unwrap();
            let quote = core.message("a", &id(local)).unwrap()["quote"].clone();
            assert_eq!(quote["state"], "recalled");
            assert!(quote["embeddedLink"].is_null());
            assert!(quote["embeddedSticker"].is_null());
            assert!(core.media_assets("a", &id(local)).is_err());
        }
        assert_eq!(
            core.message("a", &id(25)).unwrap()["quote"]["embeddedText"],
            "https://example.com/?a=1&b=2"
        );
        for (server, parent) in [("18", 19), ("997", 20)] {
            core.store
                .record_recall("a", "room@chatroom", server, None, None, None, "live")
                .unwrap();
            let recalled = core.message("a", &id(parent)).unwrap()["quote"].clone();
            assert_eq!(recalled["state"], "recalled");
            assert!(recalled["embeddedText"].is_null());
        }
        assert!(core.message("b", &id(10)).is_err());
    }
    #[test]
    fn quote_fields_are_direct_bounded_and_unsigned() {
        let xml = "<msg><appmsg><type>57</type><title><![CDATA[look at this]]></title><refermsg><type>3</type><svrid>18446744073709551615</svrid><chatusr>foreign</chatusr><content>&lt;private-url&gt;</content></refermsg></appmsg></msg>";
        let parsed = app_message(xml).unwrap();
        assert_eq!(parsed.title.as_deref(), Some("look at this"));
        assert_eq!(parsed.reference, Some((u64::MAX.to_string(), 3)));
        for id in ["0", "01", "-1", "18446744073709551616", "1e3"] {
            assert!(app_message(&xml.replace("18446744073709551615", id))
                .unwrap()
                .reference
                .is_none());
        }
        assert!(
            app_message(&xml.replace("<svrid>", "<svrid>2</svrid><svrid>"))
                .unwrap()
                .reference
                .is_none()
        );
        assert!(
            app_message(&xml.replace("<type>57</type>", "<nested><type>57</type></nested>"))
                .is_none()
        );
        assert!(app_message(&format!("<!DOCTYPE msg>{xml}")).is_none());
        assert!(app_message(&xml.replace("<msg>", "<msg xmlns='foreign'>")).is_none());
        assert!(app_message(&format!("<msg>{}</msg>", "<n>".repeat(40))).is_none());
    }
    #[test]
    fn shared_text_quotes_use_only_the_embedded_title_and_keep_parser_bounds() {
        for (content, expected) in [
            ("<msg><appmsg><type>1</type><title>Shared &amp; text</title><des>Not the title</des><url/></appmsg></msg>".to_owned(), Some("Shared & text")),
            ("<msg><appmsg><type>1</type><title/><des>No fallback</des></appmsg></msg>".to_owned(), None),
            ("<msg><appmsg><type>1</type><title>one</title><title>two</title></appmsg></msg>".to_owned(), None),
            ("<msg><appmsg><type>1</type><title><nested>Not text</nested></title></appmsg></msg>".to_owned(), None),
            (format!("<msg><appmsg><type>1</type><title>{}</title></appmsg></msg>", "x".repeat(16385)), None),
        ] {
            let content = content.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
            let parent = app_message(&format!("<msg><appmsg><type>57</type><title>Comment</title><refermsg><type>49</type><svrid>1</svrid><content>{content}</content></refermsg></appmsg></msg>")).unwrap();
            let quote = embedded_quote(&parent, None).unwrap();
            assert_eq!(quote["embeddedText"].as_str(), expected);
            assert_eq!(quote["state"], if expected.is_some() { "embedded" } else { "missing" });
            assert!(quote["embeddedLink"].is_null());
        }
    }

    #[test]
    fn partial_quote_verifies_text_announcement_and_falls_back_on_mismatch() {
        let full = "Meet Tuesday at 3pm or Tuesday at 5pm 🙂";
        let start = full.rfind("Tuesday").unwrap();
        let partial = wechat_protocol::quote_send::PartialQuoteText::from_byte_range(
            full,
            start,
            start + "Tuesday at 5pm".len(),
        )
        .unwrap();
        let parent = app_message(&format!(
            "<msg><appmsg><type>57</type><title>5pm works</title><refermsg><type>1</type><svrid>100</svrid><fromusr>alice</fromusr><content>{full}</content><partialtext><start><![CDATA[{}]]></start><end><![CDATA[{}]]></end><startindex>{}</startindex><endindex>{}</endindex><quotemd5>{}</quotemd5></partialtext></refermsg></appmsg></msg>",
            partial.start, partial.end, partial.start_index, partial.end_index, partial.quote_md5
        ))
        .unwrap();
        let quote = embedded_quote(&parent, None).unwrap();
        assert_eq!(quote["embeddedText"], full);
        assert_eq!(
            quote["partial"],
            json!({"text": "Tuesday at 5pm", "truncatedBefore": true, "truncatedAfter": true})
        );

        // Tampered MD5 silently falls back to full embeddedText without `partial`.
        let bad_md5 = app_message(&format!(
            "<msg><appmsg><type>57</type><title>5pm works</title><refermsg><type>1</type><svrid>100</svrid><fromusr>alice</fromusr><content>{full}</content><partialtext><start><![CDATA[T]]></start><end><![CDATA[m]]></end><startindex>1</startindex><endindex>1</endindex><quotemd5>{}</quotemd5></partialtext></refermsg></appmsg></msg>",
            "0".repeat(32)
        ))
        .unwrap();
        let bad_quote = embedded_quote(&bad_md5, None).unwrap();
        assert_eq!(bad_quote["embeddedText"], full);
        assert!(bad_quote.get("partial").is_none());

        // Group Announcement (49/87) resolves against raw <textannouncement>, not "[Group announcement]\n".
        let raw_announcement = "Office closes at 6pm on Friday";
        let ann_partial = wechat_protocol::quote_send::PartialQuoteText::from_byte_range(
            raw_announcement,
            raw_announcement.find("6pm").unwrap(),
            raw_announcement.find("6pm").unwrap() + "6pm".len(),
        )
        .unwrap();
        let inner = format!(
            "<msg><appmsg><type>87</type><textannouncement>{raw_announcement}</textannouncement></appmsg></msg>"
        )
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
        let ann_parent = app_message(&format!(
            "<msg><appmsg><type>57</type><title>Noted</title><refermsg><type>49</type><svrid>101</svrid><fromusr>room@chatroom</fromusr><chatusr>alice</chatusr><content>{inner}</content><partialtext><start><![CDATA[{}]]></start><end><![CDATA[{}]]></end><startindex>{}</startindex><endindex>{}</endindex><quotemd5>{}</quotemd5></partialtext></refermsg></appmsg></msg>",
            ann_partial.start, ann_partial.end, ann_partial.start_index, ann_partial.end_index, ann_partial.quote_md5
        ))
        .unwrap();
        let ann_quote = embedded_quote(&ann_parent, None).unwrap();
        assert_eq!(
            ann_quote["partial"],
            json!({"text": "6pm", "truncatedBefore": true, "truncatedAfter": true})
        );
    }

    #[test]
    fn partial_quote_handles_nested_reply_long_text_and_crlf() {
        // Partially quoting another 49/57 reply resolves against its <title>.
        let reply_title = "Let's confirm Tuesday at 5pm";
        let nested_partial = wechat_protocol::quote_send::PartialQuoteText::from_byte_range(
            reply_title,
            reply_title.find("Tuesday").unwrap(),
            reply_title.len(),
        )
        .unwrap();
        let nested_inner =
            format!("<msg><appmsg><type>57</type><title>{reply_title}</title></appmsg></msg>")
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
        let nested_parent = app_message(&format!(
            "<msg><appmsg><type>57</type><title>Confirmed</title><refermsg><type>49</type><svrid>102</svrid><fromusr>alice</fromusr><content>{nested_inner}</content><partialtext><start><![CDATA[{}]]></start><end><![CDATA[{}]]></end><startindex>{}</startindex><endindex>{}</endindex><quotemd5>{}</quotemd5></partialtext></refermsg></appmsg></msg>",
            nested_partial.start, nested_partial.end, nested_partial.start_index, nested_partial.end_index, nested_partial.quote_md5
        ))
        .unwrap();
        let nested_quote = embedded_quote(&nested_parent, None).unwrap();
        assert_eq!(nested_quote["state"], "embedded");
        assert_eq!(nested_quote["embeddedText"], reply_title);
        assert_eq!(
            nested_quote["partial"],
            json!({"text": "Tuesday at 5pm", "truncatedBefore": true, "truncatedAfter": false})
        );

        // Plain text >16 KiB keeps embeddedText null while resolving a <=16 KiB partial excerpt.
        let long_text = format!("{}Tuesday at 5pm{}", "a".repeat(17_000), "b".repeat(500));
        let long_start = long_text.find("Tuesday").unwrap();
        let long_partial = wechat_protocol::quote_send::PartialQuoteText::from_byte_range(
            &long_text,
            long_start,
            long_start + "Tuesday at 5pm".len(),
        )
        .unwrap();
        let long_xml = wechat_protocol::quote_send::quote_xml(
            "bob",
            "Got it",
            &wechat_protocol::quote_send::QuoteReference {
                message_type: 1,
                server_id: "103".into(),
                from_user: "alice".into(),
                chat_user: "alice".into(),
                display_name: "Alice".into(),
                content: long_text,
                created_at: 1_700_000_000,
                msg_source: None,
                partial_text: Some(long_partial),
            },
        )
        .unwrap();
        let long_quote = embedded_quote(
            &app_message(&format!("<msg>{long_xml}</msg>")).unwrap(),
            None,
        )
        .unwrap();
        assert_eq!(long_quote["state"], "embedded");
        assert!(long_quote["embeddedText"].is_null());
        assert_eq!(
            long_quote["partial"],
            json!({"text": "Tuesday at 5pm", "truncatedBefore": true, "truncatedAfter": true})
        );

        // CRLF content round-trips through quote_xml without XML 1.0 §2.11 breaking MD5 verification.
        let crlf_text = "First line\r\nSecond line\r\nThird line";
        let crlf_start = crlf_text.find("line\r\nSecond").unwrap();
        let crlf_partial = wechat_protocol::quote_send::PartialQuoteText::from_byte_range(
            crlf_text,
            crlf_start,
            crlf_start + "line\r\nSecond".len(),
        )
        .unwrap();
        let crlf_xml = wechat_protocol::quote_send::quote_xml(
            "bob",
            "Replying to CRLF",
            &wechat_protocol::quote_send::QuoteReference {
                message_type: 1,
                server_id: "104".into(),
                from_user: "alice".into(),
                chat_user: "alice".into(),
                display_name: "Alice".into(),
                content: crlf_text.into(),
                created_at: 1_700_000_000,
                msg_source: None,
                partial_text: Some(crlf_partial),
            },
        )
        .unwrap();
        let crlf_quote = embedded_quote(
            &app_message(&format!("<msg>{crlf_xml}</msg>")).unwrap(),
            None,
        )
        .unwrap();
        assert_eq!(
            crlf_quote["partial"],
            json!({"text": "line\r\nSecond", "truncatedBefore": true, "truncatedAfter": true})
        );
    }
}
