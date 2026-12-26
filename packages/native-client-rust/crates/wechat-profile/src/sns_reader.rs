//! Reading the feed, albums and posts stored in `sns/sns.db`.
use super::db::{check_schema, compare, tid_parts, MomentTimeline};
use super::{MomentCard, MomentChannelsPost, MomentMediaFiles, MomentPost};
use crate::snapshot::ReadConnection;
use crate::{ProfileError, ProfileReader, Result};
use rusqlite::{types::Value, OptionalExtension};

/// Most rows one page read returns.
pub const MAX_MOMENT_ROWS: usize = 200;

/// Maximum number of raw `SnsTimeLine` rows returned in one call to
/// [`ProfileReader::stored_timeline_rows`].
pub const MAX_STORED_MOMENT_BATCH: usize = 500;

/// One raw stored row from `SnsTimeLine`, returned by
/// [`ProfileReader::stored_timeline_rows`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct StoredMomentRow {
    /// Unsigned 64-bit post ID.
    pub tid: u64,
    /// Author's WeChat ID from `SnsTimeLine.user_name` (empty when NULL).
    pub user_name: String,
    /// Stored `<SnsDataItem>` or `<TimelineObject>` XML from
    /// `SnsTimeLine.content` (empty when NULL).
    pub content: String,
}

/// Local coverage of stored Moments in `sns/sns.db`, returned by
/// [`ProfileReader::stored_moments_coverage`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct StoredMomentsCoverage {
    /// Whether `sns/sns.db` is present and readable in the profile.
    pub has_database: bool,
    /// Number of stored `SnsTimeLine` rows in scope (scoped to `author` when
    /// given).
    pub saved_count: u64,
    /// Whether the break-flag table for the scope (`SnsMainTimeLineBreakFlag`
    /// for the feed, or `SnsUserTimeLineBreakFlagV2` for an author) records a
    /// gap not explained by `terminal_tid`.
    pub has_gaps: bool,
}

/// One listed feed or album row with its stored post.
#[derive(Clone)]
pub struct MomentRow {
    /// Post ID.
    pub tid: u64,
    /// The row's break flag: nonzero when older posts below it have not been
    /// read from the server. A missing value reads as 0, as the official
    /// client's database layer reads it. It also reads as 1 when the next
    /// older listed post has no `SnsTimeLine` row (another list's write removed
    /// it), so that post is read from the server again.
    pub break_flag: i64,
    /// The stored post, or `None` when its row is unreadable.
    pub post: Option<MomentPost>,
}

