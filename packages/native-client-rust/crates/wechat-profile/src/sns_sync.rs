//! What a Moments sync reply writes in `sns/sns.db`, as the official Linux
//! 4.1.13.26 client writes it:
//!
//! - a friend's newest post (sync command 45) goes to `SnsTopItem_1`, the
//!   feed's red-dot row;
//! - likes, comments and mentions (command 46, types 1, 2 and 4) are added to
//!   `SnsMessage_tmp3`, the interaction notices, once per client ID, and
//!   `SnsIgnoredDataItem` lists the posts whose notices are muted;
//! - a deleted comment (type 9) marks its notices deleted and read;
//! - a deleted post (type 11) leaves the feed list.
//!
//! A like or comment that failed is recorded in `SnsErrorMessage` (see
//! [`apply_moment_error`]).
//!
//! Unread counts are not stored: the official client counts unread notices
//! when it reads them.
use super::db::{compare, tid_parts};
use crate::{KeyFile, ProfileError, ProfileLocation, Result, WriteOptions};
use rusqlite::types::Value;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Transaction};

/// `SnsAction.CommentFlag` bit: the post's notices are muted. Such a notice
/// is stored read, and the post is listed in `SnsIgnoredDataItem`.
pub const MOMENT_COMMENT_FLAG_MUTED: u32 = 0x2;
/// `SnsAction.CommentFlag` bit: the action concerns this account.
pub const MOMENT_COMMENT_FLAG_RELATED: u32 = 0x2_0000;
/// `SnsAction.Type` of a like.
pub const MOMENT_ACTION_LIKE: u32 = 1;
/// `SnsAction.Type` of a comment or a reply.
pub const MOMENT_ACTION_COMMENT: u32 = 2;
/// `SnsAction.Type` of a mention.
pub const MOMENT_ACTION_MENTION: u32 = 4;
/// Notice types a deleted comment marks deleted (`type IN (2, 4, 8, 16)`).
const RETRACTED_TYPES: &str = "2,4,8,16";
pub(super) const MAX_WRITES: usize = 8192;
const MAX_TEXT_BYTES: usize = 1024 * 1024;

/// One action of a notice (`micromsg.SnsAction`), the fields the official
/// notice row reads. The caller copies them from its protocol decoder.
#[derive(Clone, Default)]
pub struct MomentActionInput {
    /// Field 1.
    pub from_username: String,
    /// Field 2.
    pub to_username: String,
    /// Field 3.
    pub from_nickname: String,
    /// Field 4.
    pub to_nickname: String,
    /// Field 5: 1 like, 2 comment, 4 mention.
    pub kind: u32,
    /// Field 7.
    pub create_time: u32,
    /// Field 8.
    pub content: String,
    /// Field 10.
    pub comment_id: i32,
    /// Field 13.
    pub comment_id2: u64,
    /// Field 15.
    pub comment_flag: u32,
}

/// One notice (`micromsg.SnsActionGroup`) as the server sends it.
#[derive(Clone, Default)]
pub struct MomentActionGroupInput {
    /// The post's ID (field 1).
    pub id: u64,
    /// The notice's client ID (field 5).
    pub client_id: String,
    /// The action (field 3).
    pub current: MomentActionInput,
    /// Field 3's bytes as received.
    pub current_raw: Vec<u8>,
    /// `FromUsername` of the comment a reply answers (field 4's field 1), when
    /// field 4 is present.
    pub refer_from_username: Option<String>,
    /// Field 4's bytes as received, or empty.
    pub refer_raw: Vec<u8>,
}

/// One `SnsMessage_tmp3` row prepared from a notice.
#[derive(Clone, PartialEq, Eq)]
pub struct StagedMomentNotice {
    /// `create_time`: the action's.
    pub create_time: u32,
    /// `type`: the action's.
    pub kind: u32,
    /// `feed_id`: the post's ID.
    pub feed_id: u64,
    /// `is_unread`: unread unless the post's notices are muted.
    pub is_unread: bool,
    /// `from_username`.
    pub from_username: String,
    /// `from_nickname`.
    pub from_nickname: String,
    /// `to_username`.
    pub to_username: String,
    /// `to_nickname`.
    pub to_nickname: String,
    /// `content`: the comment text, plain.
    pub content: String,
    /// `serialized_comment_buf`: the action's protobuf bytes.
    pub comment_buf: Vec<u8>,
    /// `serialized_ref_buf`: the answered comment's action bytes, or empty.
    pub ref_buf: Vec<u8>,
    /// `comment_id`.
    pub comment_id: i32,
    /// `client_id`: duplicates of a stored client ID are not added. A notice
    /// with an empty one is not added when a notice of the same post and type
    /// holds the same action bytes.
    pub client_id: String,
    /// `comment64_id`.
    pub comment64_id: u64,
    /// `comment_flag`.
    pub comment_flag: u32,
    /// `is_relative_me`: a mention, an action flagged as concerning this
    /// account, or a reply to one of this account's comments.
    pub is_relative_me: bool,
}

