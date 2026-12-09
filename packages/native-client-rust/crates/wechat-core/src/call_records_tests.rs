use super::*;
use crate::readonly_summaries::parse_call_message;
use crate::CallMedia;
use wechat_protocol::protobuf as p;

// A server call bubble with the elements, in the order, that the official
// Linux 4.1.13.26 reader takes from it (static analysis of that build; this
// repository has no encoder for it). Values are synthetic.
fn bubble(room_type: u32, red_dot: u32, business: u32, timestamp_ms: u64) -> String {
    format!(
        "<voipmsg type=\"VoIPBubbleMsg\"><VoIPBubbleMsg><msg><![CDATA[Call canceled by other user]]></msg><room_type>{room_type}</room_type><red_dot>{red_dot}</red_dot><roomid>4242424242</roomid><roomkey>1717171717</roomkey><business>{business}</business><inviteid64>9000000000000000001</inviteid64><inviteid>12345</inviteid><timestamp>{timestamp_ms}</timestamp><duration>0</duration></VoIPBubbleMsg></voipmsg>"
    )
}

#[test]
fn bubble_reads_the_fields_the_client_saves_by() {
    let Some(CallRecordXml::Bubble(missed)) = parse(&bubble(1, 1, 0, 1_800_000_000_123)) else {
        panic!("bubble not read");
    };
    assert_eq!(
        missed,
        CallBubble {
            room_type: 1,
            red_dot: true,
            room_id: 4_242_424_242,
            invite_id: 12345,
            timestamp_ms: 1_800_000_000_123,
        }
    );
    assert!(!missed.video());
    assert!(missed.names_call());
    assert_eq!(missed.created_at(), Some(1_800_000_000));

    // `<business>1</business>` reads the 64-bit invite ID instead.
    let Some(CallRecordXml::Bubble(video)) = parse(&bubble(0, 0, 1, 999)) else {
        panic!("bubble not read");
    };
    assert_eq!(video.invite_id, 9_000_000_000_000_000_001);
    assert!(video.video());
    assert!(!video.red_dot);
    // Under a second rounds down to 0, which means "use the save time".
    assert_eq!(video.created_at(), None);

    // Room type 2 is saved as a voice call.
    let Some(CallRecordXml::Bubble(other)) = parse(&bubble(2, 0, 0, 0)) else {
        panic!("bubble not read");
    };
    assert!(!other.video());

    // An XML declaration and leading space are allowed.
    assert!(matches!(
        parse(&format!(
            "  <?xml version=\"1.0\"?>\n{}",
            bubble(1, 0, 0, 0)
        )),
        Some(CallRecordXml::Bubble(_))
    ));
}

#[test]
fn a_bubble_without_call_ids_names_no_call() {
    let empty = "<voipmsg type=\"VoIPBubbleMsg\"><VoIPBubbleMsg><room_type>1</room_type><roomid>0</roomid><inviteid>0</inviteid></VoIPBubbleMsg></voipmsg>";
    let Some(CallRecordXml::Bubble(record)) = parse(empty) else {
        panic!("bubble not read");
    };
    assert!(!record.names_call());
    let Some(CallRecordXml::Bubble(record)) =
        parse("<voipmsg type=\"VoIPBubbleMsg\"><other/></voipmsg>")
    else {
        panic!("bubble not read");
    };
    assert!(!record.names_call());
    // Text that isn't a number reads as 0.
    let Some(CallRecordXml::Bubble(record)) =
        parse(&empty.replace("<roomid>0</roomid>", "<roomid>room</roomid>"))
    else {
        panic!("bubble not read");
    };
    assert!(!record.names_call());
}

#[test]
fn other_content_is_not_a_call_record() {
    for content in [
        "",
        "voip_content_voice",
        "<voipmsg type=\"VoIPBubbleMsg\"><VoIPBubbleMsg>",
        "<voipmsg type=\"Other\"><VoIPBubbleMsg><roomid>1</roomid></VoIPBubbleMsg></voipmsg>",
        "<voipmsg><VoIPBubbleMsg><roomid>1</roomid></VoIPBubbleMsg></voipmsg>",
        "<voipbubblemsg><roomid>1</roomid></voipbubblemsg>",
        "<msg><voipmsg type=\"VoIPBubbleMsg\"/></msg>",
        "<!DOCTYPE voipmsg><voipmsg type=\"VoIPBubbleMsg\"/>",
    ] {
        assert_eq!(parse(content), None, "{content}");
    }
    let oversized = format!(
        "<voipmsg type=\"VoIPBubbleMsg\"><VoIPBubbleMsg><msg>{}</msg><roomid>1</roomid></VoIPBubbleMsg></voipmsg>",
        "x".repeat(MAX_CALL_XML)
    );
    assert_eq!(parse(&oversized), None);
}

