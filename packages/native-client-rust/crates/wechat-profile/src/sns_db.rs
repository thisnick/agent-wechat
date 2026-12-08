//! Writing Moments pages and posts into `sns/sns.db`, and creating it.
use super::StagedMoment;
use crate::{KeyFile, ProfileError, ProfileLocation, Result, WriteOptions};
use rusqlite::{params, types::Value, Connection, OptionalExtension, Transaction};

/// The inspected official layout of `sns/sns.db`.
pub(crate) const SNS_LAYOUT: &str = include_str!("layout/sns.db.sql");
pub(crate) const SNS_DATABASE: &str = "sns/sns.db";
const MAIN: &str = "SnsMainTimeLineBreakFlag";
const USER: &str = "SnsUserTimeLineBreakFlagV2";
/// `pack_info_buf` of a post outside a business-account group: a serialized
/// `SnsTimeLinePackedInfo` holding one empty field 1, stored as two bytes of
/// TEXT.
pub const MOMENT_PACK_INFO: &str = "\n\0";
const MAX_PAGE_ROWS: usize = 1024;

/// Which list a page belongs to.
#[derive(Clone, PartialEq, Eq)]
pub enum MomentTimeline {
    /// The account's feed (`SnsMainTimeLineBreakFlag`).
    Feed,
    /// One person's album (`SnsUserTimeLineBreakFlagV2` rows with this `user_name`).
    Album(String),
}

impl MomentTimeline {
    fn table(&self) -> &'static str {
        match self {
            Self::Feed => MAIN,
            Self::Album(_) => USER,
        }
    }
    fn user(&self) -> Option<&str> {
        match self {
            Self::Feed => None,
            Self::Album(user) => Some(user),
        }
    }
    /// `AND user_name = ?N` for an album.
    fn scope(&self, n: usize) -> String {
        match self {
            Self::Feed => String::new(),
            Self::Album(_) => format!(" AND user_name=?{n}"),
        }
    }
}

/// A post ID as SQLite stores it: the signed value, and the unsigned high and
/// low 32 bits the break-flag tables order by.
pub(crate) fn tid_parts(tid: u64) -> (i64, i64, i64) {
    (tid as i64, (tid >> 32) as i64, (tid & 0xffff_ffff) as i64)
}

/// `tid_heigh_bit`/`tid_low_bit` compare as `(high, low) <op> (?a, ?b)`.
pub(crate) fn compare(op: &str, a: usize, b: usize) -> String {
    let strict = op.trim_end_matches('=');
    format!("(tid_heigh_bit{strict}?{a} OR (tid_heigh_bit=?{a} AND tid_low_bit{op}?{b}))")
}

/// A column: name, declared type and primary-key position.
type Column = (&'static str, &'static str, i64);
const COLUMNS: &[(&str, &[Column])] = &[
    (
        "SnsTimeLine",
        &[
            ("tid", "INTEGER", 1),
            ("user_name", "TEXT", 0),
            ("content", "TEXT", 0),
            ("pack_info_buf", "TEXT", 0),
        ],
    ),
    (
        MAIN,
        &[
            ("tid", "INTEGER", 0),
            ("tid_heigh_bit", "INTEGER", 1),
            ("tid_low_bit", "INTEGER", 2),
            ("break_flag", "INTEGER", 0),
        ],
    ),
    (
        USER,
        &[
            ("tid", "INTEGER", 0),
            ("tid_heigh_bit", "INTEGER", 0),
            ("tid_low_bit", "INTEGER", 0),
            ("break_flag", "INTEGER", 0),
            ("user_name", "TEXT", 0),
        ],
    ),
    (
        "SnsNoteVoice",
        &[
            ("tid", "INTEGER", 1),
            ("data_id", "TEXT", 2),
            ("buff", "TEXT", 0),
        ],
    ),
];

/// Refuse a `sns.db` whose timeline tables differ from the inspected layout.
pub(crate) fn check_schema(db: &Connection, relative: &str) -> Result<()> {
    for (name, expected) in COLUMNS {
        let table = crate::schema::inspect_named_table(db, name)?
            .ok_or_else(|| ProfileError::UnsupportedSchema(relative.into()))?;
        let same = table.columns.len() == expected.len()
            && table.triggers.is_empty()
            && table.columns.iter().zip(expected.iter()).all(|(c, e)| {
                c.name == e.0
                    && c.declared_type.eq_ignore_ascii_case(e.1)
                    && c.primary_key_position == e.2
                    && !c.not_null
                    && c.hidden == 0
                    && c.default_sql.is_none()
            });
        if !same {
            return Err(ProfileError::UnsupportedSchema(relative.into()));
        }
    }
    Ok(())
}

