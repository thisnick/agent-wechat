//! Reading received contact cards (message types `42`, `66` and `67`) and Channels
//! account cards (app message subtype `50`). Nothing here fetches a profile or
//! sends a friend request.
use crate::xml_read::{leaf, only_child};

/// App-message subtype of a Channels account card.
pub const CHANNELS_CARD_SUBTYPE: i32 = 50;

/// What kind of account a received card shares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceivedCardKind {
    /// A personal WeChat account.
    Personal,
    /// An Official Account (`gh_*`, `weixin`, or certification flag 8).
    OfficialAccount,
    /// A Photo Account (`phacct_*`).
    PhotoAccount,
    /// A WeCom (OpenIM) contact: type `66` or a username ending in `@openim`.
    Wecom,
    /// A WeCom customer-support contact: type `67` or a username ending in `@kefu.openim`.
    CustomerSupport,
    /// A Channels account (app message subtype `50`).
    Channels,
}

/// A received card's fields, as sent. The username may be an opaque
/// server-rewritten `@stranger` token, and `antispam_ticket` is the friend-request
/// ticket; neither is meant for display. Debug output leaves out the ticket and
/// avatar URLs.
#[derive(Clone, PartialEq, Eq)]
pub struct ReceivedContactCard {
    /// Account kind.
    pub kind: ReceivedCardKind,
    /// Username as sent (`wxid_*`, `gh_*`, `*@openim`, a `@stranger` token, or a Channels ID).
    pub username: String,
    /// Display nickname.
    pub nickname: Option<String>,
    /// WeChat alias, for contact cards.
    pub alias: Option<String>,
    /// Verified: certification flag 8 on an Official Account card, or `auth_icon` 1 on a
    /// Channels card. None otherwise.
    pub verified: Option<bool>,
    /// Certification text: `certinfo` of an Official Account card, `auth_job` of a Channels
    /// card.
    pub cert_info: Option<String>,
    /// Organization of a WeCom or customer-support card (`openimdesc`).
    pub organization: Option<String>,
    /// City supplied with the card.
    pub city: Option<String>,
    /// Province supplied with the card.
    pub province: Option<String>,
    /// Small avatar URL (`smallheadimgurl`, or a Channels card's `avatar`).
    pub small_head_url: Option<String>,
    /// Large avatar URL (`bigheadimgurl`).
    pub big_head_url: Option<String>,
    /// Friend-request ticket (`antispamticket`). Contact cards only.
    pub antispam_ticket: Option<String>,
}

impl std::fmt::Debug for ReceivedContactCard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReceivedContactCard")
            .field("kind", &self.kind)
            .field("username", &self.username)
            .field("nickname", &self.nickname)
            .field("alias", &self.alias)
            .field("verified", &self.verified)
            .field("cert_info", &self.cert_info)
            .field("organization", &self.organization)
            .field("city", &self.city)
            .field("province", &self.province)
            .field(
                "small_head_url",
                &self.small_head_url.as_ref().map(|_| "[redacted]"),
            )
            .field(
                "big_head_url",
                &self.big_head_url.as_ref().map(|_| "[redacted]"),
            )
            .field(
                "antispam_ticket",
                &self.antispam_ticket.as_ref().map(|_| "[redacted]"),
            )
            .finish()
    }
}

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

fn optional_http_url(raw: Option<&str>) -> Option<String> {
    let url = optional_token(raw, 4096)?;
    let lower = url.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://")).then_some(url)
}

fn classify(message_type: u32, username: &str, certflag: u32) -> ReceivedCardKind {
    if username.ends_with("@kefu.openim") || message_type == 67 {
        ReceivedCardKind::CustomerSupport
    } else if username.ends_with("@openim") || message_type == 66 {
        ReceivedCardKind::Wecom
    } else if username.starts_with("phacct_") {
        ReceivedCardKind::PhotoAccount
    } else if username.starts_with("gh_") || (certflag & 8) != 0 || username == "weixin" {
        ReceivedCardKind::OfficialAccount
    } else {
        ReceivedCardKind::Personal
    }
}

/// Size and DTD checks on the content as received, before any trimming.
fn admissible(content: &str, max_bytes: usize) -> bool {
    let upper = content.to_ascii_uppercase();
    content.len() <= max_bytes && !upper.contains("<!DOCTYPE") && !upper.contains("<!ENTITY")
}

