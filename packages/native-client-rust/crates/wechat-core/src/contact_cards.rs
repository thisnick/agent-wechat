//! Parser for WeChat shared contact cards (message types `42`, `66`, and `67`).
//!
//! Types `42` (personal / Official Account / Photo Account), `66` (WeCom / OpenIM),
//! and `67` (WeCom Customer Support) share the same attribute-only `<msg .../>`
//! element structure. Only display-safe fields are extracted; avatar URLs,
//! anti-spam tickets, and opaque OpenIM payloads are excluded.
use crate::{ContactCardKind, MessageSummary};

fn optional_text(raw: Option<&str>, max_bytes: usize, allow_multiline: bool) -> Option<String> {
    let raw = raw?;
    if raw.len() > max_bytes
        || raw.chars().any(|c| {
            if allow_multiline {
                c.is_control() && !matches!(c, '\n' | '\r' | '\t')
            } else {
                c.is_control()
            }
        })
    {
        return None;
    }
    (!raw.trim().is_empty()).then(|| raw.to_owned())
}

fn optional_token(raw: Option<&str>, max_bytes: usize) -> Option<String> {
    let raw = raw?;
    if raw.is_empty()
        || raw.len() > max_bytes
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    Some(raw.to_owned())
}

fn classify_contact_card(kind: i64, username: &str, certflag: u32) -> ContactCardKind {
    if username.ends_with("@kefu.openim") || kind == 67 {
        ContactCardKind::CustomerSupport
    } else if username.ends_with("@openim") || kind == 66 {
        ContactCardKind::Wecom
    } else if username.starts_with("phacct_") {
        ContactCardKind::PhotoAccount
    } else if username.starts_with("gh_") || (certflag & 8) != 0 || username == "weixin" {
        ContactCardKind::OfficialAccount
    } else {
        ContactCardKind::Personal
    }
}

