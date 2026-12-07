//! Read-only forms from authenticated messages. Parsing does not fetch a
//! profile, contact a map provider, or assume any coordinate system.
use roxmltree::{Document, ParsingOptions};
use serde::Serialize;

/// Decoded contact card (`Type` 42/66/67) display metadata.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedContact {
    /// Contact username (`wxid_...`, `@openim`, or alias).
    pub username: String,
    /// Display nickname.
    pub nickname: Option<String>,
    /// Optional WeChat alias.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    /// Optional avatar URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    /// Whether the card includes an `antispamticket` enabling add-friend flows.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_add_friend: bool,
}

/// Decoded static location message (`Type` 48) metadata.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StaticLocation {
    /// Latitude in decimal degrees.
    pub latitude: f64,
    /// Longitude in decimal degrees.
    pub longitude: f64,
    /// Optional place label.
    pub name: Option<String>,
    /// Optional street/address text.
    pub address: Option<String>,
    /// Optional map zoom scale.
    pub scale: Option<i32>,
    /// Optional map provider identifier.
    pub map_type: Option<String>,
    /// Optional POI identifier.
    pub poi_id: Option<String>,
}

/// Encode a CGI `522` (`newsendmsg`) request with an explicit message `Type` and optional `msgsource`.
pub fn message_send_request_with_type(
    destination: &str,
    content: &str,
    msg_type: u32,
    created_at: u32,
    client_id: u32,
    source: Option<&str>,
) -> anyhow::Result<Vec<u8>> {
    crate::wire::typed_send_request_with_source(
        destination,
        content,
        msg_type,
        created_at,
        client_id,
        source,
    )
}

fn parse_xml(content: &str, max_bytes: usize) -> Option<Document<'_>> {
    if content.len() > max_bytes {
        return None;
    }
    let uppercase = content.to_ascii_uppercase();
    if uppercase.contains("<!DOCTYPE") || uppercase.contains("<!ENTITY") {
        return None;
    }
    let doc = Document::parse_with_options(
        content,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: 4096,
            ..Default::default()
        },
    )
    .ok()?;
    let root = doc.root_element();
    (root.tag_name().name() == "msg" && root.tag_name().namespace().is_none()).then_some(doc)
}

/// Recognize the attribute-only shared-contact form; don't retain photo URLs
/// or any extra fields in `SharedContact`.
pub fn parse_shared_contact(content: &str) -> Option<SharedContact> {
    parse_shared_contact_ticket(content).map(|(card, _)| card)
}

/// Extract both display-safe `SharedContact` and optional private `antispamticket`
/// for Rust-side friend verification. Never serialize the ticket to display models.
pub fn parse_shared_contact_ticket(content: &str) -> Option<(SharedContact, Option<String>)> {
    let doc = parse_xml(content, 128 * 1024)?;
    let root = doc.root_element();
    if root
        .children()
        .any(|n| n.is_element() || n.text().is_some_and(|s| !s.trim().is_empty()))
        || root.attributes().any(|a| a.namespace().is_some())
    {
        return None;
    }
    let username = root.attribute("username")?;
    if username.is_empty()
        || username.len() > 256
        || username
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let nickname = root.attribute("nickname").unwrap_or("");
    if nickname.len() > 4096 || nickname.chars().any(char::is_control) {
        return None;
    }
    let alias = root.attribute("alias").unwrap_or("").trim();
    if alias.len() > 256 || alias.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let ticket = root.attribute("antispamticket").unwrap_or("").trim();
    let ticket =
        (!ticket.is_empty() && ticket.len() <= 65536 && !ticket.chars().any(char::is_control))
            .then(|| ticket.to_owned());
    let avatar_url = root
        .attribute("smallheadimgurl")
        .or_else(|| root.attribute("bigheadimgurl"))
        .map(str::trim)
        .filter(|u| {
            let host = u
                .strip_prefix("https://")
                .or_else(|| u.strip_prefix("http://"))
                .and_then(|rest| rest.split(['/', '?', '#']).next())
                .unwrap_or("");
            let allowed_host = matches!(
                host,
                "wx.qlogo.cn"
                    | "thirdwx.qlogo.cn"
                    | "mmsns.qpic.cn"
                    | "shmmsns.qpic.cn"
                    | "wx.qpic.cn"
            );
            allowed_host
                && u.len() <= 2048
                && !u.chars().any(|c| c.is_control() || c.is_whitespace())
        })
        .map(|u| {
            if let Some(rest) = u.strip_prefix("http://") {
                format!("https://{rest}")
            } else {
                u.to_owned()
            }
        });
    let inner = username.strip_suffix("@stranger").unwrap_or(username);
    let can_add_friend = !inner.is_empty() && !inner.contains('@');
    Some((
        SharedContact {
            username: username.into(),
            nickname: (!nickname.trim().is_empty()).then(|| nickname.to_owned()),
            alias: (!alias.is_empty()).then(|| alias.to_owned()),
            avatar_url,
            can_add_friend,
        },
        ticket,
    ))
}

