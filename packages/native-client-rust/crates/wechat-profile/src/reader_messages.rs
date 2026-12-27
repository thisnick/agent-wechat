//! Pages of stored messages, newest first. One chat's messages come in
//! sort-sequence order, the order the official client lists a chat in, and a
//! page that ends inside a group of photos and videos runs on to the group's
//! end, as the official client's pages do. History across all chats comes in
//! time order.
use super::*;
use crate::media_groups::{grouped_row, packed_info, MAX_MEDIA_GROUP_TAIL};

/// A row's place in a page: its order key (sort sequence in one chat, time
/// across chats), database, table and local ID.
type Position = (i64, String, String, i64);

/// What one page of [`ProfileReader::messages`] reads.
struct PageRead<'a> {
    shards: &'a [MessageShard<'a>],
    hashes: &'a BTreeMap<String, Vec<String>>,
    query: &'a MessageQuery,
    after: Option<&'a Position>,
}

/// One readable message shard with the message tables a query reads.
struct MessageShard<'a> {
    database: &'a str,
    connection: crate::snapshot::ReadConnection<'a>,
    names: BTreeMap<i64, String>,
    tables: Vec<&'a crate::TableSchema>,
}

/// SQL for a row's order key. In one chat it is the row's sort sequence, or
/// its time in milliseconds when it has none; across chats it is its time.
/// [`position`] computes the same key from a decoded row.
pub(crate) fn order_sql(in_chat: bool, table: &crate::TableSchema) -> &'static str {
    if !in_chat {
        "create_time"
    } else if table.columns.iter().any(|c| c.name == "sort_seq") {
        "CASE WHEN typeof(sort_seq)='integer' THEN sort_seq ELSE create_time*1000 END"
    } else {
        "create_time*1000"
    }
}

/// Tie-breaking key for [`ProfileReader::latest_messages`]: prefers the newer
/// `create_time`, then `sort_seq` (avoiding lexicographical database-path ties
/// across `biz_message_0.db` and `message_0.db` within the same second).
pub(super) fn latest_message_order(m: &Message) -> (i64, i64, &str, &str, i64) {
    let sort = num(&m.raw_fields, "sort_seq").unwrap_or_else(|| m.create_time.saturating_mul(1000));
    (
        m.create_time,
        sort,
        &m.id.database,
        &m.id.table,
        m.id.local_id.parse().unwrap_or(0),
    )
}

fn position(m: &Message, in_chat: bool) -> (i64, &str, &str, i64) {
    let key = if in_chat {
        num(&m.raw_fields, "sort_seq").unwrap_or_else(|| m.create_time.saturating_mul(1000))
    } else {
        m.create_time
    };
    (
        key,
        &m.id.database,
        &m.id.table,
        m.id.local_id.parse().unwrap_or(0),
    )
}

/// Whether a row is a member of a group of photos and videos by its type and
/// `packed_info_data`, the check the official client makes on a page's last row.
fn group_member(m: &Message) -> bool {
    grouped_row(m.message_type, packed_info(&m.raw_fields).as_deref())
}

/// How many rows after the first `n` belong to the group the `n`th row is a
/// member of: the following rows in the same table that are members with the
/// same time, at most [`MAX_MEDIA_GROUP_TAIL`].
fn group_tail(items: &[Message], n: usize) -> usize {
    let Some(last) = n.checked_sub(1).and_then(|i| items.get(i)) else {
        return 0;
    };
    if !group_member(last) {
        return 0;
    }
    items[n..]
        .iter()
        .take(MAX_MEDIA_GROUP_TAIL)
        .take_while(|m| {
            m.id.table == last.id.table && m.create_time == last.create_time && group_member(m)
        })
        .count()
}

pub(crate) fn table_peer(hashes: &BTreeMap<String, Vec<String>>, table: &str) -> Option<String> {
    hashes
        .get(&table[4..].to_ascii_lowercase())
        .filter(|v| v.len() == 1)
        .map(|v| v[0].clone())
}

impl ProfileReader {
    /// Capture complete history membership in one pass per shard. This reads
    /// only IDs and order keys; callers resolve delivered content with
    /// `messages_by_ids` against this same snapshot. The order is the order of
    /// [`Self::messages`] for the same chat. No state is cached across
    /// snapshots, and incompatible message tables remain errors.
    pub fn message_references(
        &self,
        chat: Option<&str>,
        max_items: usize,
    ) -> Result<Vec<MessageReference>> {
        if max_items == 0 || max_items > 100_000 {
            return Err(ProfileError::InvalidQuery);
        }
        if let Some(chat) = chat {
            validate_name(chat)?;
        }
        let shards = self.message_shards(chat)?;
        let mut records = Vec::new();
        for shard in &shards {
            for table in &shard.tables {
                let sql = format!(
                    "SELECT local_id,{} FROM {} LIMIT ?1",
                    order_sql(chat.is_some(), table),
                    quote_identifier(&table.name)
                );
                let mut statement = shard.connection.prepare(&sql)?;
                let mut rows = statement.query([max_items + 1 - records.len()])?;
                while let Some(row) = rows.next()? {
                    let local: i64 = row.get(0)?;
                    let key: i64 = row.get(1)?;
                    records.push((key, shard.database.to_owned(), table.name.clone(), local));
                    if records.len() > max_items {
                        return Err(ProfileError::ResourceLimit);
                    }
                }
            }
        }
        let hashes = self.peer_hashes(chat, &shards)?;
        records.sort_unstable_by(|a, b| b.cmp(a));
        Ok(records
            .into_iter()
            .map(|(_, database, table, local)| MessageReference {
                peer: table_peer(&hashes, &table),
                id: SourceMessageId {
                    database,
                    table,
                    local_id: local.to_string(),
                },
            })
            .collect())
    }

