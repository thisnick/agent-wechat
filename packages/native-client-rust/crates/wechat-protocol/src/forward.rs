//! Wire codecs and XML builders for native message forwarding:
//! - Static location pins (type `48`) over CGI `522` (`/cgi-bin/micromsg-bin/newsendmsg`).
//! - Preserved application messages (type `49` subtypes) and combine-and-forward chat
//!   history records (type `49` / subtype `19`) over CGI `222` (`/cgi-bin/micromsg-bin/sendappmsg`).
use crate::{protobuf as p, wire::base_request, AccountState};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};

/// Maximum serialized byte length of a forwarded or combined type-`49` app-message XML payload.
pub const MAX_FORWARD_APP_MSG_XML_BYTES: usize = 512 * 1024;
/// Maximum number of source messages packaged into one combine-and-forward (`49/19`) record.
pub const MAX_COMBINE_FORWARD_ITEMS: usize = 100;
/// Maximum serialized byte length of a forwarded type-`48` location XML payload.
pub const MAX_LOCATION_XML_BYTES: usize = 64 * 1024;
const MAX_XML_NODES: u32 = 20_000;

fn valid_identity(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && !value
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
}

fn valid_text(value: &str, max: usize, allow_multiline: bool) -> bool {
    value.len() <= max
        && value.chars().all(|ch| {
            let ok_ctrl = if allow_multiline {
                matches!(ch, '\n' | '\r' | '\t')
            } else {
                false
            };
            (!ch.is_control() || ok_ctrl) && !matches!(ch, '\u{fffe}' | '\u{ffff}')
        })
}

fn hex32(value: &str) -> Result<String> {
    ensure!(
        value.len() == 32 && value.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid hex digest"
    );
    Ok(value.to_ascii_lowercase())
}

fn escape_xml(value: &str, out: &mut String) {
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\n' | '\r' | '\t' => out.push(ch),
            c if c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}') => {}
            c => out.push(c),
        }
    }
}

fn push_tag(out: &mut String, name: &str, value: &str) {
    out.push('<');
    out.push_str(name);
    out.push('>');
    escape_xml(value, out);
    out.push_str("</");
    out.push_str(name);
    out.push('>');
}

fn push_cdata(out: &mut String, value: &str) {
    out.push_str("<![CDATA[");
    let mut rest = value;
    while let Some(idx) = rest.find("]]>") {
        out.push_str(&rest[..idx]);
        out.push_str("]]]]><![CDATA[>");
        rest = &rest[idx + 3..];
    }
    out.push_str(rest);
    out.push_str("]]>");
}

fn parse_xml_strict(xml: &str, max_bytes: usize) -> Result<roxmltree::Document<'_>> {
    ensure!(
        !xml.is_empty()
            && xml.len() <= max_bytes
            && !xml.contains('\0')
            && !xml.to_ascii_uppercase().contains("<!DOCTYPE")
            && !xml.to_ascii_uppercase().contains("<!ENTITY"),
        "invalid_forward_xml"
    );
    let doc = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: MAX_XML_NODES,
            ..Default::default()
        },
    )
    .map_err(|_| anyhow::anyhow!("invalid_forward_xml"))?;
    ensure!(
        !doc.descendants()
            .any(|node| node.ancestors().take(40).count() > 38),
        "invalid_forward_xml"
    );
    Ok(doc)
}

fn xml_child<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
    name: &str,
) -> Option<roxmltree::Node<'a, 'input>> {
    node.children().find(|child| {
        child.is_element() && child.has_tag_name(name) && child.tag_name().namespace().is_none()
    })
}

fn xml_direct_text(node: roxmltree::Node<'_, '_>) -> String {
    node.children()
        .filter(|child| child.is_text())
        .filter_map(|child| child.text())
        .collect()
}

/// Validate a static location XML document (`<msg><location x="..." y="..." .../></msg>`)
/// and return the trimmed canonical XML string.
pub fn validate_location_xml(raw_xml: &str) -> Result<String> {
    let trimmed = raw_xml.trim();
    let doc = parse_xml_strict(trimmed, MAX_LOCATION_XML_BYTES)?;
    let root = doc.root_element();
    ensure!(
        root.has_tag_name("msg") && root.tag_name().namespace().is_none(),
        "invalid_location_xml"
    );
    let pin = xml_child(root, "location").context("invalid_location_xml")?;
    ensure!(
        !pin.children().any(|n| n.is_element())
            && !pin.attributes().any(|a| a.namespace().is_some()),
        "invalid_location_xml"
    );
    let lat: f64 = pin
        .attribute("x")
        .context("invalid_location_xml")?
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid_location_xml"))?;
    let lng: f64 = pin
        .attribute("y")
        .context("invalid_location_xml")?
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid_location_xml"))?;
    ensure!(
        lat.is_finite()
            && lng.is_finite()
            && (-90.0..=90.0).contains(&lat)
            && (-180.0..=180.0).contains(&lng),
        "invalid_location_xml"
    );
    Ok(trimmed.to_owned())
}

