//! VoIP call records (message type 50) received through sync.
//!
//! The official Linux 4.1.13.26 client takes a type-50 AddMsg out of its
//! ordinary message batch and saves it through its call-record path instead:
//!
//! - A server bubble, `<voipmsg type="VoIPBubbleMsg"><VoIPBubbleMsg>…`, is
//!   saved with its content unchanged, under the AddMsg's server ID, with
//!   `status` 2, `origin_source` 1, an empty `source` and `server_seq` 0. Its
//!   time is the bubble's `<timestamp>` (milliseconds) in seconds, or the time
//!   it is saved when that is 0, not the AddMsg's time.
//! - A legacy `<voipinvitemsg>` is a call invitation. The client doesn't save
//!   it. When it is at least 61 seconds old, the client saves a "Not answered"
//!   record it builds itself ([`local_record_xml`]), under the invitation's
//!   room ID until a server bubble replaces it, at the AddMsg's time. A newer
//!   one rings, which this daemon doesn't do.
//! - Content that isn't XML, any other root, or a record whose invite ID and
//!   room ID are both 0 is not saved. Neither is a server ID already saved.
//!
//! The chat list shows "Video Call" or "Voice Call", never the bubble's text.
//! A server bubble counts as unread only when its `<red_dot>` is set and bit 0
//! of AddMsg field 15 is clear; an expired invitation counts when it is
//! incoming. Call records are never added to the message search index.
use crate::readonly_summaries::parse_call_message;
use crate::CallMedia;
use wechat_protocol::protobuf as p;

/// The AddMsg and stored message type of a call record.
pub(crate) const CALL_RECORD_TYPE: i32 = 50;
/// `status` of a saved call record: the client saves it as a completed
/// local message.
pub(crate) const CALL_RECORD_STATUS: i64 = 2;
/// `origin_source` of a saved call record.
pub(crate) const CALL_RECORD_ORIGIN_SOURCE: i64 = 1;
/// Age, in seconds, from which a legacy invitation is saved as a missed call
/// instead of ringing.
pub(crate) const LEGACY_INVITE_EXPIRY_SECS: i64 = 61;
/// `wording_type` of a call that wasn't answered ("Not answered").
pub(crate) const NOT_ANSWERED_WORDING: u32 = 0x1500;
/// The longest content parsed as a call record.
const MAX_CALL_XML: usize = 64 * 1024;

/// The call-record XML forms the client saves something for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CallRecordXml {
    /// `<voipmsg type="VoIPBubbleMsg">`: the server's record of a call.
    Bubble(CallBubble),
    /// `<voipinvitemsg>`: a legacy call invitation.
    LegacyInvite(LegacyInvite),
}

/// The fields of a server bubble the client reads when saving it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CallBubble {
    /// `<room_type>`: 0 is a video call. Other values are saved as a voice
    /// call.
    pub room_type: u64,
    /// `<red_dot>` is not 0: the call was missed.
    pub red_dot: bool,
    /// `<roomid>`.
    pub room_id: u64,
    /// `<inviteid64>` when `<business>` is 1, otherwise `<inviteid>`.
    pub invite_id: u64,
    /// `<timestamp>`, in milliseconds.
    pub timestamp_ms: u64,
}

impl CallBubble {
    /// Whether the call was a video call.
    pub(crate) fn video(&self) -> bool {
        self.room_type == 0
    }

    /// Whether the record names its call. The client saves nothing for a
    /// bubble whose invite ID and room ID are both 0.
    pub(crate) fn names_call(&self) -> bool {
        self.invite_id != 0 || self.room_id != 0
    }

    /// The saved time in seconds, or `None` when it is 0 and the save time
    /// is used instead.
    pub(crate) fn created_at(&self) -> Option<i64> {
        i64::try_from(self.timestamp_ms / 1000)
            .ok()
            .filter(|seconds| *seconds != 0)
    }
}

/// The fields of a legacy invitation the client reads when saving a missed
/// call for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LegacyInvite {
    /// `<roomid>`.
    pub room_id: u64,
    /// `<invite_type>` (or `<invitetype>`) is 0: a video call.
    pub video: bool,
}

/// The first element child named `name`, as the client's XML reader finds it.
fn first_child<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
    name: &str,
) -> Option<roxmltree::Node<'a, 'input>> {
    node.children()
        .find(|child| child.is_element() && child.tag_name().name() == name)
}

/// An element's number. A missing element, or text that isn't a number,
/// reads as 0, as in the client.
fn number(node: Option<roxmltree::Node<'_, '_>>) -> u64 {
    let Some(text) = node.and_then(|node| node.text()) else {
        return 0;
    };
    let text = text.trim();
    let parsed = match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16),
        None => text.parse::<u64>(),
    };
    parsed.unwrap_or(0)
}

