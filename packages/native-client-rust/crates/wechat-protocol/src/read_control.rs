//! Strict parsers for the read notices another device of the same account
//! sends as AddMsg type 51 (`statusnotify` XML): conversation reads (opcodes
//! 1, 2 and 5, `lastMessage`), Moments notice reads (opcode 7,
//! `MomentsUnreadMsgStatus`) and Moments feed reads (opcode 9,
//! `MomentsTimelineStatus`). Opcode 13, a conversation another device marked
//! unread, is parsed here too. Every other control returns `None` so the caller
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

/// A conversation another device of this account marked unread by hand
/// (`AddMsg` type 51, opcode 13). It has no read-through time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteThreadUnread {
    /// Peer or group username of the conversation.
    pub thread: String,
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
/// A phone sends message ID 0 when the chat's last entry has no server ID.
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
/// Message ID 0 is accepted here as it is for opcode 2.
pub fn parse_remote_thread_exit_read(
    message: &AddMessage,
    own_username: &str,
) -> Option<RemoteThreadRead> {
    parse_thread_control(message, own_username, "5")
}

/// Return the conversation another device marked unread (opcode 13).
///
/// A phone names the conversation only as the outer recipient and sends the
/// chat's `lastMessage` in `<op>`, with no `<username>`. The official Linux
/// 4.1.13.26 handler also takes the conversation from the outer message. It
/// ignores the notification time and everything inside `<op>`, and its own mark
/// names no function. This accepts one own-account -> peer `<op id="13">` with
/// no function or with `lastMessage`, and requires a `username`, if any, to
/// repeat the outer peer. Any other form returns `None`.
pub fn parse_remote_thread_unread(
    message: &AddMessage,
    own_username: &str,
) -> Option<RemoteThreadUnread> {
    let parse = || -> Result<RemoteThreadUnread> {
        own_to_peer(message, own_username)?;
        let document = parse_status_document(&message.content)?;
        let op = parse_status_op(&document, "13")?;
        let children: Vec<_> = op.children().filter(|node| node.is_element()).collect();
        for child in &children {
            let name = child.tag_name().name();
            ensure!(matches!(name, "username" | "name" | "arg"), UNSUPPORTED);
            single_child(&children, name)?;
        }
        ensure!(
            !children.iter().any(|child| ordinary(*child, "username"))
                || text_field(&children, "username")? == message.to,
            UNSUPPORTED
        );
        let function = children.iter().find(|child| ordinary(**child, "name"));
        ensure!(
            matches!(
                function.and_then(|name| name.text()),
                None | Some("lastMessage")
            ),
            UNSUPPORTED
        );
        Ok(RemoteThreadUnread {
            thread: message.to.clone(),
        })
    };
    parse().ok()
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

/// Require a type 51 notice this account's other device sent about a peer.
fn own_to_peer(message: &AddMessage, own_username: &str) -> Result<()> {
    ensure!(
        message.message_type == 51
            && valid_identity(own_username)
            && message.from == own_username
            && message.to != own_username
            && message.peer == message.to
            && message.outgoing
            && valid_identity(&message.to),
        UNSUPPORTED
    );
    Ok(())
}

fn parse_thread_control(
    message: &AddMessage,
    own_username: &str,
    operation: &str,
) -> Option<RemoteThreadRead> {
    let parse = || -> Result<RemoteThreadRead> {
        own_to_peer(message, own_username)?;
        ensure!(message.created_at != 0, UNSUPPORTED);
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
                .is_ok_and(|value| value.to_string() == last.server_id),
            UNSUPPORTED
        );
        // A phone sends 0 when it opens or leaves a chat whose last entry has
        // no server ID. The read runs through the notice's own time, so the
        // missing ID takes nothing away. Opcode 1 was not seen in this form.
        ensure!(
            last.server_id != "0" || matches!(operation, "2" | "5"),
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
    fn unread_mark_takes_the_outer_peer_and_ignores_the_notice_time() {
        // The form a phone was seen to send, with synthetic values. The other
        // accepted forms are hand-written: the official handler reads only the
        // opcode and the outer peer.
        const PHONE: &str = "<msg><op id='13'><name>lastMessage</name>\
            <arg>{\"messageSvrId\":\"1234567890123456789\",\
            \"MsgCreateTime\":\"1700000000000\"}</arg></op></msg>";
        let unread = |to: &str, created_at: u32, content: &str| {
            let value = AddMessage {
                to: to.into(),
                peer: to.into(),
                created_at,
                content: content.as_bytes().to_vec(),
                ..message()
            };
            parse_remote_thread_unread(&value, "self").map(|unread| unread.thread)
        };
        for content in [
            PHONE,
            r#"<msg><op id="13"/></msg>"#,
            r#"<msg><op id="13"><username>peer</username></op></msg>"#,
            r#"<msg><op id="13"><username>peer</username><name/><arg></arg></op></msg>"#,
        ] {
            assert_eq!(unread("peer", 0, content).as_deref(), Some("peer"));
        }
        assert_eq!(
            unread("room@chatroom", 100, r#"<msg><op id="13"/></msg>"#).as_deref(),
            Some("room@chatroom")
        );
        assert_eq!(unread("self", 100, r#"<msg><op id="13"/></msg>"#), None);
        for content in [
            r#"<msg><op id="1"/></msg>"#,
            r#"<msg><op id="013"/></msg>"#,
            r#"<msg><op id="13"/><op id="13"/></msg>"#,
            r#"<msg><op id="1"/><op id="13"/></msg>"#,
            r#"<msg><op id="13"><username>other</username></op></msg>"#,
            r#"<msg><op id="13"><username/></op></msg>"#,
            r#"<msg><op id="13"><other/></op></msg>"#,
            r#"<msg><op id="13"><name>otherFunction</name><arg>1</arg></op></msg>"#,
            r#"<msg><op id="13"><name/><name/></op></msg>"#,
            r#"<msg><op id="13">peer</op></msg>"#,
            "not xml",
        ] {
            assert_eq!(unread("peer", 100, content), None, "{content}");
        }
        let marked = AddMessage {
            content: br#"<msg><op id="13"/></msg>"#.to_vec(),
            ..message()
        };
        assert!(parse_remote_thread_unread(&marked, "self").is_some());
        for foreign in [
            AddMessage {
                from: "other".into(),
                ..marked.clone()
            },
            AddMessage {
                outgoing: false,
                ..marked.clone()
            },
            AddMessage {
                message_type: 1,
                ..marked.clone()
            },
        ] {
            assert!(parse_remote_thread_unread(&foreign, "self").is_none());
        }
        assert!(parse_remote_thread_read(&marked, "self").is_none());
    }

    #[test]
    fn opening_and_leaving_a_chat_whose_last_entry_has_no_server_id_reads_it() {
        // The form a phone was seen to send for a group, with synthetic values.
        let notice = |operation: u32| AddMessage {
            to: "room@chatroom".into(),
            peer: "room@chatroom".into(),
            content: format!(
                "<msg>\n<op id='{operation}'>\n<username>room@chatroom</username>\n\
                 <name>lastMessage</name>\n\
                 <arg>{{\"messageSvrId\":\"0\",\"MsgCreateTime\":\"1700000000123\"}}</arg>\n\
                 </op>\n</msg>"
            )
            .into_bytes(),
            ..message()
        };
        let read = Some(RemoteThreadRead {
            thread: "room@chatroom".into(),
            through_time: 100,
        });
        assert_eq!(parse_remote_thread_entry_read(&notice(2), "self"), read);
        assert_eq!(parse_remote_thread_exit_read(&notice(5), "self"), read);
        assert_eq!(parse_remote_thread_read(&notice(1), "self"), None);
        // Only a plain 0 is that form.
        for id in ["", "00", "-0", "-1", "0x0", " 0", "18446744073709551616"] {
            for operation in [2, 5] {
                let mut other = notice(operation);
                let content = String::from_utf8(other.content).unwrap();
                other.content = content
                    .replace(r#"SvrId":"0""#, &format!(r#"SvrId":"{id}""#))
                    .into_bytes();
                assert_eq!(parse_remote_thread_entry_read(&other, "self"), None, "{id}");
                assert_eq!(parse_remote_thread_exit_read(&other, "self"), None, "{id}");
            }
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
}
