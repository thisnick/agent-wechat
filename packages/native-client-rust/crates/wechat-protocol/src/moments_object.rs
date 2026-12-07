//! The post protobufs Moments replies carry: `micromsg.SnsObject` and the like,
//! comment and tagged-friend entries in it (`micromsg.SnsCommentInfo`).
//!
//! Field numbers follow the official Linux 4.1.13.26 client. As in its
//! protobuf runtime, a repeated scalar field keeps its last value, 32-bit
//! fields keep the low 32 bits of the varint, string fields need not be UTF-8,
//! and unknown fields are ignored.
use crate::protobuf::{self as p, Field, Value};
use anyhow::{bail, ensure, Result};

/// Largest post XML (`ObjectDesc`) accepted from one object.
pub const MAX_OBJECT_DESC_BYTES: usize = 1024 * 1024;
/// Most entries accepted in one like, comment or tagged-friend list.
pub const MAX_INTERACTIONS: usize = 10_000;
const MAX_TEXT_BYTES: usize = 64 * 1024;
const MAX_LIST: usize = 10_000;
const MAX_COMMENT_MEDIA: usize = 64;

/// One Moments post as the server returns it (`micromsg.SnsObject`).
///
/// The post's text, media, location and share card are in [`Self::object_desc`],
/// the post XML (`<TimelineObject>`), kept as received.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct SnsObject {
    /// Post ID (field 1), an unsigned 64-bit value.
    pub id: u64,
    /// Author (field 2).
    pub username: String,
    /// Author's display name (field 3).
    pub nickname: String,
    /// Creation time in Unix seconds (field 4).
    pub create_time: u32,
    /// Post XML from the `ObjectDesc` buffer (field 5); empty when absent.
    pub object_desc: Vec<u8>,
    /// Like flag (field 6). It can stay set after this account unlikes, so
    /// whether this account likes the post is read from [`Self::likes`].
    pub like_flag: u32,
    /// Like count (field 7).
    pub like_count: u32,
    /// Likes (field 9).
    pub likes: Vec<SnsCommentInfo>,
    /// Comment count (field 10).
    pub comment_count: u32,
    /// Comments (field 12).
    pub comments: Vec<SnsCommentInfo>,
    /// Count of tagged friends (field 13).
    pub with_user_count: u32,
    /// Tagged friends (field 15).
    pub with_users: Vec<SnsCommentInfo>,
    /// Extension flags (field 16).
    pub ext_flag: u32,
    /// Nonzero when the post has not changed since this client last stored it
    /// (field 17); such an object carries only its ID.
    pub no_change: u32,
    /// IDs of the groups the post is shared with (field 19, `SnsGroup` field 1).
    pub group_ids: Vec<u64>,
    /// Nonzero when the post is plain text rather than rich text (field 20).
    pub is_not_rich_text: u32,
    /// Users the post is hidden from (field 24).
    pub black_list: Vec<String>,
    /// Deletion flag (field 25). The official client does not read it.
    pub delete_flag: u32,
    /// Users the post is shown to (field 27).
    pub group_users: Vec<String>,
    /// Video pre-download hints (field 30).
    pub predownload: Option<SnsPreDownloadInfo>,
    /// Contact tags the post is hidden from (field 43).
    pub black_contact_tags: Vec<u32>,
    /// Contact tags the post is shown to (field 45).
    pub group_contact_tags: Vec<u32>,
    /// Top-guide value (field 51).
    pub guide_top: u32,
    /// Nonzero for a post pinned to its author's album (field 52).
    pub is_top: u32,
}

