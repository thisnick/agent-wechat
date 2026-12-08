//! Moments sync (CGI 214 `mmsnssync`) and the like, comment, mention and
//! deletion notices it carries (`micromsg.SnsActionGroup`, command 46).
//!
//! Fields follow the official Linux 4.1.13.26 client. The key sent and
//! returned is the account's one sync key, the one NewSync uses: the caller
//! merges [`SyncReply::key`] into its stored key with
//! [`apply_cursor`](crate::wire::apply_cursor) (code 0), which keeps key IDs
//! the reply leaves out and takes the larger value of each, as the official
//! client merges both replies. The official client sends one request per
//! trigger and never repeats it for [`SyncReply::continue_flag`].
use super::object::{Message, SnsCommentImageInfo, SnsEmojiInfo};
use crate::{protobuf as p, AccountState};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};

/// CGI number of the Moments sync request (`mmsnssync`).
pub const SYNC_CGI: u16 = 214;
/// Path of the Moments sync request.
pub const SYNC_PATH: &str = "/cgi-bin/micromsg-bin/mmsnssync";
/// The Moments sync selector: the request's field 2, and the bit of a push
/// notification's selector, a heartbeat's selector or a NewSync reply's
/// continue flag that asks for a Moments sync.
pub const SYNC_SELECTOR: u32 = 0x100;
/// Sync command carrying a post (`micromsg.SnsObject`).
pub const SYNC_CMD_OBJECT: i32 = 45;
/// Sync command carrying a like, comment, mention or deletion
/// (`micromsg.SnsActionGroup`).
pub const SYNC_CMD_ACTION_GROUP: i32 = 46;
/// Most commands accepted in one sync reply.
pub const MAX_SYNC_COMMANDS: usize = 4096;
const MAX_KEY_BYTES: usize = 64 * 1024;
const MAX_REPLY_BYTES: usize = 16 * 1024 * 1024;
const MAX_ACTION_MEDIA: usize = 64;
const MAX_BUFFER_BYTES: usize = 1024 * 1024;
/// The declared code a reply that cannot be decoded is raised with.
const REPLY_INVALID: &str = "moments_reply_invalid";

/// One Moments sync reply (`SnsSyncResponse`). Every command is kept, in
/// order, whatever its ID.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncReply {
    /// The commands of field 2 (`CmdList`), as received.
    pub commands: Vec<SyncItem>,
    /// Field 3 (`ContinueFlag`). The official client never reads it.
    pub continue_flag: u32,
    /// Field 4 (`KeyBuf`): a serialized `micromsg.SyncKey`, or empty.
    pub key: Vec<u8>,
}

/// One command of a sync reply (`CmdItem`).
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncItem {
    /// Command ID (field 1): [`SYNC_CMD_OBJECT`], [`SYNC_CMD_ACTION_GROUP`] or
    /// one this build does not apply.
    pub id: i32,
    /// The command's bytes (field 2, an `SKBuiltinBuffer_t`).
    pub payload: Vec<u8>,
}

/// What an action does (`SnsAction.Type`), as the official client names the
/// values it handles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnsActionKind {
    /// 1: a like.
    Like,
    /// 2: a comment or a reply.
    Comment,
    /// 4: this account was mentioned or tagged.
    Mention,
    /// 7: a like on an advertisement.
    AdLike,
    /// 8: a comment on an advertisement.
    AdComment,
    /// 9: a comment was deleted.
    DeleteComment,
    /// 10: an action on an advertisement.
    AdAction,
    /// 11: the post was deleted.
    DeletePost,
}

impl SnsActionKind {
    /// The kind of a wire value, or `None` for a value the official client
    /// does not handle.
    pub fn from_wire(value: u32) -> Option<Self> {
        Some(match value {
            1 => Self::Like,
            2 => Self::Comment,
            4 => Self::Mention,
            7 => Self::AdLike,
            8 => Self::AdComment,
            9 => Self::DeleteComment,
            10 => Self::AdAction,
            11 => Self::DeletePost,
            _ => return None,
        })
    }
    /// The wire value.
    pub fn wire(self) -> u32 {
        match self {
            Self::Like => 1,
            Self::Comment => 2,
            Self::Mention => 4,
            Self::AdLike => 7,
            Self::AdComment => 8,
            Self::DeleteComment => 9,
            Self::AdAction => 10,
            Self::DeletePost => 11,
        }
    }
    /// Whether the official client's advertising handler, not its Moments
    /// manager, takes this kind.
    pub fn is_advertising(self) -> bool {
        matches!(self, Self::AdLike | Self::AdComment | Self::AdAction)
    }
}

