//! The combined record (`49/19`) of a combine-and-forward, and the `<dataitem>` of each selected
//! message in it.
//!
//! Each supported message type maps to one record item. Media items reuse the source message's
//! transfer references; nothing is downloaded or uploaded while the record is planned. An image,
//! video or file from a WeCom sender has only WeCom addresses: its item is built without CDN
//! references, and the forward copies its media to the WeChat CDN before it sends the record
//! (`forward_media.rs`).
use super::*;
#[path = "forward_combine_emoji.rs"]
mod emoji;
use super::media::{PendingRecord, RecordReupload};
use emoji::{emoji_item, EmojiItem};

/// Record item `datatype`s this module writes by name: text, image, video and file.
const RECORD_TEXT: u32 = 1;
const RECORD_IMAGE: u32 = 2;
const RECORD_VIDEO: u32 = 4;
const RECORD_FILE: u32 = 8;

/// The step that sends the selected `messages` as one combined record: the items in order, the
/// card title, and up to four preview lines. A record with WeCom items is planned without its
/// XML, which execution makes once their media is on the WeChat CDN; the XML is still built here
/// once, so a record that can't be written is refused at admission.
pub(super) fn plan_combined_record(
    op_id: &str,
    messages: &[(String, wechat_profile::Message)],
    request: &MessageForwardRequest,
    source_thread: Option<&str>,
    own_username: &str,
    reader: &wechat_profile::ProfileReader,
    created_at: u32,
) -> Result<ForwardStepPlan> {
    let mut items = Vec::with_capacity(messages.len());
    let mut preview_lines = Vec::new();
    let mut reuploads = Vec::new();
    for (idx, (opaque_id, msg)) in messages.iter().enumerate() {
        let (item, line, reupload) =
            build_combine_data_item(op_id, idx, msg, own_username, reader)?;
        if preview_lines.len() < 4 {
            preview_lines.push(line);
        }
        items.push(item);
        reuploads.extend(reupload.map(|kind| RecordReupload {
            index: idx,
            source_message_id: opaque_id.clone(),
            kind,
        }));
    }
    let is_chatroom = source_thread.is_some_and(is_group_chat);
    let raw_title = if let Some(override_title) = &request.title {
        override_title.trim().to_owned()
    } else if is_chatroom {
        "Chat History for Group Chats".into()
    } else if let Some(peer) = source_thread {
        let own_name = contact_display_name(reader, own_username);
        let peer_name = contact_display_name(reader, peer);
        format!("Chat History for {own_name} and {peer_name}")
    } else {
        "Chat History".into()
    };
    let title = Some(sanitize_single_line(&raw_title, MAX_TITLE_BYTES))
        .filter(|cleaned| !cleaned.is_empty())
        .unwrap_or_else(|| "Chat History".into());
    let payload = CombineRecordPayload {
        title: title.clone(),
        description: sanitize_multiline(&preview_lines.join("\n"), 2000),
        is_chat_room: is_chatroom,
        fav_create_time: u64::from(created_at),
        items,
    };
    let wire_xml = combine_record_xml(own_username, &payload)?;
    let (wire_xml, pending) = if reuploads.is_empty() {
        (wire_xml, None)
    } else {
        let record = payload;
        (String::new(), Some(PendingRecord { record, reuploads }))
    };
    Ok(ForwardStepPlan {
        index: 0,
        kind: "combined_record".into(),
        source_message_ids: request.message_ids.clone(),
        client_id: format!("fwd_{}_0", op_id.replace('-', "")),
        payload: ForwardStepPayload::AppMsg {
            favorite: None,
            subtype: 19,
            wire_xml,
            summary: app_session_summary(19, Some(&title)),
            created_at,
            pending,
        },
    })
}

/// The fields an application message (type 49) shares across subtypes.
struct AppFields {
    subtype: u32,
    title: Option<String>,
    des: Option<String>,
    url: Option<String>,
}

