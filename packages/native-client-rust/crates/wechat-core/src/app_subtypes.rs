//! Named WeChat application messages: their message type and the subtypes
//! (`<appmsg><type>`) code compares. The TypeScript names are
//! `WECHAT_MESSAGE_TYPE.APP` and `WECHAT_APP_SUBTYPE` in `packages/shared`.

/// The message type of every application message (49).
pub const MESSAGE_TYPE: i64 = 49;

/// A shared link or article (49/5).
pub const LINK: i32 = 5;
/// A file (49/6).
pub const FILE: i32 = 6;
/// A shared sticker (49/8).
pub const STICKER: i32 = 8;
/// A forwarded chat history (49/19).
pub const CHAT_HISTORY: i32 = 19;
/// A Mini Program page share or profile card (49/33).
pub const MINI_PROGRAM: i32 = 33;
/// A Mini Program share of another form (49/36).
pub const MINI_PROGRAM_ALTERNATE: i32 = 36;
/// A Channels post (49/51).
pub const CHANNELS_VIDEO: i32 = 51;
/// The notice a sender's client posts while it uploads a file (49/74).
pub const FILE_UPLOAD_NOTICE: i32 = 74;
/// The other file form (49/130). No sample of it has been seen on this platform.
pub const FILE_VARIANT: i32 = 130;
/// The other upload-notice form (49/131). No sample of it has been seen on this platform.
pub const FILE_UPLOAD_NOTICE_VARIANT: i32 = 131;

/// Text sent as an application message (49/1).
pub(crate) const TEXT: i32 = 1;
/// A music card (49/3).
pub(crate) const MUSIC: i32 = 3;
/// A shared favorite note (49/24).
pub(crate) const FAVORITE_NOTE: i32 = 24;
/// A Channels contact card (49/50).
pub(crate) const CHANNELS_CARD: i32 = crate::contact_cards::CHANNELS_CARD_SUBTYPE;
/// A Group Note (49/53).
pub(crate) const GROUP_NOTE: i32 = crate::group_notes::SUBTYPE;
/// A reply that quotes a message (49/57).
pub(crate) const QUOTE_REPLY: i32 = 57;
/// A shared Channels live stream (49/63).
pub(crate) const CHANNELS_LIVE: i32 = 63;
/// A group announcement (49/87).
pub(crate) const GROUP_ANNOUNCEMENT: i32 = 87;
/// Text with Markdown formatting (49/139).
pub(crate) const MARKDOWN_TEXT: i32 = 139;
/// A money transfer (49/2000).
pub const TRANSFER: i32 = 2000;
/// A red packet (49/2001).
pub const RED_PACKET: i32 = 2001;

/// The application messages the official Linux client offers a reminder for. A
/// transfer ([`TRANSFER`]) is offered one too, but only when it was received.
pub(crate) const REMINDABLE: [i32; 17] = [
    TEXT,
    MUSIC,
    LINK,
    FILE,
    STICKER,
    CHAT_HISTORY,
    FAVORITE_NOTE,
    MINI_PROGRAM,
    MINI_PROGRAM_ALTERNATE,
    CHANNELS_CARD,
    CHANNELS_VIDEO,
    GROUP_NOTE,
    QUOTE_REPLY,
    CHANNELS_LIVE,
    GROUP_ANNOUNCEMENT,
    FILE_VARIANT,
    MARKDOWN_TEXT,
];
/// Subtypes the official client also offers a reminder for, but whose kind of
/// message is not known here, so they have no name.
pub(crate) const REMINDABLE_UNNAMED: [i32; 7] = [68, 88, 92, 93, 101, 104, 105];
