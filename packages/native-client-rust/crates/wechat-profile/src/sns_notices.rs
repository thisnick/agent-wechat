//! Reading Moments interaction notices (`SnsMessage_tmp3`).
use super::sync::{notice_condition, retract_condition, MAX_WRITES};
use super::MomentSyncWrite;
use crate::{ProfileError, ProfileReader, Result};
use rusqlite::types::Value;
use rusqlite::{params_from_iter, Connection};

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
    /// Whether `serialized_ref_buf` is not empty. WeChat can send an
    /// answered-comment action that names nothing with a plain comment, so
    /// this alone does not make a reply; see [`Self::is_reply`].
    pub has_reference: bool,
    /// The answered comment's author (field 1 of `serialized_ref_buf`), or
    /// empty.
    pub reference_username: String,
    /// The answered comment's own 32-bit ID (field 10 of
    /// `serialized_ref_buf`), or 0.
    pub reference_comment_id: i32,
    /// The answered comment's own 64-bit ID (field 13 of
    /// `serialized_ref_buf`), or 0.
    pub reference_comment_id2: u64,
}

impl MomentNoticeRecord {
    /// Whether the notice is a reply to another comment: a comment whose
    /// stored action names the comment it answers, by a reply comment ID or an
    /// answered-comment action that names a user or comment. An
    /// answered-comment action that names nothing does not make a reply, as
    /// the official client's related-to-me rule reads only its user.
    pub fn is_reply(&self) -> bool {
        let (id, id2) = self.replied_comment();
        self.kind == super::MOMENT_ACTION_COMMENT
            && (id != 0 || id2 != 0 || !self.reference_username.is_empty())
    }

    /// The (32-bit, 64-bit) IDs of the comment a reply answers: the action's
    /// reply comment IDs when set, otherwise the answered-comment action's own
    /// IDs; (0, 0) when the notice names neither.
    pub fn replied_comment(&self) -> (i32, u64) {
        if self.reply_comment_id != 0 || self.reply_comment_id2 != 0 {
            (self.reply_comment_id, self.reply_comment_id2)
        } else {
            (self.reference_comment_id, self.reference_comment_id2)
        }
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

/// The `SnsMessage_tmp3` columns a [`NoticeRow`] holds, in its order.
const NOTICE_COLUMNS: &str = "local_id,create_time,type,feed_id,is_unread,from_username,\
     from_nickname,to_username,content,serialized_comment_buf,serialized_ref_buf,comment_id,\
     comment64_id,comment_flag,is_relative_me";

fn notice_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<NoticeRow> {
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
}

/// The notices matching `condition`, whose values are numbered from `?1`, in
/// row order.
fn notices_where(
    db: &Connection,
    condition: &str,
    values: Vec<Value>,
) -> Result<Vec<MomentNoticeRecord>> {
    let sql =
        format!("SELECT {NOTICE_COLUMNS} FROM SnsMessage_tmp3 WHERE {condition} ORDER BY local_id");
    let mut query = db.prepare(&sql)?;
    let rows = query
        .query_map(params_from_iter(values), notice_row)?
        .collect::<std::result::Result<Vec<NoticeRow>, _>>()?;
    Ok(rows.into_iter().map(record).collect())
}

/// The notices a Moments sync reply's writes name, as the profile holds them
/// once [`apply_moments_sync`](crate::apply_moments_sync) has written them:
/// what a caller announces after the write.
#[derive(Clone, Default)]
#[non_exhaustive]
pub struct MomentSyncNotices {
    /// For each notice write, the stored notice it names, whether added by
    /// this write or stored before, unless a deleted comment has marked it
    /// deleted.
    pub listed: Vec<MomentNoticeRecord>,
    /// For each deleted comment, the notices it marks deleted, now or before.
    pub removed: Vec<MomentNoticeRecord>,
}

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
        reference_comment_id: varint(&reference, 10) as u32 as i32,
        reference_comment_id2: varint(&reference, 13),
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
            "SELECT {NOTICE_COLUMNS} FROM SnsMessage_tmp3 WHERE {} \
             ORDER BY create_time DESC,local_id DESC LIMIT ?{}",
            conditions.join(" AND "),
            values.len()
        );
        let mut query = db.prepare(&sql)?;
        let rows = query
            .query_map(rusqlite::params_from_iter(values), notice_row)?
            .collect::<std::result::Result<Vec<NoticeRow>, _>>()?;
        Ok(rows.into_iter().map(record).collect())
    }

    /// The notices `writes` name after they were applied with
    /// [`apply_moments_sync`](crate::apply_moments_sync): each notice write's
    /// stored notice, found as that write finds a stored duplicate, and each
    /// deleted comment's notices. Other writes name none. An absent `sns.db`
    /// has none.
    pub fn moment_sync_notices(&self, writes: &[MomentSyncWrite]) -> Result<MomentSyncNotices> {
        if writes.len() > MAX_WRITES {
            return Err(ProfileError::ResourceLimit);
        }
        let mut found = MomentSyncNotices::default();
        let Some(db) = self.open_sns(true)? else {
            return Ok(found);
        };
        for write in writes {
            match write {
                MomentSyncWrite::Notice(notice) => {
                    let (condition, values) = notice_condition(notice);
                    let condition = format!("{condition} AND coalesce(del_status,0)!=1");
                    found.listed.extend(notices_where(&db, &condition, values)?);
                }
                MomentSyncWrite::RetractComment {
                    feed_id,
                    comment_id,
                    comment64_id,
                } => {
                    let Some((condition, values)) =
                        retract_condition(*feed_id, *comment_id, *comment64_id)
                    else {
                        continue;
                    };
                    let condition = format!("{condition} AND del_status=1");
                    found
                        .removed
                        .extend(notices_where(&db, &condition, values)?);
                }
                MomentSyncWrite::TopItem { .. }
                | MomentSyncWrite::DeletePost { .. }
                | MomentSyncWrite::Mute { .. } => {}
            }
        }
        Ok(found)
    }
}