    /// One page of stored messages, newest first. With `chat`, messages come
    /// in the chat's sort-sequence order, and a page whose last message is a
    /// member of a group of photos and videos also holds the group's
    /// remaining members, up to [`MAX_MEDIA_GROUP_TAIL`] more messages.
    pub fn messages(&self, q: &MessageQuery) -> Result<Page<Message>> {
        let n = limit(q.limit)?;
        if let Some(chat) = &q.chat {
            validate_name(chat)?;
        }
        if let Some(own) = &q.own_username {
            validate_name(own)?;
        }
        let chat = q.chat.as_deref();
        let in_chat = chat.is_some();
        let hash = query_hash("messages", &(&q.chat, &q.own_username, q.message_type))?;
        let after = match decode_cursor(q.cursor.as_deref(), self.generation(), &hash)? {
            None => None,
            Some(CursorKey::Message {
                time,
                database,
                table,
                local,
            }) if !in_chat && message_table(&table) => Some((time, database, table, local)),
            Some(CursorKey::ChatMessage {
                sort,
                database,
                table,
                local,
            }) if in_chat && message_table(&table) => Some((sort, database, table, local)),
            _ => return Err(ProfileError::InvalidCursor),
        };
        let shards = self.message_shards(chat)?;
        let hashes = self.peer_hashes(chat, &shards)?;
        let page = PageRead {
            shards: &shards,
            hashes: &hashes,
            query: q,
            after: after.as_ref(),
        };
        let mut items = self.page_rows(&page, n + 1)?;
        let mut size = n;
        // Read on past the page only when the next row belongs to the same group.
        if in_chat && group_tail(&items, n) > 0 {
            items = self.page_rows(&page, n + 1 + MAX_MEDIA_GROUP_TAIL)?;
            size += group_tail(&items, n);
        }
        self.page(items, size, &hash, |m| {
            let (key, database, table, local) = position(m, in_chat);
            let (database, table) = (database.to_owned(), table.to_owned());
            if in_chat {
                CursorKey::ChatMessage {
                    sort: key,
                    database,
                    table,
                    local,
                }
            } else {
                CursorKey::Message {
                    time: key,
                    database,
                    table,
                    local,
                }
            }
        })
    }

    /// The first `wanted` messages of a page in page order, read in full.
    fn page_rows(&self, page: &PageRead<'_>, wanted: usize) -> Result<Vec<Message>> {
        let in_chat = page.query.chat.is_some();
        let own = page.query.own_username.as_deref();
        let mut items = Vec::new();
        for shard in page.shards {
            for table in &shard.tables {
                let peer = table_peer(page.hashes, &table.name);
                let rows = message_rows(
                    shard,
                    table,
                    in_chat,
                    page.after,
                    page.query.message_type,
                    wanted,
                )?;
                for r in rows {
                    let local = num(&r, "local_id").ok_or(ProfileError::InvalidMetadata)?;
                    let id = SourceMessageId {
                        database: shard.database.to_owned(),
                        table: table.name.clone(),
                        local_id: local.to_string(),
                    };
                    items.push(self.message_record(r, &id, peer.clone(), own, &shard.names)?);
                }
                items.sort_by(|a, b| position(b, in_chat).cmp(&position(a, in_chat)));
                items.truncate(wanted);
            }
        }
        Ok(items)
    }