/// Prepare the notice row the official client writes for a like, comment or
/// mention notice. `own` is this account's WeChat ID.
pub fn stage_moment_notice(group: &MomentActionGroupInput, own: &str) -> StagedMomentNotice {
    let a = &group.current;
    StagedMomentNotice {
        create_time: a.create_time,
        kind: a.kind,
        feed_id: group.id,
        is_unread: a.comment_flag & MOMENT_COMMENT_FLAG_MUTED == 0,
        from_username: a.from_username.clone(),
        from_nickname: a.from_nickname.clone(),
        to_username: a.to_username.clone(),
        to_nickname: a.to_nickname.clone(),
        content: a.content.clone(),
        comment_buf: group.current_raw.clone(),
        ref_buf: group.refer_raw.clone(),
        comment_id: a.comment_id,
        client_id: group.client_id.clone(),
        comment64_id: a.comment_id2,
        comment_flag: a.comment_flag,
        is_relative_me: a.kind == MOMENT_ACTION_MENTION
            || a.comment_flag & MOMENT_COMMENT_FLAG_RELATED != 0
            || group.refer_from_username.as_deref() == Some(own),
    }
}

/// One write a Moments sync reply makes, applied in the order given.
#[derive(Clone)]
pub enum MomentSyncWrite {
    /// A friend's newest post (command 45): `SnsTopItem_1` takes its ID,
    /// author and creation time. A stored read time is kept, and the row is
    /// read when that time is at or after the post's creation.
    TopItem {
        /// Post ID.
        tid: u64,
        /// The post XML's author.
        username: String,
        /// The post's creation time.
        create_time: u32,
    },
    /// A deleted post (type 11): it leaves the feed list, and a gap below it
    /// moves to a newer row. Its `SnsTimeLine` row and album rows stay, as the
    /// official client leaves them.
    DeletePost {
        /// Post ID.
        tid: u64,
    },
    /// Whether a post's notices are muted (types 1, 2 and 4, from
    /// [`MOMENT_COMMENT_FLAG_MUTED`]): muted posts are listed in
    /// `SnsIgnoredDataItem`.
    Mute {
        /// Post ID.
        tid: u64,
        /// Muted.
        muted: bool,
    },
    /// A deleted comment (type 9): its comment and mention notices are marked
    /// deleted and read. They are matched by the 64-bit comment ID when it is
    /// nonzero, otherwise by a positive 32-bit ID; with neither nothing is
    /// matched.
    RetractComment {
        /// Post ID.
        feed_id: u64,
        /// 32-bit comment ID.
        comment_id: i32,
        /// 64-bit comment ID.
        comment64_id: u64,
    },
    /// A like, comment or mention (types 1, 2 and 4).
    Notice(StagedMomentNotice),
}

/// A column: name, declared type and primary-key position.
type Column = (&'static str, &'static str, i64);
const NOTICE_COLUMNS: &[(&str, &[Column])] = &[
    (
        "SnsMessage_tmp3",
        &[
            ("local_id", "INTEGER", 1),
            ("create_time", "INTEGER", 0),
            ("type", "INTEGER", 0),
            ("feed_id", "INTEGER", 0),
            ("is_unread", "INTEGER", 0),
            ("from_username", "TEXT", 0),
            ("from_nickname", "TEXT", 0),
            ("to_username", "TEXT", 0),
            ("to_nickname", "TEXT", 0),
            ("content", "TEXT", 0),
            ("serialized_comment_buf", "BLOB", 0),
            ("serialized_ref_buf", "BLOB", 0),
            ("comment_id", "INTEGER", 0),
            ("client_id", "TEXT", 0),
            ("comment64_id", "INTEGER", 0),
            ("comment_flag", "INTEGER", 0),
            ("del_status", "INTEGER", 0),
            ("is_relative_me", "INTEGER", 0),
        ],
    ),
    ("SnsIgnoredDataItem", &[("tid", "INTEGER", 1)]),
    (
        "SnsTopItem_1",
        &[
            ("tid", "INTEGER", 0),
            ("username", "TEXT", 0),
            ("summary", "TEXT", 0),
            ("create_time", "INTEGER", 0),
            ("last_read_time", "INTEGER", 0),
            ("is_read", "INTEGER", 0),
        ],
    ),
];

