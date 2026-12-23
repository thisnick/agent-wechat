//! Pinned posts. The official client keeps a pin in two places: the post's
//! `isTop`, and the list of an album's pinned posts, which are
//! `SnsUserTimeLineBreakFlagV2` rows whose `user_name` is the author's WeChat
//! ID followed by `_user_top` ([`MomentTimeline::pinned`]).
use super::db::{compare, open, tid_parts, write_page, MomentTimeline};
use super::StagedMoment;
use crate::{KeyFile, ProfileError, ProfileLocation, Result, WriteOptions};
use rusqlite::{params, OptionalExtension, Transaction};
use std::collections::HashSet;

const MAX_PINNED_ROWS: usize = 1024;

/// Prepare a stored row again with its pin (`isTop`) set or taken away, as
/// the official client writes the post it holds once WeChat accepted the
/// change. `None` when the row already says so. Content that is not a stored
/// post is refused.
pub fn stage_moment_pin(content: &str, pinned: bool) -> Result<Option<StagedMoment>> {
    super::restage(content, |overlay, _| {
        std::mem::replace(&mut overlay.is_top, pinned) != pinned
    })
}

/// The `user_name` an author's pinned posts are listed under.
pub(super) fn list_name(author: &str) -> String {
    format!("{author}_user_top")
}

/// [`list_name`], refused when it could not be read back.
fn pinned_list(author: &str) -> Result<String> {
    crate::projection::identity(author)?;
    let list = list_name(author);
    crate::projection::identity(&list)?;
    Ok(list)
}

/// Whether stored content says its author pinned the post (`isTop`). Content
/// that cannot be read says no.
pub(super) fn is_pinned(content: &str) -> bool {
    let mut pinned = false;
    // Nothing is changed, so nothing is written again.
    let _ = super::restage(content, |overlay, _| {
        pinned = overlay.is_top;
        false
    });
    pinned
}

/// Store the posts `author` pinned, as an album's first page or the
/// pinned-posts request gives them.
///
/// Posts are written as an album page is (see
/// [`apply_moments_page`](super::apply_moments_page)), listed under
/// [`MomentTimeline::pinned`]. With `complete` (the server named no further
/// page), rows for older posts are then removed from the list, or every row
/// when `rows` is empty. The posts themselves always stay stored, since the
/// feed or the album may list them; the official client removes a post that
/// left the window `rows` covers and relies on the album it writes next to
/// bring it back. With `complete`
/// false, an empty reply changes nothing.
///
/// Writes only `sns/sns.db` in one transaction and is safe to repeat.
/// Requires exclusive ownership and a durable intent.
pub fn apply_pinned_moments(
    location: &ProfileLocation,
    keys: &KeyFile,
    author: &str,
    rows: &[StagedMoment],
    complete: bool,
    options: &WriteOptions,
) -> Result<()> {
    if rows.len() > MAX_PINNED_ROWS {
        return Err(ProfileError::ResourceLimit);
    }
    let list = pinned_list(author)?;
    let timeline = MomentTimeline::Album(list.clone());
    let mut db = open(location, keys, options)?;
    let tx = db.transaction()?;
    if !rows.is_empty() {
        // Written over what is listed, not after removing it: that would
        // remove the posts too.
        write_page(&tx, &timeline, 0, rows, false)?;
        drop_unlisted(&tx, &list, rows)?;
    }
    if complete {
        match rows.iter().map(|row| row.tid).min() {
            Some(oldest) => {
                let (_, high, low) = tid_parts(oldest);
                let sql = format!(
                    "DELETE FROM SnsUserTimeLineBreakFlagV2 WHERE {} AND user_name=?3",
                    compare("<", 1, 2)
                );
                tx.execute(&sql, params![high, low, list])?;
            }
            None => {
                tx.execute(
                    "DELETE FROM SnsUserTimeLineBreakFlagV2 WHERE user_name=?1",
                    [list],
                )?;
            }
        }
    }
    tx.commit()?;
    Ok(())
}

/// Remove from `list` the posts at or above the oldest of `rows` that `rows`
/// does not hold.
fn drop_unlisted(tx: &Transaction<'_>, list: &str, rows: &[StagedMoment]) -> Result<()> {
    let Some(oldest) = rows.iter().map(|row| row.tid).min() else {
        return Ok(());
    };
    let (_, high, low) = tid_parts(oldest);
    let sql = format!(
        "SELECT tid_heigh_bit,tid_low_bit FROM SnsUserTimeLineBreakFlagV2 \
         WHERE {} AND user_name=?3",
        compare(">=", 1, 2)
    );
    let listed: Vec<(i64, i64)> = tx
        .prepare(&sql)?
        .query_map(params![high, low, list], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    let kept: HashSet<(i64, i64)> = rows
        .iter()
        .map(|row| tid_parts(row.tid))
        .map(|(_, high, low)| (high, low))
        .collect();
    for (high, low) in listed.into_iter().filter(|post| !kept.contains(post)) {
        tx.execute(
            "DELETE FROM SnsUserTimeLineBreakFlagV2 \
             WHERE tid_heigh_bit=?1 AND tid_low_bit=?2 AND user_name=?3",
            params![high, low, list],
        )?;
    }
    Ok(())
}

/// Store that WeChat accepted a pin of this account's own post or its
/// removal: the post's row, when `row` changes it, and for a removal the
/// post's row in the author's pinned list, whose gap mark (break flag 1), if
/// it had one, moves to the next newer pinned post. As in the official client,
/// a new pin adds no row to that list: the next read of the album or of the
/// pinned posts does.
///
/// Writes only `sns/sns.db` in one transaction and is safe to repeat.
/// Requires exclusive ownership and a durable intent.
pub fn apply_moment_pin(
    location: &ProfileLocation,
    keys: &KeyFile,
    (author, tid): (&str, u64),
    row: Option<&StagedMoment>,
    pinned: bool,
    options: &WriteOptions,
) -> Result<()> {
    let list = pinned_list(author)?;
    if tid == 0 || row.is_some_and(|row| row.tid != tid) {
        return Err(ProfileError::InvalidMetadata);
    }
    let mut db = open(location, keys, options)?;
    let tx = db.transaction()?;
    if let Some(row) = row {
        super::db::put_post(&tx, row)?;
    }
    if !pinned {
        let (_, high, low) = tid_parts(tid);
        let flag: Option<Option<i64>> = tx
            .query_row(
                "SELECT break_flag FROM SnsUserTimeLineBreakFlagV2 \
                 WHERE tid_heigh_bit=?1 AND tid_low_bit=?2 AND user_name=?3 LIMIT 1",
                params![high, low, list],
                |r| r.get(0),
            )
            .optional()?;
        if flag == Some(Some(1)) {
            let newer = format!(
                "SELECT rowid FROM SnsUserTimeLineBreakFlagV2 WHERE {} AND user_name=?3 \
                 ORDER BY tid_heigh_bit ASC,tid_low_bit ASC LIMIT 1",
                compare(">", 1, 2)
            );
            let newer: Option<i64> = tx
                .query_row(&newer, params![high, low, list], |r| r.get(0))
                .optional()?;
            if let Some(newer) = newer {
                tx.execute(
                    "UPDATE SnsUserTimeLineBreakFlagV2 SET break_flag=1 WHERE rowid=?1",
                    [newer],
                )?;
            }
        }
        tx.execute(
            "DELETE FROM SnsUserTimeLineBreakFlagV2 \
             WHERE tid_heigh_bit=?1 AND tid_low_bit=?2 AND user_name=?3",
            params![high, low, list],
        )?;
    }
    tx.commit()?;
    Ok(())
}