/// Encode a CGI `522` (`/cgi-bin/micromsg-bin/newsendmsg`) request for a type-`48`
/// static location pin.
pub fn location_send_request(
    destination: &str,
    content_xml: &str,
    created_at: u32,
    client_id: u32,
) -> Result<Vec<u8>> {
    let validated = validate_location_xml(content_xml)?;
    crate::wire::typed_send_request_with_source(
        destination,
        &validated,
        48,
        created_at,
        client_id,
        None,
    )
}

/// Parameters for submitting a type-`49` application message via CGI `222`
/// (`/cgi-bin/micromsg-bin/sendappmsg`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppMsgSendParams {
    /// Target chat username (`wxid_*`, `@chatroom`, `filehelper`, etc.).
    pub destination: String,
    /// Persisted unique client message ID used to correlate the reply.
    pub client_id: String,
    /// Creation timestamp in Unix seconds.
    pub created_at: u32,
    /// WeChat app-message subtype (`AppMsg.Type`, e.g. `5`, `6`, `19`, `24`, `33`, `36`, `51`, `63`).
    pub subtype: u32,
    /// Serialized `<appmsg ...>...</appmsg><fromusername>...</fromusername>` content without an outer `<msg>` wrapper.
    pub content_xml: String,
    /// Optional 32-hex plaintext MD5 digest (field `5`, used for file attachments).
    pub md5: Option<String>,
    /// Optional outer file type indicator (field `6`; `7` for large files above 25 MiB).
    pub file_type: Option<u32>,
    /// Outer forward type flag (field `11`; `2` for standard and forwarded app messages).
    pub msg_forward_type: u32,
}

/// Encode a CGI `222` (`/cgi-bin/micromsg-bin/sendappmsg`) request for a verified
/// type-`49` application message subtype.
pub fn app_msg_send_request(state: &AccountState, params: &AppMsgSendParams) -> Result<Vec<u8>> {
    ensure!(
        valid_identity(&state.own_username, 256)
            && valid_identity(&params.destination, 256)
            && !params.client_id.is_empty()
            && params.client_id.len() <= 1024
            && !params.client_id.chars().any(char::is_control)
            && params.created_at > 0
            && params.subtype > 0
            && !params.content_xml.is_empty()
            && params.content_xml.len() <= MAX_FORWARD_APP_MSG_XML_BYTES
            && !params.content_xml.contains('\0'),
        "invalid_app_msg_send_request"
    );
    let md5_hex = match params.md5.as_deref() {
        Some(value) if !value.is_empty() => Some(hex32(value)?),
        _ => None,
    };
    let app = p::message(&[
        p::bytes(1, state.own_username.as_bytes()),
        p::bytes(2, &[]),
        p::uint(3, 0),
        p::bytes(4, params.destination.as_bytes()),
        p::uint(5, u64::from(params.subtype)),
        p::bytes(6, params.content_xml.as_bytes()),
        p::uint(7, u64::from(params.created_at)),
        p::bytes(8, params.client_id.as_bytes()),
        p::int32(10, 1),
        p::bytes(13, &[]),
        p::bytes(14, &[]),
        p::bytes(15, &[]),
    ])?;
    let mut fields = vec![
        p::bytes(1, &base_request(&state.device, state.uin, 0)?),
        p::bytes(2, &app),
    ];
    if let Some(md5) = &md5_hex {
        fields.push(p::bytes(5, md5.as_bytes()));
    } else {
        fields.push(p::bytes(5, &[]));
    }
    if let Some(file_type) = params.file_type {
        fields.push(p::uint(6, u64::from(file_type)));
    }
    fields.extend([
        p::uint(9, 0),
        p::uint(10, 0),
        p::uint(11, u64::from(params.msg_forward_type)),
    ]);
    p::message(&fields)
}