fn document(xml: &str) -> Option<roxmltree::Document<'_>> {
    roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 4096,
            ..Default::default()
        },
    )
    .ok()
}

/// Read a received contact card: the attribute-only `<msg .../>` body of a type `42`, `66`
/// or `67` message, after any group sender prefix has been removed. None for other message
/// types, child elements, namespaced attributes, a missing username or oversized input.
pub fn parse_contact_card(message_type: u32, content: &str) -> Option<ReceivedContactCard> {
    if !matches!(message_type, 42 | 66 | 67) {
        return None;
    }
    if !admissible(content, 128 * 1024) {
        return None;
    }
    let doc = document(content.trim())?;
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
    let username = optional_token(root.attribute("username"), 512)?;
    let nickname = root.attribute("nickname").unwrap_or("");
    if nickname.len() > 4096 || nickname.chars().any(char::is_control) {
        return None;
    }
    let certflag = root
        .attribute("certflag")
        .and_then(|value| value.trim().parse::<u32>().ok())
        .unwrap_or(0);
    let kind = classify(message_type, &username, certflag);
    let (organization, verified, cert_info) = match kind {
        ReceivedCardKind::OfficialAccount => (
            None,
            ((certflag & 8) != 0).then_some(true),
            optional_text(root.attribute("certinfo"), 4096, true),
        ),
        ReceivedCardKind::Wecom | ReceivedCardKind::CustomerSupport => (
            optional_text(root.attribute("openimdesc"), 4096, false),
            None,
            None,
        ),
        ReceivedCardKind::Personal
        | ReceivedCardKind::PhotoAccount
        | ReceivedCardKind::Channels => (None, None, None),
    };
    Some(ReceivedContactCard {
        kind,
        username,
        nickname: (!nickname.trim().is_empty()).then(|| nickname.to_owned()),
        alias: optional_token(root.attribute("alias"), 256),
        verified,
        cert_info,
        organization,
        city: optional_text(root.attribute("city"), 128, false),
        province: optional_text(root.attribute("province"), 128, false),
        small_head_url: optional_http_url(root.attribute("smallheadimgurl")),
        big_head_url: optional_http_url(root.attribute("bigheadimgurl")),
        antispam_ticket: optional_token(root.attribute("antispamticket"), 65536),
    })
}

