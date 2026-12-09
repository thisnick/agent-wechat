//! Online views retain membership/order independently of mutable official files.
use crate::catalog_search::{catalog_item_matches, catalog_search_terms, search_keys, SearchKeys};
use crate::Core;
use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
};
use wechat_error::codes;
use wechat_profile::{ListQuery, MessageQuery, ProfileReader};

#[derive(Clone, Default)]
pub struct CatalogQuery {
    pub limit: Option<usize>,
    pub cursor: Option<String>,
    pub search: Option<String>,
    pub thread_kind: Option<String>,
    /// Contact membership filter: friend (default), non_contact, unknown, or all.
    pub relation: Option<String>,
    /// Contact lists only: only blocked (`true`) or only unblocked (`false`)
    /// contacts.
    pub blocked: Option<bool>,
    /// Chat lists only: only folded (`true`) or only unfolded (`false`)
    /// chats. A chat whose fold setting is unknown counts as unfolded.
    pub folded: Option<bool>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    version: u32,
    view: String,
    query: String,
    last: String,
    expires: i64,
}
#[derive(Serialize, Deserialize)]
struct View {
    ids: Vec<String>,
    metadata: Value,
    // Account-wide message continuations retain each peer even when mutable
    // contact/name tables no longer identify it. Older scoped views omit this.
    #[serde(default)]
    message_threads: BTreeMap<String, String>,
}
const MAX_ITEMS: usize = 100_000;
// Large history exports need a bounded window longer than an interactive read.
const VIEW_SECONDS: i64 = 30 * 60;

impl Core {
    pub(crate) fn group_member(&self, account: &str, group: &str, username: &str) -> Result<Value> {
        wechat_protocol::ordinary_identity(group)?;
        wechat_protocol::ordinary_identity(username)?;
        if !group.ends_with("@chatroom") {
            bail!(codes::INVALID_GROUP_IDENTITY);
        }
        let reader = self.profile_reader_owned(account)?;
        let own = self.profile_username(account)?;
        let mut member = self
            .catalog_rows(
                account,
                "members",
                Some(group),
                &reader,
                own.as_deref(),
                None,
            )?
            .into_iter()
            .find(|m| m["username"] == username);
        if let Some(member) = member.as_mut() {
            self.classify_peers(account, std::slice::from_mut(member), &reader)?;
        }
        // A cached roster can be incomplete. Absence is never an authoritative
        // server assertion that this person is not a member.
        Ok(
            json!({"groupId":group,"username":username,"state":if member.is_some(){"present"}else{"unconfirmed"},"member":member,"coverage":"cached"}),
        )
    }
    fn pagination_continuation(
        &self,
        account: &str,
        query: &str,
        encoded: &str,
    ) -> Result<(Cursor, View, String, usize)> {
        if encoded.len() > 8192 {
            bail!(codes::INVALID_CURSOR);
        }
        let decode = || -> Result<Cursor> {
            let bytes = URL_SAFE_NO_PAD.decode(encoded)?;
            let plain = self
                .cursor_vault
                .open_record(account, "pagination-cursor", &bytes)?;
            Ok(serde_json::from_slice(&plain)?)
        };
        let cursor = decode().map_err(|_| anyhow::anyhow!(codes::INVALID_CURSOR))?;
        if cursor.version != 1 || cursor.query != query {
            bail!(codes::INVALID_CURSOR);
        }
        if cursor.expires <= wechat_store::unix_seconds() {
            bail!(codes::PAGINATION_CURSOR_EXPIRED);
        }
        let retained = self.store.pagination_view(account, &cursor.view)?;
        if retained.query_hash != query || retained.expires_at != cursor.expires {
            bail!(codes::INVALID_CURSOR);
        }
        let plain = self.vault.open_record(
            account,
            &format!("pagination-view:{}", cursor.view),
            &retained.payload,
        )?;
        let view: View = serde_json::from_slice(&plain)?;
        let start = view
            .ids
            .iter()
            .position(|id| id == &cursor.last)
            .context(codes::INVALID_CURSOR)?
            + 1;
        Ok((cursor, view, retained.event_cursor, start))
    }

