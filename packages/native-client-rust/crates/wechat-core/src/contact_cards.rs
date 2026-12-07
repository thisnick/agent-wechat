//! Parser and send-request types for WeChat shared contact cards (message types `42`, `66`, and `67`)
//! and Channels account cards (`49/50`).
//!
//! Types `42` (personal / Official Account / Photo Account), `66` (WeCom / OpenIM),
//! and `67` (WeCom Customer Support) share the same attribute-only `<msg .../>`
//! element structure. Only display-safe fields are exposed in [`MessageSummary::ContactCard`];
//! raw avatar URLs, anti-spam tickets, opaque `@stranger` tokens, and OpenIM payloads stay internal.
use crate::{ContactCardKind, MessageSummary};
use wechat_protocol::contact_card::{ReceivedCardKind, ReceivedContactCard};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use wechat_error::codes;

/// Send a native WeChat contact card to a chat.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum ContactCardSendRequest {
    /// Send a contact card for the signed-in account, a contact, or an Official Account.
    ContactCard {
        /// ID of the chat to send to.
        #[serde(rename = "threadId")]
        thread_id: String,
        /// Contact username to share (`"self"` for the signed-in account, a `wxid_*` contact,
        /// or a `gh_*` Official Account).
        #[serde(rename = "contactId")]
        contact_id: String,
    },
}

impl ContactCardSendRequest {
    /// Destination thread ID for this contact-card send.
    pub fn destination(&self) -> &str {
        let Self::ContactCard { thread_id, .. } = self;
        thread_id
    }

    /// Validate structural constraints on destination and target fields.
    pub fn validate(&self) -> Result<()> {
        let Self::ContactCard {
            thread_id,
            contact_id,
        } = self;
        ensure!(
            !thread_id.is_empty()
                && thread_id.len() <= 256
                && !thread_id
                    .chars()
                    .any(|c| c.is_control() || c.is_whitespace()),
            codes::INVALID_CONTACT_CARD_REQUEST
        );
        ensure!(
            !contact_id.is_empty()
                && contact_id.len() <= 256
                && !contact_id
                    .chars()
                    .any(|c| c.is_control() || c.is_whitespace())
                && !contact_id.ends_with("@chatroom")
                && !contact_id.ends_with("@im.chatroom"),
            codes::INVALID_CONTACT_CARD_REQUEST
        );
        Ok(())
    }
}

/// Sealed contact-card payload persisted inside an outgoing send intent before submission.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ResolvedContactCardSend {
    pub(crate) request: ContactCardSendRequest,
    pub(crate) msg_type: u32,
    pub(crate) xml: String,
    pub(crate) summary: String,
}

/// Fixed friend-request scene sealed for incoming personal contact cards.
/// Untrusted `scene` attributes in sender-written card XML are never forwarded.
pub(crate) const CONTACT_CARD_FRIEND_REQUEST_SCENE: u32 = 17;

/// Internal parsed view of a stored contact card, including private fields used for
/// server-side avatar proxying, contact matching, and friend requests.
#[derive(Clone, Debug)]
pub(crate) struct ParsedContactCard {
    pub(crate) summary: MessageSummary,
    pub(crate) card_kind: ContactCardKind,
    pub(crate) raw_username: String,
    pub(crate) nickname: Option<String>,
    pub(crate) antispam_ticket: Option<String>,
    pub(crate) small_head_url: Option<String>,
    pub(crate) big_head_url: Option<String>,
}

/// Whether two contact-card XML payloads for the same `(server_id, peer, type)` represent
/// the same card, allowing WeChat's server-side rewrite of personal `wxid_*` usernames into
/// opaque `@stranger` tokens while still rejecting mismatched cards.
pub(crate) fn contact_card_echo_matches(
    message_type: i64,
    peer: &str,
    stored_sender: Option<&str>,
    stored_content: &str,
    incoming_sender: Option<&str>,
    incoming_content: &str,
) -> bool {
    if !matches!(message_type, 42 | 66 | 67) {
        return false;
    }
    let stored_xml = strip_card_sender_prefix(Some(peer), stored_sender, stored_content);
    let incoming_xml = strip_card_sender_prefix(Some(peer), incoming_sender, incoming_content);
    let (Some(stored), Some(incoming)) = (
        parse_contact_card_detail(message_type, stored_xml),
        parse_contact_card_detail(message_type, incoming_xml),
    ) else {
        return false;
    };
    if stored.card_kind != incoming.card_kind {
        return false;
    }
    let stored_nick = stored.nickname.as_deref().map(str::trim);
    let incoming_nick = incoming.nickname.as_deref().map(str::trim);
    if stored_nick != incoming_nick {
        return false;
    }
    let username_rewritten_to_stranger = stored.card_kind == ContactCardKind::Personal
        && (stored.raw_username.ends_with("@stranger")
            != incoming.raw_username.ends_with("@stranger"));
    if stored_nick.is_none() || !username_rewritten_to_stranger {
        return stored.raw_username == incoming.raw_username;
    }
    true
}

