//! Strict parsers for the read notices another device of the same account
//! sends as AddMsg type 51 (`statusnotify` XML): conversation reads (opcodes
//! 1, 2 and 5, `lastMessage`), Moments notice reads (opcode 7,
//! `MomentsUnreadMsgStatus`) and Moments feed reads (opcode 9,
//! `MomentsTimelineStatus`). Every other control returns `None` so the caller
//! can keep it opaque.
use crate::wire::AddMessage;
use anyhow::{ensure, Context, Result};
use serde::Deserialize;

const UNSUPPORTED: &str = "unsupported_read_control";

/// A conversation another device of this account marked read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteThreadRead {
    /// Peer or group username of the conversation.
    pub thread: String,
    /// Read-through cutoff in Unix seconds. The official handler uses the
    /// AddMsg notification time as its local clear cutoff; the JSON
    /// last-message time is not that cutoff.
    pub through_time: i64,
}

/// Cross-device Moments notice read notification (`AddMsg` type 51, opcode 7,
/// function `MomentsUnreadMsgStatus`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteMomentNoticesRead {
    /// Read-through cutoff in Unix seconds from `<arg>`, or `None` when `<arg>`
    /// is empty or `0` (meaning mark all unread notices read).
    pub up_to: Option<u32>,
}

/// Cross-device Moments feed read notification (`AddMsg` type 51, opcode 9,
/// function `MomentsTimelineStatus`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteMomentFeedRead {
    /// Read-through cutoff in Unix seconds selected from `<arg>`, or the outer
    /// `AddMessage.created_at` when `<arg>` is empty or holds no positive
    /// timestamp in `1..=0x7fff_fffe`.
    pub up_to: u32,
}

/// Cross-device chat migration lifecycle notification (`AddMsg` type 51,
/// opcodes 17, 19, and 20).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MobileMigrationNotify {
    /// Operation code (`17` start/local IP, `19` close, `20` pause).
    pub op: u32,
    /// Phone LAN IP address carried by opcode 17, if present.
    pub phone_ip: String,
    /// Peer or account label carried by `startExportToPC` JSON, if present.
    pub contact_name: String,
    /// Migration scene (`100` standard, `102` export-to-PC, or `0` for close/pause).
    pub scene: u32,
    /// Server session ID carried by opcode 20, if present.
    pub server_id: String,
    /// Outer notification timestamp in Unix seconds.
    pub create_time: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LastMessage {
    #[serde(rename = "messageSvrId")]
    server_id: String,
    #[serde(rename = "MsgCreateTime")]
    create_time: String,
}

/// Return only the observed own-account -> peer opcode 1 lastMessage form.
/// Missing, ambiguous, foreign-account and other opcode controls remain blocked
/// by the caller; opcodes 2 and 5 are not aliases for opcode 1.
pub fn parse_remote_thread_read(
    message: &AddMessage,
    own_username: &str,
) -> Option<RemoteThreadRead> {
    parse_thread_control(message, own_username, "1")
}

/// Project only the shared unread component for the strict own-to-peer entry
/// form. Linux 4.1.13.26's 0x61f92c0 -> 0x638ce60 -> 0x638dd10 uses the outer
/// AddMsg time. Session preparation, recent handling and observers stay pending.
pub fn parse_remote_thread_entry_read(
    message: &AddMessage,
    own_username: &str,
) -> Option<RemoteThreadRead> {
    let read = parse_thread_control(message, own_username, "2")?;
    // Friend-request sessions take a separate official entry path.
    (read.thread != "fmessage").then_some(read)
}

/// Opcode 5 includes a bounded unread-clear side effect, plus distinct session
/// exit behavior. Parsing this form does not mark its complete control applied.
pub fn parse_remote_thread_exit_read(
    message: &AddMessage,
    own_username: &str,
) -> Option<RemoteThreadRead> {
    parse_thread_control(message, own_username, "5")
}

/// Return the Moments notice read cutoff from a self-to-self AddMsg type 51
/// opcode 7 control whose function name is `MomentsUnreadMsgStatus`.
///
/// An empty `<arg>` or `<arg>0</arg>` yields `up_to: None` (mark all unread
/// notices read); a positive canonical decimal `u32` timestamp yields
/// `up_to: Some(cutoff)`. Other opcode 7 functions, foreign-account controls
/// and malformed arguments return `None`.
pub fn parse_remote_moment_notices_read(
    message: &AddMessage,
    own_username: &str,
) -> Option<RemoteMomentNoticesRead> {
    let parse = || -> Result<RemoteMomentNoticesRead> {
        let raw = parse_self_status_arg(message, own_username, "7", "MomentsUnreadMsgStatus")?;
        let up_to = match raw {
            None => None,
            Some(text) => {
                let value = parse_canonical_u32(&text)?;
                (value != 0).then_some(value)
            }
        };
        Ok(RemoteMomentNoticesRead { up_to })
    };
    parse().ok()
}