/// The record item for message `index` of combine forward `op_id`, its one-line preview
/// (`sender: summary`) for the card description, and the kind of media to copy to the WeChat CDN
/// for a WeCom item.
fn build_combine_data_item(
    op_id: &str,
    index: usize,
    msg: &wechat_profile::Message,
    own_username: &str,
    reader: &wechat_profile::ProfileReader,
) -> Result<(RecordDataItem, String, Option<MediaKind>)> {
    let peer = msg.peer.as_deref();
    let sender_id = msg
        .sender
        .as_deref()
        .filter(|s| !s.is_empty())
        .or_else(|| (msg.outgoing == Some(true)).then_some(own_username))
        .or(peer)
        .unwrap_or(own_username);
    let source_name = {
        let cleaned = sanitize_single_line(&contact_display_name(reader, sender_id), 512);
        if cleaned.is_empty() {
            sanitize_single_line(sender_id, 256)
        } else {
            cleaned
        }
    };
    let source_time = format_record_time(msg.create_time);
    let real_chat_name = peer
        .filter(|p| is_group_chat(p) && valid_chat_id(p))
        .map(str::to_owned);
    let raw_content = msg.content.text.as_deref().unwrap_or("");
    let content = strip_group_sender_prefix(peer, msg.sender.as_deref(), raw_content);

    let mut item = RecordDataItem {
        data_id: data_id_for(op_id, index),
        source_name: source_name.clone(),
        source_time,
        from_user: valid_chat_id(sender_id).then(|| sender_id.to_owned()),
        real_chat_name,
        src_msg_local_id: sanitize_opt_single_line(Some(msg.id.local_id.clone()), 64),
        src_msg_create_time: u64::try_from(msg.create_time.max(0)).unwrap_or(0),
        from_new_msg_id: sanitize_opt_single_line(msg.server_message_id.clone(), 64),
        ..Default::default()
    };

    let preview = match msg.message_type {
        1 => text_item(&mut item, content)?,
        3 => image_item(&mut item, content)?,
        42 | 67 => bail!(codes::UNSUPPORTED_COMBINE_MESSAGE_TYPE),
        43 => video_item(&mut item, content)?,
        47 => sticker_item(&mut item, content)?,
        48 => location_item(&mut item, content)?,
        49 => app_item(&mut item, content)?,
        _ => bail!(codes::UNSUPPORTED_FORWARD_MESSAGE_TYPE),
    };
    let preview = sanitize_single_line(&preview, 120);
    let wecom = take_wecom_media(&mut item);
    Ok((item, format!("{source_name}: {preview}"), wecom))
}

/// The media of an image, video or file item built without a CDN reference, because its source
/// has only WeCom addresses. The forward copies it to the WeChat CDN before it sends the record.
/// The item's keys, read from the source, belong to its WeCom copy and are dropped: the upload
/// brings new ones.
fn take_wecom_media(item: &mut RecordDataItem) -> Option<MediaKind> {
    if item.cdn_data_url.is_some() || item.cdn_thumb_url.is_some() {
        return None;
    }
    let kind = match item.datatype {
        RECORD_IMAGE => MediaKind::Image,
        RECORD_VIDEO => MediaKind::Video,
        RECORD_FILE => MediaKind::File,
        _ => return None,
    };
    item.cdn_data_key = None;
    item.cdn_thumb_key = None;
    Some(kind)
}

/// Turn a WeCom item whose media couldn't be copied into the text item the official client sends
/// in its place: the kind's placeholder, keeping who sent it and when, without media fields.
pub(super) fn downgrade_record_item(item: &mut RecordDataItem, kind: MediaKind) {
    let placeholder = match kind {
        MediaKind::Image => "[Image]",
        MediaKind::Video => "[Video]",
        _ => "[File]",
    };
    let source = std::mem::take(item);
    *item = RecordDataItem {
        datatype: RECORD_TEXT,
        data_id: source.data_id,
        source_name: source.source_name,
        source_time: source.source_time,
        from_user: source.from_user,
        real_chat_name: source.real_chat_name,
        src_msg_local_id: source.src_msg_local_id,
        src_msg_create_time: source.src_msg_create_time,
        from_new_msg_id: source.from_new_msg_id,
        data_desc: Some(placeholder.into()),
        ..Default::default()
    };
}

