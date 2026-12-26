//! Alert text for cards, such as a transfer, a Red Packet or a forwarded chat. It
//! reads as the chat list does, with the same words: `formatSummaryPreview` in
//! `client-ui/src/message-summary-text.ts` for cards the daemon summarizes, and
//! `messageSummary` in `client-ui/src/thread-preview.ts` for the others.
use crate::i18n::shared_text_in;
use serde::Deserialize;
use serde_json::Value;

/// Subtypes of cards the daemon sends without a summary, named as in
/// `WECHAT_APP_SUBTYPE` in `packages/shared`.
const STICKER: u64 = 8;
const CHAT_HISTORY: u64 = 19;
const CHANNELS_VIDEO: u64 = 51;

/// The parts of the daemon's `MessageSummary` an alert shows. Kinds that are no app
/// message or have alert rules of their own are not here.
#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
enum Summary {
    /// A Channels account: other contact cards are no app message.
    ContactCard {
        nickname: Option<String>,
        username: Option<String>,
    },
    Note {
        title: Option<String>,
        excerpt: Option<String>,
    },
    MiniProgram {
        title: Option<String>,
        app_name: Option<String>,
    },
    ChannelsLive {
        host_name: Option<String>,
        title: Option<String>,
    },
    Transfer {
        status: TransferStatus,
        amount_text: Option<String>,
        memo: Option<String>,
    },
    RedPacket {
        greeting: Option<String>,
    },
    SplitBill {
        title: Option<String>,
    },
    LocationSharing {
        title: Option<String>,
    },
    FileUpload {
        filename: Option<String>,
    },
    GroupAnnouncement {
        text: String,
    },
    GroupNote {
        title: Option<String>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum TransferStatus {
    Pending,
    PendingDelayed,
    Accepted,
    AcceptedDelayed,
    Rejected,
    Expired,
    #[serde(other)]
    Unknown,
}

/// What a card says, or `None` for one that is not known here.
pub(super) fn card_preview(message: &Value, language: &str) -> Option<String> {
    summary_preview(&message["summary"], language).or_else(|| plain_preview(message, language))
}

/// A card without a summary: its kind, or the text or title it carries.
fn plain_preview(message: &Value, language: &str) -> Option<String> {
    let given = |value: &Value| filled(value.as_str().map(str::to_owned));
    match message["appMessageType"].as_u64()? {
        STICKER => Some(shared_text_in(language, "threadPreview.sticker")),
        CHAT_HISTORY => given(&message["body"])
            .or_else(|| Some(shared_text_in(language, "threadPreview.forwardedMessages"))),
        CHANNELS_VIDEO => joined(
            [
                Some(shared_text_in(language, "threadPreview.channelsVideo")),
                given(&message["link"]["description"]),
            ],
            ": ",
        ),
        // Music and video links.
        _ => given(&message["link"]["title"]),
    }
}

/// `[Transfer] ￥1.00 · Pending confirmation`, or `None` for a message without a
/// summary of one of these kinds.
fn summary_preview(summary: &Value, language: &str) -> Option<String> {
    let (name, detail) = match Summary::deserialize(summary).ok()? {
        Summary::ContactCard { nickname, username } => (
            shared_text_in(language, "messageSummary.channelsContactCard"),
            filled(nickname).or_else(|| filled(username)),
        ),
        Summary::Note { title, excerpt } => (
            shared_text_in(language, "messageSummary.note"),
            filled(title).or_else(|| filled(excerpt)),
        ),
        Summary::MiniProgram { title, app_name } => (
            shared_text_in(language, "messageSummary.miniProgram"),
            filled(title).or_else(|| filled(app_name)),
        ),
        Summary::ChannelsLive { host_name, title } => (
            shared_text_in(language, "messageSummary.channelsLive"),
            joined([filled(host_name), filled(title)], ": "),
        ),
        Summary::Transfer {
            status,
            amount_text,
            memo,
        } => (
            shared_text_in(language, "messageSummary.transfer"),
            joined(
                [
                    filled(amount_text),
                    status.text(language).or_else(|| filled(memo)),
                ],
                " · ",
            ),
        ),
        Summary::RedPacket { greeting } => (
            shared_text_in(language, "messageSummary.redPacket"),
            filled(greeting),
        ),
        Summary::SplitBill { title } => (
            shared_text_in(language, "messageSummary.splitBill"),
            filled(title),
        ),
        Summary::LocationSharing { title } => (
            shared_text_in(language, "messageSummary.locationSharing"),
            filled(title),
        ),
        Summary::FileUpload { filename } => (
            shared_text_in(language, "threadPreview.labelFile"),
            filled(filename),
        ),
        Summary::GroupAnnouncement { text } => (
            shared_text_in(language, "messageSummary.groupAnnouncement"),
            filled(Some(text)),
        ),
        Summary::GroupNote { title } => (
            shared_text_in(language, "messageSummary.groupNote"),
            filled(title),
        ),
    };
    Some(match detail {
        Some(detail) => format!("[{name}] {detail}"),
        None => format!("[{name}]"),
    })
}

impl TransferStatus {
    /// The words for a received transfer in this status.
    fn text(&self, language: &str) -> Option<String> {
        Some(match self {
            Self::Pending | Self::PendingDelayed => {
                shared_text_in(language, "messageSummary.transferPendingConfirmation")
            }
            Self::Accepted => shared_text_in(language, "messageSummary.transferAccepted"),
            Self::AcceptedDelayed => {
                shared_text_in(language, "messageSummary.transferAcceptedAwaitingDeposit")
            }
            Self::Rejected => shared_text_in(language, "messageSummary.transferRefunded"),
            Self::Expired => shared_text_in(language, "messageSummary.transferExpired"),
            Self::Unknown => return None,
        })
    }
}

/// The value without surrounding space, unless nothing is left of it.
fn filled(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn joined(parts: [Option<String>; 2], separator: &str) -> Option<String> {
    let parts: Vec<_> = parts.into_iter().flatten().collect();
    (!parts.is_empty()).then(|| parts.join(separator))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_transfer_shows_its_amount_and_status() {
        let transfer = |status: &str| json!({"kind":"transfer","status":status,"amountText":"￥0.01","memo":"Lunch","isGroup":false});
        let shown = |status, language| summary_preview(&transfer(status), language).unwrap();
        assert_eq!(
            shown("pending", "en"),
            "[Transfer] ￥0.01 · Pending confirmation"
        );
        assert_eq!(shown("pending", "zh-CN"), "[转账] ￥0.01 · 待确认");
        assert_eq!(shown("accepted", "en"), "[Transfer] ￥0.01 · Accepted");
        assert_eq!(shown("rejected", "en"), "[Transfer] ￥0.01 · Refunded");
        assert_eq!(shown("unknown", "en"), "[Transfer] ￥0.01 · Lunch");
        assert_eq!(shown("a later status", "en"), "[Transfer] ￥0.01 · Lunch");
        let bare = json!({"kind":"transfer","status":"unknown"});
        assert_eq!(summary_preview(&bare, "en").as_deref(), Some("[Transfer]"));
    }

    #[test]
    fn every_other_card_names_itself_and_its_content() {
        for (summary, expected) in [
            (
                json!({"kind":"red_packet","greeting":"Best wishes"}),
                "[Red Packet] Best wishes",
            ),
            (
                json!({"kind":"split_bill","title":"Dinner"}),
                "[Split Bill] Dinner",
            ),
            (
                json!({"kind":"mini_program","title":" ","appName":"Example"}),
                "[Mini Program] Example",
            ),
            (
                json!({"kind":"channels_live","hostName":"Mei","title":"Live"}),
                "[Channels Live] Mei: Live",
            ),
            (
                json!({"kind":"contact_card","cardKind":"channels","nickname":"Mei"}),
                "[Channels contact card] Mei",
            ),
            (
                json!({"kind":"note","excerpt":"Shopping"}),
                "[Note] Shopping",
            ),
            (json!({"kind":"location_sharing"}), "[Location sharing]"),
            (
                json!({"kind":"group_announcement","text":"Meet at 9"}),
                "[Group announcement] Meet at 9",
            ),
            (
                json!({"kind":"group_note","title":"Sign up"}),
                "[Group Note] Sign up",
            ),
            (
                json!({"kind":"file_upload","filename":"plan.pdf"}),
                "[File] plan.pdf",
            ),
        ] {
            assert_eq!(summary_preview(&summary, "en").as_deref(), Some(expected));
        }
        assert_eq!(summary_preview(&json!({"kind":"later"}), "en"), None);
        assert_eq!(summary_preview(&Value::Null, "en"), None);
    }

    #[test]
    fn a_card_without_a_summary_says_what_it_holds() {
        for (message, expected) in [
            (json!({"appMessageType":8}), "Sticker"),
            (
                json!({"appMessageType":19,"body":"Mei: Lunch?"}),
                "Mei: Lunch?",
            ),
            (json!({"appMessageType":19}), "Forwarded messages"),
            (
                json!({"appMessageType":51,"link":{"title":"","description":"A cat"}}),
                "Channels video: A cat",
            ),
            (
                json!({"appMessageType":3,"link":{"title":"A song"}}),
                "A song",
            ),
        ] {
            assert_eq!(card_preview(&message, "en").as_deref(), Some(expected));
        }
        assert_eq!(card_preview(&json!({"appMessageType":9999}), "en"), None);
    }
}
