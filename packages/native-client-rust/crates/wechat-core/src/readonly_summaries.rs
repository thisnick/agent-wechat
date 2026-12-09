//! Read-only parsers for VoIP call records (type `50`) and extended AppMsg
//! subtypes (`24`, `33`, `36`, `63`, `2000`, `2001`). Channels cards (`49/50`) and Group
//! Notes (`49/53`) are dispatched here and parsed in `contact_cards` and `group_notes`.
//!
//! Only display-safe fields are extracted. Private transport IDs, room keys,
//! payment identifiers, signs, URLs, and unverified upgrade copy are excluded.
//! Type `11000` (local chatlog migration unsupported placeholder) and subtype
//! `49/2003` (absent in verified builds) are intentionally not parsed.
use crate::quotes::{child, leaf};
use crate::{
    CallMedia, CallOutcome, MessageSummary, RedPacketScene, RedPacketStatus, SplitBillInvolvement,
    TransferStatus,
};

fn notice_has_url(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("//")
        || lower.contains("www.")
        || [
            "http:",
            "https:",
            "weixin:",
            "wxpay:",
            "mailto:",
            "tel:",
            "data:",
            "javascript:",
        ]
        .into_iter()
        .any(|scheme| {
            lower.match_indices(scheme).any(|(index, _)| {
                (index == 0
                    || !matches!(
                        lower.as_bytes()[index - 1],
                        b'a'..=b'z' | b'0'..=b'9' | b'+' | b'.' | b'-'
                    ))
                    && lower[index + scheme.len()..]
                        .chars()
                        .next()
                        .is_some_and(|c| !c.is_whitespace())
            })
        })
}

/// Bounded plain text for user-authored fields (allows `<3`, `->`, `//`, etc.;
/// XML is already parsed by `roxmltree` and downstream renderers never interpret HTML).
/// Values longer than `max_chars` are shortened at a char boundary instead of dropped.
fn bounded_display_text(raw: &str, max_chars: usize, allow_multiline: bool) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let has_bad_control = trimmed.chars().any(|c| {
        if allow_multiline {
            c.is_control() && !matches!(c, '\n' | '\r' | '\t')
        } else {
            c.is_control()
        }
    });
    if has_bad_control {
        return None;
    }
    if trimmed.chars().nth(max_chars).is_some() {
        let shortened: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
        return Some(format!("{}…", shortened.trim_end()));
    }
    Some(trimmed.to_owned())
}

/// Stricter filter for call-bubble wording (`VoIPBubbleMsg.msg` / `display_content`)
/// so untrusted markup or phishing links never appear inside a call pill.
fn safe_call_display_text(raw: &str, max_chars: usize) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.chars().nth(max_chars).is_some() {
        return None;
    }
    let text = bounded_display_text(trimmed, max_chars, false)?;
    if text.contains(['<', '>']) || notice_has_url(&text) {
        return None;
    }
    Some(text)
}

fn bounded_username(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 256
        || trimmed.contains(['<', '>'])
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    Some(trimmed.to_owned())
}

/// Unique namespace-free child element with `name`. Because `quotes::child` only
/// requires uniqueness on the queried tag name, unrelated duplicate siblings
/// (such as duplicate `<scenetext>` in live 49/2001) remain tolerated while
/// ambiguous duplicate target fields are rejected.
fn child_leaf(node: roxmltree::Node<'_, '_>, name: &str) -> Option<String> {
    child(node, name).and_then(leaf)
}

fn child_display(
    node: roxmltree::Node<'_, '_>,
    name: &str,
    max_chars: usize,
    allow_multiline: bool,
) -> Option<String> {
    child_leaf(node, name)
        .and_then(|value| bounded_display_text(&value, max_chars, allow_multiline))
}

fn child_call_display(node: roxmltree::Node<'_, '_>, name: &str) -> Option<String> {
    child_leaf(node, name).and_then(|value| safe_call_display_text(&value, 512))
}

fn parse_u32_text(raw: &str) -> Option<u32> {
    let trimmed = raw.trim();
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        u32::from_str_radix(hex, 16).ok()
    } else {
        trimmed.parse::<u32>().ok()
    }
}

fn parse_i32_text(raw: &str) -> Option<i32> {
    raw.trim().parse::<i32>().ok()
}

pub(crate) fn parse_xml_bounded(xml: &str, max_bytes: usize) -> Option<roxmltree::Document<'_>> {
    if xml.len() > max_bytes {
        return None;
    }
    let upper = xml.to_ascii_uppercase();
    if upper.contains("<!DOCTYPE") || upper.contains("<!ENTITY") {
        return None;
    }
    let doc = roxmltree::Document::parse_with_options(
        xml,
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
    Some(doc)
}

fn map_call_media(raw: Option<&str>) -> CallMedia {
    // Verified for type 50 XML (VoIPBubbleMsg.room_type & voipinvitemsg.invite_type):
    // 0 = video call, 1 = voice call. This differs from ConfService/iLink signaling.
    match raw.map(str::trim) {
        Some("0") => CallMedia::Video,
        Some("1") => CallMedia::Voice,
        _ => CallMedia::Unknown,
    }
}