#[test]
fn legacy_invitation_reads_its_room_and_media() {
    // A legacy invitation with its sibling elements and no enclosing root, in
    // the element names the official reader takes (values synthetic).
    let voice = "<voipinvitemsg><roomid>55667788</roomid><key>123</key><status>1</status><invitetype>1</invitetype></voipinvitemsg><voipextinfo><recvtime>0</recvtime></voipextinfo>";
    assert_eq!(
        parse(voice),
        Some(CallRecordXml::LegacyInvite(LegacyInvite {
            room_id: 55_667_788,
            invite_type: 1,
        }))
    );
    let video = "<voipinvitemsg><roomid>1</roomid><invite_type>0</invite_type></voipinvitemsg>";
    assert_eq!(
        parse(video),
        Some(CallRecordXml::LegacyInvite(LegacyInvite {
            room_id: 1,
            invite_type: 0,
        }))
    );
}

#[test]
fn local_record_matches_the_client_template() {
    // The official serializer's template for a record the client builds
    // itself, from static analysis of Linux 4.1.13.26: room ID, key, status
    // and receive time are always 0.
    assert_eq!(
        local_record_xml(false, NOT_ANSWERED_WORDING, 0),
        "<voipinvitemsg><roomid>0</roomid><key>0</key><status>0</status><invite_type>1</invite_type></voipinvitemsg><voipextinfo><recvtime>0</recvtime></voipextinfo><voiplocalinfo><wording_type>5376</wording_type><duration>0</duration><display_content></display_content></voiplocalinfo>"
    );
    // Read back, it is a "Not answered" voice call.
    let summary = parse_call_message(50, &local_record_xml(false, NOT_ANSWERED_WORDING, 0));
    assert_eq!(
        summary,
        Some(crate::MessageSummary::Call {
            media: CallMedia::Voice,
            display_text: None,
            outcome: Some(crate::CallOutcome::NotAnswered),
            duration_seconds: None,
        })
    );
    assert!(
        local_record_xml(true, NOT_ANSWERED_WORDING, 0).contains("<invite_type>0</invite_type>")
    );
}

#[test]
fn field_15_bit_0_suppresses_unread() {
    let with = |value: u64| p::message(&[p::uint(4, 50), p::uint(15, value)]).unwrap();
    assert!(unread_suppressed(&with(1)));
    assert!(unread_suppressed(&with(3)));
    assert!(!unread_suppressed(&with(2)));
    assert!(!unread_suppressed(&p::message(&[p::uint(4, 50)]).unwrap()));
    assert!(!unread_suppressed(b"\xff"));
    // Written by hand from the protobuf wire format, not by our encoder:
    // field 4 (tag 0x20) = 50, then field 15 (tag 0x78) = 1 or 2.
    assert!(unread_suppressed(b"\x20\x32\x78\x01"));
    assert!(!unread_suppressed(b"\x20\x32\x78\x02"));
}

#[test]
fn summaries_name_the_call_kind() {
    assert_eq!(session_summary(true), "Video Call");
    assert_eq!(session_summary(false), "Voice Call");
    assert_eq!(stored_session_summary(&bubble(0, 0, 0, 0)), "Video Call");
    assert_eq!(stored_session_summary(&bubble(1, 0, 0, 0)), "Voice Call");
    // Read back from the profile, room type 2 is taken as it is.
    assert_eq!(
        stored_session_summary(&bubble(2, 0, 0, 0)),
        "[Unsupported Message]"
    );
    // A bubble without `<room_type>` reads as 0, a video call, both ways.
    let without = bubble(0, 0, 0, 0).replace("<room_type>0</room_type>", "");
    assert_eq!(stored_session_summary(&without), "Video Call");
    // A record the client built reads its `<invite_type>`.
    assert_eq!(
        stored_session_summary(&local_record_xml(false, NOT_ANSWERED_WORDING, 0)),
        "Voice Call"
    );
    assert_eq!(stored_session_summary("not xml"), "[Unsupported Message]");
}