/// Whether `node` names one of the WeCom (Enterprise WeChat) HTTPS addresses in `attributes`.
fn has_wecom_address(node: roxmltree::Node<'_, '_>, attributes: &[&str]) -> bool {
    attributes
        .iter()
        .any(|name| node.attribute(*name).is_some_and(|v| !v.trim().is_empty()))
}

fn text_item(item: &mut RecordDataItem, content: &str) -> Result<String> {
    let text = sanitize_multiline(content, 64 * 1024);
    ensure!(!text.is_empty(), codes::UNSUPPORTED_FORWARD_MESSAGE_TYPE);
    item.datatype = RECORD_TEXT;
    item.data_desc = Some(text.clone());
    Ok(sanitize_single_line(&text, 120))
}

fn image_item(item: &mut RecordDataItem, content: &str) -> Result<String> {
    item.datatype = RECORD_IMAGE;
    item.data_fmt = Some("jpg".into());
    item.cdn_encry_ver = Some(1);
    let mut wecom = false;
    if let Some(doc) = parse_xml_bounded(content.trim(), 256 * 1024) {
        if let Some(img) = xml_child(doc.root_element(), "img") {
            wecom = has_wecom_address(img, &["tpurl", "tphdurl", "tpthumburl"]);
            item.cdn_data_url = sanitize_opt_single_line(
                img.attribute("cdnmidimgurl")
                    .or_else(|| img.attribute("cdnbigimgurl"))
                    .map(str::to_owned),
                8192,
            );
            item.cdn_data_key =
                sanitize_opt_single_line(img.attribute("aeskey").map(str::to_owned), 128);
            item.cdn_thumb_url =
                sanitize_opt_single_line(img.attribute("cdnthumburl").map(str::to_owned), 8192);
            item.cdn_thumb_key = sanitize_opt_single_line(
                img.attribute("cdnthumbaeskey")
                    .or_else(|| img.attribute("aeskey"))
                    .map(str::to_owned),
                128,
            );
            item.data_size = img
                .attribute("length")
                .or_else(|| img.attribute("hdlength"))
                .and_then(|v| v.parse::<u64>().ok());
            item.thumb_size = img
                .attribute("cdnthumblength")
                .and_then(|v| v.parse::<u64>().ok());
            item.full_md5 = img.attribute("md5").and_then(valid_hex32);
        }
    }
    ensure!(
        item.cdn_data_url.is_some() || item.cdn_thumb_url.is_some() || wecom,
        codes::UNSUPPORTED_COMBINE_MESSAGE_TYPE
    );
    Ok("[Image]".into())
}

fn video_item(item: &mut RecordDataItem, content: &str) -> Result<String> {
    item.datatype = RECORD_VIDEO;
    item.data_fmt = Some("mp4".into());
    item.cdn_encry_ver = Some(1);
    let mut wecom = false;
    if let Some(doc) = parse_xml_bounded(content.trim(), 256 * 1024) {
        if let Some(video) = xml_child(doc.root_element(), "videomsg") {
            wecom = has_wecom_address(video, &["tpvideourl"]);
            item.cdn_data_url =
                sanitize_opt_single_line(video.attribute("cdnvideourl").map(str::to_owned), 8192);
            item.cdn_data_key =
                sanitize_opt_single_line(video.attribute("aeskey").map(str::to_owned), 128);
            item.cdn_thumb_url =
                sanitize_opt_single_line(video.attribute("cdnthumburl").map(str::to_owned), 8192);
            item.cdn_thumb_key = sanitize_opt_single_line(
                video
                    .attribute("cdnthumbaeskey")
                    .or_else(|| video.attribute("aeskey"))
                    .map(str::to_owned),
                128,
            );
            item.data_size = video
                .attribute("length")
                .and_then(|v| v.parse::<u64>().ok());
            item.thumb_size = video
                .attribute("cdnthumblength")
                .and_then(|v| v.parse::<u64>().ok());
            item.duration = video
                .attribute("playlength")
                .and_then(|v| v.parse::<u32>().ok());
            item.full_md5 = video.attribute("md5").and_then(valid_hex32);
        }
    }
    ensure!(
        item.cdn_data_url.is_some() || item.cdn_thumb_url.is_some() || wecom,
        codes::UNSUPPORTED_COMBINE_MESSAGE_TYPE
    );
    Ok("[Video]".into())
}