fn escape_xml_attr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Build an official type-42 contact-card `<msg .../>` XML payload.
#[deprecated(note = "use wechat_protocol::contact_card::contact_card_xml for sending")]
pub fn build_shared_contact_xml(
    username: &str,
    nickname: &str,
    alias: &str,
    big_head_url: &str,
    small_head_url: &str,
    antispam_ticket: &str,
) -> Option<String> {
    if username.is_empty()
        || username.len() > 256
        || username
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
        || username.ends_with("@chatroom")
        || username.ends_with("@im.chatroom")
    {
        return None;
    }
    if nickname.len() > 4096 || alias.len() > 256 || antispam_ticket.len() > 65536 {
        return None;
    }
    Some(format!(
        "<msg username=\"{}\" nickname=\"{}\" fullpy=\"\" shortpy=\"\" alias=\"{}\" imagestatus=\"3\" scene=\"17\" province=\"\" city=\"\" sign=\"\" sex=\"0\" certflag=\"0\" certinfo=\"\" brandIconUrl=\"\" brandHomeUrl=\"\" brandSubscriptConfigUrl=\"\" brandFlags=\"0\" regionCode=\"\" bigheadimgurl=\"{}\" smallheadimgurl=\"{}\" antispamticket=\"{}\"/>",
        escape_xml_attr(username),
        escape_xml_attr(nickname),
        escape_xml_attr(alias),
        escape_xml_attr(big_head_url),
        escape_xml_attr(small_head_url),
        escape_xml_attr(antispam_ticket),
    ))
}

/// Recognize one exact static pin. Live location messages and ambiguous XML
/// are not valid pins. The numeric coordinates are returned without conversion.
pub fn parse_static_location(content: &str) -> Option<StaticLocation> {
    let doc = parse_xml(content, 256 * 1024)?;
    if doc
        .descendants()
        .any(|n| n.ancestors().take(34).count() > 32)
    {
        return None;
    }
    let mut pins = doc
        .root_element()
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "location");
    let pin = pins.next()?;
    if pins.next().is_some()
        || pin.tag_name().namespace().is_some()
        || pin.children().any(|n| n.is_element())
        || pin.attributes().any(|a| a.namespace().is_some())
    {
        return None;
    }
    let latitude = pin.attribute("x")?.parse::<f64>().ok()?;
    let longitude = pin.attribute("y")?.parse::<f64>().ok()?;
    if !latitude.is_finite()
        || !longitude.is_finite()
        || !(-90.0..=90.0).contains(&latitude)
        || !(-180.0..=180.0).contains(&longitude)
    {
        return None;
    }
    let text = |key, max| -> Option<Option<String>> {
        let value = pin.attribute(key).unwrap_or("").trim();
        if value.len() > max || value.chars().any(char::is_control) {
            return None;
        }
        Some((!value.is_empty()).then(|| value.to_owned()))
    };
    Some(StaticLocation {
        latitude,
        longitude,
        name: text("poiname", 4096)?,
        address: text("label", 4096)?,
        scale: pin
            .attribute("scale")
            .filter(|s| !s.is_empty())
            .map(str::parse)
            .transpose()
            .ok()?,
        map_type: text("maptype", 1024)?,
        poi_id: text("poiid", 1024)?,
    })
}
