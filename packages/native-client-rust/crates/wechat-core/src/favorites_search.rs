//! Strictly local-only text search over stored Favorites in `favorite.db`.
//!
//! Scans `fav_db_item` newest-first with a deterministic per-page row budget
//! (never elapsed time), never starts a WeChat Favorites sync, and builds no
//! parallel index or sidecar copy.
use super::*;
use crate::search_text::{
    all_terms_match_fields, normalize_text, parse_search_terms, push_opt_field,
    raw_xml_precheck_passes, ContactTermMatches,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use std::collections::HashSet;
use wechat_profile::{FavoriteItem, FavoriteSyncStatus};

/// Maximum `fav_db_item` rows scanned per search page before returning
/// `scanComplete: false` with a continuation cursor at the last scanned row.
pub(crate) const MAX_FAVORITE_SEARCH_SCAN_ROWS: usize = 5_000;
const DEFAULT_LIMIT: usize = 50;
const MAX_LIMIT: usize = 200;
const BATCH_SIZE: usize = 250;
const MAX_CURSOR_BYTES: usize = 1024;

#[derive(Serialize, Deserialize)]
struct SearchCursor {
    version: u8,
    query: String,
    time: u32,
    local_id: i64,
}

/// Deterministic scan counters returned alongside search results for tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FavoriteSearchStats {
    pub(crate) scanned_rows: usize,
    pub(crate) batches: usize,
    pub(crate) xml_parsed: usize,
}

fn cursor_query_hash(
    item_type: Option<i32>,
    tag: Option<u32>,
    starred: Option<bool>,
    terms: &[String],
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"favorites-search|");
    hasher.update(format!("{item_type:?}|{tag:?}|{starred:?}|").as_bytes());
    for term in terms {
        hasher.update(term.as_bytes());
        hasher.update(b"\0");
    }
    let digest = format!("{:x}", hasher.finalize());
    digest[..32].to_owned()
}

fn decode_cursor(cursor: &str, expected_query: &str) -> Result<(u32, i64)> {
    ensure!(cursor.len() <= MAX_CURSOR_BYTES, codes::INVALID_CURSOR);
    let bytes = URL_SAFE_NO_PAD
        .decode(cursor)
        .map_err(|_| anyhow::Error::from(codes::INVALID_CURSOR))?;
    let parsed: SearchCursor =
        serde_json::from_slice(&bytes).map_err(|_| anyhow::Error::from(codes::INVALID_CURSOR))?;
    ensure!(
        parsed.version == 1 && parsed.query == expected_query,
        codes::INVALID_CURSOR
    );
    Ok((parsed.time, parsed.local_id))
}

