//! Contact labels as the official Linux 4.1.13.26 client stores them.
//!
//! `contact.db` `contact_label(label_id_, label_name_, sort_order_)` holds the
//! account's labels. The official client rewrites the whole table from each
//! list reply (CGI 639), with `sort_order_` = position in that reply. A
//! contact's own label IDs live in `contact.extra_buffer` protobuf field 30,
//! a comma-separated decimal string copied verbatim from ModContact field 61.
//! Lab observation: the string may carry empty segments such as `",1"`.
use crate::projection::{apply_row, identity, ownership, proto_chunks, var_out};
use crate::writer::{find_database, open_write};
use crate::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use rusqlite::params;
use serde::Serialize;

/// `extra_buffer` field that holds a contact's label ID list.
const LABEL_LIST_FIELD: u64 = 30;
const MAX_LABELS: usize = 4096;
const MAX_LABEL_NAME_BYTES: usize = 1024;
const MAX_LABEL_LIST_BYTES: usize = 64 * 1024;

/// One row of the official `contact_label` table.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct ProfileContactLabel {
    /// Server-assigned label ID (`label_id_`).
    pub id: u32,
    /// Label name (`label_name_`).
    pub name: String,
    /// Position in the last list reply (`sort_order_`).
    pub sort_order: i64,
}