fn map_wording_type(code: u32) -> CallOutcome {
    match code {
        0x0 | 0x1000 => CallOutcome::NotConnected,
        0x1100 => CallOutcome::UnsupportedByPeer,
        0x1200 => CallOutcome::Canceled,
        0x1201 => CallOutcome::CanceledByPeer,
        0x1300 => CallOutcome::Declined,
        0x1301 => CallOutcome::DeclinedByPeer,
        0x1400 => CallOutcome::Busy,
        0x1401 => CallOutcome::BusyPeer,
        0x1500 => CallOutcome::NotAnswered,
        0x1501 => CallOutcome::NotAnsweredByPeer,
        0x1600 => CallOutcome::AnsweredElsewhere,
        0x2000 | 0x2001 => CallOutcome::Ended,
        0x3000 => CallOutcome::DeclinedElsewhere,
        0x3001 => CallOutcome::AnsweredElsewhere,
        // The bubble shows "Duration" and the call's length.
        0x10000 => CallOutcome::Connected,
        _ => CallOutcome::Unknown,
    }
}

pub(crate) fn strip_xml_prolog(content: &str) -> &str {
    let trimmed = content.trim();
    if let Some(rest) = trimmed.strip_prefix("<?xml") {
        if let Some(end) = rest.find("?>") {
            return rest[end + 2..].trim_start();
        }
    }
    trimmed
}

fn parse_call_from_root(root: roxmltree::Node<'_, '_>) -> Option<MessageSummary> {
    if root.tag_name().namespace().is_some() {
        return None;
    }

    // Modern schema: <voipmsg type="VoIPBubbleMsg"><VoIPBubbleMsg>...</VoIPBubbleMsg></voipmsg>
    let bubble = match root.tag_name().name() {
        "VoIPBubbleMsg" => Some(root),
        "voipmsg" => child(root, "VoIPBubbleMsg"),
        "msg" => child(root, "voipmsg")
            .and_then(|v| child(v, "VoIPBubbleMsg"))
            .or_else(|| child(root, "VoIPBubbleMsg")),
        _ => None,
    };
    if let Some(bubble) = bubble {
        let media = map_call_media(child_leaf(bubble, "room_type").as_deref());
        let display_text = child_call_display(bubble, "msg");
        let outcome = child_leaf(bubble, "wording_type")
            .and_then(|raw| parse_u32_text(&raw))
            .map(map_wording_type);
        let duration_seconds = child_leaf(bubble, "duration")
            .and_then(|raw| parse_u32_text(&raw))
            .filter(|secs| *secs > 0);
        if media == CallMedia::Unknown
            && display_text.is_none()
            && outcome.is_none_or(|value| value == CallOutcome::Unknown)
            && duration_seconds.is_none()
        {
            return None;
        }
        return Some(MessageSummary::Call {
            media,
            display_text,
            outcome,
            duration_seconds,
        });
    }

    // Legacy/local triple: <voipinvitemsg>, <voipextinfo>, <voiplocalinfo>
    let invite = match root.tag_name().name() {
        "voipinvitemsg" => Some(root),
        "msg" | "_voip_root" => child(root, "voipinvitemsg"),
        _ => None,
    };
    let local = match root.tag_name().name() {
        "voiplocalinfo" => Some(root),
        "msg" | "_voip_root" => child(root, "voiplocalinfo"),
        _ => None,
    };
    if invite.is_none() && local.is_none() {
        return None;
    }

    let media = invite
        .and_then(|node| child_leaf(node, "invite_type").or_else(|| child_leaf(node, "invitetype")))
        .as_deref()
        .map(|raw| map_call_media(Some(raw)))
        .unwrap_or(CallMedia::Unknown);
    let display_text = local.and_then(|node| {
        child_call_display(node, "display_content")
            .or_else(|| child_call_display(node, "diaplay_content"))
    });
    let outcome = local
        .and_then(|node| child_leaf(node, "wording_type"))
        .and_then(|raw| parse_u32_text(&raw))
        .map(map_wording_type);
    let duration_seconds = local
        .and_then(|node| child_leaf(node, "duration"))
        .and_then(|raw| parse_u32_text(&raw))
        .filter(|secs| *secs > 0);

    if media == CallMedia::Unknown
        && display_text.is_none()
        && outcome.is_none_or(|value| value == CallOutcome::Unknown)
        && duration_seconds.is_none()
    {
        return None;
    }
    Some(MessageSummary::Call {
        media,
        display_text,
        outcome,
        duration_seconds,
    })
}