fn format_region(city: Option<String>, province: Option<String>) -> Option<String> {
    match (city, province) {
        (Some(c), Some(p)) if c.eq_ignore_ascii_case(&p) => Some(c),
        (Some(c), Some(p)) => Some(format!("{c}, {p}")),
        (Some(c), None) => Some(c),
        (None, Some(p)) => Some(p),
        (None, None) => None,
    }
}

pub(crate) fn strip_card_sender_prefix<'a>(
    peer: Option<&str>,
    sender: Option<&str>,
    content: &'a str,
) -> &'a str {
    let is_group = peer.is_some_and(|p| p.ends_with("@chatroom") || p.ends_with("@im.chatroom"));
    if is_group {
        if let Some(sender) = sender {
            if let Some(rest) = content.strip_prefix(&format!("{sender}:\n")) {
                return rest;
            }
        }
        // Fallback when stored sender differs or is absent: strip a single non-XML `user:\n` prefix.
        if let Some((prefix, rest)) = content.split_once(":\n") {
            if !prefix.is_empty()
                && prefix.len() <= 256
                && !prefix.contains('<')
                && !prefix.chars().any(|c| c.is_control() || c.is_whitespace())
                && rest.trim_start().starts_with('<')
            {
                return rest;
            }
        }
    }
    content
}

fn card_kind(kind: ReceivedCardKind) -> ContactCardKind {
    match kind {
        ReceivedCardKind::Personal => ContactCardKind::Personal,
        ReceivedCardKind::OfficialAccount => ContactCardKind::OfficialAccount,
        ReceivedCardKind::PhotoAccount => ContactCardKind::PhotoAccount,
        ReceivedCardKind::Wecom => ContactCardKind::Wecom,
        ReceivedCardKind::CustomerSupport => ContactCardKind::CustomerSupport,
        ReceivedCardKind::Channels => ContactCardKind::Channels,
    }
}

/// Builds the API summary and the private fields from a card the protocol crate read.
fn parsed_card(card: ReceivedContactCard) -> ParsedContactCard {
    let card_kind = card_kind(card.kind);
    // Hide opaque server-rewritten `@stranger` tokens from public display fields.
    let public_username = (card_kind == ContactCardKind::Channels
        || !card.username.ends_with("@stranger"))
    .then(|| card.username.clone());
    let avatar_available =
        (card.small_head_url.is_some() || card.big_head_url.is_some()).then_some(true);
    let summary = MessageSummary::ContactCard {
        card_kind,
        nickname: card.nickname.clone(),
        username: public_username,
        alias: card.alias,
        organization: card.organization,
        verified: card.verified,
        cert_info: card.cert_info,
        region: format_region(card.city, card.province),
        contact_id: None,
        is_self: None,
        avatar_available,
        recipient_ref: None,
    };
    ParsedContactCard {
        summary,
        card_kind,
        raw_username: card.username,
        nickname: card.nickname,
        antispam_ticket: card.antispam_ticket,
        small_head_url: card.small_head_url,
        big_head_url: card.big_head_url,
    }
}

pub(crate) fn parse_contact_card_detail(kind: i64, content: &str) -> Option<ParsedContactCard> {
    wechat_protocol::contact_card::parse_contact_card(u32::try_from(kind).ok()?, content)
        .map(parsed_card)
}

/// App-message subtype of a Channels account card (`49/50`).
pub(crate) const CHANNELS_CARD_SUBTYPE: i32 = wechat_protocol::contact_card::CHANNELS_CARD_SUBTYPE;

/// A Channels account card (`49/50`) from the full app-message XML. A Channels account is not
/// a WeChat contact: the card has no friend-request ticket or contact match.
pub(crate) fn parse_channels_card(content: &str) -> Option<ParsedContactCard> {
    wechat_protocol::contact_card::parse_channels_card(content).map(parsed_card)
}

