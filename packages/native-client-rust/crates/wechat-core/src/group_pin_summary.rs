//! Which messages can be pinned in a group, and the text WeChat shows for a
//! pin, which every member sees.
//!
//! Both follow the official Linux 4.1.13.26 client. It pins any message except
//! an upload notice, a transfer, a red packet, a split bill and a personal
//! contact card, and sends a label for the message's type followed by its own
//! text. It words the label in its display language. The daemon has none, so
//! it uses Simplified Chinese, as it does for the labels in `openim_projection`.
//!
//! A type whose text isn't known here is refused, because a wrong text would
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

/// The text for a pin of `message`, or `None` when it can't be pinned. A card
/// doesn't say whether its account is a service account, so
/// `is_service_account` looks that up in the account's contacts.
pub(crate) fn pin_summary(
    message: &Message,
    own: Option<&str>,
    is_service_account: impl Fn(&str) -> bool,
) -> Option<String> {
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
        MSG_TYPE_IMAGE => Some("[图片]".into()),
        MSG_TYPE_VIDEO => Some("[视频]".into()),
        MSG_TYPE_STICKER => Some("[动画表情]".into()),
        MSG_TYPE_VOICE => {
            let seconds = (voice_milliseconds(content)?.saturating_add(500) / 1000).max(1);
            Some(format!("[语音]{seconds}\""))
        }
        MSG_TYPE_LOCATION => {
            let name = crate::locations::parse(content)?.name.unwrap_or_default();
            Some(format!("[位置]{name}"))
        }
        CONTACT_CARD | WECOM_CARD => {
            card_summary(message.message_type, content, is_service_account)
        }
        CALL_RECORD => match crate::readonly_summaries::parse_call_message(CALL_RECORD, content)? {
            MessageSummary::Call {
                media: CallMedia::Video,
                ..
            } => Some("[视频通话]".into()),
            MessageSummary::Call {
                media: CallMedia::Voice,
                ..
            } => Some("[语音通话]".into()),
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

fn card_summary(
    kind: i64,
    content: &str,
    is_service_account: impl Fn(&str) -> bool,
) -> Option<String> {
    let card = crate::contact_cards::parse_contact_card_detail(kind, content)?;
    let nickname = card.nickname?;
    if kind == WECOM_CARD {
        return Some(format!("[企业微信名片]{nickname}"));
    }
    match card.card_kind {
        ContactCardKind::OfficialAccount if is_service_account(&card.raw_username) => {
            Some(format!("[服务号名片] {nickname}"))
        }
        ContactCardKind::OfficialAccount => Some(format!("[公众号名片] {nickname}")),
        ContactCardKind::PhotoAccount => Some(format!("[贴图号名片] {nickname}")),
        _ => None,
    }
}

fn app_summary(message: &Message, content: &str, own: Option<&str>) -> Option<String> {
    let parsed = crate::quotes::message_app_for(message, own)?;
    let labelled = |label: &str| {
        let title = parsed.title.as_deref().unwrap_or_default();
        Some(format!("{label}{title}"))
    };
    match parsed.subtype {
        app::TEXT | app::QUOTE | crate::group_notes::SUBTYPE | crate::pats::PAT_APP_SUBTYPE => {
            parsed.title.filter(|title| !title.is_empty())
        }
        app::MUSIC => labelled("[音乐]"),
        app::VIDEO_LINK => labelled("[视频]"),
        app::LINK => labelled("[链接]"),
        app::FILE | app::FILE_VARIANT => labelled("[文件]"),
        app::STICKER => Some("[动画表情]".into()),
        app::CHAT_HISTORY => Some("[聊天记录]".into()),
        app::NOTE => {
            // `parsed.summary` shortens a long note, and a pin shows all of it.
            let text = [app_field(content, "des"), parsed.title]
                .into_iter()
                .flatten()
                .find(|text| !text.trim().is_empty())?;
            Some(format!("[笔记]{text}"))
        }
        app::MINI_PROGRAM | app::MINI_PROGRAM_ALTERNATE => labelled("[小程序]"),
        crate::contact_cards::CHANNELS_CARD_SUBTYPE => match parsed.summary? {
            MessageSummary::ContactCard { nickname, .. } => {
                Some(format!("[视频号名片]{}", nickname?))
            }
            _ => None,
        },
        app::CHANNELS_VIDEO => Some(format!(
            "[视频号]{}的动态",
            channels_name(content, "finderFeed")?
        )),
        app::CHANNELS_LIVE => Some(format!(
            "[视频号]{}的直播",
            channels_name(content, "finderLive")?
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