/// Extract the `<appmsg ...>...</appmsg>` subtree from a stored type-`49` message XML,
/// enforce `<disableforward>` restrictions, and append a sibling `<fromusername>` naming
/// `sender` (without an outer `<msg>` wrapper) for CGI `222` submission.
///
/// Returns `(subtype, wire_xml)`.
pub fn forward_app_msg_xml(sender: &str, raw_xml: &str) -> Result<(u32, String)> {
    ensure!(valid_identity(sender, 256), "invalid_forward_sender");
    let trimmed = raw_xml.trim();
    let doc = parse_xml_strict(trimmed, MAX_FORWARD_APP_MSG_XML_BYTES)?;
    let root = doc.root_element();
    let appmsg = if root.has_tag_name("appmsg") && root.tag_name().namespace().is_none() {
        root
    } else if root.has_tag_name("msg") && root.tag_name().namespace().is_none() {
        xml_child(root, "appmsg").context("invalid_forward_xml")?
    } else {
        bail!("invalid_forward_xml");
    };
    let subtype_text = xml_child(appmsg, "type")
        .map(xml_direct_text)
        .unwrap_or_default();
    let subtype: u32 = subtype_text
        .trim()
        .parse()
        .ok()
        .filter(|value| *value > 0)
        .context("invalid_forward_xml")?;

    // Check Mini Program / AppMsg forward restrictions.
    let disabled = xml_child(appmsg, "disableforward")
        .or_else(|| xml_child(appmsg, "weappinfo").and_then(|w| xml_child(w, "disableforward")))
        .map(xml_direct_text)
        .is_some_and(|v| matches!(v.trim(), "1" | "true" | "TRUE"));
    ensure!(!disabled, "forward_disabled");

    let appmsg_slice = trimmed.get(appmsg.range()).context("invalid_forward_xml")?;
    let mut out = String::with_capacity(appmsg_slice.len() + sender.len() + 32);
    out.push_str(appmsg_slice);
    push_tag(&mut out, "fromusername", sender);
    ensure!(
        out.len() <= MAX_FORWARD_APP_MSG_XML_BYTES,
        "forward_payload_too_large"
    );
    Ok((subtype, out))
}

/// Location sub-element (`<locitem>`) embedded inside a combine-and-forward `<dataitem datatype="6">`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordLocationItem {
    /// Longitude formatted as decimal text (`<lng>`).
    pub lng: String,
    /// Latitude formatted as decimal text (`<lat>`).
    pub lat: String,
    /// Optional map zoom scale (`<scale>`).
    pub scale: Option<i32>,
    /// Optional address label (`<label>`).
    pub label: Option<String>,
    /// Optional place name (`<poiname>`).
    pub poiname: Option<String>,
    /// Optional POI identifier (`<poiid>`).
    pub poiid: Option<String>,
}

/// Web-link sub-element (`<weburlitem>`) embedded inside a combine-and-forward `<dataitem datatype="5">`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordWebUrlItem {
    /// Page title (`<pagetitle>`).
    pub page_title: String,
    /// Page description (`<pagedesc>`).
    pub page_desc: String,
    /// Canonical URL (`<clean_url>`).
    pub clean_url: String,
    /// Optional thumbnail URL (`<pagethumb_url>`).
    pub page_thumb_url: Option<String>,
}

/// Quoted-reference sub-element (`<refermsgitem>`) embedded inside a combine-and-forward quote item.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordReferMsgItem {
    /// Quoted content or excerpt (`<content>`).
    pub content: String,
    /// Server ID of the referenced message (`<svrid>`).
    pub svrid: String,
    /// Sender display name of the referenced message (`<displayname>`).
    pub display_name: String,
    /// Numeric WeChat message type of the referenced message (`<type>`).
    pub msg_type: i32,
}

