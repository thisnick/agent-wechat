//! The post protobufs Moments replies carry: `micromsg.SnsObject` and the like,
//! comment and tagged-friend entries in it (`micromsg.SnsCommentInfo`).
//!
//! Field numbers follow the official Linux 4.1.13.26 client. Fields are read
//! as its generated protobuf parsers read them: a repeated scalar field keeps
//! its last value, 32-bit fields keep the low 32 bits of the varint (so an
//! `int32` sent as a 10-byte negative varint reads back), repeated scalars
//! may be packed or not, string fields need not be UTF-8, and a field with an
//! unknown number, or a known number but an unexpected wire type, is skipped,
//! groups included. Only a message whose bytes do not parse fails; its error
//! names the message's path, the field and what was found, never data.
use anyhow::{bail, Result};

/// Largest post XML (`ObjectDesc`) accepted from one object.
pub const MAX_OBJECT_DESC_BYTES: usize = 1024 * 1024;
/// Most entries accepted in one like, comment or tagged-friend list.
pub const MAX_INTERACTIONS: usize = 10_000;
const MAX_TEXT_BYTES: usize = 1024 * 1024;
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

/// One field's value as the wire format carries it.
#[derive(Clone, Copy)]
enum Wire<'a> {
    Varint(u64),
    Fixed,
    Bytes(&'a [u8]),
}

const MAX_FIELDS: usize = 65_536;
const MAX_GROUP_DEPTH: usize = 32;

