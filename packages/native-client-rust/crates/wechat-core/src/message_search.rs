//! Streaming, row- and byte-bounded newest-first message search.
//!
//! Replaces the full-catalog 32 MiB / 100,000-message in-memory snapshot load
//! for `GET /v1/accounts/{a}/messages?search=...` and
//! `GET /v1/accounts/{a}/threads/{thread}/messages?search=...` without adding
//! any parallel index, sidecar copy, FTS rebuild or schema migration.
//!
//! Each request streams candidate rows newest-first via
//! [`wechat_profile::MessageScanner`], applies a sound raw-content pre-filter
//! before full XML/recall normalization, and stops deterministically once
//! `limit` matches are found, history ends, or the row/decoded-byte budget is
//! exhausted. Continuations use a sealed keyset cursor bound to the account and
//! query hash (writing no `pagination_views` row).

use crate::catalog_search::{catalog_item_matches, catalog_search_terms, fold_search_text};
use crate::pagination::{catalog_thread_kind, CatalogQuery, VIEW_SECONDS};
use crate::recalls::RECALLED_BODY;
use crate::Core;
use anyhow::{bail, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use wechat_error::codes;
use wechat_profile::{MessageScanPosition, MessageScanQuery, MessageScanRow, PAT_LOCAL_TYPE};

/// Maximum number of stored message rows inspected in one streaming message
/// search request before returning a continuation cursor.
pub const MAX_MESSAGE_SEARCH_SCAN_ROWS: usize = 20_000;

/// Maximum number of decoded message payload bytes inspected in one streaming
/// message search request before returning a continuation cursor (32 MiB).
pub const MAX_MESSAGE_SEARCH_SCAN_BYTES: usize = 32 * 1024 * 1024;

/// Distinct AEAD label separating stateless keyset search cursors from
/// retained-view pagination cursors.
const CURSOR_AAD: &str = "message-search-cursor";
const CURSOR_VERSION: u32 = 1;
const MAX_CURSOR_LEN: usize = 8192;
const CANDIDATE_BATCH_CUSHION: usize = 4;
const MAX_CANDIDATE_BATCH: usize = 200;

/// WeChat numeric message types whose normalized `body` can be non-null even
/// when unrecalled. All other message types (photos `3`, voice `34`, video
/// `43`/`62`, stickers `47`, etc.) have `body: null` unless recalled.
const MSG_TYPE_TEXT: i64 = 1;
const MSG_TYPE_CONTACT_CARD: i64 = 42;
const MSG_TYPE_LOCATION: i64 = 48;
const MSG_TYPE_APP: i64 = crate::app_subtypes::MESSAGE_TYPE;
const MSG_TYPE_CALL: i64 = 50;
const MSG_TYPE_WECOM_CARD: i64 = 66;
const MSG_TYPE_OPENIM_CARD: i64 = 67;
const MSG_TYPE_SYSTEM: i64 = 10_000;
/// `status` integer matching `recalls::PENDING_OWN_STATUS` for provisional own
/// rows whose recall marker may be keyed by source identity.
const PENDING_OWN_STATUS_CODE: i64 = 7;

#[derive(Default)]
struct RecallCandidateIndex {
    by_peer_server: HashSet<(String, String)>,
    by_source: HashSet<(String, i64)>,
}

impl RecallCandidateIndex {
    fn load(core: &Core, account: &str) -> Result<Self> {
        let mut index = Self::default();
        for marker in core.store.recall_markers(account)? {
            index
                .by_peer_server
                .insert((marker.thread_id, marker.server_id));
            if let (Some(id), Some(created)) = (marker.message_id, marker.source_created_at) {
                index.by_source.insert((id, created));
            }
        }
        Ok(index)
    }

    fn matches_row(&self, row: &MessageScanRow<'_>, raw_id: &str) -> bool {
        if self.by_peer_server.is_empty() && self.by_source.is_empty() {
            return false;
        }
        if let (Some(peer), Some(server)) = (row.peer(), row.server_message_id()) {
            if self.by_peer_server.contains(&(peer.to_owned(), server)) {
                return true;
            }
        }
        let pending_own =
            row.outgoing() == Some(true) && row.status() == Some(PENDING_OWN_STATUS_CODE);
        if row.peer().is_none() || pending_own {
            return self
                .by_source
                .contains(&(raw_id.to_owned(), row.create_time()));
        }
        false
    }
}

/// Exhaustive lowercase vocabulary of synthetic ASCII labels that
/// `normalized_message`, `MessageSummary::fallback_body`, `LinkCard`, and
/// `forwarded::body` can emit into `body` for rich message types (`42`, `49`,
/// `66`, `67`). A query term containing ASCII letters that is not a substring
/// of this vocabulary cannot be synthesized by normalization and must appear
/// in the raw XML (unless numeric XML character references are present).
const SYNTHETIC_RICH_LABELS: &str = concat!(
    "[shared contact] [channels contact card] unknown ",
    "[note] [mini program] [channels live] [channels video] [channels] ",
    "[link] [music] [transfer] pending accepted refunded expired ",
    "[red packet] [split bill] [location sharing notice] [file uploading] ",
    "[group announcement] [official account] article [notification] ",
    "[chat history] [chat history unavailable] [chat history truncated] ",
    "[nested chat history omitted: depth limit] ",
    "[nested chat history unavailable] ",
    "[image] [voice] [video] [file] [sticker] [location] [contact card] ",
    "[media] [message recalled]"
);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchCursor {
    version: u32,
    query: String,
    position: MessageScanPosition,
    expires: i64,
}

/// Internal work counters for one streaming message search call.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SearchRunCounters {
    pub scanned_rows: usize,
    pub scanned_bytes: usize,
    pub hydrated_rows: usize,
    pub budget_exhausted: bool,
}