/// One message entry serialized as `<dataitem>` inside a combine-and-forward (`49/19`) record.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordDataItem {
    /// WeChat `datatype` attribute (`1` text/quote, `2` image, `4` video, `5` link, `6` location,
    /// `7` music, `8` file, `17` nested chat history, `19` mini program, `21` note, `22` channels feed,
    /// `23` channels live, `37` sticker).
    pub datatype: u32,
    /// Unique identifier for this record entry (`dataid` attribute, e.g. 32 lowercase hex chars).
    pub data_id: String,
    /// Sender display name (`<sourcename>`).
    pub source_name: String,
    /// Formatted timestamp (`YYYY-MM-DD HH:MM:SS`, `<sourcetime>`).
    pub source_time: String,
    /// Original sender username (`<dataitemsource><fromusr>`).
    pub from_user: Option<String>,
    /// Original group chatroom ID when the source came from a group (`<dataitemsource><realchatname>`).
    pub real_chat_name: Option<String>,
    /// Original local message ID (`<srcMsgLocalid>`).
    pub src_msg_local_id: Option<String>,
    /// Original message Unix creation timestamp in seconds (`<srcMsgCreateTime>`).
    pub src_msg_create_time: u64,
    /// Original server message ID (`<fromnewmsgid>`).
    pub from_new_msg_id: Option<String>,
    /// Entry title (`<datatitle>`).
    pub data_title: Option<String>,
    /// Entry text or description (`<datadesc>`).
    pub data_desc: Option<String>,
    /// File or media format suffix (`<datafmt>`).
    pub data_fmt: Option<String>,
    /// Link URL (`<link>`).
    pub link: Option<String>,
    /// Primary encrypted CDN object ID (`<cdndataurl>`).
    pub cdn_data_url: Option<String>,
    /// Primary hex AES-128 key (`<cdndatakey>`).
    pub cdn_data_key: Option<String>,
    /// Thumbnail encrypted CDN object ID (`<cdnthumburl>`).
    pub cdn_thumb_url: Option<String>,
    /// Thumbnail hex AES-128 key (`<cdnthumbkey>`).
    pub cdn_thumb_key: Option<String>,
    /// Primary plaintext byte length (`<datasize>`).
    pub data_size: Option<u64>,
    /// Thumbnail plaintext byte length (`<thumbsize>`).
    pub thumb_size: Option<u64>,
    /// Plaintext MD5 hex digest (`<fullmd5>`).
    pub full_md5: Option<String>,
    /// CDN encryption version (`<cdnencryver>`).
    pub cdn_encry_ver: Option<u32>,
    /// Media duration in seconds (`<duration>`).
    pub duration: Option<u32>,
    /// Static location payload (`<locitem>`).
    pub location: Option<RecordLocationItem>,
    /// Link metadata (`<weburlitem>`).
    pub web_url: Option<RecordWebUrlItem>,
    /// Quoted-message excerpt (`<refermsgitem>`).
    pub refer_msg: Option<RecordReferMsgItem>,
    /// Inner `<recordinfo>...</recordinfo>` XML for a nested chat-history record (`<recordxml>`).
    pub nested_record_xml: Option<String>,
    /// Preserved well-formed child XML fragment for specialized subtypes (`<finderFeed>`, `<emojiitem>`, `<appbranditem>`).
    pub preserved_child_xml: Option<String>,
}

/// Complete combine-and-forward (`49/19`) record message payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CombineRecordPayload {
    /// Card title (outer `<title>` and `<recordinfo><title>`).
    pub title: String,
    /// Compact preview description (outer `<des>` and `<recordinfo><desc>`, up to 4 lines).
    pub description: String,
    /// Whether the source conversation is a group chat (`<isChatRoom>`).
    pub is_chat_room: bool,
    /// Record creation timestamp in Unix seconds (`<favcreatetime>`).
    pub fav_create_time: u64,
    /// Ordered list of 1 to 100 items in `<datalist>`.
    pub items: Vec<RecordDataItem>,
}

fn validate_preserved_child_xml(xml: &str) -> Result<&str> {
    let trimmed = xml.trim();
    let doc = parse_xml_strict(trimmed, MAX_FORWARD_APP_MSG_XML_BYTES / 2)?;
    let root = doc.root_element();
    ensure!(
        root.tag_name().namespace().is_none()
            && matches!(
                root.tag_name().name(),
                "finderFeed"
                    | "finderLive"
                    | "emojiitem"
                    | "appbranditem"
                    | "weappinfo"
                    | "musicShareItem"
            ),
        "invalid_forward_xml"
    );
    trimmed.get(root.range()).context("invalid_forward_xml")
}