/// Return the Moments feed read cutoff from a self-to-self AddMsg type 51
/// opcode 9 control whose function name is `MomentsTimelineStatus`.
///
/// `<arg>` is empty or holds one or two comma-separated canonical decimal
/// `u32` values. Matching the official Linux 4.1.13.26 client (`0x61fb210`),
/// positive candidates in `1..=0x7fff_fffe` are accepted, favoring the first
/// usable value and falling back to the second; when `<arg>` is empty or
/// neither value is in range, `up_to` uses the outer `AddMessage.created_at`.
/// Other opcode 9 functions, foreign-account controls and malformed arguments
/// return `None`.
pub fn parse_remote_moment_feed_read(
    message: &AddMessage,
    own_username: &str,
) -> Option<RemoteMomentFeedRead> {
    const MAX_FEED_READ_TIME: u32 = 0x7fff_fffe;
    let parse = || -> Result<RemoteMomentFeedRead> {
        let raw = parse_self_status_arg(message, own_username, "9", "MomentsTimelineStatus")?;
        let selected = match raw {
            None => None,
            Some(text) => {
                let parts: Vec<&str> = text.split(',').collect();
                ensure!(matches!(parts.len(), 1 | 2), UNSUPPORTED);
                let mut picked = None;
                for part in parts {
                    let value = parse_canonical_u32(part)?;
                    if picked.is_none() && (1..=MAX_FEED_READ_TIME).contains(&value) {
                        picked = Some(value);
                    }
                }
                picked
            }
        };
        Ok(RemoteMomentFeedRead {
            up_to: selected.unwrap_or(message.created_at),
        })
    };
    parse().ok()
}

/// Parse an own-account `AddMsg` type 51 opcode 13 mark-conversation-unread notice.
pub fn parse_remote_thread_mark_unread(
    message: &AddMessage,
    own_username: &str,
) -> Option<RemoteThreadRead> {
    if message.message_type != 51
        || message.from != own_username
        || message.created_at == 0
        || message.content.len() > 1024 * 1024
    {
        return None;
    }
    let xml = std::str::from_utf8(&message.content).ok()?;
    let doc = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            nodes_limit: 4096,
            allow_dtd: false,
            ..Default::default()
        },
    )
    .ok()?;
    let op = doc.descendants().find(|n| n.has_tag_name("op"))?;
    let id = op
        .attribute("id")
        .or_else(|| {
            op.children()
                .find(|n| n.has_tag_name("id"))
                .and_then(|n| n.text())
        })?
        .trim();
    if id != "13" {
        return None;
    }
    let thread = op
        .children()
        .find(|n| n.has_tag_name("username"))
        .and_then(|n| n.text())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let to = message.to.trim();
            (!to.is_empty() && to != own_username).then_some(to)
        })?;
    if thread.len() > 512
        || thread.eq_ignore_ascii_case(own_username)
        || thread.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    Some(RemoteThreadRead {
        thread: thread.to_owned(),
        through_time: i64::from(message.created_at),
    })
}