fn varint(raw: &[u8], offset: &mut usize) -> Option<u64> {
    let mut value = 0u64;
    for i in 0..10 {
        let byte = *raw.get(*offset)?;
        *offset += 1;
        value |= u64::from(byte & 0x7f) << (7 * i);
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

/// A post's ID (field 1) from its raw bytes when the post itself could not be
/// decoded: from its fields when they parse, else from a leading field 1
/// varint. `None` when neither gives a nonzero ID.
pub(crate) fn object_id(raw: &[u8]) -> Option<u64> {
    let id = match Message::decode(raw, "SnsObject") {
        Ok(m) => m.u64(1),
        Err(_) => {
            let mut offset = 0;
            match varint(raw, &mut offset) {
                Some(8) => varint(raw, &mut offset)?,
                _ => return None,
            }
        }
    };
    (id != 0).then_some(id)
}

/// The fields of one message, read with the official parsers' rules, and the
/// message's path for error messages (such as `SnsObject.CommentUserList[2]`).
pub(crate) struct Message<'a> {
    path: String,
    fields: Vec<(u32, Wire<'a>)>,
}

impl<'a> Message<'a> {
    /// Parse a message's fields. Groups are skipped; a malformed tag, length
    /// or wire type fails, naming where.
    pub(crate) fn decode(raw: &'a [u8], path: impl Into<String>) -> Result<Self> {
        let path = path.into();
        let mut fields = Vec::new();
        let mut offset = 0;
        let mut groups: Vec<u32> = Vec::new();
        while offset < raw.len() {
            let at = offset;
            let Some(key) = varint(raw, &mut offset) else {
                bail!("{path}: truncated field tag at byte {at}");
            };
            let number = key >> 3;
            if number == 0 || number >= 1 << 29 {
                bail!("{path}: field number {number} at byte {at} is out of range");
            }
            let number = number as u32;
            let value = match key & 7 {
                0 => match varint(raw, &mut offset) {
                    Some(v) => Wire::Varint(v),
                    None => bail!("{path} field {number}: truncated varint at byte {at}"),
                },
                wire @ (1 | 5) => {
                    let width = if wire == 1 { 8 } else { 4 };
                    if raw.len() - offset < width {
                        bail!("{path} field {number}: truncated {width}-byte value at byte {at}");
                    }
                    offset += width;
                    Wire::Fixed
                }
                2 => {
                    let Some(length) = varint(raw, &mut offset) else {
                        bail!("{path} field {number}: truncated length at byte {at}");
                    };
                    let left = raw.len() - offset;
                    if length > left as u64 {
                        bail!(
                            "{path} field {number}: length-delimited value of {length} bytes at byte {at} runs past the end ({left} left)"
                        );
                    }
                    let value = &raw[offset..offset + length as usize];
                    offset += length as usize;
                    Wire::Bytes(value)
                }
                3 => {
                    if groups.len() >= MAX_GROUP_DEPTH {
                        bail!("{path} field {number}: groups nested too deep at byte {at}");
                    }
                    groups.push(number);
                    continue;
                }
                4 => {
                    if groups.pop() != Some(number) {
                        bail!("{path} field {number}: end of a group never started at byte {at}");
                    }
                    continue;
                }
                wire => bail!("{path} field {number}: invalid wire type {wire} at byte {at}"),
            };
            // Fields inside a group belong to it, which no Moments message
            // uses: skip them with the group.
            if groups.is_empty() {
                if fields.len() >= MAX_FIELDS {
                    bail!("{path}: more than {MAX_FIELDS} fields");
                }
                fields.push((number, value));
            }
        }
        if let Some(number) = groups.last() {
            bail!("{path} field {number}: group without an end");
        }
        Ok(Self { path, fields })
    }
    fn occurrences(&self, number: u32) -> impl DoubleEndedIterator<Item = Wire<'a>> + '_ {
        self.fields
            .iter()
            .filter(move |(n, _)| *n == number)
            .map(|(_, value)| *value)
    }
    /// The last varint value of a scalar field, or 0.
    pub(crate) fn u64(&self, number: u32) -> u64 {
        self.occurrences(number)
            .rev()
            .find_map(|value| match value {
                Wire::Varint(v) => Some(v),
                _ => None,
            })
            .unwrap_or(0)
    }
    pub(crate) fn u32(&self, number: u32) -> u32 {
        self.u64(number) as u32
    }
    pub(crate) fn i32(&self, number: u32) -> i32 {
        self.u64(number) as u32 as i32
    }
    /// Whether a scalar field is present.
    pub(crate) fn has(&self, number: u32) -> bool {
        self.occurrences(number)
            .any(|value| matches!(value, Wire::Varint(_)))
    }
    /// The last length-delimited value of a field.
    pub(crate) fn bytes(&self, number: u32) -> Option<&'a [u8]> {
        self.occurrences(number)
            .rev()
            .find_map(|value| match value {
                Wire::Bytes(v) => Some(v),
                _ => None,
            })
    }
    /// A string field. As in the official client's proto2 runtime, its bytes
    /// are not required to be UTF-8; invalid sequences read as U+FFFD.
    pub(crate) fn text(&self, number: u32) -> Result<String> {
        let bytes = self.bytes(number).unwrap_or_default();
        if bytes.len() > MAX_TEXT_BYTES {
            bail!(
                "{} field {number}: string of {} bytes over the {MAX_TEXT_BYTES}-byte limit",
                self.path,
                bytes.len()
            );
        }
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }
    /// The entries of a repeated message field, with each one's path.
    pub(crate) fn entries(
        &self,
        number: u32,
        name: &str,
        limit: usize,
    ) -> Result<Vec<(String, &'a [u8])>> {
        let mut out = Vec::new();
        for value in self.occurrences(number) {
            if let Wire::Bytes(raw) = value {
                if out.len() == limit {
                    bail!(
                        "{}.{name} (field {number}): more than {limit} entries",
                        self.path
                    );
                }
                out.push((format!("{}.{name}[{}]", self.path, out.len()), raw));
            }
        }
        Ok(out)
    }
    /// Where this message sits, for error messages.
    pub(crate) fn path(&self) -> &str {
        &self.path
    }
    /// A nested message field, with its path.
    pub(crate) fn child(&self, number: u32, name: &str) -> Result<Option<Message<'a>>> {
        self.bytes(number)
            .map(|raw| Message::decode(raw, format!("{}.{name}", self.path)))
            .transpose()
    }
    /// A repeated `uint32`, packed or not.
    fn check_list(&self, number: u32, name: &str, len: usize) -> Result<()> {
        if len > MAX_LIST {
            bail!(
                "{}.{name} (field {number}): more than {MAX_LIST} entries",
                self.path
            );
        }
        Ok(())
    }
    fn packed_u32(&self, number: u32, name: &str) -> Result<Vec<u32>> {
        let mut out = Vec::new();
        for value in self.occurrences(number) {
            match value {
                Wire::Varint(v) => out.push(v as u32),
                Wire::Bytes(packed) => {
                    let mut offset = 0;
                    while offset < packed.len() {
                        let Some(v) = varint(packed, &mut offset) else {
                            bail!(
                                "{}.{name} (field {number}): malformed packed list",
                                self.path
                            );
                        };
                        out.push(v as u32);
                        self.check_list(number, name, out.len())?;
                    }
                }
                Wire::Fixed => {}
            }
            self.check_list(number, name, out.len())?;
        }
        Ok(out)
    }
    /// An `SKBuiltinBuffer_t`: its bytes (field 2). Its length field (1) is
    /// not checked against them.
    pub(crate) fn buffer(&self, number: u32, name: &str, limit: usize) -> Result<Option<Vec<u8>>> {
        let Some(buffer) = self.child(number, name)? else {
            return Ok(None);
        };
        let data = buffer.bytes(2).unwrap_or_default();
        if data.len() > limit {
            bail!(
                "{} field 2: {} bytes over the {limit}-byte limit",
                buffer.path,
                data.len()
            );
        }
        Ok(Some(data.to_vec()))
    }
    /// Repeated `SKBuiltinString_t`: field 1 of each is the string.
    fn strings(&self, number: u32, name: &str) -> Result<Vec<String>> {
        self.entries(number, name, MAX_LIST)?
            .into_iter()
            .map(|(path, raw)| Message::decode(raw, path)?.text(1))
            .collect()
    }
}