#[expect(clippy::too_many_lines)]
fn serialize_record_info(payload: &CombineRecordPayload) -> Result<String> {
    ensure!(
        !payload.items.is_empty() && payload.items.len() <= MAX_COMBINE_FORWARD_ITEMS,
        "invalid_combine_record_items"
    );
    ensure!(
        !payload.title.trim().is_empty()
            && valid_text(&payload.title, 1024, false)
            && valid_text(&payload.description, 4096, true),
        "invalid_combine_record_header"
    );
    let mut out = String::with_capacity(512 + payload.items.len() * 256);
    out.push_str("<recordinfo>");
    push_tag(&mut out, "fromscene", "0");
    push_tag(
        &mut out,
        "favcreatetime",
        &payload.fav_create_time.to_string(),
    );
    push_tag(
        &mut out,
        "isChatRoom",
        if payload.is_chat_room { "1" } else { "0" },
    );
    push_tag(&mut out, "title", &payload.title);
    push_tag(&mut out, "desc", &payload.description);
    out.push_str(&format!("<datalist count=\"{}\">", payload.items.len()));
    for item in &payload.items {
        ensure!(
            item.datatype > 0
                && !item.data_id.is_empty()
                && item.data_id.len() <= 128
                && item
                    .data_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                && valid_text(&item.source_name, 512, false)
                && valid_text(&item.source_time, 64, false),
            "invalid_combine_record_item"
        );
        out.push_str("<dataitem datatype=\"");
        out.push_str(&item.datatype.to_string());
        out.push_str("\" dataid=\"");
        escape_xml(&item.data_id, &mut out);
        out.push_str("\">");
        if !item.source_name.is_empty() {
            push_tag(&mut out, "sourcename", &item.source_name);
        }
        if !item.source_time.is_empty() {
            push_tag(&mut out, "sourcetime", &item.source_time);
        }
        if let Some(title) = item.data_title.as_deref().filter(|s| !s.is_empty()) {
            ensure!(
                valid_text(title, 16 * 1024, true),
                "invalid_combine_record_item"
            );
            push_tag(&mut out, "datatitle", title);
        }
        if let Some(desc) = item.data_desc.as_deref().filter(|s| !s.is_empty()) {
            ensure!(
                valid_text(desc, 64 * 1024, true),
                "invalid_combine_record_item"
            );
            push_tag(&mut out, "datadesc", desc);
        }
        if let Some(fmt) = item.data_fmt.as_deref().filter(|s| !s.is_empty()) {
            ensure!(valid_text(fmt, 64, false), "invalid_combine_record_item");
            push_tag(&mut out, "datafmt", fmt);
        }
        if let Some(link) = item.link.as_deref().filter(|s| !s.is_empty()) {
            ensure!(valid_text(link, 8192, false), "invalid_combine_record_item");
            push_tag(&mut out, "link", link);
        }
        if let Some(v) = item.cdn_data_url.as_deref().filter(|s| !s.is_empty()) {
            ensure!(valid_text(v, 8192, false), "invalid_combine_record_item");
            push_tag(&mut out, "cdndataurl", v);
        }
        if let Some(v) = item.cdn_data_key.as_deref().filter(|s| !s.is_empty()) {
            ensure!(valid_text(v, 128, false), "invalid_combine_record_item");
            push_tag(&mut out, "cdndatakey", v);
        }
        if let Some(v) = item.cdn_thumb_url.as_deref().filter(|s| !s.is_empty()) {
            ensure!(valid_text(v, 8192, false), "invalid_combine_record_item");
            push_tag(&mut out, "cdnthumburl", v);
        }
        if let Some(v) = item.cdn_thumb_key.as_deref().filter(|s| !s.is_empty()) {
            ensure!(valid_text(v, 128, false), "invalid_combine_record_item");
            push_tag(&mut out, "cdnthumbkey", v);
        }
        if let Some(size) = item.data_size {
            push_tag(&mut out, "datasize", &size.to_string());
        }
        if let Some(size) = item.thumb_size {
            push_tag(&mut out, "thumbsize", &size.to_string());
        }
        if let Some(md5) = item.full_md5.as_deref().filter(|s| !s.is_empty()) {
            let md5 = hex32(md5)?;
            push_tag(&mut out, "fullmd5", &md5);
        }
        if let Some(ver) = item.cdn_encry_ver {
            push_tag(&mut out, "cdnencryver", &ver.to_string());
        }
        if let Some(duration) = item.duration {
            push_tag(&mut out, "duration", &duration.to_string());
        }
        if let Some(local_id) = item.src_msg_local_id.as_deref().filter(|s| !s.is_empty()) {
            ensure!(
                valid_text(local_id, 64, false),
                "invalid_combine_record_item"
            );
            push_tag(&mut out, "srcMsgLocalid", local_id);
        }
        if item.src_msg_create_time > 0 {
            push_tag(
                &mut out,
                "srcMsgCreateTime",
                &item.src_msg_create_time.to_string(),
            );
        }
        if let Some(svr_id) = item.from_new_msg_id.as_deref().filter(|s| !s.is_empty()) {
            ensure!(valid_text(svr_id, 64, false), "invalid_combine_record_item");
            push_tag(&mut out, "fromnewmsgid", svr_id);
        }
        if item.from_user.is_some() || item.real_chat_name.is_some() || !item.source_name.is_empty()
        {
            out.push_str("<dataitemsource>");
            if let Some(from) = item.from_user.as_deref().filter(|s| !s.is_empty()) {
                ensure!(valid_identity(from, 256), "invalid_combine_record_item");
                push_tag(&mut out, "fromusr", from);
            }
            if let Some(room) = item.real_chat_name.as_deref().filter(|s| !s.is_empty()) {
                ensure!(valid_identity(room, 256), "invalid_combine_record_item");
                push_tag(&mut out, "realchatname", room);
            }
            if !item.source_name.is_empty() {
                push_tag(&mut out, "sourcename", &item.source_name);
            }
            out.push_str("</dataitemsource>");
        }
        if let Some(loc) = &item.location {
            out.push_str("<locitem>");
            push_tag(&mut out, "lng", &loc.lng);
            push_tag(&mut out, "lat", &loc.lat);
            if let Some(scale) = loc.scale {
                push_tag(&mut out, "scale", &scale.to_string());
            }
            if let Some(label) = loc.label.as_deref().filter(|s| !s.is_empty()) {
                ensure!(
                    valid_text(label, 4096, false),
                    "invalid_combine_record_item"
                );
                push_tag(&mut out, "label", label);
            }
            if let Some(poiname) = loc.poiname.as_deref().filter(|s| !s.is_empty()) {
                ensure!(
                    valid_text(poiname, 4096, false),
                    "invalid_combine_record_item"
                );
                push_tag(&mut out, "poiname", poiname);
            }
            if let Some(poiid) = loc.poiid.as_deref().filter(|s| !s.is_empty()) {
                ensure!(
                    valid_text(poiid, 1024, false),
                    "invalid_combine_record_item"
                );
                push_tag(&mut out, "poiid", poiid);
            }
            out.push_str("</locitem>");
        }
        if let Some(web) = &item.web_url {
            out.push_str("<weburlitem>");
            push_tag(&mut out, "pagetitle", &web.page_title);
            push_tag(&mut out, "pagedesc", &web.page_desc);
            push_tag(&mut out, "clean_url", &web.clean_url);
            if let Some(thumb) = web.page_thumb_url.as_deref().filter(|s| !s.is_empty()) {
                ensure!(
                    valid_text(thumb, 8192, false),
                    "invalid_combine_record_item"
                );
                push_tag(&mut out, "pagethumb_url", thumb);
            }
            out.push_str("</weburlitem>");
        }
        if let Some(refer) = &item.refer_msg {
            out.push_str("<refermsgitem>");
            push_tag(&mut out, "content", &refer.content);
            push_tag(&mut out, "svrid", &refer.svrid);
            push_tag(&mut out, "displayname", &refer.display_name);
            push_tag(&mut out, "type", &refer.msg_type.to_string());
            out.push_str("</refermsgitem>");
        }
        if let Some(nested) = item.nested_record_xml.as_deref().filter(|s| !s.is_empty()) {
            let trimmed = nested.trim();
            let doc = parse_xml_strict(trimmed, MAX_FORWARD_APP_MSG_XML_BYTES / 2)?;
            let root = doc.root_element();
            ensure!(
                root.has_tag_name("recordinfo") && root.tag_name().namespace().is_none(),
                "invalid_combine_record_item"
            );
            let element = trimmed
                .get(root.range())
                .context("invalid_combine_record_item")?;
            out.push_str("<recordxml>");
            out.push_str(element);
            out.push_str("</recordxml>");
        }
        if let Some(extra) = item
            .preserved_child_xml
            .as_deref()
            .filter(|s| !s.is_empty())
        {
            let valid = validate_preserved_child_xml(extra)?;
            out.push_str(valid);
        }
        out.push_str("</dataitem>");
    }
    out.push_str("</datalist></recordinfo>");
    ensure!(
        out.len() <= MAX_FORWARD_APP_MSG_XML_BYTES,
        "forward_payload_too_large"
    );
    Ok(out)
}

