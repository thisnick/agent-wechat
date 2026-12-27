//! Contact lists and single contacts.
//!
//! A first page orders and filters everyone by their saved names alone
//! ([`ProfileReader::contact_catalog_entries`], one pass over the contact
//! table) and keeps the usernames as the view. Every page, first or continued,
//! then reads only its own rows ([`ProfileReader::contacts_by_usernames`]), so
//! walking a list costs one pass plus the rows delivered.
use super::{tombstone, CatalogQuery, View};
use crate::catalog_search::{catalog_search_terms, fold_search_text, name_keys};
use crate::contact_sort::contact_sort_key;
use crate::runtime::contact_labels::{parse_saved_label_ids, saved_label_names};
use crate::runtime::contact_requests::{add_contact_marks, contact_relation};
use crate::Core;
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use wechat_error::codes;
use wechat_profile::{
    Contact, ContactCatalogEntry, ContactCatalogQuery, ContactCatalogRelation, ProfileError,
    ProfileReader, SqlValue,
};

fn catalog_relation(relation: &str) -> ContactCatalogRelation {
    match relation {
        "friend" => ContactCatalogRelation::Friend,
        "non_contact" => ContactCatalogRelation::NonContact,
        "unknown" => ContactCatalogRelation::Unknown,
        _ => ContactCatalogRelation::All,
    }
}

fn contact_row(contact: &Contact, generation: &str) -> Value {
    let mut row = json!({
        "id": contact.username,
        "username": contact.username,
        "displayName": contact.label,
        "nickname": contact.nickname,
        "remark": contact.remark,
        "alias": contact.alias,
        "relation": contact_relation(contact),
        "version": generation,
    });
    add_contact_marks(&mut row, contact);
    row
}

/// Whether a saved row is a person in the contact list. The same rule as
/// [`ProfileReader::contacts`]: not a group, not deleted, and not someone
/// removed from the account's groups.
fn listed_contact(contact: &Contact) -> bool {
    let present = match contact.raw_fields.get("delete_flag") {
        None | Some(SqlValue::Null) => true,
        Some(SqlValue::Integer(value) | SqlValue::Real(value)) => value.parse() == Ok(0.0),
        Some(_) => false,
    };
    let removed = matches!(contact.local_type, Some(3 | 4))
        && matches!(
            contact.raw_fields.get("flag"),
            Some(SqlValue::Integer(flag)) if flag.parse::<i64>().is_ok_and(|flag| flag & 1 == 0)
        );
    !contact.is_group && present && !removed
}

/// Whether a row still belongs in a view opened with these filters. Anyone who
/// isn't a friend has no `blocked` and counts as not blocked.
fn row_matches(row: &Value, relation: &str, blocked: Option<bool>) -> bool {
    (relation == "all" || row["relation"] == relation)
        && blocked.is_none_or(|blocked| row["blocked"].as_bool().unwrap_or(false) == blocked)
}

/// The text search of a contact list: each term must match one of the names
/// the row shows, or the extra keys `catalog_search` describes.
struct ContactSearch {
    terms: Vec<String>,
    label_names: HashMap<u32, String>,
}

impl ContactSearch {
    fn new(search: Option<&str>, reader: &ProfileReader) -> Self {
        let terms = catalog_search_terms(search);
        let label_names = if terms.is_empty() {
            HashMap::new()
        } else {
            saved_label_names(reader)
                .into_iter()
                .map(|(id, name)| (id, fold_search_text(&name)))
                .collect()
        };
        Self { terms, label_names }
    }

    fn matches(&self, entry: &ContactCatalogEntry) -> bool {
        // The display name is one of these names.
        let shown: Vec<_> = [
            Some(entry.username.as_str()),
            entry.nick_name.as_deref(),
            entry.remark.as_deref(),
            entry.alias.as_deref(),
            entry.description.as_deref(),
        ]
        .into_iter()
        .flatten()
        .map(fold_search_text)
        .collect();
        let mut rest = self
            .terms
            .iter()
            .filter(|term| !shown.iter().any(|text| text.contains(term.as_str())))
            .peekable();
        if rest.peek().is_none() {
            return true;
        }
        let mut keys = name_keys(
            entry.nick_name.as_deref(),
            entry.quan_pin.as_deref(),
            entry.pin_yin_initial.as_deref(),
        );
        keys.extend(name_keys(
            entry.remark.as_deref(),
            entry.remark_quan_pin.as_deref(),
            entry.remark_pin_yin_initial.as_deref(),
        ));
        let labels = parse_saved_label_ids(entry.label_list.as_deref().unwrap_or_default());
        keys.extend(
            labels
                .iter()
                .filter_map(|id| self.label_names.get(id).cloned()),
        );
        rest.all(|term| keys.iter().any(|key| key.contains(term.as_str())))
    }
}