impl SnsObject {
    /// Decode one `SnsObject`. A zero ID is refused.
    pub fn decode(raw: &[u8]) -> Result<Self> {
        Self::decode_at(raw, "SnsObject")
    }

    pub(crate) fn decode_at(raw: &[u8], path: impl Into<String>) -> Result<Self> {
        let m = Message::decode(raw, path)?;
        let id = m.u64(1);
        if id == 0 {
            bail!("{} field 1: missing Id", m.path);
        }
        let entries = |number, name| -> Result<Vec<SnsCommentInfo>> {
            m.entries(number, name, MAX_INTERACTIONS)?
                .into_iter()
                .map(|(path, raw)| SnsCommentInfo::decode_at(raw, path))
                .collect()
        };
        let group_ids = m
            .entries(19, "GroupList", MAX_LIST)?
            .into_iter()
            .map(|(path, raw)| Ok(Message::decode(raw, path)?.u64(1)))
            .collect::<Result<_>>()?;
        let predownload = m.child(30, "PreDownloadInfo")?.map(|info| -> Result<_> {
            Ok(SnsPreDownloadInfo {
                percent: info.u32(1),
                net_type: info.u32(2),
                no_pre_download_range: info.text(3)?,
            })
        });
        Ok(Self {
            id,
            username: m.text(2)?,
            nickname: m.text(3)?,
            create_time: m.u32(4),
            object_desc: m
                .buffer(5, "ObjectDesc", MAX_OBJECT_DESC_BYTES)?
                .unwrap_or_default(),
            like_flag: m.u32(6),
            like_count: m.u32(7),
            likes: entries(9, "LikeUserList")?,
            comment_count: m.u32(10),
            comments: entries(12, "CommentUserList")?,
            with_user_count: m.u32(13),
            with_users: entries(15, "WithUserList")?,
            ext_flag: m.u32(16),
            no_change: m.u32(17),
            group_ids,
            is_not_rich_text: m.u32(20),
            black_list: m.strings(24, "BlackList")?,
            delete_flag: m.u32(25),
            group_users: m.strings(27, "GroupUser")?,
            predownload: predownload.transpose()?,
            black_contact_tags: m.packed_u32(43, "BlackContactTagIdList")?,
            group_contact_tags: m.packed_u32(45, "GroupContactTagIdList")?,
            guide_top: m.u32(51),
            is_top: m.u32(52),
        })
    }
}