/// Whether `term` cannot come from any synthetic English label, numbered list
/// prefix (`1.`), or formatted timestamp emitted for types `42`/`49`/`66`/`67`.
fn term_cannot_be_synthetic(term: &str) -> bool {
    if term.chars().any(|c| !c.is_ascii() && c != '·') {
        return true;
    }
    term.chars().any(|c| c.is_ascii_alphabetic()) && !SYNTHETIC_RICH_LABELS.contains(term)
}

/// Sound pre-skip check for rich XML rows (`42`, `49` non-pat, `66`, `67`).
/// Returns `true` only when it is mathematically impossible for
/// `normalized_message().body` to contain every term in `unmatched`.
fn can_skip_rich_xml(raw: &str, unmatched: &[&str]) -> bool {
    if raw.contains("&#")
        || raw.contains("amp;#")
        || raw.contains("]]><![CDATA[")
        || raw.contains("<!--")
    {
        return false;
    }
    let has_amp = raw.contains('&');
    let mut folded: Option<String> = None;
    for &term in unmatched {
        if term.ends_with(':') || term.contains('…') {
            continue;
        }
        if has_amp
            && term
                .chars()
                .any(|c| matches!(c, '&' | '<' | '>' | '"' | '\''))
        {
            continue;
        }
        if !term_cannot_be_synthetic(term) {
            continue;
        }
        let haystack = folded.get_or_insert_with(|| fold_search_text(raw));
        if !haystack.contains(term) {
            return true;
        }
    }
    false
}