/// The failed-like and failed-comment table.
const ERROR_COLUMNS: &[(&str, &[Column])] = &[(
    "SnsErrorMessage",
    &[
        ("local_id", "INTEGER", 1),
        ("error_type", "INTEGER", 0),
        ("creat_time", "INTEGER", 0),
        ("tid", "INTEGER", 0),
        ("packed_info_data", "TEXT", 0),
    ],
)];

/// Refuse a `sns.db` whose notice tables differ from the inspected layout.
pub(crate) fn check_notice_schema(db: &Connection, relative: &str) -> Result<()> {
    check_tables(db, relative, NOTICE_COLUMNS)
}

/// Check `SnsMessage_tmp3` when present in `sns.db`. Returns `Ok(false)` when
/// the table does not exist yet, `Ok(true)` when it matches the inspected
/// official layout, and `UnsupportedSchema` when its columns or triggers differ.
pub(crate) fn check_notice_message_table_if_present(
    db: &Connection,
    relative: &str,
) -> Result<bool> {
    check_notice_table_if_present(db, relative, "SnsMessage_tmp3")
}

/// Check `SnsTopItem_1` when present in `sns.db`. Returns `Ok(false)` when the
/// table does not exist yet, `Ok(true)` when it matches the inspected official
/// layout, and `UnsupportedSchema` when its columns or triggers differ.
pub(crate) fn check_top_item_table_if_present(db: &Connection, relative: &str) -> Result<bool> {
    check_notice_table_if_present(db, relative, "SnsTopItem_1")
}

fn check_notice_table_if_present(db: &Connection, relative: &str, name: &str) -> Result<bool> {
    let (_, expected) = NOTICE_COLUMNS
        .iter()
        .find(|(table, _)| *table == name)
        .ok_or_else(|| ProfileError::UnsupportedSchema(relative.into()))?;
    let Some(table) = crate::schema::inspect_named_table(db, name)? else {
        return Ok(false);
    };
    if !table_matches(&table, expected) {
        return Err(ProfileError::UnsupportedSchema(relative.into()));
    }
    Ok(true)
}

fn table_matches(table: &crate::schema::TableSchema, expected: &[Column]) -> bool {
    table.columns.len() == expected.len()
        && table.triggers.is_empty()
        && table.columns.iter().zip(expected.iter()).all(|(c, e)| {
            c.name == e.0
                && c.declared_type.eq_ignore_ascii_case(e.1)
                && c.primary_key_position == e.2
                && !c.not_null
                && c.hidden == 0
                && c.default_sql.is_none()
        })
}

fn check_tables(db: &Connection, relative: &str, tables: &[(&str, &[Column])]) -> Result<()> {
    for (name, expected) in tables {
        let table = crate::schema::inspect_named_table(db, name)?
            .ok_or_else(|| ProfileError::UnsupportedSchema(relative.into()))?;
        if !table_matches(&table, expected) {
            return Err(ProfileError::UnsupportedSchema(relative.into()));
        }
    }
    Ok(())
}

/// `SnsErrorMessage.error_type` of a like that failed.
pub const MOMENT_ERROR_LIKE: u32 = 1;
/// `SnsErrorMessage.error_type` of a like WeChat refused with code 1 or 208.
pub const MOMENT_ERROR_LIKE_REFUSED: u32 = 2;
/// `SnsErrorMessage.error_type` of a comment or reply that failed, or a reply
/// refused before sending because the commenter is not a friend.
pub const MOMENT_ERROR_COMMENT: u32 = 3;
/// `SnsErrorMessage.error_type` of a comment WeChat refused with code 1 or 208.
pub const MOMENT_ERROR_COMMENT_REFUSED: u32 = 4;

