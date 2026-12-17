//! Reading and marking read the Moments feed's red-dot row (`SnsTopItem_1`)
//! and counting unread interaction notices (`SnsMessage_tmp3`).
use super::sync::check_top_item_table_if_present;
use crate::{KeyFile, ProfileLocation, ProfileReader, Result, WriteOptions};
use rusqlite::{params, OptionalExtension, TransactionBehavior};

/// The Moments feed's single red-dot row in `sns/sns.db` (`SnsTopItem_1`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MomentFeedIndicatorRecord {
    /// Latest friend post ID observed in Moments sync (`tid`).
    pub tid: u64,
    /// Author's WeChat ID (`username`).
    pub username: String,
    /// Creation time of that post in Unix seconds (`create_time`).
    pub create_time: u32,
    /// Read-through cutoff in Unix seconds (`last_read_time`), or `0` when
    /// none has been recorded yet.
    pub last_read_time: u32,
    /// Whether the feed indicator is marked read (`is_read != 0`).
    pub is_read: bool,
}

/// What [`apply_moment_feed_read`] changed in `sns/sns.db` (`SnsTopItem_1`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MomentFeedRead {
    /// Whether `SnsTopItem_1.is_read` changed from `0` to nonzero.
    pub cleared: bool,
    /// Stored `last_read_time` in Unix seconds after the update, or `0` when
    /// `sns/sns.db` or `SnsTopItem_1` is absent or empty.
    pub last_read_time: u32,
}

type TopItemRow = (
    Option<i64>,
    Option<String>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
);

impl ProfileReader {
    /// The Moments feed's single red-dot row from `SnsTopItem_1`, or `None`
    /// when `sns.db` is absent, the table is empty, or the row names no post.
    pub fn moment_feed_indicator(&self) -> Result<Option<MomentFeedIndicatorRecord>> {
        let Some(db) = self.open_sns(true)? else {
            return Ok(None);
        };
        let row: Option<TopItemRow> = db
            .query_row(
                "SELECT tid,username,create_time,last_read_time,is_read \
                 FROM SnsTopItem_1 ORDER BY rowid LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        let Some((tid, username, create_time, last_read_time, is_read)) = row else {
            return Ok(None);
        };
        let tid = tid.unwrap_or(0) as u64;
        let username = username.unwrap_or_default();
        if tid == 0 || username.is_empty() {
            return Ok(None);
        }
        Ok(Some(MomentFeedIndicatorRecord {
            tid,
            username,
            create_time: non_negative_u32(create_time),
            last_read_time: non_negative_u32(last_read_time),
            is_read: is_read.unwrap_or(0) != 0,
        }))
    }

    /// Number of unread interaction notices in `SnsMessage_tmp3` whose
    /// `del_status` is not deleted (`coalesce(del_status,0)!=1`). An absent
    /// `sns.db` has `0`.
    pub fn unread_moment_notice_count(&self) -> Result<usize> {
        let Some(db) = self.open_sns(true)? else {
            return Ok(0);
        };
        let count: i64 = db.query_row(
            "SELECT COUNT(*) FROM SnsMessage_tmp3 \
             WHERE coalesce(del_status,0)!=1 AND is_unread!=0",
            [],
            |r| r.get(0),
        )?;
        Ok(usize::try_from(count.max(0)).unwrap_or(usize::MAX))
    }
}

fn non_negative_u32(value: Option<i64>) -> u32 {
    match value {
        Some(v) if v > 0 => u32::try_from(v).unwrap_or(u32::MAX),
        _ => 0,
    }
}

/// Update `SnsTopItem_1` in `sns/sns.db` to mark the Moments feed indicator
/// read up to `up_to`, matching the official Linux 4.1.13.26 client's
/// `MomentsTimelineStatus` writer (`0x6d66040`).
///
/// When `up_to` is `None` or `Some(0)`, advances `last_read_time` to at least
/// the stored row's `create_time` and sets `is_read = 1`. When `up_to` is
/// `Some(cutoff)` with `cutoff > 0`, advances `last_read_time` monotonically
/// (`max(last_read_time, cutoff)`) and marks `is_read = 1` only when
/// `last_read_time >= create_time`, so a delayed older read cutoff never clears
/// a newer unread friend post.
///
/// Writes only `sns/sns.db` in one immediate transaction and is safe to repeat.
/// When `sns/sns.db` or `SnsTopItem_1` is absent or empty, does not create it
/// and returns [`MomentFeedRead::default()`]. Requires exclusive ownership and
/// a durable intent.
pub fn apply_moment_feed_read(
    location: &ProfileLocation,
    keys: &KeyFile,
    up_to: Option<u32>,
    options: &WriteOptions,
) -> Result<MomentFeedRead> {
    crate::projection::ownership(location, keys, options)?;
    let Some(relative) = crate::writer::find_database_if_present(location, "sns.db")? else {
        return Ok(MomentFeedRead::default());
    };
    let mut db = crate::writer::open_write(location, &relative, keys, options.allow_plaintext)?;
    if !check_top_item_table_if_present(&db, &relative)? {
        return Ok(MomentFeedRead::default());
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let row: Option<(Option<i64>, Option<i64>, Option<i64>)> = tx
        .query_row(
            "SELECT create_time,last_read_time,is_read FROM SnsTopItem_1 ORDER BY rowid LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((create_time, last_read_time, is_read)) = row else {
        tx.commit()?;
        return Ok(MomentFeedRead::default());
    };
    let existing_create = non_negative_u32(create_time);
    let existing_last_read = non_negative_u32(last_read_time);
    let was_read = is_read.unwrap_or(0) != 0;
    let (new_last_read, new_is_read) = match up_to.filter(|&cutoff| cutoff > 0) {
        Some(cutoff) => {
            let last = existing_last_read.max(cutoff);
            let read = was_read || (last != 0 && last >= existing_create);
            (last, read)
        }
        None => (existing_last_read.max(existing_create), true),
    };
    if new_last_read != existing_last_read || new_is_read != was_read {
        tx.execute(
            "UPDATE SnsTopItem_1 SET last_read_time=?1,is_read=?2",
            params![i64::from(new_last_read), i64::from(new_is_read)],
        )?;
    }
    tx.commit()?;
    Ok(MomentFeedRead {
        cleared: !was_read && new_is_read,
        last_read_time: new_last_read,
    })
}