/// Parse a document without a DTD, within the size and depth the other
/// readers allow.
fn parse_bounded(xml: &str) -> Option<roxmltree::Document<'_>> {
    let upper = xml.to_ascii_uppercase();
    if xml.len() > MAX_CALL_XML + 32 || upper.contains("<!DOCTYPE") || upper.contains("<!ENTITY") {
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
    doc.descendants()
        .all(|node| node.ancestors().take(34).count() <= 32)
        .then_some(doc)
}

/// Read a type-50 AddMsg's content as the client does when choosing whether
/// and how to save it. `None` means it saves nothing: the content isn't XML,
/// or its first element is neither form.
pub(crate) fn parse(content: &str) -> Option<CallRecordXml> {
    if content.len() > MAX_CALL_XML {
        return None;
    }
    let mut body = content.trim();
    if let Some(rest) = body.strip_prefix("<?xml") {
        body = rest[rest.find("?>")? + 2..].trim_start();
    }
    // The client's reader accepts several top-level elements and looks at the
    // first; wrapping them gives the same first element.
    let wrapped = format!("<_call_record>{body}</_call_record>");
    let doc = parse_bounded(&wrapped)?;
    let root = doc.root_element().children().find(|n| n.is_element())?;
    if root.tag_name().namespace().is_some() {
        return None;
    }
    match root.tag_name().name() {
        "voipmsg" if root.attribute("type") == Some("VoIPBubbleMsg") => {
            let Some(bubble) = first_child(root, "VoIPBubbleMsg") else {
                // Nothing names the call, so nothing is saved.
                return Some(CallRecordXml::Bubble(CallBubble::default()));
            };
            let field = |name| number(first_child(bubble, name));
            let invite_id = if field("business") == 1 {
                field("inviteid64")
            } else {
                u64::from(u32::try_from(field("inviteid")).unwrap_or(0))
            };
            Some(CallRecordXml::Bubble(CallBubble {
                room_type: field("room_type"),
                red_dot: field("red_dot") != 0,
                room_id: field("roomid"),
                invite_id,
                timestamp_ms: field("timestamp"),
            }))
        }
        "voipinvitemsg" => {
            let kind = first_child(root, "invite_type").or_else(|| first_child(root, "invitetype"));
            Some(CallRecordXml::LegacyInvite(LegacyInvite {
                room_id: number(first_child(root, "roomid")),
                video: number(kind) == 0,
            }))
        }
        _ => None,
    }
}

/// Whether bit 0 of AddMsg field 15 is set, which keeps a missed call from
/// counting as unread. A missing or unreadable field reads as clear.
pub(crate) fn unread_suppressed(raw_add_message: &[u8]) -> bool {
    let Ok(fields) = p::decode(raw_add_message) else {
        return false;
    };
    matches!(p::optional(&fields, 15), Ok(Some(p::Value::Varint(value))) if value & 1 == 1)
}

/// The record the client builds for a call it saves itself, such as an
/// expired invitation: the legacy invitation, extra and local elements, with
/// the room ID, key, status and receive time always 0.
pub(crate) fn local_record_xml(video: bool, wording: u32, duration: u32) -> String {
    let invite_type = u8::from(!video);
    format!(
        "<voipinvitemsg><roomid>0</roomid><key>0</key><status>0</status><invite_type>{invite_type}</invite_type></voipinvitemsg><voipextinfo><recvtime>0</recvtime></voipextinfo><voiplocalinfo><wording_type>{wording}</wording_type><duration>{duration}</duration><display_content></display_content></voiplocalinfo>"
    )
}

/// The chat-list summary the client stores when it saves a call record.
pub(crate) fn session_summary(video: bool) -> &'static str {
    if video {
        "Video Call"
    } else {
        "Voice Call"
    }
}

/// The chat-list summary for a call record read back from the profile: the
/// saved `<room_type>` or `<invite_type>` taken as it is, so a value other
/// than 0 or 1 is unsupported.
pub(crate) fn stored_session_summary(content: &str) -> String {
    let media = match parse_call_message(i64::from(CALL_RECORD_TYPE), content) {
        Some(crate::MessageSummary::Call { media, .. }) => media,
        _ => CallMedia::Unknown,
    };
    match media {
        CallMedia::Video => session_summary(true),
        CallMedia::Voice => session_summary(false),
        CallMedia::Unknown => "[Unsupported Message]",
    }
    .to_owned()
}

#[cfg(test)]
#[path = "call_records_tests.rs"]
mod tests;
