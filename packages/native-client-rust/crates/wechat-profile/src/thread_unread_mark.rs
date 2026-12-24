//! The mark the official client keeps for a chat marked unread by hand: two
//! exclusive bits of `SessionTable.status`. It is separate from
//! `unread_count`, which only counts messages.
use crate::{
    projection::{check_known_table, identity, ownership},
    writer::{find_database, open_write},
    *,
};
use rusqlite::{params, OptionalExtension};

/// Set for a chat that shows a last message. It adds one to the badge.
const MARKED: i64 = 0x1000;
/// Set for a chat without one. It raises the badge to at least one.
const MARKED_EMPTY: i64 = 0x2000;
/// Every bit of the mark. The official client writes one or neither, and
/// shows no mark for a row holding both.
pub(crate) const MARK_BITS: i64 = MARKED | MARKED_EMPTY;

/// Whether a session `status` holds the mark.
pub(crate) fn status_marked(status: i64) -> bool {
    matches!(status & MARK_BITS, MARKED | MARKED_EMPTY)
}

impl Thread {
    /// Whether the chat was marked unread by hand. `None` when the saved
    /// session has no readable `status`.
    pub fn marked_unread(&self) -> Option<bool> {
        match self.raw_fields.get("status")? {
            SqlValue::Null => Some(false),
            SqlValue::Integer(status) => status.parse().ok().map(status_marked),
            _ => None,
        }
    }

    /// The number the official client shows on the chat: `unread_count`, plus
    /// one for a chat marked unread by hand, or at least one when the mark was
    /// set on a chat without a last message. `None` when the unread count is
    /// unknown.
    pub fn badge_count(&self) -> Option<i64> {
        let unread = self.unread_count?;
        let status = crate::reader::num(&self.raw_fields, "status").unwrap_or(0);
        Some(match status & MARK_BITS {
            MARKED => unread.saturating_add(1),
            MARKED_EMPTY => unread.max(1),
            _ => unread,
        })
    }
}

/// Set (`unread`) or clear the unread mark in the chat's `SessionTable.status`,
/// in one `session.db` transaction. No other column, table or database changes,
/// and a chat without a session row is left alone, as the official client does.
/// Repeating the call leaves the same state. Returns whether the chat has a
/// session row. It sends nothing: the caller owns notifying other devices.
/// [`mark_read_thread`] clears the mark itself.
pub fn apply_thread_unread_mark(
    location: &ProfileLocation,
    keys: &KeyFile,
    thread: &str,
    unread: bool,
    options: &WriteOptions,
) -> Result<bool> {
    ownership(location, keys, options)?;
    identity(thread)?;
    let relative = find_database(location, "session.db")?;
    let mut database = open_write(location, &relative, keys, options.allow_plaintext)?;
    check_known_table(&database, "SessionTable")?;
    let tx = database.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let session = tx
        .query_row(
            "SELECT COALESCE(status,0),\
             COALESCE(last_msg_type,0)<>0 OR COALESCE(length(summary),0)<>0 \
             OR COALESCE(length(last_sender_display_name),0)<>0 \
             FROM SessionTable WHERE username=?1",
            [thread],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, bool>(1)?)),
        )
        .optional()?;
    let Some((status, has_preview)) = session else {
        return Ok(false);
    };
    let mark = match (unread, has_preview) {
        (false, _) => 0,
        (true, true) => MARKED,
        (true, false) => MARKED_EMPTY,
    };
    let next = (status & !MARK_BITS) | mark;
    if next != status {
        tx.execute(
            "UPDATE SessionTable SET status=?1 WHERE username=?2",
            params![next, thread],
        )?;
        tx.commit()?;
    }
    Ok(true)
}

#[cfg(test)]
#[path = "thread_unread_mark_tests.rs"]
mod tests;