fn open(location: &ProfileLocation, keys: &KeyFile, options: &WriteOptions) -> Result<Connection> {
    crate::projection::ownership(location, keys, options)?;
    let relative = crate::writer::find_database(location, "sns.db")?;
    let db = crate::writer::open_write(location, &relative, keys, options.allow_plaintext)?;
    check_schema(&db, &relative)?;
    Ok(db)
}

fn put_post(tx: &Transaction<'_>, row: &StagedMoment) -> Result<()> {
    if let Some(content) = &row.content {
        if content.len() > super::MAX_MOMENT_CONTENT_BYTES {
            return Err(ProfileError::ResourceLimit);
        }
        tx.execute(
            "INSERT OR REPLACE INTO SnsTimeLine(tid,user_name,content,pack_info_buf)VALUES(?1,?2,?3,?4)",
            params![tid_parts(row.tid).0, row.user_name, content, MOMENT_PACK_INFO],
        )?;
    }
    Ok(())
}

/// Store one post read on its own (the single-post request): only its
/// `SnsTimeLine` row is written; no feed or album row changes. A row with no
/// content (the server marked the post unchanged) keeps the stored row.
///
/// Writes `sns/sns.db` in one transaction and is safe to repeat. Requires
/// exclusive ownership and a durable intent.
pub fn apply_moment(
    location: &ProfileLocation,
    keys: &KeyFile,
    row: &StagedMoment,
    options: &WriteOptions,
) -> Result<()> {
    let mut db = open(location, keys, options)?;
    let tx = db.transaction()?;
    put_post(&tx, row)?;
    tx.commit()?;
    Ok(())
}

/// Remove one post (`tid`) and any feed/album break-flag or note-voice rows
/// for it in `sns/sns.db`. Returns whether a `SnsTimeLine` row was removed.
///
/// Writes `sns/sns.db` in one transaction and is safe to repeat. Requires
/// exclusive ownership and a durable intent.
pub fn delete_moment(
    location: &ProfileLocation,
    keys: &KeyFile,
    tid: u64,
    options: &WriteOptions,
) -> Result<bool> {
    let mut db = open(location, keys, options)?;
    let tx = db.transaction()?;
    let (raw_tid, _, _) = tid_parts(tid);
    let removed = tx.execute("DELETE FROM SnsTimeLine WHERE tid=?1", [raw_tid])?;
    tx.execute(&format!("DELETE FROM {MAIN} WHERE tid=?1"), [raw_tid])?;
    tx.execute(&format!("DELETE FROM {USER} WHERE tid=?1"), [raw_tid])?;
    tx.execute("DELETE FROM SnsNoteVoice WHERE tid=?1", [raw_tid])?;
    tx.commit()?;
    Ok(removed > 0)
}

/// Store one page of the feed or an album as the official client does.
///
/// `anchor` is zero for the first page, or the post ID the page was requested
/// below (its `MaxId`). For a page of posts, in one transaction:
///
/// 1. Posts are ordered by unsigned ID, newest first. Every post but the
///    oldest gets break flag 0. The oldest gets 0 when that post is already
///    listed with a break flag other than 1 (the page joins rows already
///    read), otherwise 1.
/// 2. Listed rows inside the page's window, and their posts, are removed: IDs
///    from the oldest post up (first page), or from the oldest post up to but
///    not including the anchor. This drops posts deleted on the server. Their
///    note voices are kept, as the official client keeps them here.
/// 3. The anchor's break flag is cleared, and the page's rows and posts are
///    written.
///
/// An empty page removes every listed row older than the anchor (all of
/// them for a first page) with their posts and, only here, their note
/// voices. A post the server marked unchanged keeps its stored row.
///
/// As in the official writer, a removed post's `SnsTimeLine` row goes even
/// when the other list (the feed or an album) still lists it; the reader then
/// treats that row as a gap so the post is read from the server again.
///
/// Writes only `sns/sns.db` and is safe to repeat. Requires exclusive
/// ownership and a durable intent.
pub fn apply_moments_page(
    location: &ProfileLocation,
    keys: &KeyFile,
    timeline: &MomentTimeline,
    anchor: u64,
    rows: &[StagedMoment],
    options: &WriteOptions,
) -> Result<()> {
    write_moments_page(location, keys, timeline, anchor, rows, options, true)
}