fn encode_cursor(query: String, time: u32, local_id: i64) -> Result<String> {
    let cursor = SearchCursor {
        version: 1,
        query,
        time,
        local_id,
    };
    let bytes =
        serde_json::to_vec(&cursor).map_err(|_| anyhow::Error::from(codes::INVALID_CURSOR))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// Collect normalized searchable user fields of a parsed favorite. XML tag
/// names, CDN keys/URLs and internal identifiers are never included.
fn favorite_searchable_fields(fav: &Favorite) -> Vec<String> {
    let mut fields = Vec::new();
    push_opt_field(&mut fields, fav.summary.title.as_deref());
    push_opt_field(&mut fields, fav.summary.description.as_deref());
    if let Some(link) = &fav.link {
        push_opt_field(&mut fields, link.title.as_deref());
        push_opt_field(&mut fields, link.description.as_deref());
        push_opt_field(&mut fields, link.url.as_deref());
    }
    if let Some(location) = &fav.location {
        push_opt_field(&mut fields, location.poi_name.as_deref());
        push_opt_field(&mut fields, location.label.as_deref());
    }
    for entry in &fav.data_items {
        push_opt_field(&mut fields, entry.title.as_deref());
        push_opt_field(&mut fields, entry.description.as_deref());
        push_opt_field(&mut fields, entry.format.as_deref());
    }
    if let Some(history) = &fav.chat_history {
        for msg in history {
            push_opt_field(&mut fields, msg.sender_name.as_deref());
            push_opt_field(&mut fields, msg.description.as_deref());
        }
    }
    if let Some(channels) = &fav.channels {
        push_opt_field(&mut fields, channels.author.as_deref());
        push_opt_field(&mut fields, channels.description.as_deref());
    }
    fields
}

/// Two-stage match for one `fav_db_item` row:
/// 1a. Check tag names and resolved sender/chat contact names & pinyin.
/// 1b. Fast normalized raw-UTF8 pre-check on `content` for remaining terms.
/// 2. Parse `<favitem>` XML and verify every remaining term against actual
///    user-visible fields.
fn match_favorite_candidate(
    item: &FavoriteItem,
    terms: &[String],
    tags: &BTreeMap<u32, String>,
    tag_matches: &[HashSet<u32>],
    contacts: &ContactTermMatches,
    stats: &mut FavoriteSearchStats,
) -> Option<FavoriteSummary> {
    let remaining: Vec<&str> = terms
        .iter()
        .enumerate()
        .filter(|(idx, term)| {
            let tag_hit = item
                .tag_ids
                .iter()
                .any(|tag_id| tag_matches[*idx].contains(tag_id));
            let sender_hit = contacts.matches_user(*idx, term, &item.from_user);
            let chat_hit = contacts.matches_user(*idx, term, &item.real_chat_name);
            !(tag_hit || sender_hit || chat_hit)
        })
        .map(|(_, term)| term.as_str())
        .collect();
    let complete =
        item.sync_status != Some(FavoriteSyncStatus::NoDetail) && !item.content.is_empty();
    if remaining.is_empty() {
        if complete {
            stats.xml_parsed += 1;
        }
        return Some(view::favorite(item, tags).summary);
    }
    if !complete || !raw_xml_precheck_passes(&item.content, &remaining) {
        return None;
    }
    stats.xml_parsed += 1;
    let parsed = view::favorite(item, tags);
    let fields = favorite_searchable_fields(&parsed);
    all_terms_match_fields(&remaining, &fields).then_some(parsed.summary)
}

fn build_tag_matches(tags: &BTreeMap<u32, String>, terms: &[String]) -> Vec<HashSet<u32>> {
    let normalized: Vec<(u32, String)> = tags
        .iter()
        .map(|(id, name)| (*id, normalize_text(name)))
        .collect();
    terms
        .iter()
        .map(|term| {
            normalized
                .iter()
                .filter(|(_, name)| name.contains(term.as_str()))
                .map(|(id, _)| *id)
                .collect()
        })
        .collect()
}

/// Validate a Favorites search filter without touching any profile or network.
pub(super) fn validate_search_filter(filter: &FavoriteFilter) -> Result<Vec<String>> {
    let raw = filter.search.as_deref().context(codes::INVALID_REQUEST)?;
    let terms = parse_search_terms(raw, codes::INVALID_REQUEST)?;
    if let Some(kind) = filter.favorite_type {
        kind.code().context(codes::INVALID_FAVORITE_TYPE)?;
    }
    let limit = filter.limit.unwrap_or(DEFAULT_LIMIT);
    ensure!((1..=MAX_LIMIT).contains(&limit), codes::INVALID_REQUEST);
    Ok(terms)
}

impl Core {
    /// Strictly local-only Favorites search over `favorite.db`. Never triggers
    /// `start_favorites_sync`.
    pub(super) async fn search_favorites(
        self: &Arc<Self>,
        account: &str,
        filter: &FavoriteFilter,
    ) -> Result<FavoriteList> {
        let terms = validate_search_filter(filter)?;
        let owned = account.to_owned();
        let query = filter.clone();
        self.read(account, move |view| {
            let (list, _) = view.search_favorites_with_budget(
                &owned,
                &query,
                &terms,
                MAX_FAVORITE_SEARCH_SCAN_ROWS,
            )?;
            Ok(list)
        })
        .await
    }

    /// Execute one bounded Favorites search page inside an already-opened read
    /// view, returning both the API page and deterministic scan counters.
    pub(crate) fn search_favorites_with_budget(
        &self,
        account: &str,
        filter: &FavoriteFilter,
        terms: &[String],
        max_scan_rows: usize,
    ) -> Result<(FavoriteList, FavoriteSearchStats)> {
        let item_type = match filter.favorite_type {
            Some(kind) => Some(kind.code().context(codes::INVALID_FAVORITE_TYPE)?),
            None => None,
        };
        let limit = filter.limit.unwrap_or(DEFAULT_LIMIT);
        ensure!((1..=MAX_LIMIT).contains(&limit), codes::INVALID_REQUEST);
        ensure!(max_scan_rows > 0, codes::INVALID_REQUEST);
        let hash = cursor_query_hash(item_type, filter.tag, filter.starred, terms);
        let mut after = filter
            .cursor
            .as_deref()
            .map(|cursor| decode_cursor(cursor, &hash))
            .transpose()?;
        let reader = self.profile_reader_owned(account)?;
        let status = reader.favorite_storage_status()?;
        let tags = tag_names(&reader)?;
        let tag_matches = build_tag_matches(&tags, terms);
        let contacts = ContactTermMatches::build(&reader, terms)?;

        let mut stats = FavoriteSearchStats::default();
        let mut items: Vec<(FavoriteSummary, u32, i64)> = Vec::new();
        let mut last_scanned: Option<(u32, i64)> = None;
        let mut has_more_matches = false;
        let mut exhausted = false;

        while stats.scanned_rows < max_scan_rows {
            let take = (max_scan_rows - stats.scanned_rows).min(BATCH_SIZE);
            // Fetch one extra row to tell whether older rows remain at budget.
            let batch = reader.favorite_items_batch(item_type, filter.tag, after, take + 1)?;
            stats.batches += 1;
            let more_in_table = batch.len() > take;
            if batch.is_empty() {
                exhausted = true;
                break;
            }
            for row in batch.into_iter().take(take) {
                stats.scanned_rows += 1;
                last_scanned = Some((row.update_time, row.local_id));
                if let Some(summary) = match_favorite_candidate(
                    &row,
                    terms,
                    &tags,
                    &tag_matches,
                    &contacts,
                    &mut stats,
                ) {
                    if filter
                        .starred
                        .is_some_and(|want| summary.starred != Some(want))
                    {
                        continue;
                    }
                    if items.len() == limit {
                        has_more_matches = true;
                        break;
                    }
                    items.push((summary, row.update_time, row.local_id));
                }
            }
            if has_more_matches {
                break;
            }
            if !more_in_table {
                exhausted = true;
                break;
            }
            after = last_scanned;
        }

        let (next_cursor, scan_complete) = if has_more_matches {
            let cursor = items
                .last()
                .map(|(_, time, local_id)| encode_cursor(hash, *time, *local_id))
                .transpose()?;
            (cursor, true)
        } else if exhausted {
            (None, true)
        } else {
            let cursor = last_scanned
                .map(|(time, local_id)| encode_cursor(hash, time, local_id))
                .transpose()?;
            (cursor, false)
        };

        Ok((
            FavoriteList {
                items: items.into_iter().map(|(summary, _, _)| summary).collect(),
                next_cursor,
                usage: self.favorites_usage(account),
                scan_complete: Some(scan_complete),
                pending_details_count: Some(status.pending_details_count),
                synced: Some(status.synced),
            },
            stats,
        ))
    }
}

#[cfg(test)]
#[path = "favorites_search_tests.rs"]
mod tests;
