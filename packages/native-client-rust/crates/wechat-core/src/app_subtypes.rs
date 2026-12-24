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

/// The application messages the official Linux client offers a reminder for. A
/// transfer ([`TRANSFER`]) is offered one too, but only when it was received.
pub(crate) const REMINDABLE: [i32; 24] = [
    1,
    3,
    LINK,
    FILE,
    STICKER,
    CHAT_HISTORY,
    24,
    MINI_PROGRAM,
    MINI_PROGRAM_ALTERNATE,
    50,
    CHANNELS_VIDEO,
    53,
    57,
    63,
    68,
    87,
    88,
    92,
    93,
    101,
    104,
    105,
    FILE_VARIANT,
    139,
];
/// A WeChat Pay transfer (49/2000).
pub(crate) const TRANSFER: i32 = 2000;
