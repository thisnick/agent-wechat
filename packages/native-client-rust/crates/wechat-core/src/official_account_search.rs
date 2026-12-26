//! Local text search helpers for Official Accounts listing and saved article
//! feed search: full-width/half-width folding, Chinese pinyin matching, cheap
//! pre-XML filtering, and per-article filtering that preserves original item
//! indexes.

use crate::catalog_search;
use crate::message_summary::OfficialAccountArticleItem;
use crate::official_account_types::{OfficialAccount, OfficialAccountFeed};
use anyhow::{ensure, Result};
use wechat_error::codes;
use wechat_profile::{ContactPinyin, OfficialAccountRow};

/// Maximum UTF-8 byte length accepted for `GET /official-accounts/feed?search=...`.
pub(crate) const MAX_SEARCH_QUERY_BYTES: usize = 256;

/// Deterministic maximum number of saved Official Account pushes inspected in
/// one `GET /official-accounts/feed?search=...` request.
pub(crate) const MAX_FEED_SEARCH_SCAN_PUSHES: usize = 2_500;

/// Internal result of a feed scan, exposing deterministic push/batch/parse
/// counts for tests alongside the public [`OfficialAccountFeed`] payload.
pub(crate) struct FeedScanOutcome {
    pub(crate) feed: OfficialAccountFeed,
    #[cfg(test)]
    pub(crate) scanned_pushes: usize,
    #[cfg(test)]
    pub(crate) batches: usize,
    #[cfg(test)]
    pub(crate) xml_parsed: usize,
}

/// Fold full-width ASCII (`U+FF01..=U+FF5E`) to ASCII (`U+0021..=U+007E`),
/// ideographic space (`U+3000`) to `' '`, and lowercase every character.
pub(crate) fn fold_search_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\u{FF01}'..='\u{FF5E}' => {
                let ascii = (ch as u32 - 0xFEE0) as u8 as char;
                out.push(ascii.to_ascii_lowercase());
            }
            '\u{3000}' => out.push(' '),
            _ => out.extend(ch.to_lowercase()),
        }
    }
    out
}

/// Parse an optional `GET /official-accounts` search string into folded
/// whitespace-separated AND terms. Keeps the existing list route lenient for
/// backwards compatibility: empty/whitespace-only input produces an empty term
/// list, tabs and newlines act as term separators, and long queries (such as
/// OpenClaw's 512-character `list` tool input) are accepted without 400 errors.
pub(crate) fn parse_list_search_terms(raw: Option<&str>) -> Vec<String> {
    let Some(raw) = raw else {
        return Vec::new();
    };
    fold_search_text(raw)
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

/// Parse an optional `GET /official-accounts/feed` `search` query into folded
/// whitespace-separated AND terms. When `Some`, rejects lengths above 256
/// bytes, control characters, and empty/whitespace-only queries with
/// `INVALID_REQUEST`.
pub(crate) fn parse_feed_search_terms(raw: Option<&str>) -> Result<Option<Vec<String>>> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    ensure!(
        raw.len() <= MAX_SEARCH_QUERY_BYTES && !raw.chars().any(char::is_control),
        codes::INVALID_REQUEST
    );
    let terms: Vec<String> = fold_search_text(raw)
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    ensure!(!terms.is_empty(), codes::INVALID_REQUEST);
    Ok(Some(terms))
}

/// Compute folded pinyin search keys (full pinyin and initials for nickname and
/// remark) for an Official Account, preferring server-supplied `contact.db`
/// columns and falling back to `pinyin` crate derivation when Hanzi is present
/// and the stored column is empty.
pub(crate) fn official_account_pinyin_keys(
    row: &OfficialAccountRow,
    pinyin: Option<&ContactPinyin>,
) -> Vec<String> {
    let nickname = row
        .nickname
        .as_deref()
        .or_else(|| pinyin.and_then(|p| p.nick_name.as_deref()));
    let remark = row
        .remark
        .as_deref()
        .or_else(|| pinyin.and_then(|p| p.remark.as_deref()));
    let mut keys = catalog_search::name_keys(
        nickname,
        pinyin.and_then(|p| p.quan_pin.as_deref()),
        pinyin.and_then(|p| p.pin_yin_initial.as_deref()),
    );
    keys.extend(catalog_search::name_keys(
        remark,
        pinyin.and_then(|p| p.remark_quan_pin.as_deref()),
        pinyin.and_then(|p| p.remark_pin_yin_initial.as_deref()),
    ));
    keys.into_iter().map(|key| fold_search_text(&key)).collect()
}

/// Pre-folded searchable text fields for one Official Account.
pub(crate) struct OaSearchFields {
    exact_id: Option<String>,
    fields: Vec<String>,
}