/// Store one page as [`apply_moments_page`] does, but remove nothing: no
/// listed row inside the page's window, and for an empty page none below
/// the anchor. For a reply that held a post which could not be read and whose
/// ID is unknown, so that its stored row cannot be told apart from a post
/// deleted on the server. The page's rows, posts and break flags are written
/// and the anchor's flag cleared as usual.
///
/// Writes only `sns/sns.db` and is safe to repeat. Requires exclusive
/// ownership and a durable intent.
pub fn apply_moments_page_keeping_window(
    location: &ProfileLocation,
    keys: &KeyFile,
    timeline: &MomentTimeline,
    anchor: u64,
    rows: &[StagedMoment],
    options: &WriteOptions,
) -> Result<()> {
    write_moments_page(location, keys, timeline, anchor, rows, options, false)
}

fn write_moments_page(
    location: &ProfileLocation,
    keys: &KeyFile,
    timeline: &MomentTimeline,
    anchor: u64,
    rows: &[StagedMoment],
    options: &WriteOptions,
    remove: bool,
) -> Result<()> {
    if rows.len() > MAX_PAGE_ROWS {
        return Err(ProfileError::ResourceLimit);
    }
    if let Some(user) = timeline.user() {
        crate::projection::identity(user)?;
    }
    let mut db = open(location, keys, options)?;
    let tx = db.transaction()?;
    if rows.is_empty() {
        if remove {
            delete_range(&tx, timeline, anchor)?;
        }
    } else {
        write_page(&tx, timeline, anchor, rows, remove)?;
    }
    tx.commit()?;
    Ok(())
}

fn user_param(timeline: &MomentTimeline) -> Value {
    timeline
        .user()
        .map_or(Value::Null, |u| Value::Text(u.to_owned()))
}

