//! Reading the feed, albums and posts stored in `sns/sns.db`.
use super::db::{check_schema, compare, tid_parts, MomentTimeline};
use super::MomentPost;
use crate::snapshot::ReadConnection;
use crate::{ProfileError, ProfileReader, Result};
use rusqlite::{types::Value, OptionalExtension};

/// Most rows one page read returns.
pub const MAX_MOMENT_ROWS: usize = 200;

/// One listed feed or album row with its stored post.
#[derive(Clone)]
pub struct MomentRow {
    /// Post ID.
    pub tid: u64,
    /// The row's break flag: nonzero when older posts below it have not been
    /// read from the server. A missing value reads as 1.
    pub break_flag: i64,
    /// The stored post, or `None` when its row is missing or unreadable.
    pub post: Option<MomentPost>,
}

impl ProfileReader {
    fn sns(&self) -> Result<Option<ReadConnection<'_>>> {
        let databases: Vec<_> = self
            .inventory()
            .iter()
            .filter(|d| d.relative_path.rsplit('/').next() == Some("sns.db"))
            .collect();
        match databases.as_slice() {
            [] => Ok(None),
            [one] => {
                let db = self.snapshot.open(&one.relative_path)?;
                check_schema(&db, &one.relative_path)?;
                Ok(Some(db))
            }
            _ => Err(ProfileError::UnsupportedSchema("sns.db".into())),
        }
    }

    /// List up to `limit` (at most [`MAX_MOMENT_ROWS`]) rows of the feed or an
    /// album, newest first by unsigned post ID, starting below `before` when
    /// given. Rows are returned whatever their break flags; the caller stops
    /// at a row whose flag is set. An absent `sns.db` lists nothing.
    pub fn moments(
        &self,
        timeline: &MomentTimeline,
        before: Option<u64>,
        limit: usize,
    ) -> Result<Vec<MomentRow>> {
        if limit == 0 || limit > MAX_MOMENT_ROWS {
            return Err(ProfileError::InvalidQuery);
        }
        if let MomentTimeline::Album(user) = timeline {
            crate::projection::identity(user)?;
        }
        let Some(db) = self.sns()? else {
            return Ok(vec![]);
        };
        let (table, user) = match timeline {
            MomentTimeline::Feed => ("SnsMainTimeLineBreakFlag", None),
            MomentTimeline::Album(user) => ("SnsUserTimeLineBreakFlagV2", Some(user.as_str())),
        };
        let mut conditions = vec!["1".to_owned()];
        let mut values = Vec::new();
        if let Some(before) = before {
            let (_, high, low) = tid_parts(before);
            values.extend([Value::Integer(high), Value::Integer(low)]);
            conditions.push(compare("<", 1, 2));
        }
        if let Some(user) = user {
            values.push(Value::Text(user.to_owned()));
            conditions.push(format!("b.user_name=?{}", values.len()));
        }
        values.push(Value::Integer(limit as i64));
        let sql = format!(
            "SELECT b.tid,b.tid_heigh_bit,b.tid_low_bit,b.break_flag,t.content FROM {table} b \
             LEFT JOIN SnsTimeLine t ON t.tid=b.tid WHERE {} \
             ORDER BY b.tid_heigh_bit DESC,b.tid_low_bit DESC LIMIT ?{}",
            conditions.join(" AND "),
            values.len()
        );
        let mut query = db.prepare(&sql)?;
        let rows = query
            .query_map(rusqlite::params_from_iter(values), |r| {
                Ok((
                    r.get::<_, Option<i64>>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows
            .into_iter()
            .filter_map(|(tid, high, low, flag, content)| {
                let tid = match (high, low, tid) {
                    (Some(high), Some(low), _) => {
                        ((high as u64) << 32) | (low as u64 & 0xffff_ffff)
                    }
                    (_, _, Some(tid)) => tid as u64,
                    _ => return None,
                };
                Some(MomentRow {
                    tid,
                    break_flag: flag.unwrap_or(1),
                    post: content.and_then(|c| MomentPost::parse(&c).ok()),
                })
            })
            .collect())
    }

    /// The break flag of one post's row in the feed or an album, or `None`
    /// when the post is not listed there.
    pub fn moment_break_flag(&self, timeline: &MomentTimeline, tid: u64) -> Result<Option<i64>> {
        let Some(db) = self.sns()? else {
            return Ok(None);
        };
        let (_, high, low) = tid_parts(tid);
        let found: Option<Option<i64>> = match timeline {
            MomentTimeline::Feed => db
                .query_row(
                    "SELECT break_flag FROM SnsMainTimeLineBreakFlag WHERE tid_heigh_bit=?1 AND tid_low_bit=?2",
                    [high, low],
                    |r| r.get(0),
                )
                .optional()?,
            MomentTimeline::Album(user) => db
                .query_row(
                    "SELECT break_flag FROM SnsUserTimeLineBreakFlagV2 WHERE tid_heigh_bit=?1 AND tid_low_bit=?2 AND user_name=?3 LIMIT 1",
                    rusqlite::params![high, low, user],
                    |r| r.get(0),
                )
                .optional()?,
        };
        Ok(found.map(|flag| flag.unwrap_or(1)))
    }

    /// One stored post by ID, or `None` when it is not stored or unreadable.
    pub fn moment(&self, tid: u64) -> Result<Option<MomentPost>> {
        let Some(db) = self.sns()? else {
            return Ok(None);
        };
        let content: Option<Option<String>> = db
            .query_row(
                "SELECT content FROM SnsTimeLine WHERE tid=?1",
                [tid_parts(tid).0],
                |r| r.get(0),
            )
            .optional()?;
        Ok(content.flatten().and_then(|c| MomentPost::parse(&c).ok()))
    }
}