impl ProfileReader {
    fn sns(&self) -> Result<Option<ReadConnection<'_>>> {
        self.open_sns(false)
    }

    /// The profile's `sns.db` with its timeline tables checked, and with
    /// `notices` its notice tables too, or `None` when it has none.
    pub(super) fn open_sns(&self, notices: bool) -> Result<Option<ReadConnection<'_>>> {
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
                if notices {
                    super::sync::check_notice_schema(&db, &one.relative_path)?;
                }
                Ok(Some(db))
            }
            _ => Err(ProfileError::UnsupportedSchema("sns.db".into())),
        }
    }

    /// List up to `limit` (at most [`MAX_MOMENT_ROWS`]) rows of the feed or an
    /// album, newest first by unsigned post ID, starting below `before` when
    /// given. The caller stops at a row whose flag is set. A listed post with
    /// no `SnsTimeLine` row ends the list: the row above it reads as a gap and
    /// the post itself is not returned; one at the top of the read is skipped.
    /// An absent `sns.db` lists nothing.
    pub fn moments(
        &self,
        timeline: &MomentTimeline,
        before: Option<u64>,
        limit: usize,
    ) -> Result<Vec<MomentRow>> {
        self.listed_moments(timeline, before, limit, "LEFT JOIN")
    }

    /// [`Self::moments`] for a list whose gaps are never filled from the
    /// server, such as [`MomentTimeline::pinned`]: a listed post with no
    /// `SnsTimeLine` row is left out and the list goes on below it.
    pub fn stored_moments(
        &self,
        timeline: &MomentTimeline,
        before: Option<u64>,
        limit: usize,
    ) -> Result<Vec<MomentRow>> {
        self.listed_moments(timeline, before, limit, "JOIN")
    }

    fn listed_moments(
        &self,
        timeline: &MomentTimeline,
        before: Option<u64>,
        limit: usize,
        join: &str,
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
        // One more row shows whether the post below the last one is missing.
        values.push(Value::Integer(limit as i64 + 1));
        let sql = format!(
            "SELECT b.tid,b.tid_heigh_bit,b.tid_low_bit,b.break_flag,t.content,t.tid IS NULL \
             FROM {table} b {join} SnsTimeLine t ON t.tid=b.tid WHERE {} \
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
                    r.get::<_, bool>(5)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut out: Vec<MomentRow> = Vec::new();
        for (tid, high, low, flag, content, missing) in rows {
            let tid = match (high, low, tid) {
                (Some(high), Some(low), _) => ((high as u64) << 32) | (low as u64 & 0xffff_ffff),
                (_, _, Some(tid)) => tid as u64,
                _ => continue,
            };
            if missing {
                match out.last_mut() {
                    Some(above) => {
                        above.break_flag = 1;
                        break;
                    }
                    // Nothing above it in this read to mark.
                    None => continue,
                }
            }
            if out.len() == limit {
                break;
            }
            out.push(MomentRow {
                tid,
                break_flag: flag.unwrap_or(0),
                post: content.and_then(|c| MomentPost::parse(&c).ok()),
            });
        }
        Ok(out)
    }

    /// The break flag of one post's row in the feed or an album, as
    /// [`MomentRow::break_flag`] reads it, or `None` when the post is not
    /// listed there.
    pub fn moment_break_flag(&self, timeline: &MomentTimeline, tid: u64) -> Result<Option<i64>> {
        let Some(db) = self.sns()? else {
            return Ok(None);
        };
        let (_, high, low) = tid_parts(tid);
        let (table, scope, user) = match timeline {
            MomentTimeline::Feed => ("SnsMainTimeLineBreakFlag", "", Value::Null),
            MomentTimeline::Album(user) => (
                "SnsUserTimeLineBreakFlagV2",
                " AND b.user_name=?3",
                Value::Text(user.clone()),
            ),
        };
        let below = format!(
            "SELECT t.tid IS NULL FROM {table} b LEFT JOIN SnsTimeLine t ON t.tid=b.tid \
             WHERE {}{scope} ORDER BY b.tid_heigh_bit DESC,b.tid_low_bit DESC LIMIT 1",
            compare("<", 1, 2)
        );
        let mut query = db.prepare(&below)?;
        let used = query.parameter_count();
        let values = [Value::Integer(high), Value::Integer(low), user];
        let next_missing: Option<bool> = query
            .query_row(rusqlite::params_from_iter(values.iter().take(used)), |r| {
                r.get(0)
            })
            .optional()?;
        drop(query);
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
        Ok(found.map(|flag| {
            if next_missing == Some(true) {
                1
            } else {
                flag.unwrap_or(0)
            }
        }))
    }

    /// Whether the post is listed in the feed or in any album
    /// (`SnsMainTimeLineBreakFlag` or `SnsUserTimeLineBreakFlagV2`), the
    /// tables the official client reads its lists through. A post read only
    /// by ID (CGI 210) is stored without such a row, so not being listed alone
    /// does not mean a post was deleted.
    pub fn moment_listed(&self, tid: u64) -> Result<bool> {
        let Some(db) = self.sns()? else {
            return Ok(false);
        };
        let (_, high, low) = tid_parts(tid);
        Ok(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM SnsMainTimeLineBreakFlag WHERE tid_heigh_bit=?1 AND tid_low_bit=?2) \
             OR EXISTS(SELECT 1 FROM SnsUserTimeLineBreakFlagV2 WHERE tid_heigh_bit=?1 AND tid_low_bit=?2)",
            [high, low],
            |r| r.get(0),
        )?)
    }

    /// One stored post's `SnsTimeLine.content` as stored, or `None` when it
    /// is not stored. [`stage_moment_edit`](crate::stage_moment_edit) reads it.
    pub fn moment_content(&self, tid: u64) -> Result<Option<String>> {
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
        Ok(content.flatten())
    }

    /// One stored post by ID, or `None` when it is not stored or unreadable.
    pub fn moment(&self, tid: u64) -> Result<Option<MomentPost>> {
        Ok(self
            .moment_content(tid)?
            .and_then(|c| MomentPost::parse(&c).ok()))
    }

    /// The share cards of these stored posts (at most [`MAX_MOMENT_ROWS`]),
    /// as [`MomentCard::parse`] reads them, paired with their post IDs. Posts
    /// that are not stored, are unreadable or have no card are left out.
    pub fn moment_cards(&self, tids: &[u64]) -> Result<Vec<(u64, MomentCard)>> {
        if tids.len() > MAX_MOMENT_ROWS {
            return Err(ProfileError::InvalidQuery);
        }
        if tids.is_empty() {
            return Ok(Vec::new());
        }
        let Some(db) = self.sns()? else {
            return Ok(Vec::new());
        };
        let mut query = db.prepare("SELECT content FROM SnsTimeLine WHERE tid=?1")?;
        let mut out = Vec::new();
        for &tid in tids {
            let content: Option<Option<String>> = query
                .query_row([tid_parts(tid).0], |r| r.get(0))
                .optional()?;
            let card = content
                .flatten()
                .and_then(|c| MomentCard::parse(&c).ok().flatten());
            if let Some(card) = card {
                out.push((tid, card));
            }
        }
        Ok(out)
    }

    /// Which of these stored posts (at most [`MAX_MOMENT_ROWS`]) their authors
    /// pinned to the top of their albums, as last read. WeChat marks a pin in
    /// the post itself (`isTop`) only for its author, so a post of anyone but
    /// `own` also counts when its author's stored pinned list
    /// ([`MomentTimeline::pinned`]) has it. Posts that are not stored or are
    /// unreadable are left out.
    pub fn pinned_moments(&self, own: Option<&str>, tids: &[u64]) -> Result<Vec<u64>> {
        if tids.len() > MAX_MOMENT_ROWS {
            return Err(ProfileError::InvalidQuery);
        }
        if tids.is_empty() {
            return Ok(Vec::new());
        }
        let Some(db) = self.sns()? else {
            return Ok(Vec::new());
        };
        let mut query = db.prepare("SELECT user_name,content FROM SnsTimeLine WHERE tid=?1")?;
        let mut listed = db.prepare(
            "SELECT 1 FROM SnsUserTimeLineBreakFlagV2 \
             WHERE tid_heigh_bit=?1 AND tid_low_bit=?2 AND user_name=?3",
        )?;
        let mut out = Vec::new();
        for &tid in tids {
            let (key, high, low) = tid_parts(tid);
            let row: Option<(Option<String>, Option<String>)> = query
                .query_row([key], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            let Some((author, Some(content))) = row else {
                continue;
            };
            let in_list = match author.filter(|author| own != Some(author)) {
                Some(author) => listed.exists(rusqlite::params![
                    high,
                    low,
                    super::pins::list_name(&author)
                ])?,
                None => false,
            };
            if in_list || super::pins::is_pinned(&content) {
                out.push(tid);
            }
        }
        Ok(out)
    }

    /// The Channels media and playback metadata of these stored posts (at most
    /// [`MAX_MOMENT_ROWS`]), as [`MomentChannelsPost::parse`] reads them,
    /// paired with their post IDs. Posts that are not stored, are unreadable
    /// or have no Channels metadata are left out.
    pub fn moment_channels_posts(&self, tids: &[u64]) -> Result<Vec<(u64, MomentChannelsPost)>> {
        if tids.len() > MAX_MOMENT_ROWS {
            return Err(ProfileError::InvalidQuery);
        }
        if tids.is_empty() {
            return Ok(Vec::new());
        }
        let Some(db) = self.sns()? else {
            return Ok(Vec::new());
        };
        let mut query = db.prepare("SELECT content FROM SnsTimeLine WHERE tid=?1")?;
        let mut out = Vec::new();
        for &tid in tids {
            let content: Option<Option<String>> = query
                .query_row([tid_parts(tid).0], |r| r.get(0))
                .optional()?;
            let channels = content
                .flatten()
                .and_then(|c| MomentChannelsPost::parse(&c).ok().flatten());
            if let Some(channels) = channels {
                out.push((tid, channels));
            }
        }
        Ok(out)
    }

    /// The place IDs of these stored posts (at most [`MAX_MOMENT_ROWS`]),
    /// paired with their post IDs. Posts that are not stored, are unreadable
    /// or name no place are left out.
    pub fn moment_place_ids(&self, tids: &[u64]) -> Result<Vec<(u64, String)>> {
        if tids.len() > MAX_MOMENT_ROWS {
            return Err(ProfileError::InvalidQuery);
        }
        if tids.is_empty() {
            return Ok(Vec::new());
        }
        let Some(db) = self.sns()? else {
            return Ok(Vec::new());
        };
        let mut query = db.prepare("SELECT content FROM SnsTimeLine WHERE tid=?1")?;
        let mut out = Vec::new();
        for &tid in tids {
            let content: Option<Option<String>> = query
                .query_row([tid_parts(tid).0], |r| r.get(0))
                .optional()?;
            let id = content.flatten().and_then(|c| super::place_id(&c).ok());
            out.extend(id.filter(|id| !id.is_empty()).map(|id| (tid, id)));
        }
        Ok(out)
    }

    /// Which files of these posts' media the official client downloads (see
    /// [`MomentMediaFiles`]), paired with their post IDs, for at most
    /// [`MAX_MOMENT_ROWS`] posts. The stored post is read again only for a
    /// type-3 post that may be an Official Account photo post; one that is
    /// no longer stored or can't be read is taken as a share card.
    pub fn moment_media_files(
        &self,
        posts: &[(u64, &MomentPost)],
    ) -> Result<Vec<(u64, MomentMediaFiles)>> {
        if posts.len() > MAX_MOMENT_ROWS {
            return Err(ProfileError::InvalidQuery);
        }
        let known: Vec<_> = posts
            .iter()
            .map(|(tid, post)| (*tid, MomentMediaFiles::of_post(post)))
            .collect();
        let db = if known.iter().any(|(_, files)| files.is_none()) {
            self.sns()?
        } else {
            None
        };
        let mut query = match &db {
            Some(db) => Some(db.prepare("SELECT content FROM SnsTimeLine WHERE tid=?1")?),
            None => None,
        };
        let mut out = Vec::with_capacity(known.len());
        for (tid, files) in known {
            let files = match (files, query.as_mut()) {
                (Some(files), _) => files,
                (None, Some(query)) => {
                    let content: Option<Option<String>> = query
                        .query_row([tid_parts(tid).0], |r| r.get(0))
                        .optional()?;
                    content
                        .flatten()
                        .and_then(|c| MomentMediaFiles::parse(&c).ok())
                        .unwrap_or(MomentMediaFiles::ThumbnailOnly)
                }
                (None, None) => MomentMediaFiles::ThumbnailOnly,
            };
            out.push((tid, files));
        }
        Ok(out)
    }

    /// Read up to `limit` (1 to [`MAX_STORED_MOMENT_BATCH`]) stored listed rows
    /// from `SnsTimeLine`, newest first by unsigned 64-bit post ID
    /// (`ORDER BY (tid < 0) DESC, tid DESC`). Only rows currently listed in the
    /// feed (`SnsMainTimeLineBreakFlag`) or an album
    /// (`SnsUserTimeLineBreakFlagV2`) are returned, so posts removed from lists
    /// by deletion or window replacement (as well as posts fetched only
    /// individually by ID via CGI 210) are excluded. Optionally scopes to
    /// `author` (`user_name = ?`) and continues strictly below `before` in
    /// unsigned 64-bit order. Returns an empty list when `sns/sns.db` is absent.
    pub fn stored_timeline_rows(
        &self,
        author: Option<&str>,
        before: Option<u64>,
        limit: usize,
    ) -> Result<Vec<StoredMomentRow>> {
        if limit == 0 || limit > MAX_STORED_MOMENT_BATCH {
            return Err(ProfileError::InvalidQuery);
        }
        if let Some(user) = author {
            crate::projection::identity(user)?;
        }
        let Some(db) = self.sns()? else {
            return Ok(Vec::new());
        };
        let mut by_tid: std::collections::BTreeMap<u64, StoredMomentRow> =
            std::collections::BTreeMap::new();
        for table in ["SnsMainTimeLineBreakFlag", "SnsUserTimeLineBreakFlagV2"] {
            let mut conditions = Vec::new();
            let mut values = Vec::new();
            if let Some(before) = before {
                let (_, high, low) = tid_parts(before);
                values.extend([Value::Integer(high), Value::Integer(low)]);
                conditions.push("(b.tid_heigh_bit,b.tid_low_bit)<(?1,?2)".to_owned());
            }
            if let Some(user) = author {
                values.push(Value::Text(user.to_owned()));
                let p = values.len();
                conditions.push(format!("t.user_name=?{p}"));
                if table == "SnsUserTimeLineBreakFlagV2" {
                    conditions.push(format!("b.user_name=?{p}"));
                }
            }
            values.push(Value::Integer(limit as i64));
            let limit_param = values.len();
            let where_clause = if conditions.is_empty() {
                "1".to_owned()
            } else {
                conditions.join(" AND ")
            };
            let distinct = if table == "SnsUserTimeLineBreakFlagV2" {
                "DISTINCT "
            } else {
                ""
            };
            // Drive from each break-flag table's `(tid_heigh_bit DESC, tid_low_bit DESC)`
            // index and join `SnsTimeLine` on its `PRIMARY KEY(tid)` so batches stay
            // O(log N + limit) rather than O(N^2) with correlated EXISTS probes.
            let sql = format!(
                "SELECT {distinct}t.tid,t.user_name,t.content \
                 FROM {table} b JOIN SnsTimeLine t ON t.tid=b.tid \
                 WHERE {where_clause} \
                 ORDER BY b.tid_heigh_bit DESC,b.tid_low_bit DESC \
                 LIMIT ?{limit_param}"
            );
            let mut query = db.prepare(&sql)?;
            let rows = query
                .query_map(rusqlite::params_from_iter(values), |row| {
                    Ok((
                        row.get::<_, Option<i64>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            for (tid, user_name, content) in rows {
                let Some(tid) = tid.map(|v| v as u64) else {
                    continue;
                };
                by_tid.entry(tid).or_insert_with(|| StoredMomentRow {
                    tid,
                    user_name: user_name.unwrap_or_default(),
                    content: content.unwrap_or_default(),
                });
            }
        }
        Ok(by_tid.into_values().rev().take(limit).collect())
    }

    /// Lightweight coverage summary of stored Moments in `sns/sns.db`: count
    /// of stored listed `SnsTimeLine` rows (scoped to `author` when given,
    /// requiring a row in `SnsMainTimeLineBreakFlag` or
    /// `SnsUserTimeLineBreakFlagV2`) and whether the corresponding break-flag
    /// table records any gap (`break_flag != 0`). When `terminal_tid` is
    /// supplied for a timeline whose end has been reached (the official client
    /// leaves `break_flag = 1` on the oldest row), a break flag on
    /// `terminal_tid` alone does not count as a gap unless older rows exist
    /// below it in the break-flag table. Returns `has_database: false` when
    /// `sns/sns.db` is absent.
    pub fn stored_moments_coverage(
        &self,
        author: Option<&str>,
        terminal_tid: Option<u64>,
    ) -> Result<StoredMomentsCoverage> {
        if let Some(user) = author {
            crate::projection::identity(user)?;
        }
        let Some(db) = self.sns()? else {
            return Ok(StoredMomentsCoverage::default());
        };
        let saved_count: i64 = match author {
            Some(user) => db.query_row(
                "SELECT COUNT(*) FROM (\
                     SELECT b.tid FROM SnsMainTimeLineBreakFlag b \
                     JOIN SnsTimeLine t ON t.tid=b.tid WHERE t.user_name=?1 \
                     UNION \
                     SELECT b.tid FROM SnsUserTimeLineBreakFlagV2 b \
                     JOIN SnsTimeLine t ON t.tid=b.tid \
                     WHERE b.user_name=?1 AND t.user_name=?1\
                 )",
                [user],
                |row| row.get(0),
            )?,
            None => db.query_row(
                "SELECT COUNT(*) FROM (\
                     SELECT b.tid FROM SnsMainTimeLineBreakFlag b \
                     JOIN SnsTimeLine t ON t.tid=b.tid \
                     UNION \
                     SELECT b.tid FROM SnsUserTimeLineBreakFlagV2 b \
                     JOIN SnsTimeLine t ON t.tid=b.tid\
                 )",
                [],
                |row| row.get(0),
            )?,
        };
        let has_gaps = stored_timeline_has_gaps(&db, author, terminal_tid)?;
        Ok(StoredMomentsCoverage {
            has_database: true,
            saved_count: saved_count.max(0) as u64,
            has_gaps,
        })
    }
}

fn stored_timeline_has_gaps(
    db: &rusqlite::Connection,
    author: Option<&str>,
    terminal_tid: Option<u64>,
) -> Result<bool> {
    let (table, scope_where, mut values) = match author {
        Some(user) => (
            "SnsUserTimeLineBreakFlagV2",
            "user_name=?1",
            vec![Value::Text(user.to_owned())],
        ),
        None => ("SnsMainTimeLineBreakFlag", "1", Vec::new()),
    };
    let sql = match terminal_tid {
        None => format!(
            "SELECT EXISTS(SELECT 1 FROM {table} \
             WHERE {scope_where} AND COALESCE(break_flag,0)!=0)"
        ),
        Some(term) => {
            let signed = term as i64;
            values.push(Value::Integer(signed));
            let param = values.len();
            let older = if signed < 0 {
                format!("(tid>=0 OR tid<?{param})")
            } else {
                format!("(tid>=0 AND tid<?{param})")
            };
            format!(
                "SELECT EXISTS(SELECT 1 FROM {table} \
                 WHERE {scope_where} AND ((COALESCE(break_flag,0)!=0 AND tid!=?{param}) OR {older}))"
            )
        }
    };
    Ok(db.query_row(&sql, rusqlite::params_from_iter(values), |row| row.get(0))?)
}
