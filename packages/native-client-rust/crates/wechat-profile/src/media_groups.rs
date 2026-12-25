//! Photos and videos sent together as one group, which the official client
//! shows as one collage. Each member stays its own `Msg_` row. The official
//! client marks members in three places, and this module reads and writes the
//! same three:
//!
//! - `message_content` holds `<extcommoninfo><groupinfo>` with the group's ID,
//!   member count and type, also after a member is recalled;
//! - `packed_info_data` holds field 13 with its first flag set;
//! - `MessageGroupTimeInfo` records the time of the group's first member, so
//!   later members take that time and consecutive sort sequences in the same
//!   second and stay together.
use crate::{
    projection::{identity, map_id, ownership, proto_fields, proto_var},
    schema::{inspect_named_table, quote_identifier},
    writer::{
        legacy_ordinary_message_database, open_read, open_write, require_writable_message_shard,
    },
    *,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use md5::{Digest, Md5};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::collections::BTreeSet;

/// Message types the official client keeps in a group: photo, video and a
/// recalled member (`IsGroupableMsgType` in Linux 4.1.13.26).
const GROUPABLE_TYPES: [i64; 3] = [3, 43, 10000];
/// How long a group's first time stays in use for later members: the default
/// of the official client's `clicfg_xwechat_message_group_time_outofdate_interval`,
/// 30 days. A member that arrives later starts a new group time.
pub const MEDIA_GROUP_TIME_SECONDS: i64 = 30 * 24 * 60 * 60;
/// Seconds within which the official client moves a group's first member past
/// the chat's newest message (`clicfg_message_sortseq_fix_threshold_xwechat`).
const SORT_FIX_SECONDS: i64 = 2;
/// `packed_info_data` field 13 with flag 1 set (a group member) and flag 2
/// clear. Flag 2 is the official client's "not opened yet" mark: it shows a
/// received group's size in bold until the group is opened, then clears the
/// flag on every member. Its own sends start with the flag clear.
const GROUP_MEMBER_FIELD: [u8; 6] = [0x6a, 0x04, 0x08, 0x01, 0x10, 0x00];
/// Field 13 with flag 1 and the "not opened yet" flag 2 set, as the official
/// client stores a member it receives from someone else.
const UNOPENED_GROUP_MEMBER_FIELD: [u8; 6] = [0x6a, 0x04, 0x08, 0x01, 0x10, 0x01];
/// The most messages a chat page adds after its last message so that it
/// doesn't end inside a group of photos and videos. The official client has
/// no such limit; a group sent from a phone or computer has at most nine
/// members, and a received one has been seen with 16.
pub const MAX_MEDIA_GROUP_TAIL: usize = 100;
const MAX_GROUP_ID_BYTES: usize = 128;
const MAX_GROUP_XML_BYTES: usize = 1024 * 1024;
pub(crate) const GROUP_TIME_TABLE: &str = "MessageGroupTimeInfo";
/// The official client creates this table and index the first time it stores
/// a grouped message, with these exact statements.
const GROUP_TIME_DDL: [&str; 2] = [
    "CREATE TABLE MessageGroupTimeInfo(chatname_id INTEGER, group_id TEXT, create_time INTEGER, initial_sort_seq INTEGER, birth_time INTEGER)",
    "CREATE INDEX MessageGroupTimeInfoINDEX_CHAT_GROUP ON MessageGroupTimeInfo(chatname_id, group_id)",
];
const GROUP_TIME_COLUMNS: [(&str, &str); 5] = [
    ("chatname_id", "INTEGER"),
    ("group_id", "TEXT"),
    ("create_time", "INTEGER"),
    ("initial_sort_seq", "INTEGER"),
    ("birth_time", "INTEGER"),
];

/// The `<groupinfo>` of one photo or video that was sent with others as one
/// group. Received values are kept as found: other clients use other ID
/// formats and counts than this crate's callers send.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct MediaGroup {
    /// The ID every member of the group shares.
    pub id: String,
    /// How many photos and videos the sender put in the group, or 0 when the
    /// XML has no readable count.
    pub count: u32,
    /// The group's `<type>`; 1 for photos and videos sent together, or 0 when
    /// the XML has no readable type.
    pub kind: u32,
    /// `<media_expire_at>` beside `<groupinfo>`, a Unix time in seconds, when
    /// the XML has one. The official client keeps it with the group, including
    /// when a member is recalled: a sender's own row holds the time it set, and
    /// a recipient's the time the server wrote.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_expire_at: Option<u32>,
}