/// The card a stored message carries: a contact card (`42`, `66`, `67`) or a Channels card
/// (`49/50`). `content` has no group sender prefix.
pub(crate) fn parse_message_card_detail(kind: i64, content: &str) -> Option<ParsedContactCard> {
    if kind != 49 {
        return parse_contact_card_detail(kind, content);
    }
    parse_channels_card(content)
}

pub(crate) fn parse_contact_card(kind: i64, content: &str) -> Option<MessageSummary> {
    parse_contact_card_detail(kind, content).map(|parsed| parsed.summary)
}

pub(crate) fn session_summary_for_card(kind: i64, content: &str) -> String {
    match parse_contact_card(kind, content) {
        Some(MessageSummary::ContactCard {
            card_kind,
            nickname,
            ..
        }) => {
            let label = match card_kind {
                ContactCardKind::OfficialAccount => "[Official Account]",
                ContactCardKind::Wecom => "[WeCom contact card]",
                ContactCardKind::CustomerSupport => "[Customer Support]",
                ContactCardKind::Channels => "[Channels contact card]",
                ContactCardKind::Personal | ContactCardKind::PhotoAccount => "[Contact card]",
            };
            match nickname.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(name) => format!("{label} {name}"),
                None => label.to_owned(),
            }
        }
        _ => "[Contact card]".to_owned(),
    }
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
    #[expect(clippy::too_many_lines)]
    fn classifies_contact_card_kinds_and_strips_private_attributes() {
        let personal = parse_contact_card(
            42,
            "<msg username='wxid_card' nickname='Alice' alias='alice_id' city='Shanghai' province='Shanghai' bigheadimgurl='https://example.invalid/avatar' antispamticket='secret-ticket'/>",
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
                region: Some("Shanghai".into()),
                contact_id: None,
                is_self: None,
                avatar_available: Some(true),
                recipient_ref: None,
            }
        );

        let stranger = parse_contact_card_detail(
            42,
            "<msg username='v3_opaque_token@stranger' nickname='Lin Mei' city='San Francisco' province='California' antispamticket='v4_ticket@stranger' scene='17'/>",
        )
        .unwrap();
        assert_eq!(stranger.raw_username, "v3_opaque_token@stranger");
        assert_eq!(
            stranger.antispam_ticket.as_deref(),
            Some("v4_ticket@stranger")
        );
        assert_eq!(
            stranger.summary,
            MessageSummary::ContactCard {
                card_kind: ContactCardKind::Personal,
                nickname: Some("Lin Mei".into()),
                username: None,
                alias: None,
                organization: None,
                verified: None,
                cert_info: None,
                region: Some("San Francisco, California".into()),
                contact_id: None,
                is_self: None,
                avatar_available: None,
                recipient_ref: None,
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
                region: None,
                contact_id: None,
                is_self: None,
                avatar_available: None,
                recipient_ref: None,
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
                region: None,
                contact_id: None,
                is_self: None,
                avatar_available: None,
                recipient_ref: None,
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
                region: None,
                contact_id: None,
                is_self: None,
                avatar_available: None,
                recipient_ref: None,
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
                region: None,
                contact_id: None,
                is_self: None,
                avatar_available: None,
                recipient_ref: None,
            }
        );

        let serialized = serde_json::to_string(&personal).unwrap();
        assert!(!serialized.contains("secret-ticket"));
        assert!(!serialized.contains("example.invalid"));
        let stranger_json = serde_json::to_string(&stranger.summary).unwrap();
        assert!(!stranger_json.contains("@stranger"));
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
                region: None,
                contact_id: None,
                is_self: None,
                avatar_available: None,
                recipient_ref: None,
            }
        );
    }

    #[test]
    fn validates_contact_card_send_request_targets() {
        let valid_self = ContactCardSendRequest::ContactCard {
            thread_id: "room@chatroom".into(),
            contact_id: "self".into(),
        };
        assert!(valid_self.validate().is_ok());

        let valid_oa = ContactCardSendRequest::ContactCard {
            thread_id: "filehelper".into(),
            contact_id: "gh_example".into(),
        };
        assert!(valid_oa.validate().is_ok());

        for invalid in [
            ContactCardSendRequest::ContactCard {
                thread_id: "filehelper".into(),
                contact_id: "".into(),
            },
            ContactCardSendRequest::ContactCard {
                thread_id: "filehelper".into(),
                contact_id: "bad id".into(),
            },
            ContactCardSendRequest::ContactCard {
                thread_id: "filehelper".into(),
                contact_id: "group@chatroom".into(),
            },
        ] {
            assert!(invalid.validate().is_err());
        }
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

    /// Shaped like the 49/50 card the official Linux client (4.1.13.26) sent in the 2026-12-05
    /// lab samples: a tab-indented `<msg>` with `<findernamecard>` after the standard leaves.
    /// Every value is synthetic.
    fn channels_card(fields: &str) -> String {
        format!(
            "<?xml version=\"1.0\"?>\n<msg>\n\t<appmsg appid=\"\" sdkver=\"0\">\n\t\t<title />\n\t\t<des />\n\t\t<type>50</type>\n\t\t<url />\n\t\t<appattach>\n\t\t\t<totallen>0</totallen>\n\t\t\t<attachid />\n\t\t</appattach>\n\t\t<extinfo />\n\t\t<md5 />\n\t\t<findernamecard>\n{fields}\t\t</findernamecard>\n\t</appmsg>\n\t<fromusername>wxid_sender</fromusername>\n\t<scene>0</scene>\n</msg>"
        )
    }

    const CHANNELS_FIELDS: &str = "\t\t\t<username>v2_synthetic0000@finder</username>\n\t\t\t<avatar>https://wx.qlogo.cn/finderhead/ver_1/synthetic/132</avatar>\n\t\t\t<nickname>Studio 声音 🎧</nickname>\n\t\t\t<auth_job>Music creator</auth_job>\n\t\t\t<auth_icon>1</auth_icon>\n\t\t\t<auth_icon_url>https://example.invalid/icon.png</auth_icon_url>\n";

    #[test]
    fn reads_channels_cards_from_findernamecard() {
        let xml = channels_card(CHANNELS_FIELDS);
        let app = crate::quotes::app_message(&xml).unwrap();
        let summary = app.summary.expect("expected a Channels card summary");
        assert_eq!(
            summary,
            MessageSummary::ContactCard {
                card_kind: ContactCardKind::Channels,
                nickname: Some("Studio 声音 🎧".into()),
                username: Some("v2_synthetic0000@finder".into()),
                alias: None,
                organization: None,
                verified: Some(true),
                cert_info: Some("Music creator".into()),
                region: None,
                contact_id: None,
                is_self: None,
                avatar_available: Some(true),
                recipient_ref: None,
            }
        );
        assert_eq!(
            app.text.as_deref(),
            Some("[Channels contact card]\nStudio 声音 🎧")
        );
        assert_eq!(summary.fallback_thread_text(), "Channels contact card");
        assert_eq!(
            serde_json::to_value(&summary).unwrap()["cardKind"],
            "channels"
        );
        // The card-avatar route reads the advertised avatar, also behind a group sender prefix.
        let grouped = format!("wxid_sender:\n{xml}");
        let stripped =
            strip_card_sender_prefix(Some("room@chatroom"), Some("wxid_sender"), &grouped);
        let detail = parse_message_card_detail(49, stripped).unwrap();
        assert_eq!(
            detail.small_head_url.as_deref(),
            Some("https://wx.qlogo.cn/finderhead/ver_1/synthetic/132")
        );
        assert!(detail.antispam_ticket.is_none());
        // Another app subtype is not a card.
        assert!(
            parse_message_card_detail(49, &xml.replace("<type>50</type>", "<type>5</type>"))
                .is_none()
        );
    }

    #[test]
    fn channels_cards_without_a_username_or_with_unsafe_fields_degrade() {
        let unverified = channels_card(
            &CHANNELS_FIELDS
                .replace("<auth_icon>1</auth_icon>", "<auth_icon>0</auth_icon>")
                .replace(
                    "https://wx.qlogo.cn/finderhead/ver_1/synthetic/132",
                    "javascript:alert(1)",
                ),
        );
        let Some(MessageSummary::ContactCard {
            verified,
            avatar_available,
            ..
        }) = crate::quotes::app_message(&unverified).unwrap().summary
        else {
            panic!("expected a Channels card summary");
        };
        assert_eq!(verified, None);
        assert_eq!(avatar_available, None);

        let anonymous = channels_card(&CHANNELS_FIELDS.replace("v2_synthetic0000@finder", ""));
        let app = crate::quotes::app_message(&anonymous).unwrap();
        assert!(app.summary.is_none());
        assert!(app.text.is_none());
        assert!(crate::quotes::app_message(&channels_card(""))
            .unwrap()
            .summary
            .is_none());
    }
}