/// Read a Channels account card: a full `<msg><appmsg>` body with subtype `50` and a
/// `<findernamecard>`, after any group sender prefix has been removed. A Channels account is
/// not a WeChat contact, so the result has no friend-request ticket.
pub fn parse_channels_card(content: &str) -> Option<ReceivedContactCard> {
    if !admissible(content, 256 * 1024) {
        return None;
    }
    let doc = document(content.trim_start())?;
    let root = doc.root_element();
    if root.tag_name().name() != "msg" || root.tag_name().namespace().is_some() {
        return None;
    }
    let app = only_child(root, "appmsg")?;
    if leaf(only_child(app, "type")?)?.trim().parse::<i32>().ok()? != CHANNELS_CARD_SUBTYPE {
        return None;
    }
    let card = only_child(app, "findernamecard")?;
    let field = |name: &str| only_child(card, name).and_then(leaf);
    Some(ReceivedContactCard {
        kind: ReceivedCardKind::Channels,
        username: optional_token(field("username").as_deref().map(str::trim), 512)?,
        nickname: optional_text(field("nickname").as_deref(), 4096, false),
        alias: None,
        verified: (field("auth_icon").as_deref().map(str::trim) == Some("1")).then_some(true),
        cert_info: optional_text(field("auth_job").as_deref(), 4096, false),
        organization: None,
        city: None,
        province: None,
        small_head_url: optional_http_url(field("avatar").as_deref().map(str::trim)),
        big_head_url: None,
        antispam_ticket: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shaped like the 49/50 card the official Linux client (4.1.13.26) sent in the 2026-12-05
    /// lab samples; every value is synthetic.
    const CHANNELS_CARD: &str = "<?xml version=\"1.0\"?>\n<msg>\n\t<appmsg appid=\"\" sdkver=\"0\">\n\t\t<title />\n\t\t<des />\n\t\t<type>50</type>\n\t\t<url />\n\t\t<appattach>\n\t\t\t<totallen>0</totallen>\n\t\t\t<attachid />\n\t\t</appattach>\n\t\t<extinfo />\n\t\t<md5 />\n\t\t<findernamecard>\n\t\t\t<username>v2_synthetic0000@finder</username>\n\t\t\t<avatar>https://wx.qlogo.cn/finderhead/ver_1/synthetic/132</avatar>\n\t\t\t<nickname>Studio</nickname>\n\t\t\t<auth_job>Music creator</auth_job>\n\t\t\t<auth_icon>1</auth_icon>\n\t\t</findernamecard>\n\t</appmsg>\n\t<fromusername>wxid_sender</fromusername>\n\t<scene>0</scene>\n</msg>";

    #[test]
    fn reads_contact_card_kinds_and_private_fields() {
        let card = parse_contact_card(
            42,
            "<msg username='wxid_card' nickname='Alice' alias='alice_id' city='Shanghai' province='Shanghai' bigheadimgurl='https://example.invalid/avatar' antispamticket='secret-ticket'/>",
        )
        .unwrap();
        assert_eq!(card.kind, ReceivedCardKind::Personal);
        assert_eq!(card.username, "wxid_card");
        assert_eq!(card.alias.as_deref(), Some("alice_id"));
        assert_eq!(card.antispam_ticket.as_deref(), Some("secret-ticket"));
        assert_eq!(
            card.big_head_url.as_deref(),
            Some("https://example.invalid/avatar")
        );
        let printed = format!("{card:?}");
        assert!(!printed.contains("secret-ticket") && !printed.contains("example.invalid"));

        let official =
            parse_contact_card(42, "<msg username='gh_example' nickname='News' certflag='24' certinfo='Line 1&#10;Line 2'/>")
                .unwrap();
        assert_eq!(official.kind, ReceivedCardKind::OfficialAccount);
        assert_eq!(official.verified, Some(true));
        assert_eq!(official.cert_info.as_deref(), Some("Line 1\nLine 2"));

        let wecom = parse_contact_card(
            42,
            " \n<?xml version=\"1.0\"?><msg username='card@openim' nickname='Chen' openimdesc='Acme'/>",
        )
        .unwrap();
        assert_eq!(wecom.kind, ReceivedCardKind::Wecom);
        assert_eq!(wecom.organization.as_deref(), Some("Acme"));
        assert_eq!(
            parse_contact_card(67, "<msg username='desk' nickname='Help'/>")
                .unwrap()
                .kind,
            ReceivedCardKind::CustomerSupport
        );
        assert_eq!(
            parse_contact_card(42, "<msg username='phacct_1' nickname='Studio'/>")
                .unwrap()
                .kind,
            ReceivedCardKind::PhotoAccount
        );
    }

    #[test]
    fn rejects_malformed_or_oversized_contact_cards() {
        for (kind, xml) in [
            (1, "<msg username='wxid_card'/>".to_owned()),
            (42, "<msg nickname='No username'/>".to_owned()),
            (42, "<msg username='wxid card'/>".to_owned()),
            (42, "<msg username='wxid_card'><child/></msg>".to_owned()),
            (
                42,
                "<msg xmlns:x='urn:x' x:username='wxid_card' username='a'/>".to_owned(),
            ),
            (42, "<!DOCTYPE msg><msg username='wxid_card'/>".to_owned()),
            (
                42,
                format!("<msg username='wxid_card'/>{}", " ".repeat(128 * 1024)),
            ),
        ] {
            assert!(parse_contact_card(kind, &xml).is_none(), "{xml:.80}");
        }
    }

    #[test]
    fn reads_channels_cards() {
        let card = parse_channels_card(CHANNELS_CARD).unwrap();
        assert_eq!(card.kind, ReceivedCardKind::Channels);
        assert_eq!(card.username, "v2_synthetic0000@finder");
        assert_eq!(card.nickname.as_deref(), Some("Studio"));
        assert_eq!(card.verified, Some(true));
        assert_eq!(card.cert_info.as_deref(), Some("Music creator"));
        assert!(card.small_head_url.is_some() && card.antispam_ticket.is_none());
        assert!(
            parse_channels_card(&CHANNELS_CARD.replace("<type>50</type>", "<type>5</type>"))
                .is_none()
        );
        assert!(parse_channels_card(
            &CHANNELS_CARD.replace("<username>v2_synthetic0000@finder</username>", "")
        )
        .is_none());
    }
}
