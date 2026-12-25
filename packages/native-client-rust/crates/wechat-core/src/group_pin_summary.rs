//! Which messages can be pinned in a group, and the text WeChat shows for a
//! pin, which WeChat sends to every member. A client that has the message can
//! show its own label instead.
//!
//! The types follow the official Linux 4.1.13.26 client. It pins any message
//! except an upload notice, a transfer, a red packet, a split bill and a
//! personal contact card, and sends a label for the message's type followed by
//! its own text.
//!
//! The label deliberately differs. The official client words it in its display
//! language, which the daemon doesn't have and the group's members may not
//! share, so the daemon uses an emoji from [`label`] instead.
//!
//! A type that isn't recognised here is refused, because a wrong text would
//! show for everyone.
use crate::app_subtypes as app;
use crate::downloads::{
    MSG_TYPE_APP, MSG_TYPE_IMAGE, MSG_TYPE_LOCATION, MSG_TYPE_STICKER, MSG_TYPE_TEXT,
    MSG_TYPE_VIDEO, MSG_TYPE_VOICE,
};
use crate::quotes::{child, leaf};
use crate::{CallMedia, ContactCardKind, MessageSummary};
use wechat_profile::Message;

const CONTACT_CARD: i64 = 42;
const WECOM_CARD: i64 = 66;
const CALL_RECORD: i64 = crate::call_records::CALL_RECORD_TYPE as i64;
const MAX_XML_BYTES: usize = 256 * 1024;

/// The emoji for each type of message. All are single characters from Unicode
/// 6.1 (2012) or earlier, which old phones can show too. Text has none.
mod label {
    pub(super) const PHOTO: &str = "📷";
    pub(super) const VIDEO: &str = "🎬";
    pub(super) const STICKER: &str = "😀";
    pub(super) const VOICE: &str = "🎤";
    pub(super) const LOCATION: &str = "📍";
    pub(super) const VOICE_CALL: &str = "📞";
    pub(super) const VIDEO_CALL: &str = "📹";
    /// An official account, a WeCom contact or a Channels account.
    pub(super) const CARD: &str = "📇";
    pub(super) const MUSIC: &str = "🎵";
    pub(super) const LINK: &str = "🔗";
    pub(super) const FILE: &str = "📎";
    pub(super) const CHAT_HISTORY: &str = "💬";
    pub(super) const NOTE: &str = "📝";
    pub(super) const MINI_PROGRAM: &str = "📱";
    pub(super) const CHANNELS_POST: &str = "📺";
    pub(super) const CHANNELS_LIVE: &str = "🔴";
}

/// A label, followed by the message's own text when it has one.
fn labelled(label: &str, text: &str) -> String {
    if text.trim().is_empty() {
        label.to_owned()
    } else {
        format!("{label} {text}")
    }
}

/// The text for a pin of `message`, or `None` when it can't be pinned.
pub(crate) fn pin_summary(message: &Message, own: Option<&str>) -> Option<String> {
    let stored = message.content.text.as_deref()?;
    let content = if message.outgoing == Some(true) {
        stored
    } else {
        crate::message_summary::strip_group_sender_prefix(
            message.peer.as_deref(),
            message.sender.as_deref(),
            stored,
        )
    };
    match message.message_type {
        MSG_TYPE_TEXT => (!content.is_empty()).then(|| content.to_owned()),
        MSG_TYPE_IMAGE => Some(label::PHOTO.into()),
        MSG_TYPE_VIDEO => Some(label::VIDEO.into()),
        MSG_TYPE_STICKER => Some(label::STICKER.into()),
        MSG_TYPE_VOICE => {
            let seconds = (voice_milliseconds(content)?.saturating_add(500) / 1000).max(1);
            Some(labelled(label::VOICE, &format!("{seconds}\"")))
        }
        MSG_TYPE_LOCATION => {
            let name = crate::locations::parse(content)?.name.unwrap_or_default();
            Some(labelled(label::LOCATION, &name))
        }
        CONTACT_CARD | WECOM_CARD => card_summary(message.message_type, content),
        CALL_RECORD => match crate::readonly_summaries::parse_call_message(CALL_RECORD, content)? {
            MessageSummary::Call {
                media: CallMedia::Video,
                ..
            } => Some(label::VIDEO_CALL.into()),
            MessageSummary::Call {
                media: CallMedia::Voice,
                ..
            } => Some(label::VOICE_CALL.into()),
            _ => None,
        },
        MSG_TYPE_APP => app_summary(message, content, own),
        _ => None,
    }
}

