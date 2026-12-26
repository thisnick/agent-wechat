//! Shared text normalization, query validation, XML pre-check and contact/pinyin
//! name resolution for strictly local text search (Favorites and Moments).
//!
//! Nothing is written: no index, no profile mutation, no sidecar copy.
use crate::catalog_search::name_keys;
use crate::contact_sort::non_empty;
use anyhow::{ensure, Result};
use std::collections::HashSet;
use wechat_error::ErrorCode;
use wechat_profile::ProfileReader;

/// Maximum UTF-8 byte length accepted for a `search` query parameter.
pub(crate) const MAX_SEARCH_BYTES: usize = 256;

/// Normalize text for substring matching: fold full-width ASCII
/// (`U+FF01..=U+FF5E` -> `U+0021..=U+007E`) and ideographic space
/// (`U+3000` -> `' '`), then lowercase Unicode via [`str::to_lowercase`].
pub(crate) fn normalize_text(text: &str) -> String {
    if !text
        .chars()
        .any(|ch| matches!(ch, '\u{FF01}'..='\u{FF5E}' | '\u{3000}'))
    {
        return text.to_lowercase();
    }
    let folded: String = text
        .chars()
        .map(|ch| match ch {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch),
            '\u{3000}' => ' ',
            other => other,
        })
        .collect();
    folded.to_lowercase()
}

/// Validate a raw `search` query parameter and split it on whitespace into
/// normalized AND-terms. Rejects inputs over [`MAX_SEARCH_BYTES`], control
/// characters other than space/tab, and empty or whitespace-only queries
/// with `code`.
pub(crate) fn parse_search_terms(raw: &str, code: ErrorCode) -> Result<Vec<String>> {
    ensure!(raw.len() <= MAX_SEARCH_BYTES, code);
    ensure!(!raw.chars().any(|ch| ch.is_control() && ch != '\t'), code);
    let normalized = normalize_text(raw);
    let mut terms = Vec::new();
    for term in normalized.split_whitespace() {
        if !terms.iter().any(|existing: &String| existing == term) {
            terms.push(term.to_owned());
        }
    }
    ensure!(!terms.is_empty(), code);
    Ok(terms)
}

/// True when `term` contains an XML-special character (`&`, `<`, `>`, `"`, `'`)
/// whose serialized form in raw XML may be entity-escaped (`&amp;`, etc.).
pub(crate) fn term_has_xml_special(term: &str) -> bool {
    term.bytes()
        .any(|b| matches!(b, b'&' | b'<' | b'>' | b'"' | b'\''))
}

/// True when `raw_xml` has adjacent CDATA boundaries or CDATA embedded inside
/// sibling text (such as `foo<![CDATA[bar]]>` or `]]><![CDATA[`), where
/// `roxmltree` merges adjacent text/CDATA segments that do not appear
/// contiguously in the raw XML string. Ordinary `<tag><![CDATA[...]]></tag>`
/// elements return `false` so the fast raw pre-check still applies.
fn has_split_cdata(raw_xml: &str) -> bool {
    let bytes = raw_xml.as_bytes();
    let mut offset = 0;
    while let Some(rel) = raw_xml[offset..].find("<![CDATA[") {
        let start = offset + rel;
        if start > 0 && bytes[start - 1] != b'>' {
            return true;
        }
        let body_start = start + "<![CDATA[".len();
        let Some(end_rel) = raw_xml[body_start..].find("]]>") else {
            return true;
        };
        let end = body_start + end_rel + "]]>".len();
        if end < bytes.len() && bytes[end] != b'<' {
            return true;
        }
        if raw_xml[end..].starts_with("<![CDATA[") {
            return true;
        }
        offset = end;
    }
    false
}

/// True when `term` can be affected by `public_article` URL normalization
/// (`http://` upgraded to `https://`, private query parameters stripped, or
/// query percent-encoding canonicalized by `url::Url`).
fn term_sensitive_to_article_url_normalization(term: &str) -> bool {
    "https://".contains(term)
        || term.contains("https")
        || term.contains("s://")
        || term.contains('?')
        || term.contains('+')
        || term.contains('%')
}