/// Build the wire-format `<appmsg>...</appmsg><fromusername>...</fromusername>` XML
/// (without an outer `<msg>` wrapper) for a combine-and-forward (`49/19`) record message.
pub fn combine_record_xml(sender: &str, payload: &CombineRecordPayload) -> Result<String> {
    ensure!(valid_identity(sender, 256), "invalid_forward_sender");
    let record_info = serialize_record_info(payload)?;
    let mut out = String::with_capacity(record_info.len() + 256);
    out.push_str("<appmsg appid=\"\" sdkver=\"0\">");
    push_tag(&mut out, "title", &payload.title);
    push_tag(&mut out, "des", &payload.description);
    push_tag(&mut out, "action", "view");
    push_tag(&mut out, "type", "19");
    push_tag(&mut out, "showtype", "0");
    out.push_str("<recorditem>");
    push_cdata(&mut out, &record_info);
    out.push_str("</recorditem>");
    out.push_str("</appmsg>");
    push_tag(&mut out, "fromusername", sender);
    ensure!(
        out.len() <= MAX_FORWARD_APP_MSG_XML_BYTES,
        "forward_payload_too_large"
    );
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DeviceProfile;

    fn sample_state() -> AccountState {
        AccountState {
            schema: 1,
            device: DeviceProfile {
                device_id: vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16],
                device_type: "linux-test".into(),
                client_version: -227_271_398,
            },
            uin: 123456,
            own_username: "wxid_sender".into(),
            cookie: vec![9; 15],
            session_key: vec![7; 16],
            request_key: vec![6; 16],
            response_key: vec![5; 16],
            auto_auth_key: vec![8; 32],
            key_info: vec![],
            database_password: vec![],
            auth_snapshot: Default::default(),
            long_host: "long.example.invalid".into(),
            short_host: "short.example.invalid".into(),
        }
    }

    #[test]
    fn location_send_request_encodes_cgi522_type48_and_validates_bounds() {
        let xml = r#"<msg><location x="37.7749" y="-122.4194" scale="15" label="Market St" poiname="Station" maptype="0" poiid="poi_1"/></msg>"#;
        let encoded = location_send_request("wxid_dest", xml, 1_700_000_000, 99).unwrap();
        let outer = p::decode(&encoded).unwrap();
        assert_eq!(p::scalar(&outer, 1).unwrap(), 1);
        let item = p::decode(p::data(&outer, 2).unwrap()).unwrap();
        let to_user = p::decode(p::data(&item, 1).unwrap()).unwrap();
        assert_eq!(p::data(&to_user, 1).unwrap(), b"wxid_dest");
        assert_eq!(p::data(&item, 2).unwrap(), xml.as_bytes());
        assert_eq!(p::scalar(&item, 3).unwrap(), 48);
        assert_eq!(p::scalar(&item, 4).unwrap(), 1_700_000_000);
        assert_eq!(p::scalar(&item, 5).unwrap(), 99);

        // Reject out-of-range coordinates or DTD.
        assert!(
            location_send_request("wxid_dest", r#"<msg><location x="91" y="0"/></msg>"#, 1, 1)
                .is_err()
        );
        assert!(location_send_request(
            "wxid_dest",
            r#"<!DOCTYPE msg><msg><location x="0" y="0"/></msg>"#,
            1,
            1
        )
        .is_err());
    }

    #[test]
    fn app_msg_send_request_encodes_cgi222_with_exact_subtype_and_forward_flag() {
        let state = sample_state();
        let params = AppMsgSendParams {
            destination: "room@chatroom".into(),
            client_id: "fwd_client_1".into(),
            created_at: 1_700_000_123,
            subtype: 19,
            content_xml: "<appmsg><type>19</type><title>Chat History</title></appmsg><fromusername>wxid_sender</fromusername>".into(),
            md5: None,
            file_type: None,
            msg_forward_type: 2,
        };
        let encoded = app_msg_send_request(&state, &params).unwrap();
        let outer = p::decode(&encoded).unwrap();
        assert!(p::data(&outer, 1).is_ok());
        let app = p::decode(p::data(&outer, 2).unwrap()).unwrap();
        assert_eq!(p::data(&app, 1).unwrap(), b"wxid_sender");
        assert_eq!(p::data(&app, 4).unwrap(), b"room@chatroom");
        assert_eq!(p::scalar(&app, 5).unwrap(), 19);
        assert_eq!(p::data(&app, 6).unwrap(), params.content_xml.as_bytes());
        assert_eq!(p::scalar(&app, 7).unwrap(), 1_700_000_123);
        assert_eq!(p::data(&app, 8).unwrap(), b"fwd_client_1");
        assert_eq!(p::scalar(&app, 10).unwrap(), 1);
        assert_eq!(p::data(&outer, 5).unwrap(), b"");
        assert_eq!(p::scalar(&outer, 9).unwrap(), 0);
        assert_eq!(p::scalar(&outer, 10).unwrap(), 0);
        assert_eq!(p::scalar(&outer, 11).unwrap(), 2);
    }

    #[test]
    fn forward_app_msg_xml_preserves_subtree_and_enforces_disableforward() {
        let raw = "<msg><appmsg appid=\"\"><title>Post</title><type>51</type><finderFeed><objectId>123</objectId><objectNonceId>456_suffix</objectNonceId></finderFeed></appmsg><fromusername>wxid_orig</fromusername></msg>";
        let (subtype, wire) = forward_app_msg_xml("wxid_sender", raw).unwrap();
        assert_eq!(subtype, 51);
        assert!(wire.starts_with("<appmsg appid=\"\">"));
        assert!(wire.contains("<objectNonceId>456_suffix</objectNonceId>"));
        assert!(wire.ends_with("<fromusername>wxid_sender</fromusername>"));
        assert!(!wire.contains("<msg>"));

        let blocked = "<msg><appmsg><type>33</type><title>App</title><weappinfo><disableforward>1</disableforward></weappinfo></appmsg></msg>";
        assert_eq!(
            forward_app_msg_xml("wxid_sender", blocked)
                .unwrap_err()
                .to_string(),
            "forward_disabled"
        );
    }

    #[test]
    fn combine_record_xml_serializes_items_and_splits_cdata_safely() {
        let payload = CombineRecordPayload {
            title: "Chat History for Alice and Bob".into(),
            description: "Alice: Hello ]]> world\nBob: [Location]".into(),
            is_chat_room: false,
            fav_create_time: 1_700_000_000,
            items: vec![
                RecordDataItem {
                    datatype: 1,
                    data_id: "0123456789abcdef0123456789abcdef".into(),
                    source_name: "Alice".into(),
                    source_time: "2026-12-01 10:00:00".into(),
                    from_user: Some("wxid_alice".into()),
                    src_msg_create_time: 1_700_000_000,
                    data_desc: Some("Hello ]]> world".into()),
                    ..Default::default()
                },
                RecordDataItem {
                    datatype: 6,
                    data_id: "fedcba9876543210fedcba9876543210".into(),
                    source_name: "Bob".into(),
                    source_time: "2026-12-01 10:01:00".into(),
                    from_user: Some("wxid_bob".into()),
                    src_msg_create_time: 1_700_000_060,
                    data_title: Some("Station".into()),
                    data_desc: Some("Market St".into()),
                    location: Some(RecordLocationItem {
                        lng: "-122.4194".into(),
                        lat: "37.7749".into(),
                        scale: Some(15),
                        label: Some("Market St".into()),
                        poiname: Some("Station".into()),
                        poiid: Some("poi_1".into()),
                    }),
                    ..Default::default()
                },
            ],
        };
        let wire = combine_record_xml("wxid_sender", &payload).unwrap();
        let wrapped = format!("<msg>{wire}</msg>");
        let doc = roxmltree::Document::parse(&wrapped).unwrap();
        let appmsg = xml_child(doc.root_element(), "appmsg").unwrap();
        assert_eq!(xml_direct_text(xml_child(appmsg, "type").unwrap()), "19");
        let record_text = xml_direct_text(xml_child(appmsg, "recorditem").unwrap());
        let inner = roxmltree::Document::parse(&record_text).unwrap();
        assert_eq!(inner.root_element().tag_name().name(), "recordinfo");
        let list = xml_child(inner.root_element(), "datalist").unwrap();
        assert_eq!(list.attribute("count"), Some("2"));
        let items: Vec<_> = list
            .children()
            .filter(|n| n.has_tag_name("dataitem"))
            .collect();
        assert_eq!(items.len(), 2);
        assert_eq!(
            xml_direct_text(xml_child(items[0], "datadesc").unwrap()),
            "Hello ]]> world"
        );
        assert_eq!(items[1].attribute("datatype"), Some("6"));
        let loc = xml_child(items[1], "locitem").unwrap();
        assert_eq!(xml_direct_text(xml_child(loc, "lat").unwrap()), "37.7749");
    }

    #[test]
    fn combine_record_xml_strips_xml_prolog_and_accepts_1024_byte_title() {
        let long_title = "a".repeat(1024);
        let payload = CombineRecordPayload {
            title: long_title.clone(),
            description: "Alice: [Chat History]".into(),
            is_chat_room: false,
            fav_create_time: 1_700_000_000,
            items: vec![
                RecordDataItem {
                    datatype: 17,
                    data_id: "0123456789abcdef0123456789abcdef".into(),
                    source_name: "Alice".into(),
                    source_time: "2026-12-01 10:00:00".into(),
                    from_user: Some("wxid_alice".into()),
                    src_msg_create_time: 1_700_000_000,
                    data_title: Some("Inner".into()),
                    nested_record_xml: Some(
                        r#"<?xml version="1.0"?><recordinfo><title>Inner</title><datalist count="0"></datalist></recordinfo>"#
                            .into(),
                    ),
                    ..Default::default()
                },
                RecordDataItem {
                    datatype: 22,
                    data_id: "fedcba9876543210fedcba9876543210".into(),
                    source_name: "Bob".into(),
                    source_time: "2026-12-01 10:01:00".into(),
                    from_user: Some("wxid_bob".into()),
                    src_msg_create_time: 1_700_000_060,
                    preserved_child_xml: Some(
                        r#"<?xml version="1.0"?><finderFeed><objectId>123</objectId></finderFeed>"#
                            .into(),
                    ),
                    ..Default::default()
                },
            ],
        };
        let wire = combine_record_xml("wxid_sender", &payload).unwrap();
        let wrapped = format!("<msg>{wire}</msg>");
        let doc = roxmltree::Document::parse(&wrapped).unwrap();
        let appmsg = xml_child(doc.root_element(), "appmsg").unwrap();
        let record_text = xml_direct_text(xml_child(appmsg, "recorditem").unwrap());
        assert!(!record_text.contains("<?xml"));
        let inner = roxmltree::Document::parse(&record_text).unwrap();
        assert_eq!(
            xml_direct_text(xml_child(inner.root_element(), "title").unwrap()),
            long_title
        );

        let too_long = CombineRecordPayload {
            title: "a".repeat(1025),
            ..payload
        };
        assert!(combine_record_xml("wxid_sender", &too_long).is_err());
    }
}