/// Parse an own-account `AddMsg` type 51 mobile chat migration notice (opcodes 17, 19, or 20).
pub fn parse_mobile_migration_notify(
    message: &AddMessage,
    own_username: &str,
) -> Option<MobileMigrationNotify> {
    if message.message_type != 51
        || (!message.from.eq_ignore_ascii_case(own_username)
            && !message.to.eq_ignore_ascii_case(own_username))
        || message.created_at == 0
        || message.content.len() > 256 * 1024
    {
        return None;
    }
    let xml = std::str::from_utf8(&message.content).ok()?;
    let doc = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            nodes_limit: 4096,
            allow_dtd: false,
            ..Default::default()
        },
    )
    .ok()?;
    let op_node = doc.descendants().find(|n| n.has_tag_name("op"))?;
    let id = op_node
        .attribute("id")
        .or_else(|| {
            op_node
                .children()
                .find(|n| n.has_tag_name("id"))
                .and_then(|n| n.text())
        })?
        .trim();
    let name = op_node
        .children()
        .find(|n| n.has_tag_name("name"))
        .or_else(|| op_node.descendants().find(|n| n.has_tag_name("name")))
        .and_then(|n| n.text())
        .map(str::trim)
        .unwrap_or("");
    let arg = op_node
        .children()
        .find(|n| n.has_tag_name("arg"))
        .or_else(|| op_node.descendants().find(|n| n.has_tag_name("arg")))
        .and_then(|n| n.text())
        .map(str::trim)
        .unwrap_or("");
    match id {
        "17" => {
            if name.eq_ignore_ascii_case("startExportToPC") || arg.starts_with('{') {
                let parsed = serde_json::from_str::<serde_json::Value>(arg).ok();
                let phone_ip = parsed
                    .as_ref()
                    .and_then(|p| {
                        p.get("local_ip")
                            .or_else(|| p.get("localIp"))
                            .or_else(|| p.get("ip"))
                    })
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| s.len() <= 128)
                    .unwrap_or("")
                    .to_owned();
                let contact_name = parsed
                    .as_ref()
                    .and_then(|p| {
                        p.get("contactName")
                            .or_else(|| p.get("contact_name"))
                            .or_else(|| p.get("nickName"))
                            .or_else(|| p.get("nick_name"))
                    })
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .unwrap_or("")
                    .chars()
                    .take(256)
                    .collect();
                let default_scene = if name.eq_ignore_ascii_case("startExportToPC") {
                    102
                } else {
                    100
                };
                let scene = parsed
                    .as_ref()
                    .and_then(|p| p.get("scene"))
                    .and_then(|v| v.as_u64())
                    .and_then(|v| u32::try_from(v).ok())
                    .filter(|&v| v != 0)
                    .unwrap_or(default_scene);
                Some(MobileMigrationNotify {
                    op: 17,
                    phone_ip,
                    contact_name,
                    scene,
                    server_id: String::new(),
                    create_time: message.created_at,
                })
            } else if name.eq_ignore_ascii_case("local_ip") {
                let phone_ip = if arg.len() <= 128 {
                    arg.to_owned()
                } else {
                    String::new()
                };
                Some(MobileMigrationNotify {
                    op: 17,
                    phone_ip,
                    contact_name: String::new(),
                    scene: 100,
                    server_id: String::new(),
                    create_time: message.created_at,
                })
            } else {
                let phone_ip = if arg.len() <= 128 && arg.parse::<std::net::IpAddr>().is_ok() {
                    arg.to_owned()
                } else {
                    String::new()
                };
                Some(MobileMigrationNotify {
                    op: 17,
                    phone_ip,
                    contact_name: String::new(),
                    scene: 100,
                    server_id: String::new(),
                    create_time: message.created_at,
                })
            }
        }
        "19" => Some(MobileMigrationNotify {
            op: 19,
            phone_ip: String::new(),
            contact_name: String::new(),
            scene: 0,
            server_id: String::new(),
            create_time: message.created_at,
        }),
        "20" => {
            if !name.is_empty() && name != "server_id" && name != "serverId" {
                return None;
            }
            Some(MobileMigrationNotify {
                op: 20,
                phone_ip: String::new(),
                contact_name: String::new(),
                scene: 0,
                server_id: arg.chars().take(256).collect(),
                create_time: message.created_at,
            })
        }
        _ => None,
    }
}

fn parse_canonical_u32(raw: &str) -> Result<u32> {
    ensure!(
        !raw.is_empty() && raw.bytes().all(|byte| byte.is_ascii_digit()),
        UNSUPPORTED
    );
    raw.parse::<u32>()
        .ok()
        .filter(|value| value.to_string() == raw)
        .context(UNSUPPORTED)
}

fn parse_self_status_arg(
    message: &AddMessage,
    own_username: &str,
    operation: &str,
    function_name: &str,
) -> Result<Option<String>> {
    ensure!(
        message.message_type == 51
            && valid_identity(own_username)
            && message.from == own_username
            && message.to == own_username
            && message.peer == own_username
            && message.outgoing
            && message.created_at != 0,
        UNSUPPORTED
    );
    let document = parse_status_document(&message.content)?;
    let op = parse_status_op(&document, operation)?;
    let children: Vec<_> = op.children().filter(|node| node.is_element()).collect();
    ensure!(matches!(children.len(), 2 | 3), UNSUPPORTED);
    if children.len() == 3 {
        ensure!(
            text_field(&children, "username")? == own_username,
            UNSUPPORTED
        );
    }
    ensure!(text_field(&children, "name")? == function_name, UNSUPPORTED);
    let arg = single_child(&children, "arg")?;
    if arg
        .children()
        .all(|child| child.is_text() && child.text().is_some_and(str::is_empty))
    {
        return Ok(None);
    }
    ensure!(
        arg.children().count() == 1 && arg.children().all(|child| child.is_text()),
        UNSUPPORTED
    );
    Ok(Some(arg.text().context(UNSUPPORTED)?.to_owned()))
}