impl SnsCommentInfo {
    /// Decode one `SnsCommentInfo`.
    pub fn decode(raw: &[u8]) -> Result<Self> {
        Self::decode_at(raw, "SnsCommentInfo".into())
    }

    fn decode_at(raw: &[u8], path: String) -> Result<Self> {
        let m = Message::decode(raw, path)?;
        let emojis = m
            .entries(15, "SnsEmojiInfoList", MAX_COMMENT_MEDIA)?
            .into_iter()
            .map(|(path, raw)| SnsEmojiInfo::decode_at(raw, path))
            .collect::<Result<_>>()?;
        let images = m
            .entries(21, "SnsCommentImageInfoList", MAX_COMMENT_MEDIA)?
            .into_iter()
            .map(|(path, raw)| SnsCommentImageInfo::decode_at(raw, path))
            .collect::<Result<_>>()?;
        Ok(Self {
            username: m.text(1)?,
            nickname: m.text(2)?,
            source: m.u32(3),
            kind: m.u32(4),
            content: m.text(5)?,
            create_time: m.u32(6),
            comment_id: m.i32(7),
            reply_comment_id: m.i32(8),
            reply_username: m.text(9)?,
            is_not_rich_text: m.u32(10),
            reply_comment_id2: m.u64(11),
            comment_id2: m.u64(12),
            delete_flag: m.u32(13),
            comment_flag: m.u32(14),
            emojis,
            emoji_count: m.u32(16),
            remind_friends_info: m.buffer(17, "RemindFriendsInfo", MAX_TEXT_BYTES)?,
            content_type: m.i32(19),
            image_count: m.u32(20),
            images,
        })
    }
}

impl SnsEmojiInfo {
    /// Decode one `SnsEmojiInfo`.
    pub fn decode(raw: &[u8]) -> Result<Self> {
        Self::decode_at(raw, "SnsEmojiInfo".into())
    }

    pub(crate) fn decode_at(raw: &[u8], path: String) -> Result<Self> {
        let m = Message::decode(raw, path)?;
        Ok(Self {
            md5: m.text(1)?,
            info: m
                .buffer(2, "EmojiInfoBuf", MAX_TEXT_BYTES)?
                .unwrap_or_default(),
            width: m.i32(3),
            height: m.i32(4),
            size: m.i32(5),
            desc: m.text(6)?,
            ret: m.i32(7),
            expired_time: m.u32(8),
        })
    }
}

impl SnsCommentImageInfo {
    /// Decode one `SnsCommentImageInfo`.
    pub fn decode(raw: &[u8]) -> Result<Self> {
        Self::decode_at(raw, "SnsCommentImageInfo".into())
    }

    pub(crate) fn decode_at(raw: &[u8], path: String) -> Result<Self> {
        let m = Message::decode(raw, path)?;
        Ok(Self {
            url: m.text(1)?,
            url_token: m.text(2)?,
            key: m.text(3)?,
            enc_idx: m.text(4)?,
            thumb_url: m.text(5)?,
            thumb_url_token: m.text(6)?,
            thumb_key: m.text(7)?,
            thumb_enc_idx: m.text(8)?,
            width: m.u32(9),
            height: m.u32(10),
            height_percentage: m.u32(11),
            file_size: m.u32(12),
            min_area: m.u32(13),
            media_id: m.text(14)?,
            md5: m.text(15)?,
        })
    }
}
