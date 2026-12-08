//! Strict offline decoding of a supported subset of call system messages.
//!
//! This does not admit an invitation or deliver it to a controller. The caller
//! must separately verify account/recipient identity, fresh receipt admission,
//! current room/attempt and notification ordering. Even successful decoding does
//! not complete an official profile projection or advance its cursor. Retain
//! the original message for unknown effects, whether this returns None or Err.

use crate::{
    calls::{
        incoming::{CarrierKind, ConferenceNotification, NotificationCarrier, NotificationPayload},
        signaling::MAX_SIGNALING_BYTES,
    },
    wire::AddMessage,
};
use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};

/// Top-level call system message family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum NotificationFamily {
    /// `<sysmsg type="ilinkvoip">` notification.
    ILinkVoip,
    /// `<sysmsg type="voipmt">` notification.
    VoipMt,
}

/// All three protobuf layers remain available; unknown fields are not discarded.
/// No audio/video interpretation or account/call authority is inferred here.
#[non_exhaustive]
pub struct DecodedCallControl {
    /// Group transport prefix, without granting caller or membership authority.
    pub source_sender: Option<String>,
    /// Matched system-message family (`ilinkvoip` or `voipmt`).
    pub family: NotificationFamily,
    /// Outer notification carrier layer.
    pub carrier: NotificationCarrier,
    /// Conference notification routing layer.
    pub conference: ConferenceNotification,
    /// Inner signaling payload layer.
    pub payload: NotificationPayload,
}

/// Decode a type-10002 call control, leaving type-50 history and every runtime
/// effect to their separate owners. Unknown XML children fail closed, rather
/// than treating a known child as proof the whole control has been handled.
pub fn decode_system_control(message: &AddMessage) -> Result<Option<DecodedCallControl>> {
    if message.message_type != 10002 {
        return Ok(None);
    }
    ensure!(
        message.content.len() <= MAX_SIGNALING_BYTES,
        "Call XML too large"
    );
    let content = std::str::from_utf8(&message.content)?;
    let (source_sender, xml) = if message.from.ends_with("@chatroom") {
        let (sender, xml) = content
            .split_once(":\n")
            .context("Missing group call sender prefix")?;
        ensure!(
            !sender.is_empty()
                && sender.len() <= 128
                && !sender.ends_with("@chatroom")
                && !sender
                    .chars()
                    .any(|character| character.is_control() || character == ':'),
            "Invalid group call sender prefix"
        );
        (Some(sender.to_owned()), xml)
    } else {
        (None, content)
    };
    let document = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 128,
            ..Default::default()
        },
    )?;
    ensure!(
        document.descendants().all(|node| {
            (!node.is_element()
                || (node.tag_name().namespace().is_none() && node.namespaces().len() == 0))
                && node
                    .attributes()
                    .all(|attribute| attribute.namespace().is_none())
                && !node.is_comment()
                && !node.is_pi()
        }),
        "Unsupported call XML shape"
    );
    let root = document.root_element();
    if !ordinary(root, "sysmsg") {
        return Ok(None);
    }
    let family = match root.attribute("type") {
        Some("ilinkvoip") => NotificationFamily::ILinkVoip,
        Some("voipmt") => NotificationFamily::VoipMt,
        _ => return Ok(None),
    };
    ensure!(
        root.attributes().len() == 1,
        "Unsupported call root attributes"
    );
    let container = only_element(root)?;
    ensure!(
        ordinary(container, "voipmt") && container.attributes().len() == 0,
        "Unsupported call container"
    );
    let leaf = only_element(container)?;
    ensure!(
        leaf.attributes().len() == 0 && leaf.children().all(|node| node.is_text()),
        "Unsupported call leaf"
    );
    let kind = match (family, leaf.tag_name().name()) {
        (_, "invite") => CarrierKind::Invite,
        (NotificationFamily::ILinkVoip, "cancel")
        | (NotificationFamily::VoipMt, "cancelinvite") => CarrierKind::Cancel,
        _ => anyhow::bail!("Unsupported call control child"),
    };
    let text: String = leaf.children().filter_map(|node| node.text()).collect();
    let raw = decode_base64(&text)?;
    let carrier = NotificationCarrier::decode(kind, &raw)?;
    let conference = carrier.conference_notification()?;
    let payload = conference.payload()?;
    Ok(Some(DecodedCallControl {
        source_sender,
        family,
        carrier,
        conference,
        payload,
    }))
}

fn ordinary(node: roxmltree::Node<'_, '_>, name: &str) -> bool {
    node.tag_name().name() == name && node.tag_name().namespace().is_none()
}