pub(crate) fn parse_call_message(kind: i64, content: &str) -> Option<MessageSummary> {
    if kind != 50 || content.len() > 64 * 1024 {
        return None;
    }
    let trimmed = content.trim();
    if !trimmed.starts_with('<') {
        return None;
    }
    if let Some(doc) = parse_xml_bounded(trimmed, 64 * 1024) {
        return parse_call_from_root(doc.root_element());
    }
    // Legacy/local call records serialize sibling <voipinvitemsg>, <voipextinfo>,
    // and <voiplocalinfo> elements without an enclosing root tag.
    let body = strip_xml_prolog(trimmed);
    if !(body.starts_with("<voipinvitemsg")
        || body.starts_with("<voipextinfo")
        || body.starts_with("<voiplocalinfo"))
    {
        return None;
    }
    let wrapped = format!("<_voip_root>{body}</_voip_root>");
    let doc = parse_xml_bounded(&wrapped, 64 * 1024 + 32)?;
    parse_call_from_root(doc.root_element())
}

fn parse_note_recordinfo(app: roxmltree::Node<'_, '_>) -> (Option<String>, Option<String>) {
    fn from_record(record: roxmltree::Node<'_, '_>) -> (Option<String>, Option<String>) {
        if record.tag_name().name() != "recordinfo" || record.tag_name().namespace().is_some() {
            return (None, None);
        }
        (
            child_display(record, "title", 512, false),
            child_display(record, "desc", 1024, true),
        )
    }

    let Some(record_item) = child(app, "recorditem") else {
        return (None, None);
    };
    if let Some(record) = child(record_item, "recordinfo") {
        return from_record(record);
    }
    let Some(xml) = leaf(record_item) else {
        return (None, None);
    };
    if xml.len() > 128 * 1024 {
        return (None, None);
    }
    let Some(doc) = parse_xml_bounded(xml.trim(), 128 * 1024) else {
        return (None, None);
    };
    from_record(doc.root_element())
}

fn parse_note_summary(app: roxmltree::Node<'_, '_>, title: Option<&str>) -> Option<MessageSummary> {
    let outer_title = title.and_then(|value| bounded_display_text(value, 512, false));
    let outer_des = child_display(app, "des", 1024, true);
    let (inner_title, inner_desc) = if outer_title.is_none() || outer_des.is_none() {
        parse_note_recordinfo(app)
    } else {
        (None, None)
    };
    let title = outer_title.or(inner_title);
    let excerpt = outer_des
        .or(inner_desc)
        .filter(|value| Some(value.as_str()) != title.as_deref());
    if title.is_none() && excerpt.is_none() {
        return None;
    }
    Some(MessageSummary::Note { title, excerpt })
}

fn parse_mini_program_summary(
    app: roxmltree::Node<'_, '_>,
    subtype: i32,
    title: Option<&str>,
) -> Option<MessageSummary> {
    let weapp = child(app, "weappinfo")?;
    let app_name = child_display(app, "sourcedisplayname", 256, false)
        .or_else(|| child_display(weapp, "sourcedisplayname", 256, false));
    let title = title.and_then(|value| bounded_display_text(value, 512, false));
    let description = child_display(app, "des", 1024, true).filter(|value| {
        Some(value.as_str()) != title.as_deref() && Some(value.as_str()) != app_name.as_deref()
    });
    if title.is_none() && description.is_none() && app_name.is_none() {
        return None;
    }
    let weapp_type = child_leaf(weapp, "type").and_then(|raw| parse_i32_text(&raw));
    let is_profile_card = subtype == 33 && weapp_type == Some(1);
    Some(MessageSummary::MiniProgram {
        title,
        description,
        app_name,
        is_profile_card,
    })
}

fn parse_channels_live_summary(app: roxmltree::Node<'_, '_>) -> Option<MessageSummary> {
    let live = child(app, "finderLive")?;
    let host_name = child_display(live, "nickname", 256, false)
        .or_else(|| child_display(live, "bizNickname", 256, false));
    let title = child_display(live, "desc", 512, false);
    if host_name.is_none() && title.is_none() {
        return None;
    }
    Some(MessageSummary::ChannelsLive {
        title,
        host_name,
        live_status: None,
    })
}

fn parse_transfer_summary(app: roxmltree::Node<'_, '_>, is_group: bool) -> Option<MessageSummary> {
    let pay = child(app, "wcpayinfo")?;
    let status = match child_leaf(pay, "paysubtype").and_then(|raw| parse_i32_text(&raw)) {
        Some(0 | 1) => TransferStatus::Pending,
        Some(7) => TransferStatus::PendingDelayed,
        Some(2) => TransferStatus::Expired,
        Some(3) => TransferStatus::Accepted,
        Some(4) => TransferStatus::Rejected,
        Some(5) => TransferStatus::AcceptedDelayed,
        _ => TransferStatus::Unknown,
    };
    let amount_text = child_display(pay, "feedesc", 128, false);
    let memo = child_display(pay, "pay_memo", 512, true);
    if status == TransferStatus::Unknown && amount_text.is_none() && memo.is_none() {
        return None;
    }
    let payer_id = child_leaf(pay, "payer_username").and_then(|raw| bounded_username(&raw));
    let recipient_id = child_leaf(pay, "exclusive_recv_username")
        .and_then(|raw| bounded_username(&raw))
        .or_else(|| child_leaf(pay, "receiver_username").and_then(|raw| bounded_username(&raw)));
    Some(MessageSummary::Transfer {
        status,
        amount_text,
        memo,
        is_group,
        payer_id,
        recipient_id,
    })
}