pub(crate) fn parse_contact_card(kind: i64, content: &str) -> Option<MessageSummary> {
    if !matches!(kind, 42 | 66 | 67) {
        return None;
    }
    if content.len() > 128 * 1024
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
    let root = doc.root_element();
    if root.tag_name().name() != "msg"
        || root.tag_name().namespace().is_some()
        || root
            .children()
            .any(|n| n.is_element() || n.text().is_some_and(|s| !s.trim().is_empty()))
        || root.attributes().any(|a| a.namespace().is_some())
    {
        return None;
    }

    let username = optional_token(root.attribute("username"), 256)?;
    let nickname_raw = root.attribute("nickname").unwrap_or("");
    if nickname_raw.len() > 4096 || nickname_raw.chars().any(char::is_control) {
        return None;
    }
    let nickname = (!nickname_raw.trim().is_empty()).then(|| nickname_raw.to_owned());
    let alias = optional_token(root.attribute("alias"), 256);
    let certflag = root
        .attribute("certflag")
        .and_then(|value| value.trim().parse::<u32>().ok())
        .unwrap_or(0);

    let card_kind = classify_contact_card(kind, &username, certflag);
    let (organization, verified, cert_info) = match card_kind {
        ContactCardKind::OfficialAccount => (
            None,
            ((certflag & 8) != 0).then_some(true),
            optional_text(root.attribute("certinfo"), 4096, true),
        ),
        ContactCardKind::Wecom | ContactCardKind::CustomerSupport => (
            optional_text(root.attribute("openimdesc"), 4096, false),
            None,
            None,
        ),
        ContactCardKind::Personal | ContactCardKind::PhotoAccount => (None, None, None),
    };

    Some(MessageSummary::ContactCard {
        card_kind,
        nickname,
        username: Some(username),
        alias,
        organization,
        verified,
        cert_info,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture_message(
        message_type: i64,
        peer: &str,
        sender: &str,
        content: &str,
    ) -> wechat_profile::Message {
        wechat_profile::Message {
            id: wechat_profile::SourceMessageId {
                database: "message/message_0.db".into(),
                table: "Msg_synthetic".into(),
                local_id: "1".into(),
            },
            server_message_id: Some("100".into()),
            server_id_signed: None,
            peer: Some(peer.into()),
            sender: Some(sender.into()),
            outgoing: Some(false),
            message_type,
            local_type: message_type.to_string(),
            create_time: 1_700_000_000,
            sort_seq: None,
            content: wechat_profile::DecodedField {
                text: Some(content.into()),
                state: wechat_profile::DecodeState::Utf8,
                compression_flag: None,
            },
            source: wechat_profile::DecodedField {
                text: None,
                state: wechat_profile::DecodeState::Null,
                compression_flag: None,
            },
            raw_fields: Default::default(),
        }
    }

    #[test]
    fn classifies_contact_card_kinds_and_strips_private_attributes() {
        let personal = parse_contact_card(
            42,
            "<msg username='wxid_card' nickname='Alice' alias='alice_id' bigheadimgurl='https://example.invalid/avatar' antispamticket='secret-ticket'/>",
        )
        .unwrap();
        assert_eq!(
            personal,
            MessageSummary::ContactCard {
                card_kind: ContactCardKind::Personal,
                nickname: Some("Alice".into()),
                username: Some("wxid_card".into()),
                alias: Some("alice_id".into()),
                organization: None,
                verified: None,
                cert_info: None,
            }
        );

        let verified_oa = parse_contact_card(
            42,
            "<msg username='gh_example' nickname='WeChat Team' certflag='24' certinfo='Official updates&#10;Line 2' openimdesc='ignored'/>",
        )
        .unwrap();
        assert_eq!(
            verified_oa,
            MessageSummary::ContactCard {
                card_kind: ContactCardKind::OfficialAccount,
                nickname: Some("WeChat Team".into()),
                username: Some("gh_example".into()),
                alias: None,
                organization: None,
                verified: Some(true),
                cert_info: Some("Official updates\nLine 2".into()),
            }
        );

        let unverified_oa =
            parse_contact_card(42, "<msg username='gh_unverified' nickname='News'/>").unwrap();
        assert_eq!(
            unverified_oa,
            MessageSummary::ContactCard {
                card_kind: ContactCardKind::OfficialAccount,
                nickname: Some("News".into()),
                username: Some("gh_unverified".into()),
                alias: None,
                organization: None,
                verified: None,
                cert_info: None,
            }
        );

        let weixin_oa =
            parse_contact_card(42, "<msg username='weixin' nickname='WeChat'/>").unwrap();
        assert!(matches!(
            weixin_oa,
            MessageSummary::ContactCard {
                card_kind: ContactCardKind::OfficialAccount,
                verified: None,
                ..
            }
        ));

        let photo_account =
            parse_contact_card(42, "<msg username='phacct_123' nickname='Studio'/>").unwrap();
        assert!(matches!(
            photo_account,
            MessageSummary::ContactCard {
                card_kind: ContactCardKind::PhotoAccount,
                organization: None,
                verified: None,
                ..
            }
        ));

        let wecom = parse_contact_card(
            66,
            " \n<?xml version=\"1.0\"?><msg username='card@openim' nickname='Chen Wei' openimappid='app1' openimdesc='Acme Corp' openimdescicon='https://example.invalid/icon'/>",
        )
        .unwrap();
        assert_eq!(
            wecom,
            MessageSummary::ContactCard {
                card_kind: ContactCardKind::Wecom,
                nickname: Some("Chen Wei".into()),
                username: Some("card@openim".into()),
                alias: None,
                organization: Some("Acme Corp".into()),
                verified: None,
                cert_info: None,
            }
        );

        let support = parse_contact_card(
            67,
            "<msg username='agent@kefu.openim' nickname='Support Desk' openimdesc='Help Center'/>",
        )
        .unwrap();
        assert_eq!(
            support,
            MessageSummary::ContactCard {
                card_kind: ContactCardKind::CustomerSupport,
                nickname: Some("Support Desk".into()),
                username: Some("agent@kefu.openim".into()),
                alias: None,
                organization: Some("Help Center".into()),
                verified: None,
                cert_info: None,
            }
        );

        let serialized = serde_json::to_string(&personal).unwrap();
        assert!(!serialized.contains("secret-ticket"));
        assert!(!serialized.contains("example.invalid"));
    }

    #[test]
    fn normalizes_type_42_66_and_67_cards_and_hides_malformed_xml() {
        for (message_type, peer, sender, content, expected_body, expected_kind) in [
            (
                42,
                "group@chatroom",
                "wxid_sender",
                "wxid_sender:\n<msg username='wxid_card' nickname='Alice'/>",
                Some("[Shared contact]\nAlice"),
                Some("personal"),
            ),
            (
                66,
                "group@im.chatroom",
                "sender@openim",
                "sender@openim:\n \n<?xml version=\"1.0\"?><msg username='card@openim' nickname='Alice' openimappid='synthetic' openimdesc='Team'/>",
                Some("[Shared contact]\nAlice"),
                Some("wecom"),
            ),
            (
                67,
                "wxid_sender",
                "wxid_sender",
                "<msg username='desk@kefu.openim' nickname='Support' openimdesc='Acme Support'/>",
                Some("[Shared contact]\nSupport"),
                Some("customer_support"),
            ),
            (
                42,
                "wxid_sender",
                "wxid_sender",
                "<msg username='wxid_card' nickname='&lt;Alice&gt;'/>",
                Some("[Shared contact]\n<Alice>"),
                Some("personal"),
            ),
            (
                66,
                "group@im.chatroom",
                "sender@openim",
                "sender@openim:\n<msg username='card@openim'",
                None,
                None,
            ),
        ] {
            let msg = fixture_message(message_type, peer, sender, content);
            let normalized =
                crate::profile::normalized_message("acct", msg, Some("wxid_self"), "gen1").unwrap();
            assert_eq!(normalized["type"], message_type);
            assert_eq!(
                normalized.get("body"),
                Some(&json!(expected_body)),
                "{content:?}"
            );
            assert_eq!(
                normalized
                    .get("summary")
                    .and_then(|s| s.get("cardKind"))
                    .and_then(|v| v.as_str()),
                expected_kind,
                "{content:?}"
            );
        }
    }

    #[test]
    fn enforces_size_limit_before_trimming_and_degrades_invalid_optional_fields() {
        let card = "<msg username='wxid_card' nickname='Alice'/>";
        assert!(parse_contact_card(42, &format!("{}{card}", " ".repeat(128 * 1024))).is_none());
        assert!(parse_contact_card(42, "<msg username='wxid_card'><child/></msg>").is_none());
        assert!(parse_contact_card(
            42,
            "<!DOCTYPE msg><msg username='wxid_card' nickname='Alice'/>"
        )
        .is_none());
        assert!(parse_contact_card(66, "<msg username='bad user' nickname='Alice'/>").is_none());

        // Invalid optional fields omit only that field rather than dropping the whole card.
        let degraded = parse_contact_card(
            66,
            "<msg username='card@openim' nickname='Chen Wei' alias='has space' openimdesc='bad\u{0085}org'/>",
        )
        .unwrap();
        assert_eq!(
            degraded,
            MessageSummary::ContactCard {
                card_kind: ContactCardKind::Wecom,
                nickname: Some("Chen Wei".into()),
                username: Some("card@openim".into()),
                alias: None,
                organization: None,
                verified: None,
                cert_info: None,
            }
        );
    }

    #[test]
    fn quotes_support_type_42_and_66_but_not_type_67() {
        let quote_66 = crate::quotes::app_message(
            "<msg><appmsg><type>57</type><title>Reply</title><refermsg><type>66</type><svrid>123</svrid><fromusr>peer</fromusr><content>&lt;msg username=&quot;card@openim&quot; nickname=&quot;WeCom contact&quot; openimdesc=&quot;Team&quot;/&gt;</content></refermsg></appmsg></msg>",
        )
        .unwrap();
        let embedded = crate::quotes::embedded_quote(&quote_66, Some("self")).unwrap();
        assert_eq!(embedded["state"], "embedded");
        assert_eq!(embedded["embeddedText"], "[Shared contact]\nWeCom contact");
        assert_eq!(embedded["embeddedSummary"]["kind"], "contact_card");
        assert_eq!(embedded["embeddedSummary"]["cardKind"], "wecom");
        assert_eq!(embedded["embeddedSummary"]["organization"], "Team");

        let malformed_66 = crate::quotes::app_message(
            "<msg><appmsg><type>57</type><title>Reply</title><refermsg><type>66</type><svrid>124</svrid><fromusr>peer</fromusr><content>&lt;msg broken</content></refermsg></appmsg></msg>",
        )
        .unwrap();
        let missing = crate::quotes::embedded_quote(&malformed_66, Some("self")).unwrap();
        assert_eq!(missing["state"], "missing");
        assert!(missing.get("embeddedSummary").is_none());

        let quote_67 = crate::quotes::app_message(
            "<msg><appmsg><type>57</type><title>Reply</title><refermsg><type>67</type><svrid>125</svrid><fromusr>peer</fromusr><content>&lt;msg username=&quot;desk@kefu.openim&quot; nickname=&quot;Support&quot;/&gt;</content></refermsg></appmsg></msg>",
        )
        .unwrap();
        let unsupported = crate::quotes::embedded_quote(&quote_67, Some("self")).unwrap();
        assert_eq!(unsupported["state"], "unsupported");
        assert!(unsupported.get("embeddedSummary").is_none());
    }
}
