//! Reading Moments interaction notices (`SnsMessage_tmp3`).
use crate::{ProfileError, ProfileReader, Result};
use rusqlite::types::Value;

/// Most notices one read returns.
pub const MAX_MOMENT_NOTICES: usize = 200;

/// One stored interaction notice, as `SnsMessage_tmp3` holds it.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct MomentNoticeRecord {
    /// `local_id`: the row's own ID, never reused.
    pub local_id: i64,
    /// `create_time`, in Unix seconds.
    pub create_time: u32,
    /// `type`: 1 like, 2 comment, 4 mention.
    pub kind: u32,
    /// `feed_id`: the post's ID.
    pub feed_id: u64,
    /// `is_unread`.
    pub is_unread: bool,
    /// `from_username`: who acted.
    pub from_username: String,
    /// `from_nickname`.
    pub from_nickname: String,
    /// `to_username`.
    pub to_username: String,
    /// `content`: comment text.
    pub content: String,
    /// `comment_id`.
    pub comment_id: i32,
    /// `comment64_id`.
    pub comment64_id: u64,
    /// `comment_flag`.
    pub comment_flag: u32,
    /// `is_relative_me`.
    pub is_relative_me: bool,
    /// The action's `ReplyCommentId` (field 9 of `serialized_comment_buf`).
    pub reply_comment_id: i32,
    /// The action's `ReplyCommentId2` (field 12 of `serialized_comment_buf`).
    pub reply_comment_id2: u64,
    /// Whether the notice stores an answered comment (`serialized_ref_buf`
    /// is not empty).
    pub has_reference: bool,
    /// The answered comment's author (field 1 of `serialized_ref_buf`).
    pub reference_username: String,
}

impl MomentNoticeRecord {
    /// Whether the notice is a reply to another comment, as its stored action
    /// says: a comment with an answered comment or a reply comment ID.
    pub fn is_reply(&self) -> bool {
        self.kind == super::MOMENT_ACTION_COMMENT
            && (self.has_reference || self.reply_comment_id != 0 || self.reply_comment_id2 != 0)
    }
}

/// The fields of a stored action; an unreadable buffer reads as empty.
fn action_fields(raw: &[u8]) -> Vec<(u32, u8, &[u8])> {
    crate::reader::protobuf_fields(raw).unwrap_or_default()
}

/// The last varint of field `number`, or 0.
fn varint(fields: &[(u32, u8, &[u8])], number: u32) -> u64 {
    fields
        .iter()
        .rev()
        .find(|(n, wire, _)| *n == number && *wire == 0)
        .map(|(_, _, value)| {
            let mut out = 0u64;
            for (i, byte) in value.iter().take(10).enumerate() {
                out |= u64::from(byte & 0x7f) << (7 * i);
            }
            out
        })
        .unwrap_or(0)
}

/// The last length-delimited field `number` as text, or empty.
fn text(fields: &[(u32, u8, &[u8])], number: u32) -> String {
    fields
        .iter()
        .rev()
        .find(|(n, wire, _)| *n == number && *wire == 2)
        .map(|(_, _, value)| String::from_utf8_lossy(value).into_owned())
        .unwrap_or_default()
}

type NoticeRow = (
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<Vec<u8>>,
    Option<Vec<u8>>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
);

fn record(row: NoticeRow) -> MomentNoticeRecord {
    let (id, time, kind, feed, unread, from, nick, to, content, comment, refer, cid, c64, flag, me) =
        row;
    let comment = comment.unwrap_or_default();
    let refer = refer.unwrap_or_default();
    let action = action_fields(&comment);
    let reference = action_fields(&refer);
    MomentNoticeRecord {
        local_id: id.unwrap_or(0),
        create_time: time.unwrap_or(0) as u32,
        kind: kind.unwrap_or(0) as u32,
        feed_id: feed.unwrap_or(0) as u64,
        is_unread: unread.unwrap_or(0) != 0,
        from_username: from.unwrap_or_default(),
        from_nickname: nick.unwrap_or_default(),
        to_username: to.unwrap_or_default(),
        content: content.unwrap_or_default(),
        comment_id: cid.unwrap_or(0) as i32,
        comment64_id: c64.unwrap_or(0) as u64,
        comment_flag: flag.unwrap_or(0) as u32,
        is_relative_me: me.unwrap_or(0) != 0,
        reply_comment_id: varint(&action, 9) as u32 as i32,
        reply_comment_id2: varint(&action, 12),
        has_reference: !refer.is_empty(),
        reference_username: text(&reference, 1),
    }
}

impl ProfileReader {
    /// Up to `limit` (at most [`MAX_MOMENT_NOTICES`]) interaction notices,
    /// newest first as the official index orders them (creation time, then
    /// row ID), starting below the notice `before` when given; only unread
    /// ones with `unread_only`. Notices of deleted comments are left out. An
    /// absent `sns.db` has none, and so has a `before` that names no notice.
    pub fn moment_notices(
        &self,
        before: Option<i64>,
        limit: usize,
        unread_only: bool,
    ) -> Result<Vec<MomentNoticeRecord>> {
        if limit == 0 || limit > MAX_MOMENT_NOTICES {
            return Err(ProfileError::InvalidQuery);
        }
        let Some(db) = self.open_sns(true)? else {
            return Ok(vec![]);
        };
        let mut conditions = vec!["coalesce(del_status,0)!=1".to_owned()];
        let mut values = Vec::new();
        if unread_only {
            conditions.push("is_unread=1".to_owned());
        }
        if let Some(before) = before {
            values.push(Value::Integer(before));
            let n = values.len();
            conditions.push(format!(
                "(coalesce(create_time,0),local_id)<(SELECT coalesce(create_time,0),local_id \
                 FROM SnsMessage_tmp3 WHERE local_id=?{n})"
            ));
        }
        values.push(Value::Integer(limit as i64));
        let sql = format!(
            "SELECT local_id,create_time,type,feed_id,is_unread,from_username,from_nickname,\
             to_username,content,serialized_comment_buf,serialized_ref_buf,comment_id,comment64_id,\
             comment_flag,is_relative_me FROM SnsMessage_tmp3 WHERE {} \
             ORDER BY create_time DESC,local_id DESC LIMIT ?{}",
            conditions.join(" AND "),
            values.len()
        );
        let mut query = db.prepare(&sql)?;
        let rows = query
            .query_map(rusqlite::params_from_iter(values), |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                    r.get(10)?,
                    r.get(11)?,
                    r.get(12)?,
                    r.get(13)?,
                    r.get(14)?,
                ))
            })?
            .collect::<std::result::Result<Vec<NoticeRow>, _>>()?;
        Ok(rows.into_iter().map(record).collect())
    }
}