fn sticker_item(item: &mut RecordDataItem, content: &str) -> Result<String> {
    ensure!(
        !is_game_sticker(content),
        codes::UNSUPPORTED_FORWARD_MESSAGE_TYPE
    );
    item.datatype = 37;
    item.data_desc = Some("[Sticker]".into());
    let emoji = parse_xml_bounded(content.trim(), 128 * 1024)
        .and_then(|doc| emoji_item(doc.root_element()))
        .context(codes::UNSUPPORTED_COMBINE_MESSAGE_TYPE)?;
    // The record writer passes an `<emojiitem>` child through as is.
    item.preserved_child_xml = Some(emoji.to_xml());
    Ok("[Sticker]".into())
}

fn location_item(item: &mut RecordDataItem, content: &str) -> Result<String> {
    let loc =
        crate::locations::parse(content.trim()).context(codes::UNSUPPORTED_FORWARD_MESSAGE_TYPE)?;
    item.datatype = 6;
    item.data_title = sanitize_opt_multiline(loc.name.clone(), 16 * 1024);
    item.data_desc = sanitize_opt_multiline(loc.address.clone(), 64 * 1024);
    item.location = Some(RecordLocationItem {
        lng: loc.wechat_longitude.to_string(),
        lat: loc.wechat_latitude.to_string(),
        scale: loc.scale,
        label: sanitize_opt_single_line(loc.address.clone(), 4096),
        poiname: sanitize_opt_single_line(loc.name.clone(), 4096),
        poiid: sanitize_opt_single_line(loc.poi_id.clone(), 1024),
    });
    Ok(sanitize_single_line(&location_session_summary(&loc), 120))
}

fn app_item(item: &mut RecordDataItem, content: &str) -> Result<String> {
    let trimmed = content.trim();
    let doc = parse_xml_bounded(trimmed, MAX_FORWARD_APP_MSG_XML_BYTES)
        .context(codes::UNSUPPORTED_FORWARD_MESSAGE_TYPE)?;
    let root = doc.root_element();
    let app = if root.has_tag_name("msg") && root.tag_name().namespace().is_none() {
        xml_child(root, "appmsg").context(codes::UNSUPPORTED_FORWARD_MESSAGE_TYPE)?
    } else {
        bail!(codes::UNSUPPORTED_FORWARD_MESSAGE_TYPE);
    };
    let subtype: u32 = xml_field(app, "type")
        .and_then(|v| v.parse().ok())
        .filter(|v| *v > 0)
        .context(codes::UNSUPPORTED_FORWARD_MESSAGE_TYPE)?;
    ensure!(
        allowed_forward_app_subtype(subtype),
        codes::UNSUPPORTED_FORWARD_MESSAGE_TYPE
    );
    // Enforce disableforward on all app messages.
    let disabled = xml_child(app, "disableforward")
        .or_else(|| xml_child(app, "weappinfo").and_then(|w| xml_child(w, "disableforward")))
        .and_then(xml_text)
        .is_some_and(|v| matches!(v.as_str(), "1" | "true" | "TRUE"));
    ensure!(!disabled, codes::FORWARD_DISABLED);

    let fields = AppFields {
        subtype,
        title: sanitize_opt_multiline(xml_field(app, "title"), 16 * 1024),
        des: sanitize_opt_multiline(xml_field(app, "des"), 64 * 1024),
        url: sanitize_opt_single_line(xml_field(app, "url"), 8192),
    };
    match subtype {
        1 => {
            let body = fields
                .title
                .or(fields.des)
                .context(codes::UNSUPPORTED_FORWARD_MESSAGE_TYPE)?;
            item.datatype = RECORD_TEXT;
            item.data_desc = Some(body.clone());
            Ok(sanitize_single_line(&body, 120))
        }
        57 => quote_item(item, app, fields),
        3 => {
            item.link = fields.url.clone();
            let summary = titled_item(item, fields, 7);
            Ok(sanitize_single_line(&summary, 120))
        }
        4 | 5 => Ok(web_link_item(item, app, fields)),
        6 => app_file_item(item, app, fields),
        8 => app_sticker_item(item, app),
        19 => {
            let title = fields.title.clone();
            let summary = titled_item(item, fields, 17);
            if title.is_none() {
                item.data_title = Some("Chat History".into());
            }
            item.nested_record_xml = extract_nested_recordinfo(app, trimmed);
            Ok(summary)
        }
        24 => Ok(titled_item(item, fields, 21)),
        33 | 36 => Ok(preserved_item(item, app, trimmed, fields, 19, "weappinfo")),
        51 => Ok(preserved_item(item, app, trimmed, fields, 22, "finderFeed")),
        63 => Ok(preserved_item(item, app, trimmed, fields, 23, "finderLive")),
        _ => Ok(other_app_item(item, fields)),
    }
}