    pub fn catalog_item(&self, account: &str, kind: &str, id: &str) -> Result<Value> {
        if !matches!(kind, "threads" | "contacts" | "groups") || id.is_empty() || id.len() > 512 {
            bail!(codes::INVALID_REQUEST);
        }
        let reader = self.profile_reader_owned(account)?;
        let own = self.profile_username(account)?;
        let mut item = self
            .catalog_rows(account, kind, None, &reader, own.as_deref(), None)?
            .into_iter()
            .find(|r| r["id"] == id)
            .context(codes::NOT_FOUND)?;
        if kind == "threads" {
            self.thread_summaries(
                account,
                std::slice::from_mut(&mut item),
                &reader,
                own.as_deref(),
            )?;
        } else {
            self.classify_peers(account, std::slice::from_mut(&mut item), &reader)?;
        }
        if kind == "contacts" {
            self.annotate_contacts(
                account,
                own.as_deref(),
                &reader,
                std::slice::from_mut(&mut item),
            )?;
        }
        Ok(item)
    }
    /// Caller holds the account writer or a request-owned profile/control snapshot.
    pub fn catalog_page(
        &self,
        account: &str,
        kind: &str,
        subject: Option<&str>,
        q: &CatalogQuery,
    ) -> Result<Value> {
        if !matches!(
            kind,
            "threads" | "contacts" | "groups" | "members" | "messages"
        ) || q.search.as_ref().is_some_and(|s| s.len() > 256)
            || q.thread_kind
                .as_ref()
                .is_some_and(|k| !matches!(k.as_str(), "direct" | "group" | "system"))
        {
            bail!(codes::INVALID_REQUEST);
        }
        let relation = q.relation.as_deref().unwrap_or("friend");
        if (kind != "contacts" && (q.relation.is_some() || q.blocked.is_some()))
            || (kind != "threads" && q.folded.is_some())
            || !matches!(relation, "friend" | "non_contact" | "unknown" | "all")
        {
            bail!(codes::INVALID_REQUEST);
        }
        let query = catalog_query_hash(kind, subject, q, relation)?;
        let limit = q.limit.unwrap_or(50);
        if !(1..=200).contains(&limit) {
            bail!(codes::INVALID_REQUEST);
        }
        let selected = if kind == "messages" {
            q.cursor
                .as_deref()
                .map(|cursor| {
                    let (_, view, _, start) =
                        self.pagination_continuation(account, &query, cursor)?;
                    view.ids
                        .iter()
                        .skip(start)
                        .take(limit)
                        .map(|id| {
                            let peer = subject
                                .or_else(|| view.message_threads.get(id).map(String::as_str))
                                .context(codes::INVALID_CURSOR)?;
                            Ok((id.clone(), peer.to_owned()))
                        })
                        .collect::<Result<Vec<_>>>()
                })
                .transpose()?
        } else {
            None
        };
        let reader = self.profile_reader_owned(account)?;
        let own = self.profile_username(account)?;
        // A continuation resolves retained IDs against the current generation.
        // New arrivals and renames cannot change the original view membership.
        let rows = if let Some(ids) = selected {
            let mut peers = BTreeMap::new();
            let mut sources = Vec::with_capacity(ids.len());
            for (id, peer) in ids {
                let table = format!("Msg_{:x}", md5::Md5::digest(peer.as_bytes()));
                let source = crate::source_message_id(&id)?;
                if !source.table.eq_ignore_ascii_case(&table) {
                    bail!(codes::INVALID_CURSOR);
                }
                // A removed database/table/row is a tombstone. A present but
                // unreadable or incompatible source remains an explicit error.
                let Some(database) = reader
                    .inventory()
                    .iter()
                    .find(|d| d.relative_path == source.database)
                else {
                    continue;
                };
                if database.state == wechat_profile::DatabaseState::Readable
                    && !reader.schemas().iter().any(|s| {
                        s.database == source.database
                            && s.tables.iter().any(|t| t.name == source.table)
                    })
                {
                    continue;
                }
                peers.insert(id, peer);
                sources.push(source);
            }
            let mut rows = Vec::with_capacity(sources.len());
            let mut encoded_bytes = 0usize;
            let mut messages = reader.messages_by_ids(&sources, own.as_deref())?;
            for message in &mut messages {
                // The retained query and table hash establish the peer even
                // after contact/name metadata changes after page one.
                let id = crate::message_id(&message.id)?;
                message.peer = Some(peers.get(&id).context(codes::INVALID_CURSOR)?.clone());
            }
            for value in
                self.normalize_recalled_batch(account, messages, own.as_deref(), &reader)?
            {
                let value = value?;
                encoded_bytes = encoded_bytes.saturating_add(serde_json::to_vec(&value)?.len());
                if encoded_bytes > 32 * 1024 * 1024 {
                    bail!(codes::PAGINATION_CAPACITY_EXCEEDED);
                }
                rows.push(value);
            }
            rows
        } else {
            // An unfiltered first page needs the full membership/order, but
            // only its delivered rows need content and recall normalization.
            // Search still requires every normalized body for matching.
            let message_limit =
                (kind == "messages" && q.search.is_none() && q.thread_kind.is_none())
                    .then_some(limit);
            self.catalog_rows(
                account,
                kind,
                subject,
                &reader,
                own.as_deref(),
                message_limit,
            )?
        };
        let rows = if kind == "contacts" && (relation != "all" || q.blocked.is_some()) {
            rows.into_iter()
                .filter(|row| relation == "all" || row["relation"] == relation)
                // Anyone who isn't a friend has no `blocked` and counts as not blocked.
                .filter(|row| {
                    q.blocked
                        .is_none_or(|blocked| row["blocked"].as_bool().unwrap_or(false) == blocked)
                })
                .collect()
        } else {
            rows
        };
        let rows = match q.folded {
            Some(folded) if kind == "threads" => {
                crate::thread_summaries::retain_folded(&reader, rows, folded)?
            }
            _ => rows,
        };
        let metadata = json!({"sourceGeneration":reader.generation(),"coverage":reader.coverage(),"order":rows.iter().map(|r|r["id"].clone()).collect::<Vec<_>>()});
        let keys = search_keys(kind, q.search.as_deref(), q.cursor.is_some(), &reader)?;
        let mut page = self.paginate_values(account, &query, q, rows, metadata, &keys)?;
        if kind == "threads" {
            self.thread_summaries(
                account,
                page["items"].as_array_mut().context("invalid page")?,
                &reader,
                own.as_deref(),
            )?;
        } else if matches!(kind, "contacts" | "groups" | "members") {
            self.classify_peers(
                account,
                page["items"].as_array_mut().context("invalid page")?,
                &reader,
            )?;
        }
        if kind == "contacts" {
            self.annotate_contacts(
                account,
                own.as_deref(),
                &reader,
                page["items"].as_array_mut().context("invalid page")?,
            )?;
        }
        Ok(page)
    }
    pub(crate) fn paginate_values(
        &self,
        account: &str,
        query: &str,
        q: &CatalogQuery,
        rows: Vec<Value>,
        metadata: Value,
        search_keys: &SearchKeys,
    ) -> Result<Value> {
        let limit = q.limit.unwrap_or(50);
        if !(1..=200).contains(&limit) {
            bail!(codes::INVALID_REQUEST);
        }
        let current: BTreeMap<String, Value> = rows
            .into_iter()
            .map(|item| {
                Ok((
                    item["id"]
                        .as_str()
                        .context("resource identity missing")?
                        .to_owned(),
                    item,
                ))
            })
            .collect::<Result<_>>()?;
        let (view_id, view, boundary, expires, start) = if let Some(encoded) = &q.cursor {
            let (cursor, view, boundary, start) =
                self.pagination_continuation(account, query, encoded)?;
            (cursor.view, view, boundary, cursor.expires, start)
        } else {
            // Preserve the source ordering explicitly; the current resource map
            // is used only for field resolution, never as the ordering contract.
            let order = metadata["order"]
                .as_array()
                .context("resource ordering missing")?;
            let mut ids = Vec::new();
            let mut seen = BTreeSet::new();
            let terms = catalog_search_terms(q.search.as_deref());
            for id in order {
                let id = id.as_str().context("resource identity missing")?;
                let Some(item) = current.get(id) else {
                    bail!("resource identity missing");
                };
                let extra = search_keys.get(id).map_or(&[][..], Vec::as_slice);
                let matches_search = catalog_item_matches(item, extra, &terms);
                let matches_kind = q
                    .thread_kind
                    .as_ref()
                    .is_none_or(|k| item["kind"].as_str() == Some(k.as_str()));
                if matches_search && matches_kind && seen.insert(id.to_owned()) {
                    ids.push(id.to_owned());
                }
                if ids.len() > MAX_ITEMS {
                    bail!(codes::PAGINATION_CAPACITY_EXCEEDED);
                }
            }
            let mut clean_metadata = metadata;
            clean_metadata
                .as_object_mut()
                .context("invalid page metadata")?
                .remove("order");
            let view = View {
                message_threads: ids
                    .iter()
                    .filter_map(|id| {
                        current
                            .get(id)?
                            .get("threadId")?
                            .as_str()
                            .map(|peer| (id.clone(), peer.to_owned()))
                    })
                    .collect(),
                ids,
                metadata: clean_metadata,
            };
            let id = uuid::Uuid::new_v4().to_string();
            let boundary = self.store.event_boundary(account)?;
            let expires = wechat_store::unix_seconds() + VIEW_SECONDS;
            if view.ids.len() > limit {
                let payload = self.vault.seal(
                    account,
                    &format!("pagination-view:{id}"),
                    &serde_json::to_vec(&view)?,
                )?;
                self.live_store
                    .as_ref()
                    .unwrap_or(&self.store)
                    .save_pagination_view(account, &id, query, &boundary, expires, &payload)?;
            }
            (id, view, boundary, expires, 0)
        };
        let end = start.saturating_add(limit).min(view.ids.len());
        let items: Vec<_> = view.ids[start..end]
            .iter()
            .map(|id| {
                current.get(id).cloned().unwrap_or_else(
                    || json!({"id":id,"deleted":true,"version":metadata_version(&view.metadata)}),
                )
            })
            .collect();
        let next = if end < view.ids.len() {
            let cursor = Cursor {
                version: 1,
                view: view_id,
                query: query.into(),
                last: view.ids[end - 1].clone(),
                expires,
            };
            Some(URL_SAFE_NO_PAD.encode(self.cursor_vault.seal(
                account,
                "pagination-cursor",
                &serde_json::to_vec(&cursor)?,
            )?))
        } else {
            None
        };
        let mut result = view.metadata;
        let object = result.as_object_mut().context("invalid page metadata")?;
        object.insert("items".into(), json!(items));
        object.insert("nextCursor".into(), json!(next));
        object.insert("asOfEventCursor".into(), json!(boundary));
        object.insert("viewExpiresAt".into(), json!(expires));
        Ok(result)
    }
    #[expect(clippy::too_many_lines)]
    fn catalog_rows(
        &self,
        account: &str,
        kind: &str,
        subject: Option<&str>,
        reader: &ProfileReader,
        own: Option<&str>,
        message_limit: Option<usize>,
    ) -> Result<Vec<Value>> {
        let mut result = Vec::new();
        let mut cursor = None;
        let mut encoded_bytes = 0usize;
        let mut thread_order = BTreeMap::new();
        let mut sort_keys = BTreeMap::new();
        let group_pinyin = if kind == "groups" {
            reader.contact_pinyin()?
        } else {
            BTreeMap::new()
        };
        if let Some(limit) = message_limit {
            let references = reader.message_references(subject, MAX_ITEMS).map_err(|e| {
                if matches!(e, wechat_profile::ProfileError::ResourceLimit) {
                    anyhow::anyhow!(codes::PAGINATION_CAPACITY_EXCEEDED)
                } else {
                    e.into()
                }
            })?;
            let ids = references
                .iter()
                .take(limit)
                .map(|m| m.id.clone())
                .collect::<Vec<_>>();
            let peers: BTreeMap<_, _> = references
                .iter()
                .take(limit)
                .map(|reference| Ok((crate::message_id(&reference.id)?, reference.peer.clone())))
                .collect::<Result<BTreeMap<_, _>>>()?;
            let mut messages = reader.messages_by_ids(&ids, own)?;
            for message in &mut messages {
                message.peer = peers
                    .get(&crate::message_id(&message.id)?)
                    .context("history row missing from snapshot")?
                    .clone();
            }
            let mut delivered = self
                .normalize_recalled_batch(account, messages, own, reader)?
                .map(|message| {
                    let message = message?;
                    Ok((
                        message["id"]
                            .as_str()
                            .context("invalid message ID")?
                            .to_owned(),
                        message,
                    ))
                })
                .collect::<Result<BTreeMap<_, _>>>()?;
            for (offset, reference) in references.into_iter().enumerate() {
                let id = crate::message_id(&reference.id)?;
                let item = if offset < limit {
                    delivered
                        .remove(&id)
                        .context("history row missing from snapshot")?
                } else {
                    json!({"id":id,"threadId":reference.peer})
                };
                encoded_bytes = encoded_bytes.saturating_add(serde_json::to_vec(&item)?.len());
                if encoded_bytes > 32 * 1024 * 1024 {
                    bail!(codes::PAGINATION_CAPACITY_EXCEEDED);
                }
                result.push(item);
            }
            return Ok(result);
        }
        loop {
            let q = ListQuery {
                limit: Some(200),
                cursor: cursor.clone(),
                search: None,
            };
            let (items, next): (Vec<Value>, Option<String>) = match kind {
                "threads" => {
                    let mut page = reader.threads(&q)?;
                    // The official client's holder row for folded chats is not a chat.
                    page.items
                        .retain(|thread| thread.username != crate::thread_summaries::FOLD_HOLDER);
                    let ids: Vec<_> = page
                        .items
                        .iter()
                        .map(|thread| thread.username.clone())
                        .collect();
                    let versions = self.store.read_versions(account, &ids)?;
                    let pinned = reader.thread_pinned(&ids).unwrap_or_default();
                    for thread in &page.items {
                        thread_order.insert(
                            thread.username.clone(),
                            (
                                pinned
                                    .get(&thread.username)
                                    .copied()
                                    .flatten()
                                    .unwrap_or(false),
                                thread
                                    .last_timestamp
                                    .unwrap_or(0)
                                    .max(thread.sort_timestamp.unwrap_or(0)),
                            ),
                        );
                    }
                    (page.items.into_iter().map(|t|{let id=t.username;let kind=if id.ends_with("@chatroom"){"group"}else if id=="filehelper"||id.starts_with("weixin"){"system"}else{"direct"};Ok(json!({"id":id,"peerId":id,"accountId":account,"kind":kind,"displayName":t.label,"unreadCount":t.unread_count,"readStateVersion":Self::read_state_hash(&id,reader.generation(),versions.get(&id).map(String::as_str).unwrap_or("0"))?,"history":{"coverage":"partial","localCount":null},"version":reader.generation()}))}).collect::<Result<Vec<_>>>()?,page.next_cursor)
                }
                "contacts" => {
                    let page = reader.contacts(&q)?;
                    let rows = page
                        .items
                        .into_iter()
                        .filter(|c| !c.is_group)
                        .map(|c| {
                            sort_keys
                                .insert(c.username.clone(), crate::contact_sort::contact_sort_key(&c));
                            let relation = crate::runtime::contact_requests::contact_relation(&c);
                            let mut row = json!({"id":c.username,"username":c.username,"displayName":c.label,"nickname":c.nickname,"remark":c.remark,"alias":c.alias,"relation":relation,"version":reader.generation()});
                            crate::runtime::contact_requests::add_contact_marks(&mut row, &c);
                            row
                        })
                        .collect();
                    (rows, page.next_cursor)
                }
                "groups" => {
                    let page = reader.groups(&q)?;
                    let rows = page
                        .items
                        .into_iter()
                        .map(|g| {
                            sort_keys.insert(
                                g.username.clone(),
                                crate::contact_sort::group_sort_key(
                                    &g,
                                    group_pinyin.get(&g.username),
                                ),
                            );
                            json!({"id":g.username,"roomId":g.username,"displayName":g.label,"ownerId":g.owner,"announcement":g.announcement,"version":reader.generation()})
                        })
                        .collect();
                    (rows, page.next_cursor)
                }
                "members" => {
                    let page = reader.group_members(subject.context("room required")?, &q)?;
                    let rows = page
                        .items
                        .into_iter()
                        .map(|m| {
                            sort_keys
                                .insert(m.username.clone(), crate::contact_sort::member_sort_key(&m));
                            let mention_name = crate::mention_send::mention_name(&m);
                            json!({"id":m.username,"username":m.username,"displayName":m.label,"roomDisplayName":m.room_display_name,"nickname":m.contact.nickname,"alias":m.contact.alias,"mentionName":mention_name,"version":reader.generation()})
                        })
                        .collect();
                    (rows, page.next_cursor)
                }
                "messages" => {
                    let page = reader.messages(&MessageQuery {
                        chat: subject.map(str::to_owned),
                        own_username: own.map(str::to_owned),
                        limit: Some(200),
                        cursor: cursor.clone(),
                        ..Default::default()
                    })?;
                    (
                        self.normalize_recalled_batch(account, page.items, own, reader)?
                            .collect::<Result<Vec<_>>>()?,
                        page.next_cursor,
                    )
                }
                _ => bail!(codes::INVALID_REQUEST),
            };
            for item in items {
                encoded_bytes = encoded_bytes.saturating_add(serde_json::to_vec(&item)?.len());
                if encoded_bytes > 32 * 1024 * 1024 {
                    bail!(codes::PAGINATION_CAPACITY_EXCEEDED);
                }
                result.push(item);
            }
            if result.len() > MAX_ITEMS {
                bail!(codes::PAGINATION_CAPACITY_EXCEEDED);
            }
            match next {
                Some(next) if cursor.as_ref() != Some(&next) => cursor = Some(next),
                Some(_) => bail!("invalid profile continuation"),
                None => break,
            }
        }
        if kind == "threads" {
            // Read every canonical session page before selecting the public
            // page: an older pinned thread can occur after the reader's first
            // 200 rows. Preview enrichment still runs only for returned rows.
            result.sort_by_cached_key(|row| {
                let id = row["id"].as_str().unwrap_or_default();
                let (pinned, timestamp) = thread_order.get(id).copied().unwrap_or_default();
                (Reverse(pinned), Reverse(timestamp), id.to_owned())
            });
        } else if matches!(kind, "contacts" | "groups" | "members") {
            result.sort_by(|left, right| {
                let left_id = left["id"].as_str().unwrap_or_default();
                let right_id = right["id"].as_str().unwrap_or_default();
                sort_keys
                    .get(left_id)
                    .cmp(&sort_keys.get(right_id))
                    .then_with(|| left_id.cmp(right_id))
            });
        }
        Ok(result)
    }
}
/// The hash a catalog view and its cursors are bound to.
fn catalog_query_hash(
    kind: &str,
    subject: Option<&str>,
    q: &CatalogQuery,
    relation: &str,
) -> Result<String> {
    let query = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(
            kind,
            subject,
            &q.search,
            &q.thread_kind
        ))?)
    );
    // A view without the blocked or folded filter keeps the hash it had
    // before it.
    if let (Some(folded), "threads") = (q.folded, kind) {
        return Ok(format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(&query, folded))?)
        ));
    }
    Ok(if kind == "contacts" {
        let view = match q.blocked {
            None => serde_json::to_vec(&(&query, relation))?,
            Some(blocked) => serde_json::to_vec(&(&query, relation, blocked))?,
        };
        format!("{:x}", Sha256::digest(view))
    } else {
        query
    })
}
fn metadata_version(metadata: &Value) -> Value {
    metadata
        .get("sourceGeneration")
        .cloned()
        .unwrap_or(Value::Null)
}

#[cfg(test)]
#[path = "pagination_tests.rs"]
mod tests;