/// Sound pre-filter over one lightweight scanned row before full hydration and
/// recall/quote normalization. Returning `false` guarantees the row cannot
/// match `terms` after full normalization; returning `true` sends the row to
/// `normalize_recalled_batch` + `catalog_item_matches`.
fn prefilter_message_row(
    row: &mut MessageScanRow<'_>,
    terms: &[String],
    recalled_body_folded: &str,
    recall_index: Option<&RecallCandidateIndex>,
) -> wechat_profile::Result<bool> {
    if terms.is_empty() {
        return Ok(true);
    }
    let raw_id = crate::message_id(&row.id()).unwrap_or_default();
    let id = raw_id.to_ascii_lowercase();
    let unmatched: Vec<&str> = terms
        .iter()
        .map(String::as_str)
        .filter(|term| !id.contains(*term))
        .collect();
    if unmatched.is_empty() {
        return Ok(true);
    }
    let all_in_recalled = unmatched
        .iter()
        .all(|term| recalled_body_folded.contains(*term));
    let can_match_recalled =
        all_in_recalled && recall_index.is_some_and(|idx| idx.matches_row(row, &raw_id));
    match row.message_type() {
        MSG_TYPE_TEXT => {
            let content = row.decode_content()?;
            if let Some(text) = content {
                let folded = fold_search_text(text);
                if unmatched.iter().all(|term| folded.contains(*term)) {
                    return Ok(true);
                }
            }
            Ok(can_match_recalled)
        }
        MSG_TYPE_APP | MSG_TYPE_CONTACT_CARD | MSG_TYPE_WECOM_CARD | MSG_TYPE_OPENIM_CARD => {
            let is_pat = row.local_type() as u64 == PAT_LOCAL_TYPE;
            let content = row.decode_content()?;
            if is_pat || can_match_recalled {
                return Ok(true);
            }
            let Some(text) = content else {
                return Ok(false);
            };
            Ok(!can_skip_rich_xml(text, &unmatched))
        }
        MSG_TYPE_LOCATION | MSG_TYPE_CALL | MSG_TYPE_SYSTEM => {
            let _ = row.decode_content()?;
            Ok(true)
        }
        _ => Ok(can_match_recalled),
    }
}

impl Core {
    fn open_search_cursor(
        &self,
        account: &str,
        query: &str,
        encoded: &str,
    ) -> Result<MessageScanPosition> {
        if encoded.len() > MAX_CURSOR_LEN {
            bail!(codes::INVALID_CURSOR);
        }
        let decode = || -> Result<SearchCursor> {
            let bytes = URL_SAFE_NO_PAD.decode(encoded)?;
            let plain = self.cursor_vault.open_record(account, CURSOR_AAD, &bytes)?;
            Ok(serde_json::from_slice(&plain)?)
        };
        let cursor = decode().map_err(|_| anyhow::anyhow!(codes::INVALID_CURSOR))?;
        if cursor.version != CURSOR_VERSION || cursor.query != query {
            bail!(codes::INVALID_CURSOR);
        }
        if cursor.expires <= wechat_store::unix_seconds() {
            bail!(codes::PAGINATION_CURSOR_EXPIRED);
        }
        Ok(cursor.position)
    }

    fn seal_search_cursor(
        &self,
        account: &str,
        query: &str,
        position: MessageScanPosition,
        expires: i64,
    ) -> Result<String> {
        let cursor = SearchCursor {
            version: CURSOR_VERSION,
            query: query.to_owned(),
            position,
            expires,
        };
        let sealed = self
            .cursor_vault
            .seal(account, CURSOR_AAD, &serde_json::to_vec(&cursor)?)?;
        Ok(URL_SAFE_NO_PAD.encode(sealed))
    }

    /// Execute one bounded streaming message search page with the default row
    /// and decoded-byte budgets.
    pub(crate) fn search_messages_page(
        &self,
        account: &str,
        subject: Option<&str>,
        q: &CatalogQuery,
        query_hash: &str,
        limit: usize,
    ) -> Result<Value> {
        let (page, _) = self.search_messages_page_with_budget(
            account,
            subject,
            q,
            query_hash,
            limit,
            MAX_MESSAGE_SEARCH_SCAN_ROWS,
            MAX_MESSAGE_SEARCH_SCAN_BYTES,
        )?;
        Ok(page)
    }