fn voice_milliseconds(content: &str) -> Option<u64> {
    let doc = crate::readonly_summaries::parse_xml_bounded(content.trim(), MAX_XML_BYTES)?;
    child(doc.root_element(), "voicemsg")?
        .attribute("voicelength")?
        .trim()
        .parse()
        .ok()
}

fn card_summary(kind: i64, content: &str) -> Option<String> {
    let card = crate::contact_cards::parse_contact_card_detail(kind, content)?;
    let can_be_pinned = kind == WECOM_CARD
        || matches!(
            card.card_kind,
            ContactCardKind::OfficialAccount | ContactCardKind::PhotoAccount
        );
    can_be_pinned.then_some(labelled(label::CARD, &card.nickname?))
}

fn app_summary(message: &Message, content: &str, own: Option<&str>) -> Option<String> {
    let parsed = crate::quotes::message_app_for(message, own)?;
    let titled = |label| Some(labelled(label, parsed.title.as_deref().unwrap_or_default()));
    match parsed.subtype {
        app::TEXT | app::QUOTE | crate::group_notes::SUBTYPE | crate::pats::PAT_APP_SUBTYPE => {
            parsed.title.filter(|title| !title.is_empty())
        }
        app::MUSIC => titled(label::MUSIC),
        app::VIDEO_LINK => titled(label::VIDEO),
        app::LINK => titled(label::LINK),
        app::FILE | app::FILE_VARIANT => titled(label::FILE),
        app::STICKER => Some(label::STICKER.into()),
        app::CHAT_HISTORY => Some(label::CHAT_HISTORY.into()),
        app::NOTE => {
            // `parsed.summary` shortens a long note, and a pin shows all of it.
            let text = [app_field(content, "des"), parsed.title]
                .into_iter()
                .flatten()
                .find(|text| !text.trim().is_empty())?;
            Some(labelled(label::NOTE, &text))
        }
        app::MINI_PROGRAM | app::MINI_PROGRAM_ALTERNATE => titled(label::MINI_PROGRAM),
        crate::contact_cards::CHANNELS_CARD_SUBTYPE => match parsed.summary? {
            MessageSummary::ContactCard { nickname, .. } => Some(labelled(label::CARD, &nickname?)),
            _ => None,
        },
        app::CHANNELS_VIDEO => Some(labelled(
            label::CHANNELS_POST,
            &channels_name(content, "finderFeed")?,
        )),
        app::CHANNELS_LIVE => Some(labelled(
            label::CHANNELS_LIVE,
            &channels_name(content, "finderLive")?,
        )),
        app::GROUP_ANNOUNCEMENT => parsed.raw_announcement_text,
        _ => None,
    }
}

/// The text of a field directly under `<appmsg>`.
fn app_field(content: &str, name: &str) -> Option<String> {
    let xml = crate::readonly_summaries::strip_xml_prolog(content);
    let doc = crate::readonly_summaries::parse_xml_bounded(xml, MAX_XML_BYTES)?;
    leaf(child(child(doc.root_element(), "appmsg")?, name)?)
}

/// The publisher's name on a Channels post or live card.
fn channels_name(content: &str, card: &str) -> Option<String> {
    let xml = crate::readonly_summaries::strip_xml_prolog(content);
    let doc = crate::readonly_summaries::parse_xml_bounded(xml, MAX_XML_BYTES)?;
    let app = child(doc.root_element(), "appmsg")?;
    child(child(app, card)?, "nickname")
        .and_then(leaf)
        .filter(|name| !name.trim().is_empty())
}

#[cfg(test)]
#[path = "group_pin_summary_tests.rs"]
mod tests;