/// Sets `datatype`, the title and the description, and returns the session summary.
fn titled_item(item: &mut RecordDataItem, fields: AppFields, datatype: u32) -> String {
    item.datatype = datatype;
    item.data_title = fields.title.clone();
    item.data_desc = fields.des;
    app_session_summary(fields.subtype, fields.title.as_deref())
}

/// A titled item that keeps one well-formed child element of the source `<appmsg>` verbatim.
fn preserved_item(
    item: &mut RecordDataItem,
    app: roxmltree::Node<'_, '_>,
    source_xml: &str,
    fields: AppFields,
    datatype: u32,
    child: &str,
) -> String {
    let summary = titled_item(item, fields, datatype);
    if let Some(node) = xml_child(app, child) {
        if let Some(slice) = source_xml.get(node.range()) {
            item.preserved_child_xml = Some(slice.to_owned());
        }
    }
    summary
}

fn quote_item(
    item: &mut RecordDataItem,
    app: roxmltree::Node<'_, '_>,
    fields: AppFields,
) -> Result<String> {
    let body = fields
        .title
        .context(codes::UNSUPPORTED_FORWARD_MESSAGE_TYPE)?;
    item.datatype = RECORD_TEXT;
    item.data_desc = Some(body.clone());
    if let Some(refer) = xml_child(app, "refermsg") {
        if let (Some(svrid), Some(msg_type)) = (
            sanitize_opt_single_line(xml_field(refer, "svrid"), 64),
            xml_field(refer, "type").and_then(|v| v.parse::<i32>().ok()),
        ) {
            item.refer_msg = Some(RecordReferMsgItem {
                content: sanitize_multiline(&xml_field(refer, "content").unwrap_or_default(), 4096),
                svrid,
                display_name: sanitize_single_line(
                    &xml_field(refer, "displayname").unwrap_or_default(),
                    256,
                ),
                msg_type,
            });
        }
    }
    Ok(sanitize_single_line(&body, 120))
}

fn web_link_item(
    item: &mut RecordDataItem,
    app: roxmltree::Node<'_, '_>,
    fields: AppFields,
) -> String {
    item.link = fields.url.clone();
    if let Some(clean_url) = fields.url.clone() {
        item.web_url = Some(RecordWebUrlItem {
            page_title: fields.title.clone().unwrap_or_default(),
            page_desc: fields.des.clone().unwrap_or_default(),
            clean_url,
            page_thumb_url: sanitize_opt_single_line(xml_field(app, "thumburl"), 8192),
        });
    }
    let summary = titled_item(item, fields, 5);
    sanitize_single_line(&summary, 120)
}