/// Fast normalized raw-UTF8 pre-check over raw XML content before invoking
/// `roxmltree`. Falls through to Stage 2 whenever raw XML contains numeric
/// character references (`&#`), XML comments (`<!--`), split CDATA sections,
/// XML-special characters in a query term, or `mp.weixin.qq.com` URLs whose
/// normalized form can differ from the raw XML string.
pub(crate) fn raw_xml_precheck_passes(raw_xml: &str, remaining_terms: &[&str]) -> bool {
    if raw_xml.contains("&#") || raw_xml.contains("<!--") || has_split_cdata(raw_xml) {
        return true;
    }
    let non_special: Vec<&str> = remaining_terms
        .iter()
        .copied()
        .filter(|term| !term_has_xml_special(term))
        .collect();
    if non_special.is_empty() {
        return true;
    }
    let normalized = normalize_text(raw_xml);
    let has_article_url = normalized.contains("mp.weixin.qq.com");
    if has_article_url && normalized.contains('%') {
        return true;
    }
    non_special
        .iter()
        .filter(|term| !(has_article_url && term_sensitive_to_article_url_normalization(term)))
        .all(|term| normalized.contains(term))
}

/// Pre-resolved `contact.db` matches per search term, mapping each term index
/// to the set of usernames whose display nickname, remark, alias, or pinyin
/// (`quan_pin`, `pin_yin_initial`, `remark_quan_pin`,
/// `remark_pin_yin_initial` with `pinyin` fallback) contains that term.
/// Raw usernames themselves match only on exact whole-ID equality so common
/// words such as `"chat"`, `"room"`, `"wx"`, or `"id"` do not falsely match
/// `...@chatroom` or `wxid_...` identifiers.
pub(crate) struct ContactTermMatches {
    by_term: Vec<HashSet<String>>,
}

impl ContactTermMatches {
    /// Scan `contact.db` once for this search request and pre-compute which
    /// usernames match each search term. Missing `contact.db` yields empty sets.
    pub(crate) fn build(reader: &ProfileReader, terms: &[String]) -> Result<Self> {
        let mut by_term: Vec<HashSet<String>> = (0..terms.len()).map(|_| HashSet::new()).collect();
        let pinyin_rows = reader.contact_pinyin()?;
        let aliases = reader.contact_aliases()?;
        let mut keys = Vec::with_capacity(8);
        for (username, row) in &pinyin_rows {
            keys.clear();
            if let Some(nick) = non_empty(row.nick_name.as_deref()) {
                keys.push(normalize_text(nick));
            }
            if let Some(remark) = non_empty(row.remark.as_deref()) {
                keys.push(normalize_text(remark));
            }
            if let Some(alias) = aliases.get(username).and_then(|v| non_empty(Some(v))) {
                keys.push(normalize_text(alias));
            }
            for key in name_keys(
                row.nick_name.as_deref(),
                row.quan_pin.as_deref(),
                row.pin_yin_initial.as_deref(),
            ) {
                keys.push(normalize_text(&key));
            }
            for key in name_keys(
                row.remark.as_deref(),
                row.remark_quan_pin.as_deref(),
                row.remark_pin_yin_initial.as_deref(),
            ) {
                keys.push(normalize_text(&key));
            }
            record_matching_terms(username, &keys, terms, &mut by_term);
        }
        // Cover any alias row whose username was absent from `contact_pinyin`.
        for (username, alias) in &aliases {
            if pinyin_rows.contains_key(username) {
                continue;
            }
            keys.clear();
            if let Some(alias) = non_empty(Some(alias)) {
                keys.push(normalize_text(alias));
            }
            record_matching_terms(username, &keys, terms, &mut by_term);
        }
        Ok(Self { by_term })
    }

    /// True when `username` matches term `term_idx` via its `contact.db`
    /// profile/pinyin, or equals `term` as a whole normalized username.
    pub(crate) fn matches_user(&self, term_idx: usize, term: &str, username: &str) -> bool {
        if username.is_empty() {
            return false;
        }
        self.by_term
            .get(term_idx)
            .is_some_and(|set| set.contains(username))
            || normalize_text(username) == term
    }
}

fn record_matching_terms(
    username: &str,
    keys: &[String],
    terms: &[String],
    by_term: &mut [HashSet<String>],
) {
    for (idx, term) in terms.iter().enumerate() {
        if keys.iter().any(|key| key.contains(term.as_str())) {
            by_term[idx].insert(username.to_owned());
        }
    }
}

/// True when every term in `remaining` is a substring of at least one
/// normalized field in `fields`.
pub(crate) fn all_terms_match_fields(remaining: &[&str], fields: &[String]) -> bool {
    remaining
        .iter()
        .all(|term| fields.iter().any(|field| field.contains(term)))
}

/// Append a normalized non-empty optional string to `fields`.
pub(crate) fn push_opt_field(fields: &mut Vec<String>, value: Option<&str>) {
    if let Some(value) = value {
        if !value.is_empty() {
            fields.push(normalize_text(value));
        }
    }
}

#[cfg(test)]
#[path = "search_text_tests.rs"]
mod tests;