/// The error type the official client records for a failed like or comment:
/// the refused type when WeChat's code is 1 or 208.
pub fn moment_error_type(comment: bool, code: Option<i32>) -> u32 {
    match (comment, matches!(code, Some(1 | 208))) {
        (false, false) => MOMENT_ERROR_LIKE,
        (false, true) => MOMENT_ERROR_LIKE_REFUSED,
        (true, false) => MOMENT_ERROR_COMMENT,
        (true, true) => MOMENT_ERROR_COMMENT_REFUSED,
    }
}

/// One `SnsErrorMessage` row: a like or comment that failed.
#[derive(Clone, PartialEq, Eq)]
pub struct StagedMomentError {
    /// `error_type`: [`MOMENT_ERROR_LIKE`] to [`MOMENT_ERROR_COMMENT_REFUSED`].
    pub error_type: u32,
    /// `creat_time`, in Unix seconds.
    pub create_time: u32,
    /// `tid`: the post's ID.
    pub tid: u64,
    /// `packed_info_data`: a serialized `micromsg.SnsErrorMessagePackedInfo`.
    pub packed_info: Vec<u8>,
}

fn varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn bytes_field(out: &mut Vec<u8>, number: u64, value: &[u8]) {
    varint(out, number << 3 | 2);
    varint(out, value.len() as u64);
    out.extend_from_slice(value);
}

/// Prepare the row the official client writes for a failed like or comment.
/// Its packed info holds, in field order: 1 the post's stored `<SnsDataItem>`
/// (`snapshot`), 3 and 4 the 32-bit and 64-bit IDs of the comment a reply
/// answers (0 otherwise), and 5 a `micromsg.SnsCommentContent` whose field 1
/// is the comment text, empty for a like. A text comment sets no sticker or
/// photo list.
pub fn stage_moment_error(
    error_type: u32,
    create_time: u32,
    tid: u64,
    snapshot: &str,
    reply: Option<(i32, u64)>,
    text: &str,
) -> Result<StagedMomentError> {
    if !(MOMENT_ERROR_LIKE..=MOMENT_ERROR_COMMENT_REFUSED).contains(&error_type) || tid == 0 {
        return Err(ProfileError::InvalidMetadata);
    }
    if snapshot.len() > super::MAX_MOMENT_CONTENT_BYTES || text.len() > MAX_TEXT_BYTES {
        return Err(ProfileError::ResourceLimit);
    }
    let (comment_id, comment64_id) = reply.unwrap_or((0, 0));
    let mut packed = Vec::new();
    bytes_field(&mut packed, 1, snapshot.as_bytes());
    varint(&mut packed, 3 << 3);
    varint(&mut packed, comment_id as i64 as u64);
    varint(&mut packed, 4 << 3);
    varint(&mut packed, comment64_id);
    let mut content = Vec::new();
    bytes_field(&mut content, 1, text.as_bytes());
    bytes_field(&mut packed, 5, &content);
    Ok(StagedMomentError {
        error_type,
        create_time,
        tid,
        packed_info: packed,
    })
}

/// Add one `SnsErrorMessage` row. The packed info is stored as TEXT with its
/// bytes unchanged, as the official writer binds it.
///
/// Writes only `sns/sns.db`. Each call adds a row. Requires exclusive
/// ownership and a durable intent.
pub fn apply_moment_error(
    location: &ProfileLocation,
    keys: &KeyFile,
    row: &StagedMomentError,
    options: &WriteOptions,
) -> Result<()> {
    crate::projection::ownership(location, keys, options)?;
    let relative = crate::writer::find_database(location, "sns.db")?;
    let db = crate::writer::open_write(location, &relative, keys, options.allow_plaintext)?;
    check_tables(&db, &relative, ERROR_COLUMNS)?;
    db.execute(
        "INSERT INTO SnsErrorMessage(error_type,creat_time,tid,packed_info_data)\
         VALUES(?1,?2,?3,CAST(?4 AS TEXT))",
        params![
            row.error_type,
            row.create_time,
            tid_parts(row.tid).0,
            row.packed_info
        ],
    )?;
    Ok(())
}

