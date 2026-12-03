//! Online views retain membership/order independently of mutable official files.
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
use wechat_profile::{ListQuery, MessageQuery, ProfileReader};

#[derive(Clone, Default)]
pub struct CatalogQuery {
    pub limit: Option<usize>,
    pub cursor: Option<String>,
    pub search: Option<String>,
    pub thread_kind: Option<String>,
    /// Contact membership filter: friend (default), non_contact, unknown, or all.
    pub relation: Option<String>,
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
    pub fn group_member(&self, account: &str, group: &str, username: &str) -> Result<Value> {
        wechat_protocol::ordinary_identity(group)?;
        wechat_protocol::ordinary_identity(username)?;
        if !group.ends_with("@chatroom") {
            bail!("invalid_group_identity");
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
            self.classify_peers(std::slice::from_mut(member), &reader)?;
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
            bail!("invalid_cursor");
        }
        let decode = || -> Result<Cursor> {
            let bytes = URL_SAFE_NO_PAD.decode(encoded)?;
            let plain = self
                .cursor_vault
                .open_record(account, "pagination-cursor", &bytes)?;
            Ok(serde_json::from_slice(&plain)?)
        };
        let cursor = decode().map_err(|_| anyhow::anyhow!("invalid_cursor"))?;
        if cursor.version != 1 || cursor.query != query {
            bail!("invalid_cursor");
        }
        if cursor.expires <= wechat_store::unix_seconds() {
            bail!("pagination_cursor_expired");
        }
        let retained = self.store.pagination_view(account, &cursor.view)?;
        if retained.query_hash != query || retained.expires_at != cursor.expires {
            bail!("invalid_cursor");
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
            .context("invalid_cursor")?
            + 1;
        Ok((cursor, view, retained.event_cursor, start))
    }

    pub fn catalog_item(&self, account: &str, kind: &str, id: &str) -> Result<Value> {
        if !matches!(kind, "threads" | "contacts" | "groups") || id.is_empty() || id.len() > 512 {
            bail!("invalid_request");
        }
        let reader = self.profile_reader_owned(account)?;
        let own = self.profile_username(account)?;
        let mut item = self
            .catalog_rows(account, kind, None, &reader, own.as_deref(), None)?
            .into_iter()
            .find(|r| r["id"] == id)
            .context("no rows")?;
        if kind == "threads" {
            self.thread_summaries(
                account,
                std::slice::from_mut(&mut item),
                &reader,
                own.as_deref(),
            )?;
        } else {
            self.classify_peers(std::slice::from_mut(&mut item), &reader)?;
        }
        if kind == "contacts" {
            self.add_contact_privacy(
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
            bail!("invalid_request");
        }
        let relation = q.relation.as_deref().unwrap_or("friend");
        if (kind != "contacts" && q.relation.is_some())
            || !matches!(relation, "friend" | "non_contact" | "unknown" | "all")
        {
            bail!("invalid_request");
        }
        let query = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(
                kind,
                subject,
                &q.search,
                &q.thread_kind
            ))?)
        );
        let query = if kind == "contacts" {
            format!(
                "{:x}",
                Sha256::digest(serde_json::to_vec(&(&query, relation))?)
            )
        } else {
            query
        };
        let limit = q.limit.unwrap_or(50);
        if !(1..=200).contains(&limit) {
            bail!("invalid_request");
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
                                .context("invalid_cursor")?;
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
                    bail!("invalid_cursor");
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
                message.peer = Some(peers.get(&id).context("invalid_cursor")?.clone());
            }
            for value in
                self.normalize_recalled_batch(account, messages, own.as_deref(), &reader)?
            {
                let value = value?;
                encoded_bytes = encoded_bytes.saturating_add(serde_json::to_vec(&value)?.len());
                if encoded_bytes > 32 * 1024 * 1024 {
                    bail!("pagination_capacity_exceeded");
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
        let rows = if kind == "contacts" && relation != "all" {
            rows.into_iter()
                .filter(|row| row["relation"] == relation)
                .collect()
        } else {
            rows
        };
        let metadata = json!({"sourceGeneration":reader.generation(),"coverage":reader.coverage(),"order":rows.iter().map(|r|r["id"].clone()).collect::<Vec<_>>()});
        let mut page = self.paginate_values(account, &query, q, rows, metadata)?;
        if kind == "threads" {
            self.thread_summaries(
                account,
                page["items"].as_array_mut().context("invalid page")?,
                &reader,
                own.as_deref(),
            )?;
        } else if matches!(kind, "contacts" | "groups" | "members") {
            self.classify_peers(
                page["items"].as_array_mut().context("invalid page")?,
                &reader,
            )?;
        }
        if kind == "contacts" {
            self.add_contact_privacy(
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
    ) -> Result<Value> {
        let limit = q.limit.unwrap_or(50);
        if !(1..=200).contains(&limit) {
            bail!("invalid_request");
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
                let matches_search = catalog_item_matches(item, &terms);
                let matches_kind = q
                    .thread_kind
                    .as_ref()
                    .is_none_or(|k| item["kind"].as_str() == Some(k.as_str()));
                if matches_search && matches_kind && seen.insert(id.to_owned()) {
                    ids.push(id.to_owned());
                }
                if ids.len() > MAX_ITEMS {
                    bail!("pagination_capacity_exceeded");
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
                    anyhow::anyhow!("pagination_capacity_exceeded")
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
                    bail!("pagination_capacity_exceeded");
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
                    let page = reader.threads(&q)?;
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
                            json!({"id":c.username,"username":c.username,"displayName":c.label,"nickname":c.nickname,"remark":c.remark,"alias":c.alias,"relation":relation,"version":reader.generation()})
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
                _ => bail!("invalid_request"),
            };
            for item in items {
                encoded_bytes = encoded_bytes.saturating_add(serde_json::to_vec(&item)?.len());
                if encoded_bytes > 32 * 1024 * 1024 {
                    bail!("pagination_capacity_exceeded");
                }
                result.push(item);
            }
            if result.len() > MAX_ITEMS {
                bail!("pagination_capacity_exceeded");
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
fn metadata_version(metadata: &Value) -> Value {
    metadata
        .get("sourceGeneration")
        .cloned()
        .unwrap_or(Value::Null)
}

/// Fields consulted by the saved-catalog text search.
const CATALOG_SEARCH_FIELDS: [&str; 7] = [
    "id",
    "displayName",
    "roomDisplayName",
    "nickname",
    "remark",
    "alias",
    "body",
];

/// Split a user query into lowercased terms. Whitespace-separated terms are
/// combined with AND semantics, so a nickname and a WeChat ID can be supplied
/// together (for example `"Mira wxid_example"`). An empty query matches all.
fn catalog_search_terms(search: Option<&str>) -> Vec<String> {
    search
        .map(|s| {
            s.split_whitespace()
                .map(str::to_lowercase)
                .filter(|t| !t.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// True when every term is a case-insensitive substring of at least one
/// searchable field. Single-term queries keep the original behavior of matching
/// any field; multiple terms may match different fields.
fn catalog_item_matches(item: &Value, terms: &[String]) -> bool {
    terms.is_empty()
        || terms.iter().all(|term| {
            CATALOG_SEARCH_FIELDS.iter().any(|key| {
                item[*key]
                    .as_str()
                    .is_some_and(|v| v.to_lowercase().contains(term.as_str()))
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    fn rows(ids: &[(&str, &str)]) -> Vec<Value> {
        ids.iter()
            .map(|(id, name)| json!({"id":id,"displayName":name}))
            .collect()
    }
    fn metadata(ids: &[&str]) -> Value {
        json!({"sourceGeneration":"test","coverage":"partial","order":ids})
    }
    #[test]
    fn paging_retains_membership_order_updates_and_tombstones_across_restart() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("store");
        let core = Core::new(Arc::new(wechat_store::Store::open(&path).unwrap()), None).unwrap();
        core.create_account("a").unwrap();
        let first = core
            .paginate_values(
                "a",
                "query",
                &CatalogQuery {
                    limit: Some(1),
                    search: Some("match".into()),
                    ..Default::default()
                },
                rows(&[("a", "match a"), ("b", "match b"), ("c", "match c")]),
                metadata(&["a", "b", "c"]),
            )
            .unwrap();
        let cursor = first["nextCursor"].as_str().unwrap().to_owned();
        drop(core);
        let core = Core::new(Arc::new(wechat_store::Store::open(&path).unwrap()), None).unwrap();
        let second = core
            .paginate_values(
                "a",
                "query",
                &CatalogQuery {
                    limit: Some(2),
                    cursor: Some(cursor.clone()),
                    search: Some("match".into()),
                    ..Default::default()
                },
                rows(&[("d", "match late old timestamp"), ("b", "renamed")]),
                metadata(&["d", "b"]),
            )
            .unwrap();
        assert_eq!(second["items"][0]["id"], "b");
        assert_eq!(second["items"][0]["displayName"], "renamed");
        assert_eq!(second["items"][1]["id"], "c");
        assert_eq!(second["items"][1]["deleted"], true);
        assert!(second["nextCursor"].is_null());
        assert!(core
            .paginate_values(
                "a",
                "other-query",
                &CatalogQuery {
                    cursor: Some(cursor),
                    ..Default::default()
                },
                rows(&[]),
                metadata(&[])
            )
            .unwrap_err()
            .to_string()
            .contains("invalid_cursor"));
    }
    #[test]
    fn thread_order_uses_saved_pins_and_timestamps_before_paging_and_retains_old_views() {
        let temp = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let profile = temp.path().join("fixture");
        let password = [42u8; 32];
        let (_, keys, _) = wechat_profile::initialize_profile(&profile, &password).unwrap();
        let open = |relative: &str| {
            let db = rusqlite::Connection::open(profile.join("db_storage").join(relative)).unwrap();
            assert_eq!(
                unsafe { rusqlite::ffi::sqlite3_key(db.handle(), password.as_ptr().cast(), 32) },
                0
            );
            db.execute_batch("PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;").unwrap();
            db
        };
        let contact = open("contact/contact.db");
        let session = open("session/session.db");
        for index in 0..205 {
            let peer = format!("peer{index:03}");
            contact
                .execute(
                    "INSERT INTO contact(username,local_type,flag,delete_flag) VALUES(?1,1,?2,0)",
                    rusqlite::params![peer, if index >= 203 { 0x801 } else { 1 }],
                )
                .unwrap();
            let sort = if index == 204 { 1 } else { 1000 - index };
            let last = match index {
                203 => 1002,
                202 => 2000,
                _ => sort,
            };
            session.execute(
                "INSERT INTO SessionTable(username,sort_timestamp,last_timestamp) VALUES(?1,?2,?3)",
                rusqlite::params![peer, sort, last],
            ).unwrap();
        }
        drop(contact);
        drop(session);
        let store = Arc::new(wechat_store::Store::open(&temp.path().join("data")).unwrap());
        store.attach("a", &profile, true).unwrap();
        let key_path = temp.path().join("keys.json");
        keys.write_new(&key_path).unwrap();
        store.set_keys_file("a", &key_path).unwrap();
        let core = Core::new(store, None).unwrap();
        let first = core
            .catalog_page(
                "a",
                "threads",
                None,
                &CatalogQuery {
                    limit: Some(2),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(first["items"][0]["id"], "peer203");
        assert_eq!(first["items"][1]["id"], "peer204");
        let cursor = first["nextCursor"].as_str().unwrap().to_owned();
        let old_order = first["order"].clone();
        // Unpinning changes the canonical sort timestamp. New messages can
        // have a newer last timestamp than their saved sort timestamp.
        let contact = open("contact/contact.db");
        contact
            .execute("UPDATE contact SET flag=1 WHERE username='peer203'", [])
            .unwrap();
        drop(contact);
        let session = open("session/session.db");
        session
            .execute(
                "UPDATE SessionTable SET sort_timestamp=2500 WHERE username='peer203'",
                [],
            )
            .unwrap();
        session.execute("UPDATE SessionTable SET last_timestamp=3000 WHERE username IN ('peer200','peer201')", []).unwrap();
        drop(session);
        let fresh = core
            .catalog_page(
                "a",
                "threads",
                None,
                &CatalogQuery {
                    limit: Some(5),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            fresh["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|item| item["id"].as_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["peer204", "peer200", "peer201", "peer203", "peer202"]
        );
        assert!(
            fresh["items"]
                .as_array()
                .unwrap()
                .iter()
                .all(|item| item.get("sortTimestamp").is_none()
                    && item.get("lastTimestamp").is_none())
        );
        let later = core
            .catalog_page(
                "a",
                "threads",
                None,
                &CatalogQuery {
                    limit: Some(2),
                    cursor: Some(cursor),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(later["order"], old_order);
        assert_eq!(later["items"][0]["id"], "peer202");
        assert_eq!(later["items"][1]["id"], "peer000");
    }

    #[test]
    fn member_search_matches_nickname_alias_and_name_in_group_behind_a_remark() {
        let temp = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let profile = temp.path().join("fixture");
        let password = [42u8; 32];
        let (_, keys, _) = wechat_profile::initialize_profile(&profile, &password).unwrap();
        let contact =
            rusqlite::Connection::open(profile.join("db_storage/contact/contact.db")).unwrap();
        assert_eq!(
            unsafe { rusqlite::ffi::sqlite3_key(contact.handle(), password.as_ptr().cast(), 32) },
            0
        );
        contact
            .execute_batch(
                "PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;",
            )
            .unwrap();
        // Each member's saved name in the group, encoded as the official
        // chat_room.ext_buffer stores it.
        let mut names_in_group = Vec::new();
        for (username, name) in [("wxid_a1", "Lantern"), ("wxid_b2", "Quiet")] {
            let mut entry = vec![0x0a, username.len() as u8];
            entry.extend_from_slice(username.as_bytes());
            entry.extend([0x12, name.len() as u8]);
            entry.extend_from_slice(name.as_bytes());
            names_in_group.extend([0x0a, entry.len() as u8]);
            names_in_group.extend(entry);
        }
        contact
            .execute_batch(
                "INSERT INTO contact(id,username,nick_name,remark,alias,local_type,delete_flag) VALUES
                 (1,'room@chatroom','Room',NULL,NULL,2,0),
                 (2,'wxid_a1','Serena','Book club','sreads42',1,0),
                 (3,'wxid_b2','Other',NULL,NULL,1,0);
                 INSERT INTO chatroom_member(room_id,member_id) VALUES(1,2),(1,3);",
            )
            .unwrap();
        contact
            .execute(
                "INSERT INTO chat_room(id,username,owner,ext_buffer) VALUES(1,'room@chatroom','wxid_b2',?1)",
                [names_in_group],
            )
            .unwrap();
        drop(contact);
        let store = Arc::new(wechat_store::Store::open(&temp.path().join("data")).unwrap());
        store.attach("a", &profile, true).unwrap();
        let key_path = temp.path().join("keys.json");
        keys.write_new(&key_path).unwrap();
        store.set_keys_file("a", &key_path).unwrap();
        let core = Core::new(store, None).unwrap();
        let search = |text: &str| {
            let page = core
                .catalog_page(
                    "a",
                    "members",
                    Some("room@chatroom"),
                    &CatalogQuery {
                        search: Some(text.to_owned()),
                        ..Default::default()
                    },
                )
                .unwrap();
            page["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|item| item["id"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        // The remark is the display name, so the nickname, WeChat ID and name
        // in the group are only searchable as their own fields.
        assert_eq!(search("book"), ["wxid_a1"]);
        assert_eq!(search("SERENA"), ["wxid_a1"]);
        assert_eq!(search("sreads42"), ["wxid_a1"]);
        assert_eq!(search("lantern"), ["wxid_a1"]);
        assert_eq!(search("serena lantern"), ["wxid_a1"]);
        assert_eq!(search("quiet"), ["wxid_b2"]);
        assert!(search("serena quiet").is_empty());
        let page = core
            .catalog_page(
                "a",
                "members",
                Some("room@chatroom"),
                &CatalogQuery::default(),
            )
            .unwrap();
        let member = &page["items"][0];
        assert_eq!(member["displayName"], "Book club");
        assert_eq!(member["nickname"], "Serena");
        assert_eq!(member["alias"], "sreads42");
        assert_eq!(member["roomDisplayName"], "Lantern");
        assert_eq!(page["items"][1]["alias"], Value::Null);
    }

    #[test]
    fn account_message_search_retains_cross_thread_membership_and_peers() {
        use md5::Digest;
        let temp = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let profile = temp.path().join("fixture");
        let password = [42u8; 32];
        let (_, keys, _) = wechat_profile::initialize_profile(&profile, &password).unwrap();
        let database = profile.join("db_storage/message/message_0.db");
        let db = rusqlite::Connection::open(&database).unwrap();
        assert_eq!(
            unsafe { rusqlite::ffi::sqlite3_key(db.handle(), password.as_ptr().cast(), 32) },
            0
        );
        db.execute_batch(
            "PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;",
        )
        .unwrap();
        for (index, peer) in [(1, "first-peer"), (2, "second@chatroom")] {
            let table = format!("Msg_{:x}", md5::Md5::digest(peer.as_bytes()));
            db.execute(
                "INSERT INTO Name2Id(rowid,user_name,is_session)VALUES(?1,?2,1)",
                rusqlite::params![index, peer],
            )
            .unwrap();
            db.execute_batch(&format!("CREATE TABLE {table}(local_id INTEGER PRIMARY KEY,server_id INTEGER,local_type INTEGER,create_time INTEGER,real_sender_id INTEGER,message_content TEXT,source TEXT,WCDB_CT_message_content INTEGER,WCDB_CT_source INTEGER);")).unwrap();
            db.execute(
                &format!("INSERT INTO {table} VALUES(1,?1,1,?1,1,'match original','',0,0)"),
                [index * 2],
            )
            .unwrap();
        }
        let first_table = format!("Msg_{:x}", md5::Md5::digest(b"first-peer"));
        db.execute_batch(&format!(
            "INSERT INTO {first_table} VALUES(2,3,1,3,1,'match middle','',0,0);"
        ))
        .unwrap();
        let store = Arc::new(wechat_store::Store::open(&temp.path().join("data")).unwrap());
        store.attach("a", &profile, true).unwrap();
        let key_path = temp.path().join("keys.json");
        keys.write_new(&key_path).unwrap();
        store.set_keys_file("a", &key_path).unwrap();
        let core = Core::new(store, None).unwrap();
        core.create_account("b").unwrap();
        let first = core
            .catalog_page(
                "a",
                "messages",
                None,
                &CatalogQuery {
                    limit: Some(1),
                    search: Some("match".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(first["items"][0]["threadId"], "second@chatroom");
        assert!(first.get("message_threads").is_none());
        let cursor = first["nextCursor"].as_str().unwrap().to_owned();
        // Retained peers survive name-map removal and a search-matching edit.
        db.execute_batch(&format!("UPDATE {first_table} SET message_content='edited' WHERE local_id=2;DELETE FROM {first_table} WHERE local_id=1;DELETE FROM Name2Id;INSERT INTO {first_table} VALUES(3,99,NULL,99,1,'late malformed row','',0,0);")).unwrap();
        let next = core
            .catalog_page(
                "a",
                "messages",
                None,
                &CatalogQuery {
                    limit: Some(2),
                    search: Some("match".into()),
                    cursor: Some(cursor.clone()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(next["items"][0]["threadId"], "first-peer");
        assert_eq!(next["items"][0]["body"], "edited");
        assert_eq!(next["items"][1]["deleted"], true);
        assert!(next["nextCursor"].is_null());
        for (account, subject, search) in [
            ("a", Some("first-peer"), "match"),
            ("a", None, "changed"),
            ("b", None, "match"),
        ] {
            assert!(core
                .catalog_page(
                    account,
                    "messages",
                    subject,
                    &CatalogQuery {
                        cursor: Some(cursor.clone()),
                        search: Some(search.into()),
                        ..Default::default()
                    }
                )
                .unwrap_err()
                .to_string()
                .contains("invalid_cursor"));
        }
    }

    #[test]
    fn message_continuation_only_resolves_retained_page_rows() {
        use md5::Digest;
        let temp = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let profile = temp.path().join("fixture");
        let password = [42u8; 32];
        let (_, keys, _) = wechat_profile::initialize_profile(&profile, &password).unwrap();
        let table = format!("Msg_{:x}", md5::Md5::digest(b"peer"));
        let database = profile.join("db_storage/message/message_0.db");
        let mut db = rusqlite::Connection::open(&database).unwrap();
        assert_eq!(
            unsafe { rusqlite::ffi::sqlite3_key(db.handle(), password.as_ptr().cast(), 32) },
            0
        );
        db.execute_batch(&format!("PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;INSERT INTO Name2Id(user_name,is_session)VALUES('peer',1);CREATE TABLE {table}(local_id INTEGER PRIMARY KEY,server_id INTEGER,local_type INTEGER,create_time INTEGER,real_sender_id INTEGER,message_content TEXT,source TEXT,WCDB_CT_message_content INTEGER,WCDB_CT_source INTEGER);")).unwrap();
        let tx = db.transaction().unwrap();
        for local in 1..=2048 {
            tx.execute(
                &format!("INSERT INTO {table} VALUES(?1,?1,1,?1,1,'original','',0,0)"),
                [local],
            )
            .unwrap();
        }
        tx.commit().unwrap();
        let store =
            std::sync::Arc::new(wechat_store::Store::open(&temp.path().join("data")).unwrap());
        store.attach("a", &profile, true).unwrap();
        let key_path = temp.path().join("keys.json");
        keys.write_new(&key_path).unwrap();
        store.set_keys_file("a", &key_path).unwrap();
        let core = Core::new(store, None).unwrap();
        let first = core
            .catalog_page(
                "a",
                "messages",
                Some("peer"),
                &CatalogQuery {
                    limit: Some(1),
                    ..Default::default()
                },
            )
            .unwrap();
        let cursor = first["nextCursor"].as_str().unwrap().to_owned();
        // Edits and deletions in the original membership must be reflected;
        // unrelated late rows must never be decoded for this continuation.
        db.execute_batch(&format!("UPDATE {table} SET message_content='edited' WHERE local_id=2047;DELETE FROM {table} WHERE local_id=2046;INSERT INTO {table} VALUES(3000,3000,NULL,0,1,'late malformed row','',0,0);")).unwrap();
        let next = core
            .catalog_page(
                "a",
                "messages",
                Some("peer"),
                &CatalogQuery {
                    limit: Some(2),
                    cursor: Some(cursor.clone()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(next["items"][0]["body"], "edited");
        assert_eq!(next["items"][0]["threadId"], "peer");
        assert_eq!(next["items"][1]["deleted"], true);
        let missing = crate::message_id(&wechat_profile::SourceMessageId {
            database: "message/message_0.db".into(),
            table: table.clone(),
            local_id: "2046".into(),
        })
        .unwrap();
        assert_eq!(next["items"][1]["id"], missing);
        assert_eq!(next["items"].as_array().unwrap().len(), 2);
        assert!(core
            .catalog_page(
                "a",
                "messages",
                Some("another_peer"),
                &CatalogQuery {
                    cursor: Some(cursor),
                    ..Default::default()
                }
            )
            .unwrap_err()
            .to_string()
            .contains("invalid_cursor"));
        db.execute("DELETE FROM Name2Id WHERE user_name='peer'", [])
            .unwrap();
        let later = core
            .catalog_page(
                "a",
                "messages",
                Some("peer"),
                &CatalogQuery {
                    limit: Some(1),
                    cursor: Some(next["nextCursor"].as_str().unwrap().into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(later["items"][0]["threadId"], "peer");
        let mut unavailable = keys.clone();
        let relative = "message/message_0.db";
        let salt = unavailable.databases[relative].salt;
        unavailable.databases.insert(
            relative.into(),
            wechat_profile::DatabaseKey::new(relative.into(), salt, [7; 32]).unwrap(),
        );
        let unavailable_path = temp.path().join("unavailable-keys.json");
        unavailable.write_new(&unavailable_path).unwrap();
        core.store.set_keys_file("a", &unavailable_path).unwrap();
        let error = core
            .catalog_page(
                "a",
                "messages",
                Some("peer"),
                &CatalogQuery {
                    cursor: Some(next["nextCursor"].as_str().unwrap().into()),
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert!(matches!(
            error.downcast_ref::<wechat_profile::ProfileError>(),
            Some(wechat_profile::ProfileError::KeyMismatch(_))
        ));
    }

    #[test]
    fn cursor_rejects_tampering_and_cross_account_use() {
        let temp = tempfile::tempdir().unwrap();
        let core = Core::new(
            Arc::new(wechat_store::Store::open(&temp.path().join("store")).unwrap()),
            None,
        )
        .unwrap();
        core.create_account("a").unwrap();
        core.create_account("b").unwrap();
        let page = core
            .paginate_values(
                "a",
                "query",
                &CatalogQuery {
                    limit: Some(1),
                    ..Default::default()
                },
                rows(&[("a", "a"), ("b", "b")]),
                metadata(&["a", "b"]),
            )
            .unwrap();
        let cursor = page["nextCursor"].as_str().unwrap().to_owned();
        assert!(core
            .paginate_values(
                "b",
                "query",
                &CatalogQuery {
                    cursor: Some(cursor.clone()),
                    ..Default::default()
                },
                rows(&[]),
                metadata(&[])
            )
            .is_err());
        let mut bytes = URL_SAFE_NO_PAD.decode(cursor).unwrap();
        bytes[5] ^= 1;
        assert!(core
            .paginate_values(
                "a",
                "query",
                &CatalogQuery {
                    cursor: Some(URL_SAFE_NO_PAD.encode(bytes)),
                    ..Default::default()
                },
                rows(&[]),
                metadata(&[])
            )
            .is_err());
    }

    #[test]
    fn catalog_search_single_term_matches_any_field() {
        let item = json!({"id":"wxid_example","displayName":"Mira"});
        assert!(catalog_item_matches(
            &item,
            &catalog_search_terms(Some("wxid_"))
        ));
        assert!(catalog_item_matches(
            &item,
            &catalog_search_terms(Some("MIRA"))
        ));
        assert!(!catalog_item_matches(
            &item,
            &catalog_search_terms(Some("nobody"))
        ));
    }

    #[test]
    fn catalog_search_terms_are_anded_across_fields() {
        let item = json!({"id":"wxid_example","displayName":"Mira","nickname":"Mira"});
        // Nickname and WeChat ID may be combined in either order.
        assert!(catalog_item_matches(
            &item,
            &catalog_search_terms(Some("mira wxid_example"))
        ));
        assert!(catalog_item_matches(
            &item,
            &catalog_search_terms(Some("wxid_example mira"))
        ));
        // A term that matches no field rejects the whole query.
        assert!(!catalog_item_matches(
            &item,
            &catalog_search_terms(Some("mira otherid"))
        ));
    }

    #[test]
    fn catalog_search_ignores_extra_whitespace_and_empty_queries() {
        let item = json!({"id":"wxid_example","displayName":"Mira"});
        assert!(catalog_item_matches(
            &item,
            &catalog_search_terms(Some("  mira   wxid_example  "))
        ));
        assert!(catalog_item_matches(
            &item,
            &catalog_search_terms(Some("   "))
        ));
        assert!(catalog_item_matches(&item, &catalog_search_terms(None)));
    }

    #[test]
    #[expect(clippy::too_many_lines)]
    fn contacts_groups_and_members_sort_alphabetically_with_pinyin_and_stable_cursors() {
        let temp = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let profile = temp.path().join("fixture");
        let password = [43u8; 32];
        let (_, keys, _) = wechat_profile::initialize_profile(&profile, &password).unwrap();
        let open = |relative: &str| {
            let db = rusqlite::Connection::open(profile.join("db_storage").join(relative)).unwrap();
            assert_eq!(
                unsafe { rusqlite::ffi::sqlite3_key(db.handle(), password.as_ptr().cast(), 32) },
                0
            );
            db.execute_batch("PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;").unwrap();
            db
        };
        let db = open("contact/contact.db");
        // Usernames intentionally reverse alphabetical order vs display/pinyin order.
        let contact_rows = [
            (1, "u_01", "⭐ VIP", None, None, None, None, None),
            (
                2,
                "u_02",
                "张伟",
                Some("zhangwei"),
                Some("ZW"),
                None,
                None,
                None,
            ),
            (3, "u_03", "Bob", Some("Bob"), Some("BOB"), None, None, None),
            (4, "u_04", "陈明", None, None, None, None, None),
            (
                5,
                "u_05",
                "Zoe",
                Some("Zoe"),
                Some("ZOE"),
                Some("安娜"),
                Some("anna"),
                Some("AN"),
            ),
            (
                6,
                "u_06",
                "alice",
                Some("alice"),
                Some("ALICE"),
                None,
                None,
                None,
            ),
        ];
        for (id, user, nick, qp, pyi, rem, rqp, rpyi) in contact_rows {
            db.execute(
                "INSERT INTO contact(id,username,local_type,flag,delete_flag,nick_name,quan_pin,pin_yin_initial,remark,remark_quan_pin,remark_pin_yin_initial) VALUES(?1,?2,1,1,0,?3,?4,?5,?6,?7,?8)",
                rusqlite::params![id, user, nick, qp, pyi, rem, rqp, rpyi],
            )
            .unwrap();
        }
        // Two groups whose usernames reverse their alphabetical/pinyin order.
        db.execute(
            "INSERT INTO contact(id,username,local_type,flag,delete_flag,nick_name,quan_pin,pin_yin_initial) VALUES(10,'g_01@chatroom',2,2,0,'项目组','xiangmuzu','XMZ')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO contact(id,username,local_type,flag,delete_flag,nick_name,quan_pin,pin_yin_initial) VALUES(11,'g_02@chatroom',2,2,0,'Alpha Team','AlphaTeam','ALPHATEAM')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO chat_room(id,username,owner) VALUES(1,'g_01@chatroom','u_06'),(2,'g_02@chatroom','u_06')",
            [],
        )
        .unwrap();
        // Add members to g_01@chatroom (including non-friend with NULL pinyin u_04).
        for member_id in [1, 2, 3, 4, 5, 6] {
            db.execute(
                "INSERT INTO chatroom_member(room_id,member_id) VALUES(1,?1)",
                [member_id],
            )
            .unwrap();
        }
        drop(db);
        let store = Arc::new(wechat_store::Store::open(&temp.path().join("data")).unwrap());
        store.attach("a", &profile, true).unwrap();
        let key_path = temp.path().join("keys.json");
        keys.write_new(&key_path).unwrap();
        store.set_keys_file("a", &key_path).unwrap();
        let core = Core::new(store, None).unwrap();

        // Paginate contacts 2 per page and verify full alphabetical+pinyin order across pages.
        let p1 = core
            .catalog_page(
                "a",
                "contacts",
                None,
                &CatalogQuery {
                    limit: Some(2),
                    ..Default::default()
                },
            )
            .unwrap();
        let ids1: Vec<_> = p1["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(ids1, vec!["u_06", "u_05"]); // alice, 安娜 (remark)
        let cursor = p1["nextCursor"].as_str().unwrap().to_owned();

        // Rename u_02 mid-pagination: existing cursor view stays stable; fresh query re-sorts.
        let db = open("contact/contact.db");
        db.execute(
            "UPDATE contact SET nick_name='Aaron', quan_pin='', pin_yin_initial='' WHERE username='u_02'",
            [],
        )
        .unwrap();
        drop(db);

        let p2 = core
            .catalog_page(
                "a",
                "contacts",
                None,
                &CatalogQuery {
                    limit: Some(10),
                    cursor: Some(cursor),
                    ..Default::default()
                },
            )
            .unwrap();
        let ids2: Vec<_> = p2["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_owned())
            .collect();
        // Old cursor view retains the remaining items in original view order without duplicates.
        assert_eq!(ids2, vec!["u_03", "u_04", "u_02", "u_01"]);

        // Fresh query immediately reflects Aaron first (despite empty quan_pin!).
        let fresh = core
            .catalog_page("a", "contacts", None, &CatalogQuery::default())
            .unwrap();
        let fresh_ids: Vec<_> = fresh["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            fresh_ids,
            vec!["u_02", "u_06", "u_05", "u_03", "u_04", "u_01"]
        );

        // Groups sort alphabetically using contact pinyin metadata.
        let groups = core
            .catalog_page("a", "groups", None, &CatalogQuery::default())
            .unwrap();
        let group_ids: Vec<_> = groups["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(group_ids, vec!["g_02@chatroom", "g_01@chatroom"]);

        // Group members sort alphabetically including fallback pinyin for NULL rows.
        let members = core
            .catalog_page(
                "a",
                "members",
                Some("g_01@chatroom"),
                &CatalogQuery::default(),
            )
            .unwrap();
        let member_ids: Vec<_> = members["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            member_ids,
            vec!["u_02", "u_06", "u_05", "u_03", "u_04", "u_01"]
        );
    }
}
