//! Wire codecs and XML builders for native message forwarding:
//! - Static location pins (type `48`) over CGI `522` (`/cgi-bin/micromsg-bin/newsendmsg`).
//! - Preserved application messages (type `49` subtypes) and combine-and-forward chat
//!   history records (type `49` / subtype `19`) over CGI `222` (`/cgi-bin/micromsg-bin/sendappmsg`).
use crate::{protobuf as p, wire::base_request, xml::XmlWriter, AccountState};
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

/// Reply to a CGI `222` (`/cgi-bin/micromsg-bin/sendappmsg`) request.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct AppMsgSendReply {
    /// Acceptance, service code, server message ID (field `9`) and client ID correlation.
    pub result: crate::media_send::MediaSendResult,
    /// Server create time in Unix seconds (field `7`) of an accepted message. The sender gets
    /// no sync echo of some messages, such as a Group Note, so this is its stored time.
    pub server_create_time: Option<u32>,
}

/// Read a CGI `222` reply: the result [`crate::media_send::decode_file_send`] reads, plus the
/// server create time.
pub fn decode_app_msg_send(input: &[u8], client_id: &str) -> Result<AppMsgSendReply> {
    let result = crate::media_send::decode_file_send(input, client_id)?;
    // A missing or unexpected time leaves it out; the result still stands.
    let server_create_time = (result.status == crate::media_send::SendStatus::ServerAccepted)
        .then(|| p::scalar(&p::decode(input).ok()?, 7).ok())
        .flatten()
        .and_then(|time| u32::try_from(time).ok())
        .filter(|time| *time > 0);
    Ok(AppMsgSendReply {
        result,
        server_create_time,
    })
}

/// Encode a CGI `222` (`/cgi-bin/micromsg-bin/sendappmsg`) request for a verified
/// type-`49` application message subtype.
pub fn app_msg_send_request(state: &AccountState, params: &AppMsgSendParams) -> Result<Vec<u8>> {
    app_msg_send_request_with_source(state, params, None)
}

/// Like [`app_msg_send_request`], and also send AppMsg field `12` (msgsource), as the official
/// client does for a Group Note (`<msgsource><alnode><fr>1</fr></alnode></msgsource>`).
pub fn app_msg_send_request_with_source(
    state: &AccountState,
    params: &AppMsgSendParams,
    msg_source: Option<&str>,
) -> Result<Vec<u8>> {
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
            && !params.content_xml.contains('\0')
            && msg_source.is_none_or(|source| {
                !source.is_empty() && source.len() <= 64 * 1024 && !source.contains('\0')
            }),
        "invalid_app_msg_send_request"
    );
    let md5_hex = match params.md5.as_deref() {
        Some(value) if !value.is_empty() => Some(hex32(value)?),
        _ => None,
    };
    let mut app_fields = vec![
        p::bytes(1, state.own_username.as_bytes()),
        p::bytes(2, &[]),
        p::uint(3, 0),
        p::bytes(4, params.destination.as_bytes()),
        p::uint(5, u64::from(params.subtype)),
        p::bytes(6, params.content_xml.as_bytes()),
        p::uint(7, u64::from(params.created_at)),
        p::bytes(8, params.client_id.as_bytes()),
        p::int32(10, 1),
    ];
    if let Some(source) = msg_source {
        app_fields.push(p::bytes(12, source.as_bytes()));
    }
    app_fields.extend([p::bytes(13, &[]), p::bytes(14, &[]), p::bytes(15, &[])]);
    let app = p::message(&app_fields)?;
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
    let mut w = XmlWriter::with_capacity(appmsg_slice.len() + sender.len() + 32);
    w.raw(appmsg_slice);
    w.text_element("fromusername", sender);
    let out = w.into_string();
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

fn write_preserved_child_xml(w: &mut XmlWriter, xml: &str) -> Result<()> {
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
    w.write_roxml_without_cdata(root, MAX_FORWARD_APP_MSG_XML_BYTES, "invalid_forward_xml")
}