fn payer_list_contains(list: &str, own: &str) -> (bool, bool) {
    let mut saw_any = false;
    for entry in list.split([',', ';', '\n']) {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        saw_any = true;
        let candidate = entry.split(':').next().unwrap_or(entry).trim();
        if candidate == own {
            return (true, true);
        }
    }
    (saw_any, false)
}

fn parse_split_bill_summary(
    app: roxmltree::Node<'_, '_>,
    pay: roxmltree::Node<'_, '_>,
    title: Option<&str>,
    own: Option<&str>,
    outgoing: Option<bool>,
) -> MessageSummary {
    let (primary_title, fallback_title) = if outgoing == Some(true) {
        ("sendertitle", "receivertitle")
    } else {
        ("receivertitle", "sendertitle")
    };
    let title = child_display(pay, primary_title, 512, false)
        .or_else(|| child_display(pay, fallback_title, 512, false))
        .or_else(|| title.and_then(|value| bounded_display_text(value, 512, false)));

    let involvement = if outgoing == Some(true) {
        SplitBillInvolvement::Creator
    } else if let (Some(own_id), Some(newaa)) =
        (own, child(pay, "newaa").or_else(|| child(app, "newaa")))
    {
        let mut saw_list = false;
        let mut is_payer = false;
        for field in ["payerlist", "customize_payerlist"] {
            if let Some(raw) = child_leaf(newaa, field) {
                let (has_entries, matched) = payer_list_contains(&raw, own_id);
                saw_list |= has_entries;
                is_payer |= matched;
            }
        }
        if is_payer {
            SplitBillInvolvement::Payer
        } else if saw_list {
            SplitBillInvolvement::NotInvolved
        } else {
            SplitBillInvolvement::Unknown
        }
    } else {
        SplitBillInvolvement::Unknown
    };

    MessageSummary::SplitBill { title, involvement }
}

fn parse_red_packet_or_split_bill_summary(
    app: roxmltree::Node<'_, '_>,
    title: Option<&str>,
    own: Option<&str>,
    outgoing: Option<bool>,
) -> Option<MessageSummary> {
    let pay = child(app, "wcpayinfo")?;
    let scene_id = child_leaf(pay, "sceneid").and_then(|raw| parse_i32_text(&raw));
    if scene_id == Some(1001) {
        return Some(parse_split_bill_summary(app, pay, title, own, outgoing));
    }

    let scene = match scene_id {
        Some(1002) => RedPacketScene::Ordinary,
        Some(1003..=1005) => RedPacketScene::Enterprise,
        _ => RedPacketScene::Other,
    };
    let (primary_title, fallback_title, primary_des, fallback_des) = if outgoing == Some(true) {
        ("sendertitle", "receivertitle", "senderdes", "receiverdes")
    } else {
        ("receivertitle", "sendertitle", "receiverdes", "senderdes")
    };
    let greeting = child_display(pay, primary_title, 512, false)
        .or_else(|| child_display(pay, fallback_title, 512, false));
    let description = child_display(pay, primary_des, 512, false)
        .or_else(|| child_display(pay, fallback_des, 512, false))
        .filter(|value| Some(value.as_str()) != greeting.as_deref());
    let recipient_id =
        child_leaf(pay, "exclusive_recv_username").and_then(|raw| bounded_username(&raw));

    if scene_id.is_none() && greeting.is_none() && description.is_none() {
        return None;
    }
    Some(MessageSummary::RedPacket {
        scene,
        status: RedPacketStatus::Unknown,
        greeting,
        description,
        recipient_id,
    })
}

pub(crate) fn is_supported_quoted_subtype(subtype: i32) -> bool {
    matches!(subtype, 24 | 33 | 36 | 63 | 2000 | 2001)
        || subtype == crate::contact_cards::CHANNELS_CARD_SUBTYPE
        || subtype == crate::group_notes::SUBTYPE
}