fn valid_identity(value: &str) -> bool {
    !value.is_empty() && value.len() <= 512 && !value.chars().any(char::is_control)
}

fn ordinary(node: roxmltree::Node<'_, '_>, name: &str) -> bool {
    node.tag_name().namespace().is_none()
        && node.tag_name().name() == name
        && node.namespaces().len() == 0
}

fn only_elements_and_spacing(node: roxmltree::Node<'_, '_>) -> bool {
    node.children().all(|child| {
        child.is_element()
            || (child.is_text() && child.text().is_some_and(|text| text.trim().is_empty()))
    })
}

fn parse_status_document(content: &[u8]) -> Result<roxmltree::Document<'_>> {
    let xml = std::str::from_utf8(content)?;
    ensure!(
        xml.len() <= 1024 * 1024
            && !xml.to_ascii_uppercase().contains("<!DOCTYPE")
            && !xml.to_ascii_uppercase().contains("<!ENTITY"),
        UNSUPPORTED
    );
    let document = roxmltree::Document::parse(xml)?;
    ensure!(document.descendants().count() <= 4096, UNSUPPORTED);
    Ok(document)
}

fn parse_status_op<'a, 'input>(
    document: &'a roxmltree::Document<'input>,
    operation: &str,
) -> Result<roxmltree::Node<'a, 'input>> {
    let root = document.root_element();
    ensure!(
        ordinary(root, "msg") && root.attributes().len() == 0 && only_elements_and_spacing(root),
        UNSUPPORTED
    );
    let ops: Vec<_> = root.children().filter(|node| node.is_element()).collect();
    ensure!(ops.len() == 1, UNSUPPORTED);
    let op = ops[0];
    ensure!(
        ordinary(op, "op")
            && op.attributes().len() == 1
            && op.attributes().all(|attr| attr.namespace().is_none())
            && op.attribute("id") == Some(operation)
            && only_elements_and_spacing(op),
        UNSUPPORTED
    );
    Ok(op)
}

fn single_child<'a, 'input>(
    children: &[roxmltree::Node<'a, 'input>],
    name: &str,
) -> Result<roxmltree::Node<'a, 'input>> {
    let nodes: Vec<_> = children
        .iter()
        .copied()
        .filter(|node| ordinary(*node, name))
        .collect();
    ensure!(
        nodes.len() == 1 && nodes[0].attributes().len() == 0,
        UNSUPPORTED
    );
    Ok(nodes[0])
}

fn text_field<'a, 'input>(children: &[roxmltree::Node<'a, 'input>], name: &str) -> Result<&'a str> {
    let node = single_child(children, name)?;
    ensure!(
        node.children().count() == 1 && node.children().all(|child| child.is_text()),
        UNSUPPORTED
    );
    node.text().context(UNSUPPORTED)
}