impl MediaGroup {
    /// A group to write. The ID must be non-empty, at most 128 bytes and free
    /// of control characters.
    pub fn new(id: impl Into<String>, count: u32, kind: u32) -> Result<Self> {
        let id = id.into();
        if !valid_group_id(&id) {
            return Err(ProfileError::InvalidMetadata);
        }
        Ok(Self {
            id,
            count,
            kind,
            media_expire_at: None,
        })
    }

    /// The same group with `<media_expire_at>`, a Unix time in seconds. Zero
    /// leaves it out.
    #[must_use]
    pub fn with_media_expire_at(self, unix_seconds: u32) -> Self {
        Self {
            media_expire_at: (unix_seconds > 0).then_some(unix_seconds),
            ..self
        }
    }

    /// Read `<extcommoninfo><groupinfo>` and `<media_expire_at>` from a
    /// message's XML: a photo or video `<msg>`, or the `<sysmsg>` that replaces
    /// a recalled member. A group chat's `sender:` line before the XML is
    /// skipped. The child elements may come in any order. Returns `None`
    /// without a usable group ID.
    pub fn parse(content: &str) -> Option<Self> {
        let xml = xml_start(content)?;
        if xml.len() > MAX_GROUP_XML_BYTES {
            return None;
        }
        let document = roxmltree::Document::parse_with_options(
            xml,
            roxmltree::ParsingOptions {
                allow_dtd: false,
                nodes_limit: 20_000,
                ..Default::default()
            },
        )
        .ok()?;
        let common = child(document.root_element(), "extcommoninfo")?;
        let info = child(common, "groupinfo")?;
        let text = |name| {
            child(info, name)
                .and_then(|node| node.text())
                .map(str::trim)
        };
        let id = text("id").filter(|id| valid_group_id(id))?;
        let number = |name| text(name).and_then(|value| value.parse().ok()).unwrap_or(0);
        let media_expire_at = child(common, "media_expire_at")
            .and_then(|node| node.text())
            .and_then(|value| value.trim().parse().ok())
            .filter(|at| *at > 0);
        Some(Self {
            id: id.to_owned(),
            count: number("count"),
            kind: number("type"),
            media_expire_at,
        })
    }

    /// The `<extcommoninfo>` element the official client stores and sends:
    /// `<groupinfo>` with `type`, `id` and `count`, in that order, then
    /// `<media_expire_at>` when the group has one.
    pub fn to_xml(&self) -> String {
        let expiry = self
            .media_expire_at
            .map(|at| format!("<media_expire_at>{at}</media_expire_at>"))
            .unwrap_or_default();
        format!(
            "<extcommoninfo><groupinfo><type>{}</type><id>{}</id><count>{}</count></groupinfo>{expiry}</extcommoninfo>",
            self.kind,
            quick_xml::escape::escape(self.id.as_str()),
            self.count
        )
    }

    /// The encoded `packed_info_data` field that marks a row as a group member,
    /// to append after a row's other fields. See [`MessageProjection`].
    /// `unopened` sets the official client's "not opened yet" mark, which it
    /// sets on a member received from someone else and clears when the group is
    /// opened. Its own sends have the mark clear.
    pub fn packed_field(unopened: bool) -> &'static [u8] {
        if unopened {
            &UNOPENED_GROUP_MEMBER_FIELD
        } else {
            &GROUP_MEMBER_FIELD
        }
    }
}