impl ProfileReader {
    /// Read the account's labels in `sort_order_` order. A profile without
    /// `contact.db` has none. No network access.
    pub fn contact_labels(&self) -> Result<Vec<ProfileContactLabel>> {
        let databases: Vec<_> = self
            .inventory()
            .iter()
            .filter(|d| d.relative_path.rsplit('/').next() == Some("contact.db"))
            .collect();
        if databases.is_empty() {
            return Ok(vec![]);
        }
        if databases.len() != 1 {
            return Err(ProfileError::UnsupportedSchema("contact.db".into()));
        }
        let db = self.snapshot.open(&databases[0].relative_path)?;
        crate::known_tables::check_known_table(&db, "contact_label")?;
        let mut query = db.prepare(
            "SELECT label_id_,label_name_,sort_order_ FROM contact_label \
             ORDER BY sort_order_,label_id_ LIMIT ?1",
        )?;
        let rows = query
            .query_map([MAX_LABELS as i64 + 1], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        if rows.len() > MAX_LABELS {
            return Err(ProfileError::ResourceLimit);
        }
        rows.into_iter()
            .map(|(id, name, sort_order)| {
                Ok(ProfileContactLabel {
                    id: u32::try_from(id).map_err(|_| ProfileError::InvalidMetadata)?,
                    name: name.unwrap_or_default(),
                    sort_order: sort_order.unwrap_or_default(),
                })
            })
            .collect()
    }
}

/// Replace the whole `contact_label` table with `labels` (ID, name) in the
/// given order, as the official client does after a list reply. Unlike the
/// official client's two commits (empty, then insert), this is one
/// transaction, so a reader never sees an empty table in between. Returns
/// whether anything changed.
pub fn replace_contact_labels(
    location: &ProfileLocation,
    keys: &KeyFile,
    labels: &[(u32, String)],
    options: &WriteOptions,
) -> Result<bool> {
    ownership(location, keys, options)?;
    if labels.len() > MAX_LABELS {
        return Err(ProfileError::ResourceLimit);
    }
    let mut seen = std::collections::HashSet::new();
    for (id, name) in labels {
        if *id == 0 || name.len() > MAX_LABEL_NAME_BYTES || !seen.insert(*id) {
            return Err(ProfileError::InvalidMetadata);
        }
    }
    let database = find_database(location, "contact.db")?;
    let mut connection = open_write(location, &database, keys, options.allow_plaintext)?;
    crate::known_tables::check_known_table(&connection, "contact_label")?;
    let transaction = connection.transaction()?;
    let current = transaction
        .prepare("SELECT label_id_,label_name_,sort_order_ FROM contact_label ORDER BY sort_order_,label_id_")?
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<i64>>(2)?,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let wanted: Vec<_> = labels
        .iter()
        .enumerate()
        .map(|(index, (id, name))| (i64::from(*id), Some(name.clone()), Some(index as i64)))
        .collect();
    if current == wanted {
        return Ok(false);
    }
    transaction.execute("DELETE FROM contact_label", [])?;
    for (id, name, sort_order) in &wanted {
        transaction.execute(
            "INSERT INTO contact_label(label_id_,label_name_,sort_order_) VALUES(?1,?2,?3)",
            params![id, name, sort_order],
        )?;
    }
    transaction.commit()?;
    Ok(true)
}

/// Read a contact's label ID list from its `extra_buffer` field 30,
/// verbatim. `None` when the row has no extra buffer or no field 30.
pub fn contact_label_list(contact: &Contact) -> Result<Option<String>> {
    let extra = match contact.raw_fields.get("extra_buffer") {
        None | Some(SqlValue::Null) => return Ok(None),
        Some(SqlValue::Blob(value) | SqlValue::TextBytes(value)) => STANDARD
            .decode(value)
            .map_err(|_| ProfileError::InvalidMetadata)?,
        Some(SqlValue::Text(value)) => value.as_bytes().to_vec(),
        Some(_) => return Err(ProfileError::InvalidMetadata),
    };
    label_list_in(&extra)
}

fn label_list_in(extra: &[u8]) -> Result<Option<String>> {
    let mut found = None;
    for chunk in proto_chunks(extra)? {
        if chunk.field != LABEL_LIST_FIELD {
            continue;
        }
        if chunk.wire != 2 || found.is_some() {
            return Err(ProfileError::InvalidMetadata);
        }
        let text = std::str::from_utf8(chunk.value).map_err(|_| ProfileError::InvalidMetadata)?;
        found = Some(text.to_owned());
    }
    Ok(found)
}

/// Return `extra` with field 30 set to `list`, keeping every other field
/// byte for byte and placing field 30 before the first higher-numbered field.
fn with_label_list(extra: &[u8], list: &str) -> Result<Vec<u8>> {
    let mut field = Vec::new();
    var_out(LABEL_LIST_FIELD << 3 | 2, &mut field);
    var_out(list.len() as u64, &mut field);
    field.extend_from_slice(list.as_bytes());
    let mut output = Vec::with_capacity(extra.len() + field.len());
    let mut placed = false;
    for chunk in proto_chunks(extra)? {
        if chunk.field == LABEL_LIST_FIELD {
            if chunk.wire != 2 {
                return Err(ProfileError::InvalidMetadata);
            }
            continue;
        }
        if !placed && chunk.field > LABEL_LIST_FIELD {
            output.extend_from_slice(&field);
            placed = true;
        }
        output.extend_from_slice(chunk.raw);
    }
    if !placed {
        output.extend_from_slice(&field);
    }
    if output.len() > 1024 * 1024 {
        return Err(ProfileError::ResourceLimit);
    }
    Ok(output)
}

/// Save a ModContact's label ID list (field 61) into the existing contact
/// row's `extra_buffer` field 30, verbatim. Returns `None` when the profile
/// has no row for `username`; this never creates a contact.
pub fn apply_contact_label_list(
    location: &ProfileLocation,
    keys: &KeyFile,
    username: &str,
    list: &str,
    options: &WriteOptions,
) -> Result<Option<AppliedContact>> {
    ownership(location, keys, options)?;
    identity(username)?;
    if list.len() > MAX_LABEL_LIST_BYTES || list.chars().any(char::is_control) {
        return Err(ProfileError::InvalidMetadata);
    }
    let database = find_database(location, "contact.db")?;
    let mut connection = open_write(location, &database, keys, options.allow_plaintext)?;
    let transaction = connection.transaction()?;
    crate::known_tables::check_known_table(&transaction, "contact")?;
    let rows = transaction
        .prepare("SELECT id,extra_buffer FROM contact WHERE username=?1 LIMIT 2")?
        .query_map([username], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, Option<Vec<u8>>>(1)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let (id, extra) = match rows.as_slice() {
        [] => return Ok(None),
        [row] => row.clone(),
        _ => return Err(ProfileError::InvalidMetadata),
    };
    let extra = extra.unwrap_or_default();
    // No labels, and none saved: nothing to change. This leaves rows without
    // a field 30 as they are instead of adding an empty one.
    if list.is_empty() && label_list_in(&extra)?.unwrap_or_default().is_empty() {
        transaction.commit()?;
        return Ok(Some(AppliedContact {
            local_id: id,
            changed: false,
        }));
    }
    let updated = with_label_list(&extra, list)?;
    let changed = updated != extra
        && apply_row(
            &transaction,
            "contact",
            "id",
            SqlValue::Integer(id.to_string()),
            &[(
                "extra_buffer".into(),
                SqlValue::Blob(STANDARD.encode(&updated)),
            )]
            .into_iter()
            .collect(),
            true,
        )?;
    transaction.commit()?;
    Ok(Some(AppliedContact {
        local_id: id,
        changed,
    }))
}

#[cfg(test)]
#[path = "contact_labels_tests.rs"]
mod tests;