/// Apply what one Moments sync reply writes, in order, in one transaction.
///
/// Writes only `sns/sns.db` and is safe to repeat: the top row is set again,
/// a notice already stored (by client ID, or by its action bytes when its
/// client ID is empty) is not added twice, and deletions and mute changes
/// leave the same state. Requires exclusive ownership and a
/// durable intent.
pub fn apply_moments_sync(
    location: &ProfileLocation,
    keys: &KeyFile,
    writes: &[MomentSyncWrite],
    options: &WriteOptions,
) -> Result<()> {
    if writes.len() > MAX_WRITES {
        return Err(ProfileError::ResourceLimit);
    }
    crate::projection::ownership(location, keys, options)?;
    let relative = crate::writer::find_database(location, "sns.db")?;
    let mut db = crate::writer::open_write(location, &relative, keys, options.allow_plaintext)?;
    super::db::check_schema(&db, &relative)?;
    check_notice_schema(&db, &relative)?;
    let tx = db.transaction()?;
    for write in writes {
        match write {
            MomentSyncWrite::TopItem {
                tid,
                username,
                create_time,
            } => put_top_item(&tx, *tid, username, *create_time)?,
            MomentSyncWrite::DeletePost { tid } => delete_post(&tx, *tid)?,
            MomentSyncWrite::Mute { tid, muted } => {
                let tid = tid_parts(*tid).0;
                if *muted {
                    tx.execute(
                        "INSERT OR IGNORE INTO SnsIgnoredDataItem(tid)VALUES(?1)",
                        [tid],
                    )?;
                } else {
                    tx.execute("DELETE FROM SnsIgnoredDataItem WHERE tid=?1", [tid])?;
                }
            }
            MomentSyncWrite::RetractComment {
                feed_id,
                comment_id,
                comment64_id,
            } => retract(&tx, *feed_id, *comment_id, *comment64_id)?,
            MomentSyncWrite::Notice(notice) => put_notice(&tx, notice)?,
        }
    }
    tx.commit()?;
    Ok(())
}