/// One like, comment, mention or deletion notice (`micromsg.SnsActionGroup`).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct SnsActionGroup {
    /// The post's ID (field 1).
    pub id: u64,
    /// Field 2.
    pub parent_id: u64,
    /// The action (field 3).
    pub current: SnsAction,
    /// Field 3's bytes as received, or empty when absent.
    pub current_raw: Vec<u8>,
    /// The comment a reply answers (field 4), when present.
    pub refer: Option<SnsAction>,
    /// Field 4's bytes as received, or empty when absent.
    pub refer_raw: Vec<u8>,
    /// The notice's client ID (field 5).
    pub client_id: String,
    /// The post's creation time in Unix seconds (field 6). The official client
    /// orders a reply's notices by it.
    pub object_create_time: u32,
}

/// One action (`micromsg.SnsAction`).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct SnsAction {
    /// Who acted (field 1).
    pub from_username: String,
    /// Field 2: the post's author, also for a reply.
    pub to_username: String,
    /// Display name of who acted (field 3).
    pub from_nickname: String,
    /// Field 4.
    pub to_nickname: String,
    /// What the action does (field 5); see [`SnsActionKind`].
    pub kind: u32,
    /// Field 6.
    pub source: u32,
    /// Creation time in Unix seconds (field 7).
    pub create_time: u32,
    /// Comment text (field 8).
    pub content: String,
    /// 32-bit ID of the comment a reply answers (field 9).
    pub reply_comment_id: i32,
    /// 32-bit comment ID (field 10).
    pub comment_id: i32,
    /// Nonzero for plain text (field 11).
    pub is_not_rich_text: u32,
    /// 64-bit ID of the comment a reply answers (field 12).
    pub reply_comment_id2: u64,
    /// 64-bit comment ID (field 13).
    pub comment_id2: u64,
    /// Field 14, an `SKBuiltinBuffer_t`, kept as received.
    pub hb_buffer: Option<Vec<u8>>,
    /// Comment flags (field 15): 0x2 the post's notices are muted, 0x20000
    /// the action concerns this account.
    pub comment_flag: u32,
    /// Mention data (field 16, `micromsg.RemindFriendsInfo`), kept as received.
    pub remind_friends_info: Option<Vec<u8>>,
    /// Stickers (field 17).
    pub emojis: Vec<SnsEmojiInfo>,
    /// Sticker count (field 18).
    pub emoji_count: u32,
    /// Field 22, an `int32` the official field tables describe both as a
    /// content type and as a flag.
    pub field22: i32,
    /// What a comment holds (field 23): 0 text (and a like), 1 a photo, 2 a
    /// sticker. The official client sets it when it comments.
    pub comment_content_type: i32,
    /// Photo count (field 24).
    pub image_count: u32,
    /// Photos (field 25).
    pub images: Vec<SnsCommentImageInfo>,
}

impl SnsAction {
    /// The action's kind, or `None` for a value the official client does not
    /// handle.
    pub fn action_kind(&self) -> Option<SnsActionKind> {
        SnsActionKind::from_wire(self.kind)
    }

    /// Decode one `SnsAction`.
    pub fn decode(raw: &[u8]) -> Result<Self> {
        Self::decode_at(raw, "SnsAction".into())
    }

    fn decode_at(raw: &[u8], path: String) -> Result<Self> {
        let m = Message::decode(raw, path)?;
        let emojis = m
            .entries(17, "SnsEmojiInfoList", MAX_ACTION_MEDIA)?
            .into_iter()
            .map(|(path, raw)| SnsEmojiInfo::decode_at(raw, path))
            .collect::<Result<_>>()?;
        let images = m
            .entries(25, "SnsCommentImageInfoList", MAX_ACTION_MEDIA)?
            .into_iter()
            .map(|(path, raw)| SnsCommentImageInfo::decode_at(raw, path))
            .collect::<Result<_>>()?;
        let remind = m.bytes(16).map(<[u8]>::to_vec);
        if remind.as_ref().is_some_and(|r| r.len() > MAX_BUFFER_BYTES) {
            anyhow::bail!(
                "{} field 16: over the {MAX_BUFFER_BYTES}-byte limit",
                m.path()
            );
        }
        Ok(Self {
            from_username: m.text(1)?,
            to_username: m.text(2)?,
            from_nickname: m.text(3)?,
            to_nickname: m.text(4)?,
            kind: m.u32(5),
            source: m.u32(6),
            create_time: m.u32(7),
            content: m.text(8)?,
            reply_comment_id: m.i32(9),
            comment_id: m.i32(10),
            is_not_rich_text: m.u32(11),
            reply_comment_id2: m.u64(12),
            comment_id2: m.u64(13),
            hb_buffer: m.buffer(14, "HBBuffer", MAX_BUFFER_BYTES)?,
            comment_flag: m.u32(15),
            remind_friends_info: remind,
            emojis,
            emoji_count: m.u32(18),
            field22: m.i32(22),
            comment_content_type: m.i32(23),
            image_count: m.u32(24),
            images,
        })
    }
}