impl Message {
    /// The group this photo, video or recalled member belongs to, when the
    /// official client would show it in a collage: its XML holds a group ID
    /// and `packed_info_data` field 13 marks it as a member.
    pub fn media_group(&self) -> Option<MediaGroup> {
        if !grouped_row(self.message_type, packed_info(&self.raw_fields).as_deref()) {
            return None;
        }
        MediaGroup::parse(self.content.text.as_deref()?)
    }
}

/// Whether a row is a group member by its type and `packed_info_data` alone:
/// the check the official client's paging makes on a page's last row. Follows
/// protobuf merge semantics across repeated field 13 messages and field 1 flags
/// (last field 1 wins).
pub(crate) fn grouped_row(message_type: i64, packed: Option<&[u8]>) -> bool {
    if !GROUPABLE_TYPES.contains(&(message_type & 0x7fff_ffff)) {
        return false;
    }
    let Some(fields) = packed.and_then(|packed| proto_fields(packed).ok()) else {
        return false;
    };
    let mut is_group = false;
    for (field, wire, value) in fields {
        if field != 13 || wire != 2 {
            continue;
        }
        let Ok(subfields) = proto_fields(value) else {
            return false;
        };
        for (subfield, subwire, subvalue) in subfields {
            if subfield == 1 && subwire == 0 {
                if let Ok(flag) = proto_var(subvalue, &mut 0) {
                    is_group = flag != 0;
                }
            }
        }
    }
    is_group
}

/// The group a stored row is a member of, read the way
/// [`Message::media_group`] reads it, or `None`.
pub(crate) fn row_media_group(
    c: &Connection,
    table: &str,
    local: i64,
) -> Result<Option<MediaGroup>> {
    let sql = format!(
        "SELECT local_type,message_content,WCDB_CT_message_content,packed_info_data FROM {} \
         WHERE local_id=?1",
        quote_identifier(table)
    );
    let Some(row) = c.query_row(&sql, [local], crate::reader::raw).optional()? else {
        return Ok(None);
    };
    let Some(kind) = crate::reader::num(&row, "local_type") else {
        return Ok(None);
    };
    if !grouped_row(kind, packed_info(&row).as_deref()) {
        return Ok(None);
    }
    let content = crate::reader::decode(
        &row,
        "message_content",
        "WCDB_CT_message_content",
        MAX_GROUP_XML_BYTES,
    );
    Ok(content
        .ok()
        .and_then(|field| field.text)
        .as_deref()
        .and_then(MediaGroup::parse))
}

pub(crate) fn packed_info(fields: &RawFields) -> Option<Vec<u8>> {
    match fields.get("packed_info_data")? {
        SqlValue::Blob(encoded) | SqlValue::TextBytes(encoded) => STANDARD.decode(encoded).ok(),
        SqlValue::Text(text) => Some(text.as_bytes().to_vec()),
        _ => None,
    }
}

fn valid_group_id(id: &str) -> bool {
    !id.is_empty()
        && id.trim() == id
        && id.len() <= MAX_GROUP_ID_BYTES
        && !id
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}'))
}

fn xml_start(content: &str) -> Option<&str> {
    let trimmed = content.trim_start();
    if trimmed.starts_with('<') {
        return Some(trimmed);
    }
    // Search bytes: a max-length 512-byte sender username plus `:\n` spans 514
    // bytes. `:` and the line break are ASCII, so the XML after them starts on
    // a character boundary.
    let head = &content.as_bytes()[..content.len().min(514)];
    let end = head.windows(2).position(|pair| pair == b":\n")?;
    Some(content[end + 2..].trim_start())
}

fn child<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
    name: &str,
) -> Option<roxmltree::Node<'a, 'input>> {
    node.children()
        .find(|child| child.is_element() && child.tag_name().name() == name)
}

/// Where one member of a group is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct GroupPlacement {
    /// The time of the group's first member, which every member takes.
    pub create_time: i64,
    /// The member's sort sequence, next after the group's previous member.
    pub sort_seq: i64,
}