    /// Execute one bounded streaming message search page with explicit
    /// `(max_rows, max_bytes)` budgets and return both the response page and
    /// deterministic work counters.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn search_messages_page_with_budget(
        &self,
        account: &str,
        subject: Option<&str>,
        q: &CatalogQuery,
        query_hash: &str,
        limit: usize,
        max_rows: usize,
        max_bytes: usize,
    ) -> Result<(Value, SearchRunCounters)> {
        let terms = catalog_search_terms(q.search.as_deref());
        let after = q
            .cursor
            .as_deref()
            .map(|encoded| self.open_search_cursor(account, query_hash, encoded))
            .transpose()?;
        let reader = self.profile_reader_owned(account)?;
        let own = self.profile_username(account)?;
        let thread_kind = q.thread_kind.as_deref();
        let scan_query = MessageScanQuery {
            chat: subject.map(str::to_owned),
            own_username: own.clone(),
            after,
            max_rows,
            max_bytes,
        };
        let mut scanner = reader
            .message_scanner(&scan_query, |peer| {
                thread_kind
                    .is_none_or(|wanted| peer.is_some_and(|id| catalog_thread_kind(id) == wanted))
            })
            .map_err(|err| {
                if matches!(err, wechat_profile::ProfileError::InvalidCursor) {
                    anyhow::anyhow!(codes::INVALID_CURSOR)
                } else {
                    err.into()
                }
            })?;

        let recalled_body_folded = fold_search_text(RECALLED_BODY);
        let recall_index = if terms
            .iter()
            .any(|term| recalled_body_folded.contains(term.as_str()))
        {
            Some(RecallCandidateIndex::load(self, account)?)
        } else {
            None
        };
        let mut items: Vec<Value> = Vec::with_capacity(limit);
        let mut cursor_position: Option<MessageScanPosition> = None;
        let mut has_more = false;
        let mut counters = SearchRunCounters::default();

        loop {
            let remaining = limit - items.len();
            if remaining == 0 {
                break;
            }
            let max_candidates = remaining
                .saturating_add(CANDIDATE_BATCH_CUSHION)
                .min(MAX_CANDIDATE_BATCH);
            let batch = scanner.next_batch(max_candidates, |row| {
                prefilter_message_row(row, &terms, &recalled_body_folded, recall_index.as_ref())
            })?;
            counters.scanned_rows = batch.scanned_rows;
            counters.scanned_bytes = batch.scanned_bytes;
            counters.hydrated_rows += batch.candidates.len();

            let batch_last_pos = batch.last_position;
            let batch_has_more = batch.has_more;
            let batch_budget_exhausted = batch.budget_exhausted;
            let candidate_count = batch.candidates.len();

            if !batch.candidates.is_empty() {
                let (positions, messages): (Vec<_>, Vec<_>) = batch.candidates.into_iter().unzip();
                let normalized = self
                    .normalize_recalled_batch(account, messages, own.as_deref(), &reader)?
                    .collect::<Result<Vec<_>>>()?;
                for (idx, (pos, value)) in positions.into_iter().zip(normalized).enumerate() {
                    if catalog_item_matches(&value, &[], &terms) {
                        items.push(value);
                        if items.len() == limit {
                            if idx + 1 < candidate_count {
                                has_more = true;
                                cursor_position = Some(pos);
                            } else {
                                has_more = batch_has_more;
                                cursor_position =
                                    batch_has_more.then_some(batch_last_pos.clone()).flatten();
                            }
                            break;
                        }
                    }
                }
            }
            if items.len() == limit {
                break;
            }
            if !batch_has_more || batch_budget_exhausted {
                has_more = batch_has_more;
                counters.budget_exhausted = batch_budget_exhausted;
                cursor_position = has_more.then_some(batch_last_pos).flatten();
                break;
            }
        }

        let boundary = self.store.event_boundary(account)?;
        let expires = wechat_store::unix_seconds() + VIEW_SECONDS;
        let next_cursor = cursor_position
            .map(|pos| self.seal_search_cursor(account, query_hash, pos, expires))
            .transpose()?;
        let page = json!({
            "items": items,
            "nextCursor": next_cursor,
            "sourceGeneration": reader.generation(),
            "coverage": reader.coverage(),
            "asOfEventCursor": boundary,
            "viewExpiresAt": expires,
            "scanComplete": !has_more,
        });
        Ok((page, counters))
    }
}

#[cfg(test)]
#[path = "message_search_tests.rs"]
mod tests;