/// `content` is the message XML that `app` was parsed from; the Channels card reader in
/// `wechat-protocol` reads it again rather than taking a `roxmltree` node.
pub(crate) fn parse_extended_app_message(
    content: &str,
    app: roxmltree::Node<'_, '_>,
    subtype: i32,
    title: Option<&str>,
    own: Option<&str>,
    outgoing: Option<bool>,
    is_group: bool,
) -> Option<MessageSummary> {
    match subtype {
        24 => parse_note_summary(app, title),
        33 | 36 => parse_mini_program_summary(app, subtype, title),
        crate::contact_cards::CHANNELS_CARD_SUBTYPE => {
            crate::contact_cards::parse_channels_card(content).map(|card| card.summary)
        }
        crate::group_notes::SUBTYPE => crate::group_notes::parse(app, title),
        63 => parse_channels_live_summary(app),
        2000 => parse_transfer_summary(app, is_group),
        2001 => parse_red_packet_or_split_bill_summary(app, title, own, outgoing),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn fixture_message(
        message_type: i64,
        local_type: &str,
        peer: &str,
        sender: &str,
        outgoing: bool,
        content: &str,
    ) -> wechat_profile::Message {
        wechat_profile::Message {
            id: wechat_profile::SourceMessageId {
                database: "message/message_0.db".into(),
                table: "Msg_synthetic".into(),
                local_id: "1".into(),
            },
            server_message_id: Some("200".into()),
            server_id_signed: None,
            peer: Some(peer.into()),
            sender: Some(sender.into()),
            outgoing: Some(outgoing),
            message_type,
            local_type: local_type.into(),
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
    fn parses_modern_voip_bubble_xml_with_verified_media_mapping_and_redacts_secrets() {
        let video = parse_call_message(
            50,
            "<?xml version=\"1.0\"?><voipmsg type=\"VoIPBubbleMsg\"><VoIPBubbleMsg><msg>Duration 02:14</msg><room_type>0</room_type><duration>134</duration><roomid>secret-room</roomid><roomkey>secret-key</roomkey><inviteid64>9999</inviteid64></VoIPBubbleMsg></voipmsg>",
        )
        .unwrap();
        assert_eq!(
            video,
            MessageSummary::Call {
                media: CallMedia::Video,
                display_text: Some("Duration 02:14".into()),
                outcome: None,
                duration_seconds: Some(134),
            }
        );
        let serialized = serde_json::to_string(&video).unwrap();
        assert!(!serialized.contains("secret-room"));
        assert!(!serialized.contains("secret-key"));
        assert!(!serialized.contains("9999"));

        let voice = parse_call_message(
            50,
            "<voipmsg type=\"VoIPBubbleMsg\"><VoIPBubbleMsg><room_type>1</room_type><msg>Canceled</msg></VoIPBubbleMsg></voipmsg>",
        )
        .unwrap();
        assert_eq!(
            voice,
            MessageSummary::Call {
                media: CallMedia::Voice,
                display_text: Some("Canceled".into()),
                outcome: None,
                duration_seconds: None,
            }
        );

        // room_type=2 is NOT voice in type 50 XML (unlike signaling).
        let unknown_media = parse_call_message(
            50,
            "<voipmsg type=\"VoIPBubbleMsg\"><VoIPBubbleMsg><room_type>2</room_type><msg>Call ended</msg></VoIPBubbleMsg></voipmsg>",
        )
        .unwrap();
        assert_eq!(
            unknown_media,
            MessageSummary::Call {
                media: CallMedia::Unknown,
                display_text: Some("Call ended".into()),
                outcome: None,
                duration_seconds: None,
            }
        );

        // Unverified plaintext tokens, roomid-only XML, URL wording, and unrecognized wording_type alone must not parse.
        assert!(parse_call_message(50, "voip_content_video").is_none());
        assert!(parse_call_message(50, "<voipmsg><roomid>private</roomid></voipmsg>").is_none());
        assert!(parse_call_message(
            50,
            "<voipmsg type=\"VoIPBubbleMsg\"><VoIPBubbleMsg><msg>https://example.invalid/phish</msg></VoIPBubbleMsg></voipmsg>"
        )
        .is_none());
        assert!(parse_call_message(
            50,
            "<voipmsg type=\"VoIPBubbleMsg\"><VoIPBubbleMsg><wording_type>999999</wording_type></VoIPBubbleMsg></voipmsg>"
        )
        .is_none());
    }

    #[test]
    fn parses_legacy_voip_triple_including_wording_types_and_typo_fallback() {
        let legacy = "<voipinvitemsg><roomid>111</roomid><key>222</key><status>2</status><invite_type>1</invite_type></voipinvitemsg><voipextinfo><recvtime>1700000000</recvtime></voipextinfo><voiplocalinfo><wording_type>4609</wording_type><duration>0</duration><diaplay_content>Call canceled by other user</diaplay_content></voiplocalinfo>";
        let parsed = parse_call_message(50, legacy).unwrap();
        assert_eq!(
            parsed,
            MessageSummary::Call {
                media: CallMedia::Voice,
                display_text: Some("Call canceled by other user".into()),
                outcome: Some(CallOutcome::CanceledByPeer),
                duration_seconds: None,
            }
        );

        for (code, expected) in [
            (0x0, CallOutcome::NotConnected),
            (0x1000, CallOutcome::NotConnected),
            (0x1100, CallOutcome::UnsupportedByPeer),
            (0x1200, CallOutcome::Canceled),
            (0x1201, CallOutcome::CanceledByPeer),
            (0x1300, CallOutcome::Declined),
            (0x1301, CallOutcome::DeclinedByPeer),
            (0x1400, CallOutcome::Busy),
            (0x1401, CallOutcome::BusyPeer),
            (0x1500, CallOutcome::NotAnswered),
            (0x1501, CallOutcome::NotAnsweredByPeer),
            (0x1600, CallOutcome::AnsweredElsewhere),
            (0x2000, CallOutcome::Ended),
            (0x3000, CallOutcome::DeclinedElsewhere),
            (0x3001, CallOutcome::AnsweredElsewhere),
            (0x10000, CallOutcome::Connected),
        ] {
            let xml = format!(
                "<voipinvitemsg><invitetype>0</invitetype></voipinvitemsg><voiplocalinfo><wording_type>{code}</wording_type><duration>45</duration></voiplocalinfo>"
            );
            let summary = parse_call_message(50, &xml).unwrap();
            assert_eq!(
                summary,
                MessageSummary::Call {
                    media: CallMedia::Video,
                    display_text: None,
                    outcome: Some(expected),
                    duration_seconds: Some(45),
                }
            );
        }
    }

    #[test]
    fn parses_note_mini_program_and_channels_live_without_leaking_urls_or_ids() {
        let note_xml = " \n<?xml version=\"1.0\"?><msg><appmsg><type>24</type><title>Packing list</title><des>Passport -&gt; charger</des></appmsg></msg>";
        let note = crate::quotes::app_message(note_xml).unwrap();
        assert_eq!(
            note.summary,
            Some(MessageSummary::Note {
                title: Some("Packing list".into()),
                excerpt: Some("Passport -> charger".into()),
            })
        );
        assert_eq!(
            note.text.as_deref(),
            Some("[Note]\nPacking list\nPassport -> charger")
        );

        let nested_note_xml = "<msg><appmsg><type>24</type><recorditem><![CDATA[<recordinfo><title>Saved note</title><desc>Line one</desc></recordinfo>]]></recorditem></appmsg></msg>";
        let nested_note = crate::quotes::app_message(nested_note_xml).unwrap();
        assert_eq!(
            nested_note.summary,
            Some(MessageSummary::Note {
                title: Some("Saved note".into()),
                excerpt: Some("Line one".into()),
            })
        );

        // Long one-paragraph notes are shortened rather than dropped as unsupported.
        let long_title = "a".repeat(700);
        let long_desc = "b".repeat(1500);
        let long_note = crate::quotes::app_message(&format!(
            "<msg><appmsg><type>24</type><title>{long_title}</title><des>{long_desc}</des></appmsg></msg>"
        ))
        .unwrap();
        match long_note.summary {
            Some(MessageSummary::Note {
                title: Some(t),
                excerpt: Some(e),
            }) => {
                assert_eq!(t.chars().count(), 512);
                assert!(t.ends_with('…'));
                assert_eq!(e.chars().count(), 1024);
                assert!(e.ends_with('…'));
            }
            other => panic!("expected shortened note summary, got {other:?}"),
        }

        let mp_share = crate::quotes::app_message(
            "<?xml version=\"1.0\"?><msg><appmsg><type>33</type><title>C++ // Rust</title><des>Group order</des><url>https://mp.weixin.qq.com/upgrade</url><sourcedisplayname>Coffee Express</sourcedisplayname><weappinfo><type>2</type><appid>wx1234</appid><pagepath>pages/index</pagepath></weappinfo></appmsg></msg>",
        )
        .unwrap();
        assert_eq!(
            mp_share.summary,
            Some(MessageSummary::MiniProgram {
                title: Some("C++ // Rust".into()),
                description: Some("Group order".into()),
                app_name: Some("Coffee Express".into()),
                is_profile_card: false,
            })
        );
        let mp_json = serde_json::to_string(&mp_share.summary).unwrap();
        assert!(!mp_json.contains("wx1234"));
        assert!(!mp_json.contains("pages/index"));
        assert!(!mp_json.contains("mp.weixin.qq.com"));

        // Subtype 33/36 without <weappinfo> must not surface outer upgrade copy.
        let mp_stub = crate::quotes::app_message(
            "<msg><appmsg><type>33</type><title>Upgrade your WeChat</title></appmsg></msg>",
        )
        .unwrap();
        assert!(mp_stub.summary.is_none());

        let mp_profile = crate::quotes::app_message(
            "<msg><appmsg><type>33</type><title>Coffee Express</title><sourcedisplayname>Coffee Express</sourcedisplayname><weappinfo><type>1</type></weappinfo></appmsg></msg>",
        )
        .unwrap();
        assert!(matches!(
            mp_profile.summary,
            Some(MessageSummary::MiniProgram {
                is_profile_card: true,
                ..
            })
        ));

        let live = crate::quotes::app_message(
            "<msg><appmsg><type>63</type><title>Upgrade copy</title><finderLive><nickname>Studio Live</nickname><desc>Evening set</desc><finderLiveID>98765</finderLiveID><webUrl>https://example.invalid/live</webUrl></finderLive></appmsg></msg>",
        )
        .unwrap();
        assert_eq!(
            live.summary,
            Some(MessageSummary::ChannelsLive {
                title: Some("Evening set".into()),
                host_name: Some("Studio Live".into()),
                live_status: None,
            })
        );
        let live_json = serde_json::to_string(&live.summary).unwrap();
        assert!(!live_json.contains("98765"));
        assert!(!live_json.contains("example.invalid"));

        // Subtype 63 without <finderLive> must not leak outer upgrade <title>.
        let live_stub = crate::quotes::app_message(
            "<msg><appmsg><type>63</type><title>Upgrade copy</title></appmsg></msg>",
        )
        .unwrap();
        assert!(live_stub.summary.is_none());
    }

    #[test]
    fn parses_transfers_across_statuses_and_rejects_duplicate_target_fields() {
        for (paysubtype, expected) in [
            (0, TransferStatus::Pending),
            (1, TransferStatus::Pending),
            (2, TransferStatus::Expired),
            (3, TransferStatus::Accepted),
            (4, TransferStatus::Rejected),
            (5, TransferStatus::AcceptedDelayed),
            (7, TransferStatus::PendingDelayed),
            (99, TransferStatus::Unknown),
        ] {
            let xml = format!(
                "<?xml version=\"1.0\"?><msg><appmsg><type>2000</type><title>WeChat Transfer</title><des>Upgrade your WeChat version</des><url>https://example.invalid/upgrade</url><wcpayinfo><paysubtype>{paysubtype}</paysubtype><feedesc><![CDATA[￥0.01]]></feedesc><transcationid><![CDATA[tx_secret]]></transcationid><transferid><![CDATA[tr_secret]]></transferid><pay_memo><![CDATA[Dinner -> split]]></pay_memo><payer_username></payer_username><receiver_username><![CDATA[wxid_recv]]></receiver_username></wcpayinfo></appmsg></msg>"
            );
            let app = crate::quotes::app_message_with_context(
                &xml,
                Some("wxid_self"),
                Some(false),
                false,
            )
            .unwrap();
            assert_eq!(
                app.summary,
                Some(MessageSummary::Transfer {
                    status: expected,
                    amount_text: Some("￥0.01".into()),
                    memo: Some("Dinner -> split".into()),
                    is_group: false,
                    payer_id: None,
                    recipient_id: Some("wxid_recv".into()),
                })
            );
            let serialized = serde_json::to_string(&app.summary).unwrap();
            assert!(!serialized.contains("tx_secret"));
            assert!(!serialized.contains("tr_secret"));
            assert!(!serialized.contains("Upgrade"));
        }

        // Duplicate target fields (e.g. ambiguous paysubtype) are not silently picked.
        let dup_xml = "<msg><appmsg><type>2000</type><wcpayinfo><paysubtype>1</paysubtype><paysubtype>3</paysubtype><feedesc>￥0.01</feedesc></wcpayinfo></appmsg></msg>";
        let dup = crate::quotes::app_message(dup_xml).unwrap();
        assert!(matches!(
            dup.summary,
            Some(MessageSummary::Transfer {
                status: TransferStatus::Unknown,
                ..
            })
        ));
    }

    #[test]
    fn parses_red_packets_with_duplicate_scenetext_and_split_bills() {
        let red_packet_xml = "<?xml version=\"1.0\"?><msg><appmsg><type><![CDATA[2001]]></type><title><![CDATA[WeChat Red Packet]]></title><wcpayinfo><url><![CDATA[https://wxpay.example.invalid/open?sign=secret]]></url><sceneid><![CDATA[1002]]></sceneid><scenetext><![CDATA[WeChat Red Packet]]></scenetext><scenetext>WeChat Red Packet</scenetext><sendertitle><![CDATA[Sender <3]]></sendertitle><receivertitle><![CDATA[Best wishes <3]]></receivertitle><senderdes><![CDATA[View Red Packet]]></senderdes><receiverdes><![CDATA[Open Red Packet]]></receiverdes><nativeurl><![CDATA[wxpay://c2cbizmessagehandler/hongbao/receivehongbao?sign=secret]]></nativeurl><paymsgid><![CDATA[pay_secret]]></paymsgid></wcpayinfo></appmsg></msg>";
        let incoming = crate::quotes::app_message_with_context(
            red_packet_xml,
            Some("wxid_self"),
            Some(false),
            false,
        )
        .unwrap();
        assert_eq!(
            incoming.summary,
            Some(MessageSummary::RedPacket {
                scene: RedPacketScene::Ordinary,
                status: RedPacketStatus::Unknown,
                greeting: Some("Best wishes <3".into()),
                description: Some("Open Red Packet".into()),
                recipient_id: None,
            })
        );
        let serialized = serde_json::to_string(&incoming.summary).unwrap();
        assert!(!serialized.contains("pay_secret"));
        assert!(!serialized.contains("sign=secret"));

        let outgoing = crate::quotes::app_message_with_context(
            red_packet_xml,
            Some("wxid_self"),
            Some(true),
            false,
        )
        .unwrap();
        assert!(matches!(
            outgoing.summary,
            Some(MessageSummary::RedPacket {
                greeting: Some(ref g),
                ..
            }) if g == "Sender <3"
        ));

        let split_bill_xml = "<msg><appmsg><type>2001</type><title>Team dinner</title><wcpayinfo><sceneid>1001</sceneid><sendertitle>Dinner (creator)</sendertitle><receivertitle>Team dinner</receivertitle><newaa><payerlist>wxid_alice,wxid_self</payerlist></newaa></wcpayinfo></appmsg></msg>";
        let payer = crate::quotes::app_message_with_context(
            split_bill_xml,
            Some("wxid_self"),
            Some(false),
            true,
        )
        .unwrap();
        assert_eq!(
            payer.summary,
            Some(MessageSummary::SplitBill {
                title: Some("Team dinner".into()),
                involvement: SplitBillInvolvement::Payer,
            })
        );

        let not_involved = crate::quotes::app_message_with_context(
            split_bill_xml,
            Some("wxid_other"),
            Some(false),
            true,
        )
        .unwrap();
        assert_eq!(
            not_involved.summary,
            Some(MessageSummary::SplitBill {
                title: Some("Team dinner".into()),
                involvement: SplitBillInvolvement::NotInvolved,
            })
        );

        let creator = crate::quotes::app_message_with_context(
            split_bill_xml,
            Some("wxid_other"),
            Some(true),
            true,
        )
        .unwrap();
        assert_eq!(
            creator.summary,
            Some(MessageSummary::SplitBill {
                title: Some("Dinner (creator)".into()),
                involvement: SplitBillInvolvement::Creator,
            })
        );
    }

    #[test]
    fn type_11000_and_subtype_2003_stay_unsupported_and_subtype_checks_hold() {
        let migration_placeholder =
            fixture_message(11000, "11000", "peer", "peer", false, "Unsupported notice");
        let normalized_11000 = crate::profile::normalized_message(
            "acct",
            migration_placeholder,
            Some("wxid_self"),
            "gen1",
        )
        .unwrap();
        assert_eq!(normalized_11000["body"], Value::Null);
        assert!(normalized_11000.get("summary").is_none());

        let xml_2003 = "<msg><appmsg><type>2003</type><title>Legacy</title><wcpayinfo><sendertitle>Greeting</sendertitle></wcpayinfo></appmsg></msg>";
        let app_2003 = crate::quotes::app_message(xml_2003).unwrap();
        assert!(app_2003.summary.is_none());
        assert!(app_2003.text.is_none());

        // Mismatched stored local_type high-32 subtype must not produce a summary or body.
        let transfer_xml = "<msg><appmsg><type>2000</type><wcpayinfo><paysubtype>1</paysubtype><feedesc>￥0.01</feedesc></wcpayinfo></appmsg></msg>";
        let mismatched = fixture_message(
            49,
            &((2001u64 << 32) | 49).to_string(),
            "peer",
            "peer",
            false,
            transfer_xml,
        );
        let normalized_bad =
            crate::profile::normalized_message("acct", mismatched, Some("wxid_self"), "gen1")
                .unwrap();
        assert_eq!(normalized_bad["appMessageType"], 2001);
        assert_eq!(normalized_bad["body"], Value::Null);
        assert!(normalized_bad.get("summary").is_none());
    }

    #[test]
    fn quotes_embed_summaries_for_supported_app_subtypes_and_reject_calls() {
        let quoted_transfer = crate::quotes::app_message(
            "<msg><appmsg><type>57</type><title>Got it</title><refermsg><type>49</type><svrid>500</svrid><fromusr>room@chatroom</fromusr><chatusr>wxid_peer</chatusr><content>&lt;msg&gt;&lt;appmsg&gt;&lt;type&gt;2000&lt;/type&gt;&lt;wcpayinfo&gt;&lt;paysubtype&gt;1&lt;/paysubtype&gt;&lt;feedesc&gt;￥0.01&lt;/feedesc&gt;&lt;/wcpayinfo&gt;&lt;/appmsg&gt;&lt;/msg&gt;</content></refermsg></appmsg></msg>",
        )
        .unwrap();
        let embedded = crate::quotes::embedded_quote(&quoted_transfer, Some("wxid_self")).unwrap();
        assert_eq!(embedded["state"], "embedded");
        assert_eq!(embedded["embeddedText"], "[Transfer]\n￥0.01 · Pending");
        assert_eq!(embedded["embeddedSummary"]["kind"], "transfer");
        assert_eq!(embedded["embeddedSummary"]["status"], "pending");
        assert_eq!(embedded["embeddedSummary"]["isGroup"], json!(true));

        let quoted_call = crate::quotes::app_message(
            "<msg><appmsg><type>57</type><title>Reply</title><refermsg><type>50</type><svrid>501</svrid><fromusr>peer</fromusr><content>&lt;voipmsg type=&quot;VoIPBubbleMsg&quot;&gt;&lt;VoIPBubbleMsg&gt;&lt;room_type&gt;0&lt;/room_type&gt;&lt;msg&gt;Canceled&lt;/msg&gt;&lt;/VoIPBubbleMsg&gt;&lt;/voipmsg&gt;</content></refermsg></appmsg></msg>",
        )
        .unwrap();
        let unsupported = crate::quotes::embedded_quote(&quoted_call, Some("wxid_self")).unwrap();
        assert_eq!(unsupported["state"], "unsupported");
        assert!(unsupported.get("embeddedSummary").is_none());
    }
}