/// `SnsTopItem_1` holds the feed's one red-dot row. The official writer reads
/// the stored row, keeps its read time and sets the rest; this keeps one row.
fn put_top_item(tx: &Transaction<'_>, tid: u64, username: &str, create_time: u32) -> Result<()> {
    if username.len() > MAX_TEXT_BYTES {
        return Err(ProfileError::ResourceLimit);
    }
    let last_read: Option<Option<i64>> = tx
        .query_row(
            "SELECT last_read_time FROM SnsTopItem_1 ORDER BY rowid LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let tid = tid_parts(tid).0;
    match last_read {
        Some(last) => {
            let last = last.unwrap_or(0);
            let read = last != 0 && last >= i64::from(create_time);
            tx.execute(
                "UPDATE SnsTopItem_1 SET tid=?1,username=?2,summary=?3,create_time=?4,is_read=?5",
                params![tid, username, "", create_time, read],
            )?;
        }
        None => {
            tx.execute(
                "INSERT INTO SnsTopItem_1(tid,username,summary,create_time,last_read_time,is_read)\
                 VALUES(?1,?2,?3,?4,0,0)",
                params![tid, username, "", create_time],
            )?;
        }
    }
    Ok(())
}

/// Remove one post from the feed list (`SnsMainTimeLineBreakFlag`), as the
/// official single-post delete does for a deleted post: where its row marks a
/// gap below it, a newer row takes the mark. The official client leaves the
/// post's `SnsTimeLine` row and album rows; a later page that spans the post
/// removes them. Its query for the newer row has no order; the next newer row
/// is taken here.
fn delete_post(tx: &Transaction<'_>, tid: u64) -> Result<()> {
    let (_, high, low) = tid_parts(tid);
    let flag: Option<Option<i64>> = tx
        .query_row(
            "SELECT break_flag FROM SnsMainTimeLineBreakFlag WHERE tid_heigh_bit=?1 AND tid_low_bit=?2 LIMIT 1",
            [high, low],
            |r| r.get(0),
        )
        .optional()?;
    let Some(flag) = flag else {
        return Ok(());
    };
    if flag == Some(1) {
        let newer = format!(
            "SELECT tid_heigh_bit,tid_low_bit FROM SnsMainTimeLineBreakFlag WHERE {} \
             ORDER BY tid_heigh_bit ASC,tid_low_bit ASC LIMIT 1",
            compare(">", 1, 2)
        );
        let above: Option<(i64, i64)> = tx
            .query_row(&newer, [high, low], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        if let Some((h, l)) = above {
            tx.execute(
                "UPDATE SnsMainTimeLineBreakFlag SET break_flag=1 WHERE tid_heigh_bit=?1 AND tid_low_bit=?2",
                [h, l],
            )?;
        }
    }
    tx.execute(
        "DELETE FROM SnsMainTimeLineBreakFlag WHERE tid_heigh_bit=?1 AND tid_low_bit=?2",
        [high, low],
    )?;
    Ok(())
}

/// The `SnsMessage_tmp3` condition naming the notices a deleted comment
/// marks deleted, with its values, or `None` when the deletion names neither
/// comment ID: the official condition then matches nothing here rather than
/// every notice of the post.
pub(super) fn retract_condition(
    feed_id: u64,
    comment_id: i32,
    comment64_id: u64,
) -> Option<(String, Vec<Value>)> {
    let (column, value) = if comment64_id != 0 {
        ("comment64_id", comment64_id as i64)
    } else if comment_id > 0 {
        ("comment_id", i64::from(comment_id))
    } else {
        return None;
    };
    let condition = format!("feed_id IS ?1 AND {column}=?2 AND type IN ({RETRACTED_TYPES})");
    Some((
        condition,
        vec![Value::Integer(tid_parts(feed_id).0), Value::Integer(value)],
    ))
}

fn retract(tx: &Transaction<'_>, feed_id: u64, comment_id: i32, comment64_id: u64) -> Result<()> {
    let Some((condition, values)) = retract_condition(feed_id, comment_id, comment64_id) else {
        return Ok(());
    };
    tx.execute(
        &format!("UPDATE SnsMessage_tmp3 SET is_unread=0,del_status=1 WHERE {condition}"),
        params_from_iter(values),
    )?;
    Ok(())
}

/// The `SnsMessage_tmp3` condition naming a staged notice once stored, with
/// its values: its client ID, or for an empty client ID, a notice of the same
/// post and type with the same action bytes (see [`put_notice`]).
pub(super) fn notice_condition(n: &StagedMomentNotice) -> (&'static str, Vec<Value>) {
    if n.client_id.is_empty() {
        (
            "client_id='' AND feed_id IS ?1 AND type=?2 AND serialized_comment_buf=?3",
            vec![
                Value::Integer(tid_parts(n.feed_id).0),
                Value::Integer(i64::from(n.kind)),
                Value::Blob(n.comment_buf.clone()),
            ],
        )
    } else {
        ("client_id=?1", vec![Value::Text(n.client_id.clone())])
    }
}

fn put_notice(tx: &Transaction<'_>, n: &StagedMomentNotice) -> Result<()> {
    if [
        &n.content,
        &n.from_username,
        &n.from_nickname,
        &n.to_username,
        &n.to_nickname,
        &n.client_id,
    ]
    .iter()
    .any(|v| v.len() > MAX_TEXT_BYTES)
        || n.comment_buf.len() > MAX_TEXT_BYTES
        || n.ref_buf.len() > MAX_TEXT_BYTES
    {
        return Err(ProfileError::ResourceLimit);
    }
    // The official client skips a notice whose client ID is already stored.
    // An empty client ID names no notice, so it would collapse every such
    // notice into the first one. Such a notice is instead taken as stored when
    // a notice of the same post and type holds the same action bytes, which
    // carry who acted, when, the text and the comment IDs. Applying a staged
    // reply again after a restart then adds nothing; the one difference from
    // adding every such notice is that byte-identical actions are kept once.
    let (condition, values) = notice_condition(n);
    let stored: bool = tx.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM SnsMessage_tmp3 WHERE {condition})"),
        params_from_iter(values),
        |r| r.get(0),
    )?;
    if stored {
        return Ok(());
    }
    tx.execute(
        "INSERT INTO SnsMessage_tmp3(create_time,type,feed_id,is_unread,from_username,from_nickname,\
         to_username,to_nickname,content,serialized_comment_buf,serialized_ref_buf,comment_id,client_id,\
         comment64_id,comment_flag,del_status,is_relative_me)\
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,0,?16)",
        params![
            n.create_time,
            n.kind,
            tid_parts(n.feed_id).0,
            n.is_unread,
            n.from_username,
            n.from_nickname,
            n.to_username,
            n.to_nickname,
            n.content,
            n.comment_buf,
            n.ref_buf,
            n.comment_id,
            n.client_id,
            n.comment64_id as i64,
            n.comment_flag,
            n.is_relative_me,
        ],
    )?;
    Ok(())
}