fn only_element<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
) -> Result<roxmltree::Node<'a, 'input>> {
    let mut selected = None;
    for child in node.children() {
        if child.is_element() {
            ensure!(selected.is_none(), "Ambiguous call XML children");
            selected = Some(child);
        } else {
            ensure!(
                child.is_text() && child.text().is_some_and(|text| text.trim().is_empty()),
                "Unsupported call XML content"
            );
        }
    }
    selected.context("Missing call XML child")
}

fn decode_base64(text: &str) -> Result<Vec<u8>> {
    ensure!(
        !text.is_empty() && text.len() <= MAX_SIGNALING_BYTES,
        "Invalid call carrier size"
    );
    // Standard padded alphabet. Whitespace/URL-safe forms are not normalized.
    Ok(STANDARD.decode(text)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protobuf as p;

    fn message(kind: i32, xml: &str) -> AddMessage {
        AddMessage {
            from: "synthetic-peer".into(),
            to: "synthetic-self".into(),
            peer: "synthetic-peer".into(),
            sender_id: None,
            outgoing: false,
            server_message_id: Some("123".into()),
            numbered1: 0,
            message_type: kind,
            content: xml.as_bytes().to_vec(),
            content_text: None,
            numbered6: 0,
            numbered7: 0,
            inline_data: vec![],
            created_at: 100,
            msgsource: None,
            opaque11: None,
            numbered13: None,
            server_sequence: None,
            raw: vec![],
        }
    }

    fn carrier(invite: bool) -> Vec<u8> {
        let inner = p::message(&[
            p::uint(1, 42),
            p::uint(2, 43),
            p::uint(3, 7),
            p::uint(4, 2),
            p::uint(99, 1),
        ])
        .unwrap();
        let third = p::message(&[
            p::uint(1, if invite { 2 } else { 3 }),
            p::bytes(2, &inner),
            p::bytes(90, b"future"),
        ])
        .unwrap();
        p::message(&[p::bytes(if invite { 6 } else { 2 }, &third), p::uint(88, 9)]).unwrap()
    }

    fn xml(family: &str, child: &str, raw: &[u8]) -> String {
        format!(
            "<sysmsg type='{family}'><voipmt><{child}>{}</{child}></voipmt></sysmsg>",
            STANDARD.encode(raw)
        )
    }

    /// Invite carrier written by hand from the protobuf wire rules, not by `p::message`:
    /// field 6 (bytes) holding {1: 2, 2: {1: 42, 2: 43, 3: 7, 4: 2, 99: 1}, 90: "future"},
    /// then field 88 = 9.
    const HAND_ENCODED_INVITE: &[u8] = &[
        0x32, 0x18, 0x08, 0x02, 0x12, 0x0b, 0x08, 0x2a, 0x10, 0x2b, 0x18, 0x07, 0x20, 0x02, 0x98,
        0x06, 0x01, 0xd2, 0x05, 0x06, b'f', b'u', b't', b'u', b'r', b'e', 0xc0, 0x05, 0x09,
    ];

    #[test]
    fn hand_encoded_invite_decodes_like_the_built_one() {
        assert_eq!(HAND_ENCODED_INVITE, carrier(true).as_slice());
        let input = message(10002, &xml("voipmt", "invite", HAND_ENCODED_INVITE));
        let control = decode_system_control(&input).unwrap().unwrap();
        assert_eq!(control.family, NotificationFamily::VoipMt);
        assert_eq!(p::scalar(control.carrier.fields(), 88).unwrap(), 9);
        assert_eq!(
            p::data(&control.conference.unknown_fields, 90).unwrap(),
            b"future"
        );
    }

    #[test]
    fn group_transport_prefix_is_separate_from_the_preserved_control() {
        let source = format!("test-sender:\n{}", xml("voipmt", "invite", &carrier(true)));
        let mut input = message(10002, &source);
        input.from = "test@chatroom".into();
        let control = decode_system_control(&input).unwrap().unwrap();
        assert_eq!(control.source_sender.as_deref(), Some("test-sender"));
        assert_eq!(p::scalar(control.carrier.fields(), 88).unwrap(), 9);
        assert_eq!(input.content, source.as_bytes());
        // A sender prefix is recognized only in a group message envelope.
        input.from = "test-direct".into();
        assert!(decode_system_control(&input).is_err());
    }

    #[test]
    fn invalid_group_transport_prefixes_do_not_decode_as_calls() {
        for prefix in ["", "bad:sender", "room@chatroom", "bad\nsender"] {
            let source = format!("{prefix}:\n{}", xml("voipmt", "invite", &carrier(true)));
            let mut input = message(10002, &source);
            input.from = "test@chatroom".into();
            assert!(decode_system_control(&input).is_err());
        }
        let mut input = message(10002, &xml("voipmt", "invite", &carrier(true)));
        input.from = "test@chatroom".into();
        assert!(decode_system_control(&input).is_err());
    }

    #[test]
    fn invitation_uses_root_family_and_preserves_all_wire_layers() {
        for (name, family) in [
            ("ilinkvoip", NotificationFamily::ILinkVoip),
            ("voipmt", NotificationFamily::VoipMt),
        ] {
            let source = xml(name, "invite", &carrier(true));
            let input = message(10002, &source);
            let control = decode_system_control(&input).unwrap().unwrap();
            assert_eq!(control.family, family);
            assert_eq!(p::scalar(control.carrier.fields(), 88).unwrap(), 9);
            assert_eq!(
                p::data(&control.conference.unknown_fields, 90).unwrap(),
                b"future"
            );
            let NotificationPayload::Invite(invite) = control.payload else {
                panic!("wrong control")
            };
            assert_eq!(invite.room_id, Some(42));
            assert_eq!(invite.room_type, Some(2));
            assert_eq!(p::scalar(&invite.unknown_fields, 99).unwrap(), 1);
            assert_eq!(input.content, source.as_bytes());
            assert!(input.server_sequence.is_none());
        }

        for (family, child) in [("ilinkvoip", "cancel"), ("voipmt", "cancelinvite")] {
            let control =
                decode_system_control(&message(10002, &xml(family, child, &carrier(false))))
                    .unwrap()
                    .unwrap();
            let NotificationPayload::Cancel(cancel) = control.payload else {
                panic!("wrong control")
            };
            assert_eq!(cancel.room_key, Some(43));
            assert_eq!(cancel.reason, Some(2));
        }
        for (family, child) in [
            ("voipmt", "cancel"),
            ("ilinkvoip", "cancelinvite"),
            ("voipmt", "banner"),
            ("ilinkvoip", "tipsbar"),
        ] {
            assert!(
                decode_system_control(&message(10002, &xml(family, child, &carrier(false))))
                    .is_err()
            );
        }

        let encoded = STANDARD.encode(carrier(true));
        let cdata = format!("<sysmsg type='ilinkvoip'><voipmt><invite><![CDATA[{encoded}]]></invite></voipmt></sysmsg>");
        assert!(decode_system_control(&message(10002, &cdata))
            .unwrap()
            .is_some());
    }

    #[test]
    fn malformed_ambiguous_extended_and_oversized_xml_fail_closed() {
        let valid = xml("ilinkvoip", "invite", &carrier(true));
        let invalid = [
            format!("<!DOCTYPE sysmsg [<!ENTITY x SYSTEM 'file:///private'>]>{valid}"),
            valid.replace("<sysmsg ", "<sysmsg xmlns='urn:unknown' "),
            valid.replace("<sysmsg ", "<sysmsg extra='1' "),
            valid.replace("<voipmt>", "<voipmt type='ilinkvoip'>"),
            valid.replace("</voipmt>", "<tipsbar>opaque</tipsbar></voipmt>"),
            valid.replace("</invite>", "<unknown/></invite>"),
            valid.replace("</sysmsg>", "</sysmsg><sysmsg/>"),
            valid.replace("<invite>", "<invite><!--comment-->"),
            valid.replace("<invite>", "<invite><?unknown value?>"),
        ];
        for source in invalid {
            assert!(decode_system_control(&message(10002, &source)).is_err());
        }
        assert!(
            decode_system_control(&message(10002, &"x".repeat(MAX_SIGNALING_BYTES + 1))).is_err()
        );
        let many = format!(
            "<sysmsg type='ilinkvoip'><voipmt>{}</voipmt></sysmsg>",
            "<invite/>".repeat(129)
        );
        assert!(decode_system_control(&message(10002, &many)).is_err());

        let valid = xml("ilinkvoip", "invite", &carrier(true));
        assert!(decode_system_control(&message(50, &valid))
            .unwrap()
            .is_none());
        assert!(
            decode_system_control(&message(10002, &valid.replace("ilinkvoip", "unhandled")))
                .unwrap()
                .is_none()
        );
        assert!(
            decode_system_control(&message(10002, "<msg type='ilinkvoip'/>"))
                .unwrap()
                .is_none()
        );
        assert!(decode_system_control(&message(
            10002,
            &valid.replace("sysmsg type='ilinkvoip'", "sysmsg")
        ))
        .unwrap()
        .is_none());
        assert!(decode_system_control(&message(
            10002,
            &xml("ilinkvoip", "invite", &carrier(false))
        ))
        .is_err());

        for encoded in ["__8=", "Zg", "Zg===", " Zg==", "Zg==\n", "Zh==", ""] {
            let source = format!(
                "<sysmsg type='ilinkvoip'><voipmt><invite>{encoded}</invite></voipmt></sysmsg>"
            );
            assert!(decode_system_control(&message(10002, &source)).is_err());
        }
    }
}