fn write_record_source(w: &mut XmlWriter, item: &RecordDataItem) -> Result<()> {
    if item.from_user.is_none() && item.real_chat_name.is_none() && item.source_name.is_empty() {
        return Ok(());
    }
    w.try_element("dataitemsource", &[], |w| {
        if let Some(from) = item.from_user.as_deref().filter(|s| !s.is_empty()) {
            ensure!(valid_identity(from, 256), "invalid_combine_record_item");
            w.text_element("fromusr", from);
        }
        if let Some(room) = item.real_chat_name.as_deref().filter(|s| !s.is_empty()) {
            ensure!(valid_identity(room, 256), "invalid_combine_record_item");
            w.text_element("realchatname", room);
        }
        if !item.source_name.is_empty() {
            w.text_element("sourcename", &item.source_name);
        }
        Ok(())
    })
}

fn write_location_item(w: &mut XmlWriter, loc: &RecordLocationItem) -> Result<()> {
    w.try_element("locitem", &[], |w| {
        w.text_element("lng", &loc.lng);
        w.text_element("lat", &loc.lat);
        if let Some(scale) = loc.scale {
            w.text_element("scale", &scale.to_string());
        }
        if let Some(label) = loc.label.as_deref().filter(|s| !s.is_empty()) {
            ensure!(
                valid_text(label, 4096, false),
                "invalid_combine_record_item"
            );
            w.text_element("label", label);
        }
        if let Some(poiname) = loc.poiname.as_deref().filter(|s| !s.is_empty()) {
            ensure!(
                valid_text(poiname, 4096, false),
                "invalid_combine_record_item"
            );
            w.text_element("poiname", poiname);
        }
        if let Some(poiid) = loc.poiid.as_deref().filter(|s| !s.is_empty()) {
            ensure!(
                valid_text(poiid, 1024, false),
                "invalid_combine_record_item"
            );
            w.text_element("poiid", poiid);
        }
        Ok(())
    })
}

fn write_web_url_item(w: &mut XmlWriter, web: &RecordWebUrlItem) -> Result<()> {
    w.try_element("weburlitem", &[], |w| {
        w.text_element("pagetitle", &web.page_title);
        w.text_element("pagedesc", &web.page_desc);
        w.text_element("clean_url", &web.clean_url);
        if let Some(thumb) = web.page_thumb_url.as_deref().filter(|s| !s.is_empty()) {
            ensure!(
                valid_text(thumb, 8192, false),
                "invalid_combine_record_item"
            );
            w.text_element("pagethumb_url", thumb);
        }
        Ok(())
    })
}

fn write_refer_msg_item(w: &mut XmlWriter, refer: &RecordReferMsgItem) {
    w.element("refermsgitem", &[], |w| {
        w.text_element("content", &refer.content);
        w.text_element("svrid", &refer.svrid);
        w.text_element("displayname", &refer.display_name);
        w.text_element("type", &refer.msg_type.to_string());
    });
}

fn write_opt_text(
    w: &mut XmlWriter,
    tag: &str,
    value: Option<&str>,
    max: usize,
    allow_multiline: bool,
) -> Result<()> {
    if let Some(v) = value.filter(|s| !s.is_empty()) {
        ensure!(
            valid_text(v, max, allow_multiline),
            "invalid_combine_record_item"
        );
        w.text_element(tag, v);
    }
    Ok(())
}