/// One like, comment or tagged friend (`micromsg.SnsCommentInfo`).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct SnsCommentInfo {
    /// Who liked, commented or was tagged (field 1).
    pub username: String,
    /// Their display name (field 2).
    pub nickname: String,
    /// Source (field 3).
    pub source: u32,
    /// Entry type (field 4): 1 like, 2 comment, 3 tagged friend.
    pub kind: u32,
    /// Comment text (field 5).
    pub content: String,
    /// Creation time in Unix seconds (field 6).
    pub create_time: u32,
    /// 32-bit comment ID (field 7).
    pub comment_id: i32,
    /// 32-bit ID of the comment this one replies to (field 8).
    pub reply_comment_id: i32,
    /// Author of the comment this one replies to (field 9).
    pub reply_username: String,
    /// Nonzero for plain text (field 10).
    pub is_not_rich_text: u32,
    /// 64-bit ID of the comment this one replies to (field 11).
    pub reply_comment_id2: u64,
    /// 64-bit comment ID (field 12).
    pub comment_id2: u64,
    /// Deletion flag (field 13).
    pub delete_flag: u32,
    /// Comment flags (field 14).
    pub comment_flag: u32,
    /// Stickers in the comment (field 15).
    pub emojis: Vec<SnsEmojiInfo>,
    /// Sticker count (field 16).
    pub emoji_count: u32,
    /// Mention data buffer (field 17), kept as received.
    pub remind_friends_info: Option<Vec<u8>>,
    /// Content type (field 19).
    pub content_type: i32,
    /// Photo count (field 20).
    pub image_count: u32,
    /// Photos in the comment (field 21).
    pub images: Vec<SnsCommentImageInfo>,
}

/// A sticker in a comment (`micromsg.SnsEmojiInfo`).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct SnsEmojiInfo {
    /// Sticker MD5 (field 1).
    pub md5: String,
    /// Sticker details buffer (field 2), a protobuf kept as received.
    pub info: Vec<u8>,
    /// Width (field 3).
    pub width: i32,
    /// Height (field 4).
    pub height: i32,
    /// Size in bytes (field 5).
    pub size: i32,
    /// Description (field 6).
    pub desc: String,
    /// Result code (field 7).
    pub ret: i32,
    /// Expiry time (field 8).
    pub expired_time: u32,
}

/// A photo in a comment (`micromsg.SnsCommentImageInfo`). Every key and index
/// is a string on the wire.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct SnsCommentImageInfo {
    /// Photo address (field 1).
    pub url: String,
    /// Photo token (field 2).
    pub url_token: String,
    /// Photo key (field 3).
    pub key: String,
    /// Photo encryption index (field 4).
    pub enc_idx: String,
    /// Thumbnail address (field 5).
    pub thumb_url: String,
    /// Thumbnail token (field 6).
    pub thumb_url_token: String,
    /// Thumbnail key (field 7).
    pub thumb_key: String,
    /// Thumbnail encryption index (field 8).
    pub thumb_enc_idx: String,
    /// Width (field 9).
    pub width: u32,
    /// Height (field 10).
    pub height: u32,
    /// Height percentage (field 11).
    pub height_percentage: u32,
    /// File size (field 12).
    pub file_size: u32,
    /// Minimum area (field 13).
    pub min_area: u32,
    /// Media ID (field 14).
    pub media_id: String,
    /// MD5 (field 15).
    pub md5: String,
}

/// Video pre-download hints (`micromsg.PreDownloadInfo`).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct SnsPreDownloadInfo {
    /// Percentage to pre-download (field 1).
    pub percent: u32,
    /// Network type allowed to pre-download (field 2).
    pub net_type: u32,
    /// Ranges not to pre-download (field 3).
    pub no_pre_download_range: String,
}

/// The fields of one message, read with the official runtime's rules.
pub(crate) struct Message(Vec<Field>);