impl SnsActionGroup {
    /// Decode one `SnsActionGroup`. A zero post ID is refused.
    pub fn decode(raw: &[u8]) -> Result<Self> {
        let m = Message::decode(raw, "SnsActionGroup")?;
        let id = m.u64(1);
        ensure!(id != 0, "{} field 1: missing Id", m.path());
        let path = |name: &str| format!("{}.{name}", m.path());
        let current_raw = m.bytes(3).unwrap_or_default().to_vec();
        let refer_raw = m.bytes(4).map(<[u8]>::to_vec);
        Ok(Self {
            id,
            parent_id: m.u64(2),
            current: SnsAction::decode_at(&current_raw, path("CurrentAction"))?,
            current_raw,
            refer: refer_raw
                .as_deref()
                .map(|raw| SnsAction::decode_at(raw, path("ReferAction")))
                .transpose()?,
            refer_raw: refer_raw.unwrap_or_default(),
            client_id: m.text(5)?,
            object_create_time: m.u32(6),
        })
    }
}

impl crate::wire::Heartbeat {
    /// Whether this heartbeat's selector asks for message work: bit 1, 2 or 4.
    pub fn requests_message_sync(&self) -> bool {
        self.selector & 7 != 0
    }
    /// Whether this heartbeat's selector has the Moments sync bit,
    /// [`SYNC_SELECTOR`], as the official client's periodic check reads it.
    pub fn requests_moments_sync(&self) -> bool {
        self.selector & SYNC_SELECTOR != 0
    }
}

impl crate::wire::SyncBatch {
    /// Whether this NewSync reply's continue flag (`flags`, its field 3, every
    /// bit as received) asks for a Moments sync, as the official client reads
    /// it after every NewSync reply.
    pub fn requests_moments_sync(&self) -> bool {
        self.flags & SYNC_SELECTOR != 0
    }
}

/// Build a Moments sync request (`SnsSyncRequest`): field 1 the base request,
/// field 2 [`SYNC_SELECTOR`] and field 3 the account's sync key. An empty key
/// is sent as one zero byte, as the official client sends it.
pub fn sync_request(state: &AccountState, key: &[u8]) -> Result<Vec<u8>> {
    ensure!(key.len() <= MAX_KEY_BYTES, "Moments sync key too large");
    let key: &[u8] = if key.is_empty() { &[0] } else { key };
    p::message(&[
        p::bytes(1, &crate::wire::base_request(&state.device, state.uin, 0)?),
        p::uint(2, u64::from(SYNC_SELECTOR)),
        p::bytes(3, &p::buffer(key)),
    ])
}

/// Decode a Moments sync reply. A nonzero `BaseResponse` code is a
/// [`ServiceRejected`](crate::ServiceRejected) error; a reply that cannot be
/// decoded, or whose key is not a sync key, is raised with the code
/// `moments_reply_invalid`. Commands are kept as received, unknown ones too;
/// their payloads are decoded by the caller.
pub fn decode_sync(raw: &[u8]) -> Result<SyncReply> {
    let decode = || -> Result<Message<'_>> {
        ensure!(
            raw.len() <= MAX_REPLY_BYTES,
            "SnsSyncResponse: {} bytes over the {MAX_REPLY_BYTES}-byte limit",
            raw.len()
        );
        Message::decode(raw, "SnsSyncResponse")
    };
    let m = decode().context(REPLY_INVALID)?;
    let code = super::pages::base_code(&m).context(REPLY_INVALID)?;
    crate::ServiceRejected::check(crate::Service::Moments, code)?;
    let reply = || -> Result<SyncReply> {
        let mut commands = Vec::new();
        if let Some(list) = m.child(2, "CmdList")? {
            for (path, item) in list.entries(2, "CmdList", MAX_SYNC_COMMANDS)? {
                let item = Message::decode(item, path)?;
                commands.push(SyncItem {
                    id: item.i32(1),
                    payload: item
                        .buffer(2, "CmdBuf", MAX_REPLY_BYTES)?
                        .unwrap_or_default(),
                });
            }
        }
        let key = m.buffer(4, "KeyBuf", MAX_KEY_BYTES)?.unwrap_or_default();
        if !key.is_empty() {
            crate::wire::decode_cursor(&key).context("SnsSyncResponse field 4: not a SyncKey")?;
        }
        Ok(SyncReply {
            commands,
            continue_flag: m.u32(3),
            key,
        })
    };
    reply().context(REPLY_INVALID)
}