fn app_file_item(
    item: &mut RecordDataItem,
    app: roxmltree::Node<'_, '_>,
    fields: AppFields,
) -> Result<String> {
    item.datatype = RECORD_FILE;
    item.data_title = fields.title.clone();
    item.cdn_encry_ver = Some(1);
    let mut wecom = false;
    if let Some(attach) = xml_child(app, "appattach") {
        item.data_fmt = sanitize_opt_single_line(xml_field(attach, "fileext"), 64);
        item.cdn_data_url = sanitize_opt_single_line(xml_field(attach, "cdnattachurl"), 8192);
        item.cdn_data_key = sanitize_opt_single_line(xml_field(attach, "aeskey"), 128);
        item.data_size = xml_field(attach, "totallen").and_then(|v| v.parse::<u64>().ok());
        wecom = xml_field(attach, "tpurl").is_some_and(|v| !v.trim().is_empty());
    }
    item.full_md5 = xml_field(app, "md5").and_then(|v| valid_hex32(&v));
    ensure!(
        item.cdn_data_url.is_some() || item.cdn_thumb_url.is_some() || wecom,
        codes::UNSUPPORTED_COMBINE_MESSAGE_TYPE
    );
    Ok(sanitize_single_line(
        &app_session_summary(fields.subtype, fields.title.as_deref()),
        120,
    ))
}

/// A shared sticker (49/8). The official client writes it like a sticker message, with an
/// `<emojiitem>` holding only the MD5 (a recipient loads the sticker by it) and the size from the
/// attachment, and without CDN fields.
fn app_sticker_item(item: &mut RecordDataItem, app: roxmltree::Node<'_, '_>) -> Result<String> {
    item.datatype = 37;
    item.data_desc = Some("[Sticker]".into());
    let attach = xml_child(app, "appattach");
    let md5 = attach
        .and_then(|attach| xml_field(attach, "emoticonmd5"))
        .and_then(|v| valid_hex32(&v))
        .or_else(|| xml_field(app, "md5").and_then(|v| valid_hex32(&v)))
        .context(codes::UNSUPPORTED_COMBINE_MESSAGE_TYPE)?;
    item.data_size = attach
        .and_then(|attach| xml_field(attach, "totallen"))
        .and_then(|v| v.trim().parse::<u64>().ok());
    item.preserved_child_xml = Some(
        EmojiItem {
            md5,
            ..Default::default()
        }
        .to_xml(),
    );
    Ok("[Sticker]".into())
}

/// Another allowed subtype: a link when it has a URL, else its text.
fn other_app_item(item: &mut RecordDataItem, fields: AppFields) -> String {
    let summary = app_session_summary(fields.subtype, fields.title.as_deref());
    if let Some(link) = fields.url {
        item.datatype = 5;
        item.data_title = fields.title;
        item.data_desc = fields.des;
        item.link = Some(link);
    } else {
        item.datatype = RECORD_TEXT;
        item.data_desc = Some(
            fields
                .title
                .or(fields.des)
                .unwrap_or_else(|| app_session_summary(fields.subtype, None)),
        );
    }
    summary
}

fn sanitize_opt_multiline(value: Option<String>, max_bytes: usize) -> Option<String> {
    value
        .map(|v| sanitize_multiline(&v, max_bytes))
        .filter(|v| !v.trim().is_empty())
}

fn valid_hex32(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (trimmed.len() == 32 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| trimmed.to_ascii_lowercase())
}

fn format_record_time(create_time: i64) -> String {
    chrono::DateTime::from_timestamp(create_time, 0)
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_else(|| "1970-01-01 00:00:00".into())
}

fn data_id_for(op_id: &str, index: usize) -> String {
    let digest = Sha256::digest(format!("fwd-item:{op_id}:{index}").as_bytes());
    format!("{:x}", digest)[..32].to_owned()
}

fn extract_nested_recordinfo(app: roxmltree::Node<'_, '_>, source_xml: &str) -> Option<String> {
    let recorditem = xml_child(app, "recorditem")?;
    if let Some(info) = xml_child(recorditem, "recordinfo") {
        return source_xml.get(info.range()).map(str::to_owned);
    }
    let inner = xml_text(recorditem)?;
    let doc = parse_xml_bounded(&inner, MAX_FORWARD_APP_MSG_XML_BYTES)?;
    let root = doc.root_element();
    if root.has_tag_name("recordinfo") && root.tag_name().namespace().is_none() {
        inner.get(root.range()).map(str::to_owned)
    } else {
        None
    }
}

#[cfg(test)]
#[path = "forward_combine_tests.rs"]
mod tests;