impl Message {
    pub(crate) fn decode(raw: &[u8]) -> Result<Self> {
        Ok(Self(p::decode(raw)?))
    }
    fn last(&self, number: u32) -> Option<&Value> {
        self.0
            .iter()
            .rev()
            .find(|f| f.number == number)
            .map(|f| &f.value)
    }
    pub(crate) fn u64(&self, number: u32) -> Result<u64> {
        match self.last(number) {
            None => Ok(0),
            Some(Value::Varint(v)) => Ok(*v),
            Some(_) => bail!("Invalid Moments field {number}"),
        }
    }
    pub(crate) fn u32(&self, number: u32) -> Result<u32> {
        Ok(self.u64(number)? as u32)
    }
    pub(crate) fn i32(&self, number: u32) -> Result<i32> {
        Ok(self.u64(number)? as u32 as i32)
    }
    pub(crate) fn has(&self, number: u32) -> bool {
        self.last(number).is_some()
    }
    pub(crate) fn bytes(&self, number: u32) -> Result<Option<&[u8]>> {
        match self.last(number) {
            None => Ok(None),
            Some(Value::Bytes(v)) => Ok(Some(v)),
            Some(_) => bail!("Invalid Moments field {number}"),
        }
    }
    /// A string field. As in the official client's proto2 runtime, its bytes
    /// are not required to be UTF-8; invalid sequences read as U+FFFD.
    pub(crate) fn text(&self, number: u32) -> Result<String> {
        let bytes = self.bytes(number)?.unwrap_or_default();
        ensure!(bytes.len() <= MAX_TEXT_BYTES, "Moments text too large");
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }
    pub(crate) fn all_bytes(&self, number: u32, limit: usize) -> Result<Vec<&[u8]>> {
        let mut out = Vec::new();
        for field in self.0.iter().filter(|f| f.number == number) {
            let Value::Bytes(v) = &field.value else {
                bail!("Invalid Moments field {number}");
            };
            ensure!(out.len() < limit, "Too many Moments entries");
            out.push(v.as_slice());
        }
        Ok(out)
    }
    /// A repeated `uint32`, packed or not.
    fn packed_u32(&self, number: u32) -> Result<Vec<u32>> {
        let mut out = Vec::new();
        for field in self.0.iter().filter(|f| f.number == number) {
            match &field.value {
                Value::Varint(v) => out.push(*v as u32),
                Value::Bytes(packed) => {
                    let mut offset = 0;
                    while offset < packed.len() {
                        out.push(p::read_varint(packed, &mut offset)? as u32);
                        ensure!(out.len() <= MAX_LIST, "Too many Moments entries");
                    }
                }
                _ => bail!("Invalid Moments field {number}"),
            }
            ensure!(out.len() <= MAX_LIST, "Too many Moments entries");
        }
        Ok(out)
    }
    /// An `SKBuiltinBuffer_t`: field 1 its length, field 2 its bytes.
    pub(crate) fn buffer(&self, number: u32, limit: usize) -> Result<Option<Vec<u8>>> {
        let Some(raw) = self.bytes(number)? else {
            return Ok(None);
        };
        let buffer = Message::decode(raw)?;
        let data = buffer.bytes(2)?.unwrap_or_default();
        ensure!(data.len() <= limit, "Moments buffer too large");
        ensure!(
            !buffer.has(1) || buffer.u64(1)? == data.len() as u64,
            "Moments buffer length mismatch"
        );
        Ok(Some(data.to_vec()))
    }
    /// Repeated `SKBuiltinString_t`: field 1 of each is the string.
    fn strings(&self, number: u32) -> Result<Vec<String>> {
        self.all_bytes(number, MAX_LIST)?
            .into_iter()
            .map(|raw| Message::decode(raw)?.text(1))
            .collect()
    }
}