/// The contact rows of these groups, for their saved names and pinyin. Empty
/// when the contact table can't be read: groups are still listed by the names
/// their own table gives.
pub(crate) fn saved_groups(
    reader: &ProfileReader,
    groups: &[String],
) -> Result<BTreeMap<String, Contact>> {
    let mut saved = BTreeMap::new();
    for chunk in groups.chunks(200) {
        match reader.contacts_by_usernames(chunk) {
            Ok(contacts) => saved.extend(contacts),
            Err(
                ProfileError::UnsupportedSchema(_)
                | ProfileError::KeyUnavailable(_)
                | ProfileError::KeyMismatch(_),
            ) => return Ok(BTreeMap::new()),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(saved)
}

impl Core {
    /// One contact, as a contact list shows it.
    pub(super) fn contact_catalog_item(&self, account: &str, id: &str) -> Result<Value> {
        let reader = self.profile_reader_owned(account)?;
        let contact = match reader.contact(id) {
            Ok(contact) if listed_contact(&contact) => contact,
            Ok(_) | Err(ProfileError::NotCached | ProfileError::InvalidQuery) => {
                bail!(codes::NOT_FOUND)
            }
            Err(error) => return Err(error.into()),
        };
        let mut item = contact_row(&contact, reader.generation());
        self.add_contact_fields(
            account,
            &reader,
            std::slice::from_mut(&mut item),
            &BTreeMap::from([(contact.username.clone(), contact)]),
        )?;
        Ok(item)
    }

    /// One page of a contact list, from a new view or the one `q.cursor`
    /// continues.
    pub(super) fn contact_catalog_page(
        &self,
        account: &str,
        q: &CatalogQuery,
        relation: &str,
        query: &str,
        limit: usize,
    ) -> Result<Value> {
        let (reader, open) = if let Some(cursor) = &q.cursor {
            let open = self.pagination_continuation(account, query, cursor)?;
            (self.profile_reader_owned(account)?, open)
        } else {
            let reader = self.profile_reader_owned(account)?;
            let view = View {
                ids: contact_order(&reader, q, relation)?,
                metadata: json!({
                    "sourceGeneration": reader.generation(),
                    "coverage": reader.coverage(),
                }),
                message_threads: BTreeMap::new(),
            };
            (reader, self.start_view(account, query, view, limit)?)
        };
        let end = open.start.saturating_add(limit).min(open.view.ids.len());
        let ids = &open.view.ids[open.start..end];
        let saved = reader.contacts_by_usernames(ids)?;
        // The view keeps its members and order. A row changed since then shows
        // its current values, or a tombstone once it no longer belongs.
        let mut items: Vec<_> = ids
            .iter()
            .map(|id| {
                saved
                    .get(id)
                    .filter(|contact| listed_contact(contact))
                    .map(|contact| contact_row(contact, reader.generation()))
                    .filter(|row| row_matches(row, relation, q.blocked))
                    .unwrap_or_else(|| tombstone(id, &open.view.metadata))
            })
            .collect();
        self.add_contact_fields(account, &reader, &mut items, &saved)?;
        self.view_page(account, query, open, items, end)
    }

    fn add_contact_fields(
        &self,
        account: &str,
        reader: &ProfileReader,
        items: &mut [Value],
        saved: &BTreeMap<String, Contact>,
    ) -> Result<()> {
        let own = self.profile_username(account)?;
        self.classify_peers(account, items, reader)?;
        self.annotate_contacts(account, own.as_deref(), reader, items, saved)
    }
}

/// The usernames of everyone matching `q`, in list order.
fn contact_order(reader: &ProfileReader, q: &CatalogQuery, relation: &str) -> Result<Vec<String>> {
    // Contacts have no chat kind, so a kind filter matches none of them.
    if q.thread_kind.is_some() {
        return Ok(Vec::new());
    }
    let search = ContactSearch::new(q.search.as_deref(), reader);
    let entries = reader
        .contact_catalog_entries(&ContactCatalogQuery {
            relation: catalog_relation(relation),
            blocked: q.blocked,
            search_fields: !search.terms.is_empty(),
        })
        .map_err(|error| match error {
            ProfileError::ResourceLimit => anyhow!(codes::PAGINATION_CAPACITY_EXCEEDED),
            error => error.into(),
        })?;
    let mut keyed: Vec<_> = entries
        .into_iter()
        .filter(|entry| search.matches(entry))
        .map(|entry| {
            let key = contact_sort_key(
                &entry.username,
                (entry.remark.as_deref(), entry.remark_quan_pin.as_deref()),
                (entry.nick_name.as_deref(), entry.quan_pin.as_deref()),
            );
            (key, entry.username)
        })
        .collect();
    keyed.sort_unstable();
    let mut seen = BTreeSet::new();
    keyed.retain(|(_, username)| seen.insert(username.clone()));
    Ok(keyed.into_iter().map(|(_, username)| username).collect())
}

#[cfg(test)]
#[path = "contact_pages_tests.rs"]
mod tests;
