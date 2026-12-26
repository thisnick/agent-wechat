//! Text search over catalog rows: contacts, groups, members, threads and messages.
//!
//! Each whitespace-separated term must match one of the row's own fields
//! ([`CATALOG_SEARCH_FIELDS`]) or one of its extra search keys. Contacts and
//! groups also match what the official client's search does (#1055), read from
//! `contact.db` only while a search runs:
//!
//! - The pinyin of the nickname and remark, from the server-supplied
//!   `quan_pin`, `pin_yin_initial`, `remark_quan_pin` and
//!   `remark_pin_yin_initial` columns, ignoring case and spaces, so `hg` and
//!   `haogang` both find 昊罡. A name whose column is empty gets that form
//!   derived with the `pinyin` crate, the way contact sorting does.
//! - For contacts, the names of the contact's labels and its `description`.
//! - For groups, the group's nickname and remark themselves, since the row's
//!   display name shows only one of them.
//!
//! Nothing is written: no index, no profile change, no sidecar copy.
use crate::contact_sort::{derived_pinyin, non_empty, raw_text};
use crate::runtime::contact_labels::{saved_label_ids, saved_label_names};
use anyhow::{bail, Result};
use pinyin::ToPinyin;
use serde_json::Value;
use std::collections::HashMap;
use wechat_profile::{ListQuery, ProfileReader};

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

/// Extra lowercase search keys by row ID, for rows whose searchable text is
/// not in the returned row itself.
pub(crate) type SearchKeys = HashMap<String, Vec<String>>;

/// Fold full-width ASCII (`U+FF01..=U+FF5E` -> `U+0021..=U+007E`) and
/// ideographic spaces (`U+3000` -> `' '`) alongside Unicode lowercasing so
/// Chinese/mixed-width queries such as `"ＰＤＦ"` or `"１２３"` match ASCII
/// text and vice versa.
pub(crate) fn fold_search_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        let mapped = match ch {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch),
            '\u{3000}' => ' ',
            other => other,
        };
        for lower in mapped.to_lowercase() {
            out.push(lower);
        }
    }
    out
}

/// Split a user query into folded, lowercased terms. Whitespace-separated
/// terms (including full-width spaces) are combined with AND semantics, so a
/// nickname and a WeChat ID can be supplied together (for example
/// `"Mira wxid_example"`). An empty query matches all.
pub(crate) fn catalog_search_terms(search: Option<&str>) -> Vec<String> {
    search
        .map(|s| {
            s.split_whitespace()
                .map(fold_search_text)
                .filter(|t| !t.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// True when every term is a case- and width-insensitive substring of at least
/// one searchable field or extra key. Single-term queries match any field;
/// multiple terms may match different fields.
pub(crate) fn catalog_item_matches(item: &Value, extra: &[String], terms: &[String]) -> bool {
    terms.is_empty()
        || terms.iter().all(|term| {
            CATALOG_SEARCH_FIELDS.iter().any(|key| {
                item[*key]
                    .as_str()
                    .is_some_and(|v| fold_search_text(v).contains(term.as_str()))
            }) || extra.iter().any(|key| key.contains(term.as_str()))
        })
}

/// Read the extra search keys a first page of `kind` needs. Empty unless this
/// is a contacts or groups search: a continuation reuses the saved view, and
/// a listing without search reads nothing more.
pub(crate) fn search_keys(
    kind: &str,
    search: Option<&str>,
    continuation: bool,
    reader: &ProfileReader,
) -> Result<SearchKeys> {
    if continuation || catalog_search_terms(search).is_empty() {
        return Ok(SearchKeys::new());
    }
    match kind {
        "contacts" => contact_search_keys(reader),
        "groups" => group_search_keys(reader),
        _ => Ok(SearchKeys::new()),
    }
}

fn contact_search_keys(reader: &ProfileReader) -> Result<SearchKeys> {
    let label_names: HashMap<u32, String> = saved_label_names(reader)
        .into_iter()
        .map(|(id, name)| (id, fold_search_text(&name)))
        .collect();
    let mut keys = SearchKeys::new();
    let mut cursor = None;
    loop {
        let page = reader.contacts(&ListQuery {
            limit: Some(200),
            cursor: cursor.clone(),
            search: None,
        })?;
        for contact in page.items.iter().filter(|c| !c.is_group) {
            let fields = &contact.raw_fields;
            let mut own = name_keys(
                contact.nickname.as_deref(),
                raw_text(fields, "quan_pin"),
                raw_text(fields, "pin_yin_initial"),
            );
            own.extend(name_keys(
                contact.remark.as_deref(),
                raw_text(fields, "remark_quan_pin"),
                raw_text(fields, "remark_pin_yin_initial"),
            ));
            own.extend(non_empty(raw_text(fields, "description")).map(fold_search_text));
            let ids = saved_label_ids(contact);
            own.extend(ids.iter().filter_map(|id| label_names.get(id)).cloned());
            if !own.is_empty() {
                keys.insert(contact.username.clone(), own);
            }
        }
        match page.next_cursor {
            Some(next) if cursor.as_ref() != Some(&next) => cursor = Some(next),
            Some(_) => bail!("invalid profile continuation"),
            None => return Ok(keys),
        }
    }
}

fn group_search_keys(reader: &ProfileReader) -> Result<SearchKeys> {
    Ok(reader
        .contact_pinyin()?
        .into_iter()
        .filter(|(username, _)| username.ends_with("@chatroom"))
        .filter_map(|(username, row)| {
            let mut own = name_keys(
                row.nick_name.as_deref(),
                row.quan_pin.as_deref(),
                row.pin_yin_initial.as_deref(),
            );
            own.extend(name_keys(
                row.remark.as_deref(),
                row.remark_quan_pin.as_deref(),
                row.remark_pin_yin_initial.as_deref(),
            ));
            own.extend(non_empty(row.nick_name.as_deref()).map(fold_search_text));
            own.extend(non_empty(row.remark.as_deref()).map(fold_search_text));
            (!own.is_empty()).then_some((username, own))
        })
        .collect())
}

/// The pinyin keys of one name: the stored full pinyin and initials, each
/// lowercased without spaces, or derived from the name when its column is
/// empty and the name has Hanzi. A name without Hanzi derives nothing: its
/// own text already matches, and joined words would match across spaces.
/// Derivation takes each character's most common reading only.
pub(crate) fn name_keys(
    name: Option<&str>,
    full: Option<&str>,
    initials: Option<&str>,
) -> Vec<String> {
    let Some(name) = non_empty(name) else {
        return Vec::new();
    };
    let derive = name.chars().any(|ch| ch.to_pinyin().is_some());
    let (full, initials) = match (non_empty(full), non_empty(initials)) {
        (Some(full), Some(initials)) => (pinyin_key(full), pinyin_key(initials)),
        (full, initials) if !derive => (
            full.map(pinyin_key).unwrap_or_default(),
            initials.map(pinyin_key).unwrap_or_default(),
        ),
        (full, initials) => {
            let (derived_full, derived_initials) = derived_pinyin(name);
            (
                full.map_or(derived_full, pinyin_key),
                initials.map_or(derived_initials, pinyin_key),
            )
        }
    };
    [full, initials]
        .into_iter()
        .filter(|key| !key.is_empty())
        .collect()
}

fn pinyin_key(value: &str) -> String {
    fold_search_text(value)
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect()
}

#[cfg(test)]
#[path = "catalog_search_tests.rs"]
mod tests;