fn parse_thread_control(
    message: &AddMessage,
    own_username: &str,
    operation: &str,
) -> Option<RemoteThreadRead> {
    let parse = || -> Result<RemoteThreadRead> {
        ensure!(
            message.message_type == 51
                && valid_identity(own_username)
                && message.from == own_username
                && message.to != own_username
                && message.peer == message.to
                && message.outgoing
                && valid_identity(&message.to)
                && message.created_at != 0,
            UNSUPPORTED
        );
        let document = parse_status_document(&message.content)?;
        let op = parse_status_op(&document, operation)?;
        let children: Vec<_> = op.children().filter(|node| node.is_element()).collect();
        ensure!(children.len() == 3, UNSUPPORTED);
        ensure!(
            text_field(&children, "username")? == message.to
                && text_field(&children, "name")? == "lastMessage",
            UNSUPPORTED
        );
        let last: LastMessage = serde_json::from_str(text_field(&children, "arg")?)?;
        ensure!(
            last.server_id
                .parse::<u64>()
                .is_ok_and(|value| value != 0 && value.to_string() == last.server_id),
            UNSUPPORTED
        );
        ensure!(
            last.create_time
                // This metadata can exceed the notification's 32-bit seconds.
                // Validate it losslessly without using it as the read cutoff.
                .parse::<u64>()
                .is_ok_and(|value| value != 0 && value.to_string() == last.create_time),
            UNSUPPORTED
        );
        Ok(RemoteThreadRead {
            thread: message.to.clone(),
            through_time: i64::from(message.created_at),
        })
    };
    parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Hand-written XML in the shape of the own-device opcode 1/2/5 notice the
    // official Linux client handles; not produced by any encoder of ours.

    fn message() -> AddMessage {
        AddMessage {
            from: "self".into(), to: "peer".into(), peer: "peer".into(),
            sender_id: None, outgoing: true, server_message_id: Some("99".into()),
            numbered1: 0, message_type: 51,
            content: br#"<msg><op id="1"><username>peer</username><name>lastMessage</name><arg><![CDATA[{"messageSvrId":"18446744073709551615","MsgCreateTime":"90"}]]></arg></op></msg>"#.to_vec(),
            content_text: None, numbered6: 0, numbered7: 0, inline_data: vec![], created_at: 100,
            msgsource: None, opaque11: None, numbered13: None, server_sequence: None, raw: vec![],
        }
    }

    #[test]
    fn entry_read_is_partial_and_bound_to_an_ordinary_peer_or_group() {
        let original = String::from_utf8(message().content)
            .unwrap()
            .replace("id=\"1\"", "id=\"2\"");
        let mut value = message();
        value.content = original.as_bytes().to_vec();
        assert_eq!(
            parse_remote_thread_entry_read(&value, "self"),
            Some(RemoteThreadRead {
                thread: "peer".into(),
                through_time: 100,
            })
        );
        assert!(parse_remote_thread_read(&value, "self").is_none());
        assert!(parse_remote_thread_exit_read(&value, "self").is_none());
        for peer in ["room@chatroom", "fmessage", "self"] {
            value.to = peer.into();
            value.peer = peer.into();
            value.content = original
                .replace(
                    "<username>peer</username>",
                    &format!("<username>{peer}</username>"),
                )
                .into_bytes();
            assert_eq!(
                parse_remote_thread_entry_read(&value, "self").is_some(),
                peer == "room@chatroom"
            );
        }
        for mutation in 0..7 {
            let mut invalid = message();
            invalid.content = original.as_bytes().to_vec();
            match mutation {
                0 => invalid.from = "foreign".into(),
                1 => invalid.outgoing = false,
                2 => invalid.peer = "other".into(),
                3 => invalid.created_at = 0,
                4 => invalid.message_type = 1,
                5 => {
                    invalid.content = original
                        .replace("<username>peer</username>", "<username>other</username>")
                        .into_bytes()
                }
                _ => {
                    invalid.content = original
                        .replace("</msg>", "<op id='5'/></msg>")
                        .into_bytes()
                }
            }
            assert!(parse_remote_thread_entry_read(&invalid, "self").is_none());
        }
        for opcode in ["1", "3", "5", "11"] {
            value.to = "peer".into();
            value.peer = "peer".into();
            value.content = original
                .replace("id=\"2\"", &format!("id=\"{opcode}\""))
                .into_bytes();
            assert!(parse_remote_thread_entry_read(&value, "self").is_none());
        }
    }

    #[test]
    fn other_opcodes_ambiguous_xml_and_invalid_boundaries_stay_opaque() {
        let original = String::from_utf8(message().content).unwrap();
        for xml in [
            original.replace("id=\"1\"", "id=\"5\""),
            original.replace("id=\"1\"", "id=\"11\""),
            original.replace("</msg>", "<op id=\"1\"/></msg>"),
            original.replace("<username>peer</username>", "<username>other</username>"),
            original.replace(
                "<username>peer</username>",
                "<username>peer</username><username>peer</username>",
            ),
            original.replace("<msg>", "<msg xmlns=\"urn:unknown\">"),
            original.replace("<msg>", "<msg>unexpected"),
            original.replace(
                "<username>peer</username>",
                "<username>peer<!-- gap -->other</username>",
            ),
            original.replace("18446744073709551615", "18446744073709551616"),
            original.replace("MsgCreateTime\":\"90", "MsgCreateTime\":\"0"),
            original.replace("MsgCreateTime\":\"90", "MsgCreateTime\":\"090"),
            format!("<!DOCTYPE msg [<!ENTITY e SYSTEM 'file:///private'>]>{original}"),
        ] {
            let mut value = message();
            value.content = xml.into_bytes();
            assert!(parse_remote_thread_read(&value, "self").is_none());
        }
        for mutation in 0..5 {
            let mut value = message();
            match mutation {
                0 => value.from = "foreign".into(),
                1 => value.peer = "other".into(),
                2 => value.outgoing = false,
                3 => value.created_at = 0,
                _ => value.message_type = 1,
            };
            assert!(parse_remote_thread_read(&value, "self").is_none());
        }
    }

    fn moment_read_message(xml: &str) -> AddMessage {
        AddMessage {
            from: "self".into(),
            to: "self".into(),
            peer: "self".into(),
            sender_id: Some("self".into()),
            outgoing: true,
            server_message_id: Some("99".into()),
            numbered1: 1,
            message_type: 51,
            content: xml.as_bytes().to_vec(),
            content_text: Some(xml.to_owned()),
            numbered6: 3,
            numbered7: 1,
            inline_data: vec![],
            created_at: 100,
            msgsource: None,
            opaque11: None,
            numbered13: None,
            server_sequence: None,
            raw: vec![],
        }
    }

    #[test]
    fn remote_moment_notices_read_decodes_independent_wire_fixture_and_all_valid_forms() {
        // Independently hand-encoded AddMsg protobuf wire bytes (not produced
        // by our encoder) carrying type 51 / opcode 7 / MomentsUnreadMsgStatus.
        let xml = br#"<msg><op id="7"><name>MomentsUnreadMsgStatus</name><arg>1790000500</arg></op></msg>"#;
        assert_eq!(xml.len(), 0x53);
        let mut wire = vec![
            0x08, 0x01, // 1: MsgId = 1
            0x12, 0x06, 0x0a, 0x04, b's', b'e', b'l', b'f', // 2: FromUserName = "self"
            0x1a, 0x06, 0x0a, 0x04, b's', b'e', b'l', b'f', // 3: ToUserName = "self"
            0x20, 0x33, // 4: MsgType = 51
            0x2a, 0x55, 0x0a, 0x53, // 5: Content (SKBuiltinString_t { 1: xml })
        ];
        wire.extend_from_slice(xml);
        wire.extend_from_slice(&[
            0x30, 0x03, // 6: Status = 3
            0x38, 0x01, // 7: ImgStatus = 1
            0x42, 0x04, 0x08, 0x00, 0x12, 0x00, // 8: ImgBuf = empty SKBuiltinBuffer_t
            0x48, 0x64, // 9: CreateTime = 100
            0x60, 0x63, // 12: NewMsgId = 99
        ]);
        let decoded = crate::wire::decode_add_message(&wire, "self").unwrap();
        assert_eq!(
            parse_remote_moment_notices_read(&decoded, "self"),
            Some(RemoteMomentNoticesRead {
                up_to: Some(1_790_000_500),
            })
        );
        // Valid alternate XML forms: CDATA, explicit matching <username>, empty/0 arg.
        for (xml, expected) in [
            (
                r#"<msg><op id="7"><name>MomentsUnreadMsgStatus</name><arg><![CDATA[1790000500]]></arg></op></msg>"#,
                Some(1_790_000_500),
            ),
            (
                r#"<msg><op id="7"><username>self</username><name>MomentsUnreadMsgStatus</name><arg>4294967295</arg></op></msg>"#,
                Some(u32::MAX),
            ),
            (
                r#"<msg><op id="7"><name>MomentsUnreadMsgStatus</name><arg/></op></msg>"#,
                None,
            ),
            (
                r#"<msg><op id="7"><name>MomentsUnreadMsgStatus</name><arg></arg></op></msg>"#,
                None,
            ),
            (
                r#"<msg><op id="7"><name>MomentsUnreadMsgStatus</name><arg><![CDATA[]]></arg></op></msg>"#,
                None,
            ),
            (
                r#"<msg><op id="7"><name>MomentsUnreadMsgStatus</name><arg>0</arg></op></msg>"#,
                None,
            ),
            (
                "<msg>\n  <op id=\"7\">\n    <name>MomentsUnreadMsgStatus</name>\n    <arg>1</arg>\n  </op>\n</msg>",
                Some(1),
            ),
        ] {
            assert_eq!(
                parse_remote_moment_notices_read(&moment_read_message(xml), "self"),
                Some(RemoteMomentNoticesRead { up_to: expected }),
                "{xml}"
            );
        }
    }

    #[test]
    fn remote_moment_notices_read_rejects_other_functions_malformed_args_and_foreign_envelopes() {
        let base = r#"<msg><op id="7"><name>MomentsUnreadMsgStatus</name><arg>1790000500</arg></op></msg>"#;
        for xml in [
            base.replace("id=\"7\"", "id=\"1\""),
            base.replace("id=\"7\"", "id=\"9\""),
            base.replace("id=\"7\"", "id=\"11\""),
            base.replace("MomentsUnreadMsgStatus", "MomentsTimelineStatus"),
            base.replace("MomentsUnreadMsgStatus", "momentsunreadmsgstatus"),
            base.replace("<name>", "<username>other</username><name>"),
            base.replace("<name>", "<extra>self</extra><name>"),
            base.replace("</op>", "<extra/></op>"),
            base.replace("</msg>", "<op id=\"7\"/></msg>"),
            base.replace("1790000500", "01"),
            base.replace("1790000500", "00"),
            base.replace("1790000500", "-1"),
            base.replace("1790000500", "+1"),
            base.replace("1790000500", " 10"),
            base.replace("1790000500", "10 "),
            base.replace("1790000500", " "),
            base.replace("1790000500", "4294967296"),
            base.replace("1790000500", "abc"),
            base.replace("1790000500", "<nested/>"),
            base.replace("1790000500", "1<!-- gap -->2"),
            base.replace("<arg>1790000500</arg>", "<arg><!-- comment --></arg>"),
            base.replace("<arg>1790000500</arg>", ""),
            base.replace("<msg>", "<msg xmlns=\"urn:unknown\">"),
            base.replace("<msg>", "<msg xmlns:x=\"urn:unknown\">"),
            base.replace("<msg>", "<msg extra=\"1\">"),
            base.replace("<arg>", "<arg extra=\"1\">"),
            format!("<!DOCTYPE msg [<!ENTITY e SYSTEM 'file:///private'>]>{base}"),
        ] {
            assert!(
                parse_remote_moment_notices_read(&moment_read_message(&xml), "self").is_none(),
                "{xml}"
            );
        }
        for mutation in 0..6 {
            let mut value = moment_read_message(base);
            match mutation {
                0 => value.from = "foreign".into(),
                1 => value.to = "peer".into(),
                2 => value.peer = "peer".into(),
                3 => value.outgoing = false,
                4 => value.created_at = 0,
                _ => value.message_type = 1,
            }
            assert!(parse_remote_moment_notices_read(&value, "self").is_none());
        }
    }

    #[test]
    fn remote_moment_feed_read_decodes_independent_wire_fixture_and_all_valid_forms() {
        // Independently hand-encoded AddMsg protobuf wire bytes (not produced
        // by our encoder) carrying type 51 / opcode 9 / MomentsTimelineStatus
        // with the two-field comma-separated timestamp format observed in
        // official WeChat cross-device statusnotify controls.
        let xml = br#"<msg><op id="9"><name>MomentsTimelineStatus</name><arg>1790000500,1790000400</arg></op></msg>"#;
        assert_eq!(xml.len(), 0x5d);
        let mut wire = vec![
            0x08, 0x01, // 1: MsgId = 1
            0x12, 0x06, 0x0a, 0x04, b's', b'e', b'l', b'f', // 2: FromUserName = "self"
            0x1a, 0x06, 0x0a, 0x04, b's', b'e', b'l', b'f', // 3: ToUserName = "self"
            0x20, 0x33, // 4: MsgType = 51
            0x2a, 0x5f, 0x0a, 0x5d, // 5: Content (SKBuiltinString_t { 1: xml })
        ];
        wire.extend_from_slice(xml);
        wire.extend_from_slice(&[
            0x30, 0x03, // 6: Status = 3
            0x38, 0x01, // 7: ImgStatus = 1
            0x42, 0x04, 0x08, 0x00, 0x12, 0x00, // 8: ImgBuf = empty SKBuiltinBuffer_t
            0x48, 0x64, // 9: CreateTime = 100
            0x60, 0x63, // 12: NewMsgId = 99
        ]);
        let decoded = crate::wire::decode_add_message(&wire, "self").unwrap();
        assert_eq!(
            parse_remote_moment_feed_read(&decoded, "self"),
            Some(RemoteMomentFeedRead {
                up_to: 1_790_000_500,
            })
        );
        for (xml, expected) in [
            (
                r#"<msg><op id="9"><name>MomentsTimelineStatus</name><arg>1790000500</arg></op></msg>"#,
                1_790_000_500,
            ),
            (
                r#"<msg><op id="9"><name>MomentsTimelineStatus</name><arg><![CDATA[0,1790000500]]></arg></op></msg>"#,
                1_790_000_500,
            ),
            (
                r#"<msg><op id="9"><username>self</username><name>MomentsTimelineStatus</name><arg>2147483647,1790000500</arg></op></msg>"#,
                1_790_000_500,
            ),
            (
                r#"<msg><op id="9"><name>MomentsTimelineStatus</name><arg>2147483646,1790000500</arg></op></msg>"#,
                0x7fff_fffe,
            ),
            (
                r#"<msg><op id="9"><name>MomentsTimelineStatus</name><arg/></op></msg>"#,
                100,
            ),
            (
                r#"<msg><op id="9"><name>MomentsTimelineStatus</name><arg>0,0</arg></op></msg>"#,
                100,
            ),
        ] {
            assert_eq!(
                parse_remote_moment_feed_read(&moment_read_message(xml), "self"),
                Some(RemoteMomentFeedRead { up_to: expected }),
                "{xml}"
            );
        }
    }

    #[test]
    fn remote_moment_feed_read_rejects_other_functions_malformed_args_and_foreign_envelopes() {
        let base = r#"<msg><op id="9"><name>MomentsTimelineStatus</name><arg>1790000500,0</arg></op></msg>"#;
        for xml in [
            base.replace("id=\"9\"", "id=\"7\""),
            base.replace("id=\"9\"", "id=\"1\""),
            base.replace("MomentsTimelineStatus", "MomentsUnreadMsgStatus"),
            base.replace("MomentsTimelineStatus", "VoiceMsgStatus"),
            base.replace("MomentsTimelineStatus", "deleteMessages"),
            base.replace("<name>", "<username>other</username><name>"),
            base.replace("1790000500,0", "1790000500,0,1"),
            base.replace("1790000500,0", "1790000500,"),
            base.replace("1790000500,0", ",1790000500"),
            base.replace("1790000500,0", "01,0"),
            base.replace("1790000500,0", "-1,0"),
            base.replace("1790000500,0", " 1790000500,0"),
            base.replace("1790000500,0", "4294967296,0"),
            base.replace("1790000500,0", "abc"),
            format!("<!DOCTYPE msg [<!ENTITY e SYSTEM 'file:///private'>]>{base}"),
        ] {
            assert!(
                parse_remote_moment_feed_read(&moment_read_message(&xml), "self").is_none(),
                "{xml}"
            );
        }
        for mutation in 0..6 {
            let mut value = moment_read_message(base);
            match mutation {
                0 => value.from = "foreign".into(),
                1 => value.to = "peer".into(),
                2 => value.peer = "peer".into(),
                3 => value.outgoing = false,
                4 => value.created_at = 0,
                _ => value.message_type = 1,
            }
            assert!(parse_remote_moment_feed_read(&value, "self").is_none());
        }
    }

    #[test]
    fn remote_mark_unread_and_migration_notices_parse_expected_opcodes() {
        let mut unread = moment_read_message(
            "<msg><op id=\"13\"><username>synthetic_peer</username></op></msg>",
        );
        let parsed = parse_remote_thread_mark_unread(&unread, "self").unwrap();
        assert_eq!(parsed.thread, "synthetic_peer");
        assert_eq!(parsed.through_time, i64::from(unread.created_at));

        unread.content = b"<msg><op id=\"13\"></op></msg>".to_vec();
        unread.to = "peer_fallback".into();
        assert_eq!(
            parse_remote_thread_mark_unread(&unread, "self")
                .unwrap()
                .thread,
            "peer_fallback"
        );
        unread.to = "self".into();
        assert!(parse_remote_thread_mark_unread(&unread, "self").is_none());

        let ip_msg = moment_read_message(
            "<msg><op id=\"17\"><name>local_ip</name><arg>192.0.2.10</arg></op></msg>",
        );
        let parsed_ip = parse_mobile_migration_notify(&ip_msg, "self").unwrap();
        assert_eq!(parsed_ip.op, 17);
        assert_eq!(parsed_ip.phone_ip, "192.0.2.10");
        assert_eq!(parsed_ip.scene, 100);

        let export_msg = moment_read_message(
            r#"<msg><op id="17"><function><name>startExportToPC</name><arg>{"contactName":"peer_a"}</arg></function></op></msg>"#,
        );
        let parsed_export = parse_mobile_migration_notify(&export_msg, "self").unwrap();
        assert_eq!(parsed_export.op, 17);
        assert_eq!(parsed_export.contact_name, "peer_a");
        assert_eq!(parsed_export.scene, 102);

        let close_msg = moment_read_message("<msg><op id=\"19\"></op></msg>");
        assert_eq!(
            parse_mobile_migration_notify(&close_msg, "self")
                .unwrap()
                .op,
            19
        );

        let pause_msg = moment_read_message(
            "<msg><op id=\"20\"><name>server_id</name><arg>srv_42</arg></op></msg>",
        );
        let parsed_pause = parse_mobile_migration_notify(&pause_msg, "self").unwrap();
        assert_eq!(parsed_pause.op, 20);
        assert_eq!(parsed_pause.server_id, "srv_42");
    }
}