impl OaSearchFields {
    /// Fields consulted by `GET /official-accounts` text filtering: ID, display
    /// name, nickname, alias, signature, verification text, and pinyin keys.
    pub(crate) fn for_list(
        oa: &OfficialAccount,
        row: &OfficialAccountRow,
        pinyin: Option<&ContactPinyin>,
    ) -> Self {
        let mut fields: Vec<String> = [
            Some(oa.id.as_str()),
            Some(oa.display_name.as_str()),
            oa.nickname.as_deref(),
            oa.alias.as_deref(),
            oa.signature.as_deref(),
            oa.verify_info.as_deref(),
        ]
        .into_iter()
        .flatten()
        .map(fold_search_text)
        .collect();
        fields.extend(official_account_pinyin_keys(row, pinyin));
        Self {
            exact_id: None,
            fields,
        }
    }

    /// Fields consulted for the publisher portion of `GET /official-accounts/feed`
    /// text search: display name, nickname, alias, pinyin keys, and exact
    /// whole-ID equality on `oa.id` (so short substrings such as `"gh"` do not
    /// match every `gh_*` publisher's articles).
    pub(crate) fn for_feed(
        oa: &OfficialAccount,
        row: &OfficialAccountRow,
        pinyin: Option<&ContactPinyin>,
    ) -> Self {
        let mut fields: Vec<String> = [
            Some(oa.display_name.as_str()),
            oa.nickname.as_deref(),
            oa.alias.as_deref(),
        ]
        .into_iter()
        .flatten()
        .map(fold_search_text)
        .collect();
        fields.extend(official_account_pinyin_keys(row, pinyin));
        Self {
            exact_id: Some(fold_search_text(&oa.id)),
            fields,
        }
    }

    fn matches_term(&self, term: &str) -> bool {
        self.exact_id.as_deref() == Some(term)
            || self.fields.iter().any(|field| field.contains(term))
    }

    /// True when every folded term matches at least one field of this account.
    pub(crate) fn matches_all(&self, terms: &[String]) -> bool {
        terms.iter().all(|term| self.matches_term(term))
    }

    /// Return the subset of `terms` not already matched by this account's own
    /// fields/pinyin (so the article itself must satisfy them).
    pub(crate) fn unmatched_terms<'a>(&self, terms: &'a [String]) -> Vec<&'a str> {
        terms
            .iter()
            .filter(|term| !self.matches_term(term))
            .map(String::as_str)
            .collect()
    }
}

fn contains_xml_special(term: &str) -> bool {
    term.bytes()
        .any(|b| matches!(b, b'&' | b'<' | b'>' | b'"' | b'\''))
}

/// Fast Stage-1 raw-content pre-check over already-decompressed `message_content`
/// before paying for `<mmreader>` XML DOM parsing.
///
/// Bypasses the raw substring check (returning `true`) when every term already
/// matched the publishing Official Account, when any remaining term contains an
/// XML-special character (`& < > " '`), or when the raw content contains a
/// numeric character reference (`&#`).
pub(crate) fn raw_content_may_match(raw: &str, remaining_terms: &[&str]) -> bool {
    if !raw.contains("<mmreader") {
        return false;
    }
    if remaining_terms.is_empty()
        || remaining_terms
            .iter()
            .any(|term| contains_xml_special(term))
        || raw.contains("&#")
    {
        return true;
    }
    let folded = fold_search_text(raw);
    remaining_terms.iter().all(|term| folded.contains(*term))
}

fn article_matches_terms(article: &OfficialAccountArticleItem, terms: &[&str]) -> bool {
    if terms.is_empty() {
        return true;
    }
    let title = fold_search_text(&article.title);
    let digest = article.digest.as_deref().map(fold_search_text);
    let url = article.url.as_deref().map(fold_search_text);
    terms.iter().all(|term| {
        title.contains(*term)
            || digest.as_deref().is_some_and(|d| d.contains(*term))
            || url.as_deref().is_some_and(|u| u.contains(*term))
    })
}

/// Stage-2 filter over parsed `<mmreader>` articles: retain only articles that
/// satisfy every remaining search term (accounting for an optional XML publisher
/// display name), preserving each article's original zero-based `index`.
pub(crate) fn filter_matching_articles(
    articles: Vec<OfficialAccountArticleItem>,
    remaining_terms: &[&str],
    xml_account_name: Option<&str>,
) -> Vec<OfficialAccountArticleItem> {
    if remaining_terms.is_empty() {
        return articles;
    }
    let xml_name = xml_account_name.map(fold_search_text);
    let still_needed: Vec<&str> = remaining_terms
        .iter()
        .copied()
        .filter(|term| !xml_name.as_deref().is_some_and(|name| name.contains(*term)))
        .collect();
    if still_needed.is_empty() {
        return articles;
    }
    articles
        .into_iter()
        .filter(|article| article_matches_terms(article, &still_needed))
        .collect()
}

#[cfg(test)]
#[path = "official_account_search_tests.rs"]
mod tests;