/// Remove listed rows matching `condition` (over `?1`..`?4`, with the album
/// user as `?5`), and their posts. Returns the removed post IDs.
fn delete_listed(
    tx: &Transaction<'_>,
    timeline: &MomentTimeline,
    condition: &str,
    bounds: [i64; 4],
) -> Result<Vec<i64>> {
    let table = timeline.table();
    let scope = timeline.scope(5);
    let values = [
        Value::Integer(bounds[0]),
        Value::Integer(bounds[1]),
        Value::Integer(bounds[2]),
        Value::Integer(bounds[3]),
        user_param(timeline),
    ];
    let sql = format!("SELECT tid FROM {table} WHERE {condition}{scope}");
    let mut select = tx.prepare(&sql)?;
    let used = select.parameter_count();
    let tids = select
        .query_map(rusqlite::params_from_iter(values.iter().take(used)), |r| {
            r.get::<_, Option<i64>>(0)
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    drop(select);
    let sql = format!("DELETE FROM {table} WHERE {condition}{scope}");
    let mut delete = tx.prepare(&sql)?;
    let used = delete.parameter_count();
    delete.execute(rusqlite::params_from_iter(values.iter().take(used)))?;
    for tid in &tids {
        tx.execute("DELETE FROM SnsTimeLine WHERE tid=?1", [tid])?;
    }
    Ok(tids)
}

fn delete_range(tx: &Transaction<'_>, timeline: &MomentTimeline, anchor: u64) -> Result<()> {
    let (_, high, low) = tid_parts(anchor);
    let condition = if anchor == 0 {
        "1".to_owned()
    } else {
        compare("<", 1, 2)
    };
    for tid in delete_listed(tx, timeline, &condition, [high, low, 0, 0])? {
        tx.execute("DELETE FROM SnsNoteVoice WHERE tid=?1", [tid])?;
    }
    Ok(())
}

type KeptRow = (Value, Value, Value);

fn write_page(
    tx: &Transaction<'_>,
    timeline: &MomentTimeline,
    anchor: u64,
    rows: &[StagedMoment],
    remove: bool,
) -> Result<()> {
    let table = timeline.table();
    let mut page: Vec<&StagedMoment> = rows.iter().collect();
    page.sort_by(|a, b| b.tid.cmp(&a.tid));
    page.dedup_by_key(|row| row.tid);
    let oldest = page.last().map(|r| r.tid).unwrap_or(0);
    let (_, oldest_high, oldest_low) = tid_parts(oldest);
    let user = user_param(timeline);
    let scope = timeline.scope(3);
    let existing: Option<Option<i64>> = tx
        .query_row(
            &format!("SELECT break_flag FROM {table} WHERE tid_heigh_bit=?1 AND tid_low_bit=?2{scope} LIMIT 1"),
            rusqlite::params_from_iter(
                [Value::Integer(oldest_high), Value::Integer(oldest_low), user.clone()]
                    .iter()
                    .take(if timeline.user().is_some() { 3 } else { 2 }),
            ),
            |r| r.get(0),
        )
        .optional()?;
    let oldest_flag = match existing {
        Some(flag) if flag != Some(1) => 0,
        _ => 1,
    };
    // Unchanged posts keep their stored rows through the window cleanup.
    let mut kept: Vec<(i64, KeptRow)> = Vec::new();
    for row in page.iter().filter(|r| r.content.is_none()) {
        let tid = tid_parts(row.tid).0;
        let found = tx
            .query_row(
                "SELECT user_name,content,pack_info_buf FROM SnsTimeLine WHERE tid=?1",
                [tid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some(found) = found {
            kept.push((tid, found));
        }
    }
    let (_, anchor_high, anchor_low) = tid_parts(anchor);
    let window = if anchor == 0 {
        compare(">=", 1, 2)
    } else {
        format!("{} AND {}", compare(">=", 1, 2), compare("<", 3, 4))
    };
    if remove {
        delete_listed(
            tx,
            timeline,
            &window,
            [oldest_high, oldest_low, anchor_high, anchor_low],
        )?;
    }
    if anchor != 0 {
        let sql = format!(
            "UPDATE {table} SET break_flag=0 WHERE tid_heigh_bit=?1 AND tid_low_bit=?2{scope}"
        );
        let values = [
            Value::Integer(anchor_high),
            Value::Integer(anchor_low),
            user.clone(),
        ];
        let mut update = tx.prepare(&sql)?;
        let used = update.parameter_count();
        update.execute(rusqlite::params_from_iter(values.iter().take(used)))?;
    }
    for (index, row) in page.iter().enumerate() {
        let (tid, high, low) = tid_parts(row.tid);
        let flag = if index + 1 == page.len() {
            oldest_flag
        } else {
            0
        };
        match timeline.user() {
            None => {
                tx.execute(
                    "INSERT OR REPLACE INTO SnsMainTimeLineBreakFlag(tid,tid_heigh_bit,tid_low_bit,break_flag)VALUES(?1,?2,?3,?4)",
                    params![tid, high, low, flag],
                )?;
            }
            Some(user) => {
                // The album table has no unique key: never list a post twice.
                tx.execute(
                    "DELETE FROM SnsUserTimeLineBreakFlagV2 WHERE tid_heigh_bit=?1 AND tid_low_bit=?2 AND user_name=?3",
                    params![high, low, user],
                )?;
                tx.execute(
                    "INSERT INTO SnsUserTimeLineBreakFlagV2(tid,tid_heigh_bit,tid_low_bit,break_flag,user_name)VALUES(?1,?2,?3,?4,?5)",
                    params![tid, high, low, flag, user],
                )?;
            }
        }
        put_post(tx, row)?;
    }
    for (tid, (user_name, content, pack)) in kept {
        tx.execute(
            "INSERT OR REPLACE INTO SnsTimeLine(tid,user_name,content,pack_info_buf)VALUES(?1,?2,?3,?4)",
            params![tid, user_name, content, pack],
        )?;
    }
    Ok(())
}

/// Create a missing `sns/sns.db` with the official layout. An existing file is
/// never replaced. Returns the new database's key, which the caller adds to
/// its protected key file; after a crash between creation and that update,
/// derive the key again from the same password. Requires ownership and a
/// durable intent.
pub fn apply_initialize_moments(
    location: &ProfileLocation,
    keys: &KeyFile,
    password: &[u8],
    options: &WriteOptions,
) -> Result<crate::DatabaseKey> {
    crate::initialize::create_missing_database(
        location,
        keys,
        password,
        options,
        SNS_DATABASE,
        SNS_LAYOUT,
    )
}