    /// How many of the messages after a page's last message belong to the
    /// same group of photos and videos, so a caller paging a chat from
    /// [`Self::message_references`] can end the page after the group, as
    /// [`Self::messages`] does. `ids` starts with the page's last message and
    /// goes on with up to [`MAX_MEDIA_GROUP_TAIL`] messages that follow it in
    /// the chat's order. Counts the following messages in the same table that
    /// are members with the same time, up to the first that is not.
    pub fn media_group_extent(&self, ids: &[SourceMessageId]) -> Result<usize> {
        let Some((last, following)) = ids.split_first() else {
            return Ok(0);
        };
        if following.len() > MAX_MEDIA_GROUP_TAIL || !message_table(&last.table) {
            return Err(ProfileError::InvalidQuery);
        }
        let member_time = |id: &SourceMessageId| -> Result<Option<i64>> {
            let Some(table) = self
                .schemas
                .iter()
                .find(|s| s.database == id.database && shard(&s.database))
                .and_then(|s| s.tables.iter().find(|t| t.name == id.table))
            else {
                return Ok(None);
            };
            if !["local_id", "local_type", "create_time", "packed_info_data"]
                .iter()
                .all(|name| table.columns.iter().any(|c| c.name == *name))
            {
                return Ok(None);
            }
            let c = self.snapshot.open(&id.database)?;
            let mut statement = c.prepare(&format!(
                "SELECT local_type,create_time,packed_info_data FROM {} WHERE local_id=?1",
                quote_identifier(&id.table)
            ))?;
            let local = id
                .local_id
                .parse::<i64>()
                .map_err(|_| ProfileError::InvalidQuery)?;
            let row = statement
                .query_row([local], |r| {
                    let packed = match r.get_ref(2)? {
                        ValueRef::Blob(b) | ValueRef::Text(b) => Some(b.to_vec()),
                        _ => None,
                    };
                    Ok((
                        r.get_ref(0)?.as_i64().ok(),
                        r.get_ref(1)?.as_i64().ok(),
                        packed,
                    ))
                })
                .optional()?;
            Ok(row.and_then(|(kind, time, packed)| {
                time.filter(|_| kind.is_some_and(|kind| grouped_row(kind, packed.as_deref())))
            }))
        };
        let Some(time) = member_time(last)? else {
            return Ok(0);
        };
        let mut count = 0;
        for id in following {
            if id.table != last.table || member_time(id)? != Some(time) {
                break;
            }
            count += 1;
        }
        Ok(count)
    }

    /// Every readable message shard, with its tables for `chat` or for every
    /// chat. Fails when no table is readable and a shard's key is missing.
    fn message_shards(&self, chat: Option<&str>) -> Result<Vec<MessageShard<'_>>> {
        let target = chat.map(|s| format!("Msg_{:x}", Md5::digest(s.as_bytes())));
        let mut shards = Vec::new();
        for db in self
            .snapshot
            .inventory
            .iter()
            .filter(|v| shard(&v.relative_path) && v.state == DatabaseState::Readable)
        {
            let schema = self
                .schemas
                .iter()
                .find(|s| s.database == db.relative_path)
                .ok_or(ProfileError::InvalidMetadata)?;
            let tables = schema
                .tables
                .iter()
                .filter(|t| {
                    message_table(&t.name)
                        && target
                            .as_ref()
                            .is_none_or(|wanted| wanted.eq_ignore_ascii_case(&t.name))
                })
                .map(|t| require_message_columns(t, &db.relative_path).map(|()| t))
                .collect::<Result<Vec<_>>>()?;
            let connection = self.snapshot.open(&db.relative_path)?;
            shards.push(MessageShard {
                database: &db.relative_path,
                names: name_map(&connection)?,
                connection,
                tables,
            });
        }
        if shards.iter().all(|s| s.tables.is_empty())
            && self
                .snapshot
                .inventory
                .iter()
                .any(|d| shard(&d.relative_path) && d.state != DatabaseState::Readable)
        {
            return Err(ProfileError::KeyUnavailable("message shards".into()));
        }
        Ok(shards)
    }

    /// Every known username by the MD5 that names its message table.
    fn peer_hashes(
        &self,
        chat: Option<&str>,
        shards: &[MessageShard<'_>],
    ) -> Result<BTreeMap<String, Vec<String>>> {
        if let Some(chat) = chat {
            let mut hashes = BTreeMap::new();
            hashes.insert(
                format!("{:x}", Md5::digest(chat.as_bytes())),
                vec![chat.to_owned()],
            );
            return Ok(hashes);
        }
        let mut names: BTreeSet<String> = self.labels()?.into_keys().collect();
        names.extend(shards.iter().flat_map(|s| s.names.values().cloned()));
        let mut hashes: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for name in names {
            hashes
                .entry(format!("{:x}", Md5::digest(name.as_bytes())))
                .or_default()
                .push(name);
        }
        Ok(hashes)
    }
}

/// Up to `wanted` rows of one table after `after`, in page order.
fn message_rows(
    shard: &MessageShard<'_>,
    table: &crate::TableSchema,
    in_chat: bool,
    after: Option<&Position>,
    message_type: Option<i64>,
    wanted: usize,
) -> Result<Vec<RawFields>> {
    let (bound, equal_mode, local_bound) = match after {
        Some((key, database, last_table, local)) => {
            let cmp = (shard.database, table.name.as_str())
                .cmp(&(database.as_str(), last_table.as_str()));
            let mode = if cmp.is_lt() {
                1
            } else if cmp.is_gt() {
                -1
            } else {
                0
            };
            (Some(*key), mode, Some(*local))
        }
        None => (None, 0, None),
    };
    let key = order_sql(in_chat, table);
    let sql = format!(
        "SELECT * FROM {} WHERE (?1 IS NULL OR {key}<?1 OR ({key}=?1 AND \
         (?2=1 OR (?2=0 AND local_id<?3)))) AND (?4 IS NULL OR (local_type & 2147483647)=?4) \
         ORDER BY {key} DESC,local_id DESC LIMIT ?5",
        quote_identifier(&table.name)
    );
    let mut statement = shard.connection.prepare(&sql)?;
    let rows = statement
        .query_map(
            params![bound, equal_mode, local_bound, message_type, wanted],
            raw,
        )?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}