/// Choose the stored time and sort sequence for one member of `group` in the
/// chat with `peer`, the way the official client does, and record the group's
/// time in the peer's primary message shard (`biz_message_0.db` for business
/// peers, `message_0.db` otherwise) the first time it is seen.
///
/// **Files and records changed:** writes only to that primary message shard:
/// creates `MessageGroupTimeInfo` and `MessageGroupTimeInfoINDEX_CHAT_GROUP`
/// with the official client's exact statements when absent, ensures `peer` in
/// `Name2Id`, and inserts a `MessageGroupTimeInfo` row when no unexpired row
/// exists for `(chatname_id, group.id)`.
///
/// **Partial-write and replay behavior:** commits in its own transaction before
/// the caller calls [`apply_message_projection`]. If the process stops between
/// the two calls, the recorded `MessageGroupTimeInfo` row remains and replaying
/// the first member reuses that group time; replaying a message already stored
/// in the profile returns what its `Msg_*` row holds without writing. `now` is
/// the current time in seconds; a group time older than
/// [`MEDIA_GROUP_TIME_SECONDS`] is not reused.
///
/// **Caller obligations:** hold exclusive profile ownership (`options`) through
/// insertion of the message row.
#[allow(clippy::too_many_arguments)]
pub fn apply_media_group_placement(
    location: &ProfileLocation,
    keys: &KeyFile,
    peer: &str,
    server_id: &str,
    group: &MediaGroup,
    created_at: i64,
    now: i64,
    options: &WriteOptions,
) -> Result<GroupPlacement> {
    ownership(location, keys, options)?;
    identity(peer)?;
    if !valid_group_id(&group.id) || created_at < 0 {
        return Err(ProfileError::InvalidMetadata);
    }
    if let Some(id) = find_projected_message(location, keys, peer, server_id, options)? {
        let c = open_write(location, &id.database, keys, options.allow_plaintext)?;
        let (create_time, sort_seq): (Option<i64>, Option<i64>) = c.query_row(
            &format!(
                "SELECT create_time,sort_seq FROM {} WHERE local_id=?1",
                quote_identifier(&id.table)
            ),
            [id.local_id
                .parse::<i64>()
                .map_err(|_| ProfileError::InvalidMetadata)?],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        return Ok(GroupPlacement {
            create_time: create_time.ok_or(ProfileError::InvalidMetadata)?,
            sort_seq: sort_seq.ok_or(ProfileError::InvalidMetadata)?,
        });
    }
    let db = require_writable_message_shard(location, peer)?;
    let legacy = match legacy_ordinary_message_database(location, peer)? {
        Some(legacy_db) => Some(open_read(
            location,
            &legacy_db,
            keys,
            options.allow_plaintext,
        )?),
        None => None,
    };
    let mut c = open_write(location, &db, keys, options.allow_plaintext)?;
    let tx = c.transaction()?;
    ensure_group_time_table(&tx, &db)?;
    let chat = map_id(&tx, "Name2Id", "user_name", peer)?;
    let table_name = format!("Msg_{:x}", Md5::digest(peer.as_bytes()));
    let table = table_present(&tx, &table_name)?.then_some(table_name.as_str());
    let legacy_table = match &legacy {
        Some(conn) => table_present(conn, &table_name)?.then_some(table_name.as_str()),
        None => None,
    };
    let live = live_group_time(&tx, chat, &group.id, now)?.or(match &legacy {
        Some(conn) => live_group_time_for_peer(conn, peer, &group.id, now)?,
        None => None,
    });
    let placement = if let Some((create_time, initial)) = live {
        let base = if initial > 0 {
            initial / 1000 * 1000
        } else {
            create_time
                .checked_mul(1000)
                .ok_or(ProfileError::ResourceLimit)?
        };
        let end = second_end(base)?;
        let previous = max_sort_in_range(&tx, table, base, end)?.max(match &legacy {
            Some(conn) => max_sort_in_range(conn, legacy_table, base, end)?,
            None => None,
        });
        let next = previous.map_or(base, |previous| previous.saturating_add(1).min(end));
        GroupPlacement {
            create_time,
            sort_seq: free_slot_across(
                &tx,
                table,
                legacy.as_ref().zip(legacy_table),
                base,
                next,
                end,
            )?,
        }
    } else {
        let second =
            first_member_second(&tx, table, legacy.as_ref().zip(legacy_table), created_at)?;
        let base = second
            .checked_mul(1000)
            .ok_or(ProfileError::ResourceLimit)?;
        let end = second_end(base)?;
        let sort_seq = free_slot_across(
            &tx,
            table,
            legacy.as_ref().zip(legacy_table),
            base,
            base,
            end,
        )?;
        tx.execute(
            "INSERT INTO MessageGroupTimeInfo(chatname_id,group_id,create_time,initial_sort_seq,birth_time) \
             VALUES(?1,?2,?3,?4,?5)",
            params![chat, group.id, created_at, base, now],
        )?;
        GroupPlacement {
            create_time: created_at,
            sort_seq,
        }
    };
    tx.commit()?;
    Ok(placement)
}

fn live_group_time(
    c: &Connection,
    chat: i64,
    group_id: &str,
    now: i64,
) -> Result<Option<(i64, i64)>> {
    let mut rows = c.prepare(
        "SELECT create_time,initial_sort_seq,birth_time FROM MessageGroupTimeInfo \
         WHERE chatname_id=?1 AND group_id=?2 ORDER BY rowid DESC",
    )?;
    let live = rows
        .query_map(params![chat, group_id], |r| {
            Ok((
                r.get::<_, Option<i64>>(0)?,
                r.get::<_, Option<i64>>(1)?,
                r.get::<_, Option<i64>>(2)?,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?
        .into_iter()
        .find_map(|(create_time, initial, birth)| {
            let create_time = create_time.filter(|t| *t >= 0)?;
            let birth = birth?;
            (birth.saturating_add(MEDIA_GROUP_TIME_SECONDS) >= now)
                .then_some((create_time, initial.unwrap_or(0)))
        });
    Ok(live)
}

fn live_group_time_for_peer(
    c: &Connection,
    peer: &str,
    group_id: &str,
    now: i64,
) -> Result<Option<(i64, i64)>> {
    if !table_present(c, GROUP_TIME_TABLE)? {
        return Ok(None);
    }
    let Some(chat): Option<i64> = c
        .query_row(
            "SELECT rowid FROM Name2Id WHERE user_name=?1",
            [peer],
            |r| r.get(0),
        )
        .optional()?
    else {
        return Ok(None);
    };
    live_group_time(c, chat, group_id, now)
}

fn max_sort_in_range(
    c: &Connection,
    table: Option<&str>,
    base: i64,
    end: i64,
) -> Result<Option<i64>> {
    let Some(table) = table else {
        return Ok(None);
    };
    Ok(c.query_row(
        &format!(
            "SELECT max(sort_seq) FROM {} WHERE sort_seq BETWEEN ?1 AND ?2",
            quote_identifier(table)
        ),
        params![base, end],
        |r| r.get::<_, Option<i64>>(0),
    )?)
}

fn second_end(base: i64) -> Result<i64> {
    if base < 0 {
        return Err(ProfileError::InvalidMetadata);
    }
    base.checked_add(999).ok_or(ProfileError::ResourceLimit)
}

/// The second whose sort sequences a group's first member starts. Like the
/// official client, when the chat already has a message in that second or up
/// to two seconds later, the group starts in the second after the chat's
/// newest message, so later messages can't land between its members.
fn first_member_second(
    c: &Connection,
    table: Option<&str>,
    legacy: Option<(&Connection, &str)>,
    created_at: i64,
) -> Result<i64> {
    let newest_in = |conn: &Connection, name: &str| -> Result<Option<i64>> {
        Ok(conn.query_row(
            &format!("SELECT max(sort_seq) FROM {}", quote_identifier(name)),
            [],
            |r| r.get(0),
        )?)
    };
    let mut newest = match table {
        Some(name) => newest_in(c, name)?,
        None => None,
    };
    if let Some((conn, name)) = legacy {
        newest = newest.max(newest_in(conn, name)?);
    }
    Ok(match newest {
        Some(newest)
            if newest / 1000 >= created_at && newest / 1000 - created_at <= SORT_FIX_SECONDS =>
        {
            newest
                .checked_div(1000)
                .and_then(|sec| sec.checked_add(1))
                .ok_or(ProfileError::ResourceLimit)?
        }
        _ => created_at,
    })
}

/// The first sort sequence in `[from..=end]` that no row of the chat uses
/// across the primary and any legacy shard, falling back to `[base..from)` when
/// `from..=end` is occupied. The profile writer refuses a duplicate sort
/// sequence.
fn free_slot_across(
    c: &Connection,
    table: Option<&str>,
    legacy: Option<(&Connection, &str)>,
    base: i64,
    from: i64,
    end: i64,
) -> Result<i64> {
    let mut used = BTreeSet::new();
    for pair in table.map(|name| (c, name)).into_iter().chain(legacy) {
        let (conn, name) = pair;
        let mut statement = conn.prepare(&format!(
            "SELECT sort_seq FROM {} WHERE sort_seq BETWEEN ?1 AND ?2",
            quote_identifier(name)
        ))?;
        for slot in statement.query_map(params![base, end], |r| r.get::<_, i64>(0))? {
            used.insert(slot?);
        }
    }
    (from..=end)
        .chain(base..from)
        .find(|n| !used.contains(n))
        .ok_or(ProfileError::ResourceLimit)
}

fn table_present(c: &Connection, name: &str) -> Result<bool> {
    Ok(c.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1",
        [name],
        |r| r.get::<_, i64>(0),
    )? > 0)
}

/// Create `MessageGroupTimeInfo` as the official client does, or check that
/// the existing table and its index have exactly the official shape.
fn ensure_group_time_table(c: &Connection, db: &str) -> Result<()> {
    if !table_present(c, GROUP_TIME_TABLE)? {
        for statement in GROUP_TIME_DDL {
            c.execute(statement, [])?;
        }
        return Ok(());
    }
    let table = inspect_named_table(c, GROUP_TIME_TABLE)?
        .ok_or_else(|| ProfileError::UnsupportedSchema(db.into()))?;
    let columns_match = table.columns.len() == GROUP_TIME_COLUMNS.len()
        && GROUP_TIME_COLUMNS.iter().all(|(name, ty)| {
            table.columns.iter().any(|column| {
                column.name == *name
                    && column.declared_type.eq_ignore_ascii_case(ty)
                    && !column.not_null
                    && column.primary_key_position == 0
                    && column.default_sql.is_none()
                    && column.hidden == 0
            })
        });
    let index_matches = table.indexes.len() == 1
        && table.indexes.iter().all(|index| {
            index.name == "MessageGroupTimeInfoINDEX_CHAT_GROUP"
                && !index.unique
                && !index.partial
                && index.columns == [Some("chatname_id".into()), Some("group_id".into())]
        });
    if !columns_match || !index_matches || !table.triggers.is_empty() {
        return Err(ProfileError::UnsupportedSchema(db.into()));
    }
    Ok(())
}

/// Whether a group in this chat has started in the second of `base`, so an
/// ordinary message must take a later second. Without the table or the chat
/// in `Name2Id` there is no group.
pub(crate) fn group_reserved_second(c: &Connection, peer: &str, base: i64) -> Result<bool> {
    let end = second_end(base)?;
    if !table_present(c, GROUP_TIME_TABLE)? {
        return Ok(false);
    }
    Ok(c.query_row(
        "SELECT EXISTS(SELECT 1 FROM MessageGroupTimeInfo WHERE chatname_id=\
         (SELECT rowid FROM Name2Id WHERE user_name=?1) AND initial_sort_seq BETWEEN ?2 AND ?3)",
        params![peer, base, end],
        |r| r.get(0),
    )?)
}

#[cfg(test)]
#[path = "media_groups_tests.rs"]
mod tests;