fn write_record_item(w: &mut XmlWriter, item: &RecordDataItem) -> Result<()> {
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
    let datatype = item.datatype.to_string();
    w.try_element(
        "dataitem",
        &[("datatype", datatype.as_str()), ("dataid", &item.data_id)],
        |w| {
            if !item.source_name.is_empty() {
                w.text_element("sourcename", &item.source_name);
            }
            if !item.source_time.is_empty() {
                w.text_element("sourcetime", &item.source_time);
            }
            write_opt_text(w, "datatitle", item.data_title.as_deref(), 16 * 1024, true)?;
            write_opt_text(w, "datadesc", item.data_desc.as_deref(), 64 * 1024, true)?;
            write_opt_text(w, "datafmt", item.data_fmt.as_deref(), 64, false)?;
            write_opt_text(w, "link", item.link.as_deref(), 8192, false)?;
            write_opt_text(w, "cdndataurl", item.cdn_data_url.as_deref(), 8192, false)?;
            write_opt_text(w, "cdndatakey", item.cdn_data_key.as_deref(), 128, false)?;
            write_opt_text(w, "cdnthumburl", item.cdn_thumb_url.as_deref(), 8192, false)?;
            write_opt_text(w, "cdnthumbkey", item.cdn_thumb_key.as_deref(), 128, false)?;
            if let Some(size) = item.data_size {
                w.text_element("datasize", &size.to_string());
            }
            if let Some(size) = item.thumb_size {
                w.text_element("thumbsize", &size.to_string());
            }
            if let Some(md5) = item.full_md5.as_deref().filter(|s| !s.is_empty()) {
                w.text_element("fullmd5", &hex32(md5)?);
            }
            if let Some(ver) = item.cdn_encry_ver {
                w.text_element("cdnencryver", &ver.to_string());
            }
            if let Some(duration) = item.duration {
                w.text_element("duration", &duration.to_string());
            }
            write_opt_text(
                w,
                "srcMsgLocalid",
                item.src_msg_local_id.as_deref(),
                64,
                false,
            )?;
            if item.src_msg_create_time > 0 {
                w.text_element("srcMsgCreateTime", &item.src_msg_create_time.to_string());
            }
            write_opt_text(
                w,
                "fromnewmsgid",
                item.from_new_msg_id.as_deref(),
                64,
                false,
            )?;
            write_record_source(w, item)?;
            if let Some(loc) = &item.location {
                write_location_item(w, loc)?;
            }
            if let Some(web) = &item.web_url {
                write_web_url_item(w, web)?;
            }
            if let Some(refer) = &item.refer_msg {
                write_refer_msg_item(w, refer);
            }
            if let Some(nested) = item.nested_record_xml.as_deref().filter(|s| !s.is_empty()) {
                let trimmed = nested.trim();
                let doc = parse_xml_strict(trimmed, MAX_FORWARD_APP_MSG_XML_BYTES / 2)?;
                let root = doc.root_element();
                ensure!(
                    root.has_tag_name("recordinfo") && root.tag_name().namespace().is_none(),
                    "invalid_combine_record_item"
                );
                w.try_element("recordxml", &[], |w| {
                    w.write_roxml_without_cdata(
                        root,
                        MAX_FORWARD_APP_MSG_XML_BYTES,
                        "invalid_combine_record_item",
                    )
                })?;
            }
            if let Some(extra) = item
                .preserved_child_xml
                .as_deref()
                .filter(|s| !s.is_empty())
            {
                write_preserved_child_xml(w, extra)?;
            }
            Ok(())
        },
    )
}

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
    let fav_create_time = payload.fav_create_time.to_string();
    let is_chat_room = if payload.is_chat_room { "1" } else { "0" };
    let count = payload.items.len().to_string();
    let mut w = XmlWriter::with_capacity(512 + payload.items.len() * 256);
    w.try_element("recordinfo", &[], |w| {
        w.text_element("fromscene", "0");
        w.text_element("favcreatetime", &fav_create_time);
        w.text_element("isChatRoom", is_chat_room);
        w.text_element("title", &payload.title);
        w.text_element("desc", &payload.description);
        w.try_element("datalist", &[("count", count.as_str())], |w| {
            for item in &payload.items {
                write_record_item(w, item)?;
                ensure!(
                    w.len() <= MAX_FORWARD_APP_MSG_XML_BYTES,
                    "forward_payload_too_large"
                );
            }
            Ok(())
        })
    })?;
    let out = w.into_string();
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
    let mut w = XmlWriter::with_capacity(record_info.len() + 256);
    w.element("appmsg", &[("appid", ""), ("sdkver", "0")], |w| {
        w.text_element("title", &payload.title);
        w.text_element("des", &payload.description);
        w.text_element("action", "view");
        w.text_element("type", "19");
        w.text_element("showtype", "0");
        // Encode `<recorditem>` as XML-escaped PCDATA rather than CDATA so no
        // nested `]]>` sequence can ever trigger split-CDATA sections that the
        // server re-indents or clients truncate.
        w.text_element("recorditem", &record_info);
    });
    w.text_element("fromusername", sender);
    let out = w.into_string();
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
    fn app_msg_send_request_with_source_adds_field_12_where_the_official_client_does() {
        let state = sample_state();
        let source = "<msgsource><alnode><fr>1</fr></alnode></msgsource>";
        let params = AppMsgSendParams {
            destination: "room@chatroom".into(),
            client_id: "1234".into(),
            created_at: 1_796_496_545,
            subtype: 53,
            content_xml: "<appmsg appid=\"\" sdkver=\"0\"><type>53</type></appmsg><fromusername>wxid_sender</fromusername>".into(),
            md5: None,
            file_type: None,
            msg_forward_type: 2,
        };
        let encoded = app_msg_send_request_with_source(&state, &params, Some(source)).unwrap();
        // Byte edges of the official Linux 4.1.13.26 Group Note request (private capture,
        // 2026-12-05): AppMsg field 10 = 1, field 12 = the 50-byte msgsource, explicit empty
        // fields 13-15, then outer field 5 empty, 9 = 0, 10 = 0 and 11 = 2.
        let mut middle = vec![0x50, 0x01, 0x62, 0x32];
        middle.extend_from_slice(source.as_bytes());
        middle.extend_from_slice(&[0x6a, 0x00, 0x72, 0x00, 0x7a, 0x00]);
        assert!(encoded.windows(middle.len()).any(|window| window == middle));
        assert!(encoded.ends_with(&[0x2a, 0x00, 0x48, 0x00, 0x50, 0x00, 0x58, 0x02]));
        let app = p::decode(p::data(&p::decode(&encoded).unwrap(), 2).unwrap()).unwrap();
        assert_eq!(p::data(&app, 12).unwrap(), source.as_bytes());
        // Without a source the request is the existing one.
        assert_eq!(
            app_msg_send_request_with_source(&state, &params, None).unwrap(),
            app_msg_send_request(&state, &params).unwrap()
        );
        assert!(app_msg_send_request_with_source(&state, &params, Some("")).is_err());
        assert!(app_msg_send_request_with_source(&state, &params, Some("a\0b")).is_err());
    }

    #[test]
    fn decode_app_msg_send_reads_the_server_time_and_message_id() {
        // A reply shaped like the official Group Note reply's field table (private capture,
        // 2026-12-05), with synthetic values, written by hand: 1 BaseResponse {1: 0, 2: ""},
        // 3 sender, 4 chat, 5 MsgId, 6 client ID, 7 server time, 8 subtype, 9 NewMsgId,
        // 11 msgsource, 12 = 0.
        let reply = hex::decode("0a04080012001a0b777869645f73656e646572220d726f6f6d4063686174726f6f6d28f19a0c32043132333438a2b9d1d806403548de9adb9adbaef6931f5a323c6d7367736f757263653e3c616c6e6f64653e3c66723e313c2f66723e3c2f616c6e6f64653e3c2f6d7367736f757263653e6000").unwrap();
        let decoded = decode_app_msg_send(&reply, "1234").unwrap();
        assert_eq!(
            decoded.result.status,
            crate::media_send::SendStatus::ServerAccepted
        );
        assert_eq!(
            decoded.result.server_message_id.as_deref(),
            Some("2245002038810692958")
        );
        assert_eq!(decoded.result.client_id_matches, Some(true));
        assert_eq!(decoded.server_create_time, Some(1_796_496_546));
        // A rejected reply has no time.
        let rejected = hex::decode("0a0d08f2ffffffffffffffff011200").unwrap();
        let decoded = decode_app_msg_send(&rejected, "1234").unwrap();
        assert_eq!(
            decoded.result.status,
            crate::media_send::SendStatus::Rejected
        );
        assert_eq!(decoded.server_create_time, None);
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
    fn combine_record_xml_encodes_recorditem_without_cdata_and_round_trips_metacharacters() {
        let payload = CombineRecordPayload {
            title: "Chat History for Alice & Bob".into(),
            description: "Alice: Hello ]]> <world> \"'&\nBob: [Location]".into(),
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
                    data_desc: Some("Hello ]]> <world> \"'&".into()),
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
        assert!(!wire.contains("<![CDATA["));
        assert!(!wire.contains("]]>"));
        let wrapped = format!("<msg>{wire}</msg>");
        let doc = roxmltree::Document::parse(&wrapped).unwrap();
        let appmsg = xml_child(doc.root_element(), "appmsg").unwrap();
        assert_eq!(xml_direct_text(xml_child(appmsg, "type").unwrap()), "19");
        let record_text = xml_direct_text(xml_child(appmsg, "recorditem").unwrap());
        assert!(!record_text.contains("<![CDATA["));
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
            "Hello ]]> <world> \"'&"
        );
        assert_eq!(items[1].attribute("datatype"), Some("6"));
        let loc = xml_child(items[1], "locitem").unwrap();
        assert_eq!(xml_direct_text(xml_child(loc, "lat").unwrap()), "37.7749");
    }

    #[test]
    fn combine_record_xml_strips_inner_cdata_from_finder_feed_and_preserves_subsequent_items() {
        let thumb_url = "https://finder.example.invalid/thumb?token=abc&encfilekey=123&size=720";
        let ext_json = r#"{"feed_source":"synthetic","tags":["a&b","c<d"]}"#;
        let finder_feed = format!(
            concat!(
                "<finderFeed>",
                "<objectId><![CDATA[1000000000000000001]]></objectId>",
                "<objectNonceId><![CDATA[9999999_0_1_2]]></objectNonceId>",
                "<feedType><![CDATA[4]]></feedType>",
                "<nickname><![CDATA[Synthetic <Channel> & Co]]></nickname>",
                "<username><![CDATA[v2_synthetic@finder]]></username>",
                "<avatar><![CDATA[https://finder.example.invalid/avatar?a=1&b=2]]></avatar>",
                "<desc><![CDATA[Video caption with ]]]]><![CDATA[> and & symbols]]></desc>",
                "<mediaCount><![CDATA[1]]></mediaCount>",
                "<localId><![CDATA[0]]></localId>",
                "<mediaList><media>",
                "<thumbUrl><![CDATA[{thumb_url}]]></thumbUrl>",
                "<url><![CDATA[https://finder.example.invalid/video?x=1&y=2]]></url>",
                "<mediaType><![CDATA[4]]></mediaType>",
                "<width><![CDATA[720]]></width>",
                "<height><![CDATA[1280]]></height>",
                "</media></mediaList>",
                "<finderShareExtInfo><![CDATA[{ext_json}]]></finderShareExtInfo>",
                "<bizUsername><![CDATA[]]></bizUsername>",
                "</finderFeed>"
            ),
            thumb_url = thumb_url,
            ext_json = ext_json,
        );
        let payload = CombineRecordPayload {
            title: "Chat History for Alice and Bob".into(),
            description: "Alice: Text 1\nAlice: Text 2\nAlice: [Channels]\nAlice: Text 4".into(),
            is_chat_room: false,
            fav_create_time: 1_700_000_000,
            items: vec![
                RecordDataItem {
                    datatype: 1,
                    data_id: "00000000000000000000000000000001".into(),
                    source_name: "Alice".into(),
                    source_time: "2026-12-01 10:00:00".into(),
                    from_user: Some("wxid_alice".into()),
                    src_msg_create_time: 1_700_000_001,
                    data_desc: Some("Text 1".into()),
                    ..Default::default()
                },
                RecordDataItem {
                    datatype: 1,
                    data_id: "00000000000000000000000000000002".into(),
                    source_name: "Alice".into(),
                    source_time: "2026-12-01 10:00:01".into(),
                    from_user: Some("wxid_alice".into()),
                    src_msg_create_time: 1_700_000_002,
                    data_desc: Some("Text 2".into()),
                    ..Default::default()
                },
                RecordDataItem {
                    datatype: 22,
                    data_id: "00000000000000000000000000000003".into(),
                    source_name: "Alice".into(),
                    source_time: "2026-12-01 10:00:02".into(),
                    from_user: Some("wxid_alice".into()),
                    src_msg_create_time: 1_700_000_003,
                    data_title: Some("Synthetic Channels Post".into()),
                    preserved_child_xml: Some(finder_feed),
                    ..Default::default()
                },
                RecordDataItem {
                    datatype: 1,
                    data_id: "00000000000000000000000000000004".into(),
                    source_name: "Alice".into(),
                    source_time: "2026-12-01 10:00:03".into(),
                    from_user: Some("wxid_alice".into()),
                    src_msg_create_time: 1_700_000_004,
                    data_desc: Some("Text 4 after Channels".into()),
                    ..Default::default()
                },
            ],
        };

        let wire = combine_record_xml("wxid_sender", &payload).unwrap();
        assert!(
            !wire.contains("<![CDATA["),
            "outer wire XML must not use CDATA"
        );
        assert!(!wire.contains("]]>"), "outer wire XML must not contain ]]>");

        let wrapped = format!("<msg>{wire}</msg>");
        let doc = roxmltree::Document::parse(&wrapped).unwrap();
        let appmsg = xml_child(doc.root_element(), "appmsg").unwrap();
        let record_text = xml_direct_text(xml_child(appmsg, "recorditem").unwrap());
        assert!(
            !record_text.contains("<![CDATA["),
            "decoded <recordinfo> must not contain nested CDATA"
        );
        assert!(
            !record_text.contains("]]>"),
            "decoded <recordinfo> must escape ]]> sequences"
        );

        let inner = roxmltree::Document::parse(&record_text).unwrap();
        let list = xml_child(inner.root_element(), "datalist").unwrap();
        assert_eq!(list.attribute("count"), Some("4"));
        let items: Vec<_> = list
            .children()
            .filter(|n| n.has_tag_name("dataitem"))
            .collect();
        assert_eq!(items.len(), 4);
        assert_eq!(
            xml_direct_text(xml_child(items[0], "datadesc").unwrap()),
            "Text 1"
        );
        assert_eq!(
            xml_direct_text(xml_child(items[1], "datadesc").unwrap()),
            "Text 2"
        );
        let feed = xml_child(items[2], "finderFeed").unwrap();
        assert_eq!(
            xml_direct_text(xml_child(feed, "nickname").unwrap()),
            "Synthetic <Channel> & Co"
        );
        assert_eq!(
            xml_direct_text(xml_child(feed, "desc").unwrap()),
            "Video caption with ]]> and & symbols"
        );
        assert_eq!(
            xml_direct_text(xml_child(feed, "finderShareExtInfo").unwrap()),
            ext_json
        );
        let media_list = xml_child(feed, "mediaList").unwrap();
        let media = xml_child(media_list, "media").unwrap();
        assert_eq!(
            xml_direct_text(xml_child(media, "thumbUrl").unwrap()),
            thumb_url
        );
        assert_eq!(
            xml_direct_text(xml_child(items[3], "datadesc").unwrap()),
            "Text 4 after Channels"
        );
    }

    #[test]
    fn combine_record_xml_strips_cdata_from_finder_live_and_nested_record_xml() {
        let nested_record = concat!(
            "<recordinfo><title><![CDATA[Inner & History]]></title>",
            "<datalist count=\"1\"><dataitem datatype=\"1\" dataid=\"inner1\">",
            "<sourcename><![CDATA[Bob]]></sourcename>",
            "<datadesc><![CDATA[Nested text with & and ]]]]><![CDATA[>]]></datadesc>",
            "</dataitem></datalist></recordinfo>"
        );
        let finder_live = concat!(
            "<finderLive>",
            "<finderObjectId><![CDATA[2000000000000000002]]></finderObjectId>",
            "<nickname><![CDATA[Live & Host]]></nickname>",
            "<coverUrl><![CDATA[https://live.example.invalid/c?a=1&b=2]]></coverUrl>",
            "</finderLive>"
        );
        let payload = CombineRecordPayload {
            title: "Nested History".into(),
            description: "Alice: [Chat History]\nBob: [Live]".into(),
            is_chat_room: true,
            fav_create_time: 1_700_000_100,
            items: vec![
                RecordDataItem {
                    datatype: 17,
                    data_id: "00000000000000000000000000000010".into(),
                    source_name: "Alice".into(),
                    source_time: "2026-12-01 10:05:00".into(),
                    nested_record_xml: Some(nested_record.into()),
                    ..Default::default()
                },
                RecordDataItem {
                    datatype: 23,
                    data_id: "00000000000000000000000000000011".into(),
                    source_name: "Bob".into(),
                    source_time: "2026-12-01 10:06:00".into(),
                    preserved_child_xml: Some(finder_live.into()),
                    ..Default::default()
                },
            ],
        };

        let wire = combine_record_xml("wxid_sender", &payload).unwrap();
        assert!(!wire.contains("<![CDATA["));
        assert!(!wire.contains("]]>"));

        let wrapped = format!("<msg>{wire}</msg>");
        let doc = roxmltree::Document::parse(&wrapped).unwrap();
        let appmsg = xml_child(doc.root_element(), "appmsg").unwrap();
        let record_text = xml_direct_text(xml_child(appmsg, "recorditem").unwrap());
        assert!(!record_text.contains("<![CDATA["));

        let inner = roxmltree::Document::parse(&record_text).unwrap();
        let list = xml_child(inner.root_element(), "datalist").unwrap();
        let items: Vec<_> = list
            .children()
            .filter(|n| n.has_tag_name("dataitem"))
            .collect();
        assert_eq!(items.len(), 2);
        let nested_root =
            xml_child(xml_child(items[0], "recordxml").unwrap(), "recordinfo").unwrap();
        assert_eq!(
            xml_direct_text(xml_child(nested_root, "title").unwrap()),
            "Inner & History"
        );
        let nested_item = xml_child(nested_root, "datalist")
            .and_then(|d| xml_child(d, "dataitem"))
            .unwrap();
        assert_eq!(
            xml_direct_text(xml_child(nested_item, "datadesc").unwrap()),
            "Nested text with & and ]]>"
        );
        let live = xml_child(items[1], "finderLive").unwrap();
        assert_eq!(
            xml_direct_text(xml_child(live, "coverUrl").unwrap()),
            "https://live.example.invalid/c?a=1&b=2"
        );
    }

    #[test]
    fn combine_record_xml_rejects_namespaced_fragments_and_enforces_escaped_size_bound() {
        let bad_ns = CombineRecordPayload {
            title: "Bad NS".into(),
            description: "desc".into(),
            is_chat_room: false,
            fav_create_time: 1_700_000_000,
            items: vec![RecordDataItem {
                datatype: 22,
                data_id: "00000000000000000000000000000020".into(),
                source_name: "Alice".into(),
                source_time: "2026-12-01 10:00:00".into(),
                preserved_child_xml: Some(
                    r#"<finderFeed><ns:bad xmlns:ns="urn:test">x</ns:bad></finderFeed>"#.into(),
                ),
                ..Default::default()
            }],
        };
        assert!(combine_record_xml("wxid_sender", &bad_ns).is_err());

        // Each `&` expands to `&amp;` inside `<recordinfo>` and `&amp;amp;` inside `<recorditem>`.
        let dense_items: Vec<RecordDataItem> = (0..10)
            .map(|i| RecordDataItem {
                datatype: 1,
                data_id: format!("id_{i:02}"),
                source_name: "Alice".into(),
                source_time: "2026-12-01 10:00:00".into(),
                data_desc: Some("&".repeat(8000)),
                ..Default::default()
            })
            .collect();
        let oversized = CombineRecordPayload {
            title: "Oversized Escaped".into(),
            description: "desc".into(),
            is_chat_room: false,
            fav_create_time: 1_700_000_000,
            items: dense_items,
        };
        assert!(serialize_record_info(&oversized).is_ok());
        assert_eq!(
            combine_record_xml("wxid_sender", &oversized)
                .unwrap_err()
                .to_string(),
            "forward_payload_too_large"
        );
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