impl SnsObject {
    /// Decode one `SnsObject`. A zero ID is refused.
    pub fn decode(raw: &[u8]) -> Result<Self> {
        let m = Message::decode(raw)?;
        let id = m.u64(1)?;
        ensure!(id != 0, "Missing Moments object ID");
        let entries = |number| -> Result<Vec<SnsCommentInfo>> {
            m.all_bytes(number, MAX_INTERACTIONS)?
                .into_iter()
                .map(SnsCommentInfo::decode)
                .collect()
        };
        let group_ids = m
            .all_bytes(19, MAX_LIST)?
            .into_iter()
            .map(|raw| Message::decode(raw)?.u64(1))
            .collect::<Result<_>>()?;
        let predownload = m
            .bytes(30)?
            .map(|raw| -> Result<_> {
                let info = Message::decode(raw)?;
                Ok(SnsPreDownloadInfo {
                    percent: info.u32(1)?,
                    net_type: info.u32(2)?,
                    no_pre_download_range: info.text(3)?,
                })
            })
            .transpose()?;
        Ok(Self {
            id,
            username: m.text(2)?,
            nickname: m.text(3)?,
            create_time: m.u32(4)?,
            object_desc: m.buffer(5, MAX_OBJECT_DESC_BYTES)?.unwrap_or_default(),
            like_flag: m.u32(6)?,
            like_count: m.u32(7)?,
            likes: entries(9)?,
            comment_count: m.u32(10)?,
            comments: entries(12)?,
            with_user_count: m.u32(13)?,
            with_users: entries(15)?,
            ext_flag: m.u32(16)?,
            no_change: m.u32(17)?,
            group_ids,
            is_not_rich_text: m.u32(20)?,
            black_list: m.strings(24)?,
            delete_flag: m.u32(25)?,
            group_users: m.strings(27)?,
            predownload,
            black_contact_tags: m.packed_u32(43)?,
            group_contact_tags: m.packed_u32(45)?,
            guide_top: m.u32(51)?,
            is_top: m.u32(52)?,
        })
    }
}

impl SnsCommentInfo {
    /// Decode one `SnsCommentInfo`.
    pub fn decode(raw: &[u8]) -> Result<Self> {
        let m = Message::decode(raw)?;
        let emojis = m
            .all_bytes(15, MAX_COMMENT_MEDIA)?
            .into_iter()
            .map(SnsEmojiInfo::decode)
            .collect::<Result<_>>()?;
        let images = m
            .all_bytes(21, MAX_COMMENT_MEDIA)?
            .into_iter()
            .map(SnsCommentImageInfo::decode)
            .collect::<Result<_>>()?;
        Ok(Self {
            username: m.text(1)?,
            nickname: m.text(2)?,
            source: m.u32(3)?,
            kind: m.u32(4)?,
            content: m.text(5)?,
            create_time: m.u32(6)?,
            comment_id: m.i32(7)?,
            reply_comment_id: m.i32(8)?,
            reply_username: m.text(9)?,
            is_not_rich_text: m.u32(10)?,
            reply_comment_id2: m.u64(11)?,
            comment_id2: m.u64(12)?,
            delete_flag: m.u32(13)?,
            comment_flag: m.u32(14)?,
            emojis,
            emoji_count: m.u32(16)?,
            remind_friends_info: m.buffer(17, MAX_TEXT_BYTES)?,
            content_type: m.i32(19)?,
            image_count: m.u32(20)?,
            images,
        })
    }
}

impl SnsEmojiInfo {
    /// Decode one `SnsEmojiInfo`.
    pub fn decode(raw: &[u8]) -> Result<Self> {
        let m = Message::decode(raw)?;
        Ok(Self {
            md5: m.text(1)?,
            info: m.buffer(2, MAX_TEXT_BYTES)?.unwrap_or_default(),
            width: m.i32(3)?,
            height: m.i32(4)?,
            size: m.i32(5)?,
            desc: m.text(6)?,
            ret: m.i32(7)?,
            expired_time: m.u32(8)?,
        })
    }
}

impl SnsCommentImageInfo {
    /// Decode one `SnsCommentImageInfo`.
    pub fn decode(raw: &[u8]) -> Result<Self> {
        let m = Message::decode(raw)?;
        Ok(Self {
            url: m.text(1)?,
            url_token: m.text(2)?,
            key: m.text(3)?,
            enc_idx: m.text(4)?,
            thumb_url: m.text(5)?,
            thumb_url_token: m.text(6)?,
            thumb_key: m.text(7)?,
            thumb_enc_idx: m.text(8)?,
            width: m.u32(9)?,
            height: m.u32(10)?,
            height_percentage: m.u32(11)?,
            file_size: m.u32(12)?,
            min_area: m.u32(13)?,
            media_id: m.text(14)?,
            md5: m.text(15)?,
        })
    }
}
