//! Repair of compressed message fields that older versions wrote without their
//! content size. The daemon reads them, but WCDB fails a query that meets one,
//! so the official client shows no message from there back.
use crate::{
    compression::{compress, decompress, lacks_size, COMPRESSIBLE},
    projection::ownership,
    reader::shard,
    schema::{message_table, quote_identifier},
    writer::{exact_columns, open_write, MESSAGE_COLUMNS},
    *,
};
use rusqlite::{params, types::ValueRef, Connection, TransactionBehavior};
use std::fs;

/// What one pass reads and saves at most, so it holds the profile briefly. A
/// table counts as one row, because opening it costs about as much.
const ROWS_READ: usize = 5_000;
const FIELDS_SAVED: usize = 500;
const BYTES_SAVED: usize = 8 * 1024 * 1024;

/// Local IDs start at 1.
const BEFORE_FIRST: i64 = 0;

/// Where the next pass of [`repair_compressed_fields`] continues.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompressedFieldPosition {
    database: String,
    /// The table to read next; empty for the database's first one.
    table: String,
    /// The last row read in `table`, or `BEFORE_FIRST`.
    local_id: i64,
}

/// What one pass of [`repair_compressed_fields`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompressedFieldRepair {
    /// Fields saved again with their content size.
    pub repaired: usize,
    /// Fields without a size that were left alone, because their content
    /// can't be read or is over the size limit.
    pub unreadable: usize,
    /// Message tables left alone, because their layout isn't known.
    pub unknown_tables: usize,
    /// Where to continue, or `None` when every message table was read.
    pub next: Option<CompressedFieldPosition>,
}

/// A field to save again, and its place in [`COMPRESSIBLE`].
struct Repair {
    local_id: i64,
    field: usize,
    old: Vec<u8>,
    new: Vec<u8>,
}

/// Save compressed message fields that lack their content size again with it,
/// for a bounded number of rows from `from` on.
///
/// Changes only `message_content` and `source` of `Msg_*` rows in the
/// `message_*.db` and `biz_message_*.db` databases, and only from one encoding
/// of a content to another: each new value is decompressed and compared with
/// the old content first, and saved only if the row still holds the old value.
/// Each pass saves in one transaction. Start with `None`; an interrupted repair
/// can start again and skips what is done.
pub fn repair_compressed_fields(
    location: &ProfileLocation,
    keys: &KeyFile,
    from: Option<&CompressedFieldPosition>,
    options: &WriteOptions,
) -> Result<CompressedFieldRepair> {
    ownership(location, keys, options)?;
    let mut pass = CompressedFieldRepair::default();
    let mut databases = message_databases(location)?;
    if let Some(from) = from {
        databases.retain(|name| *name >= from.database);
    }
    let Some(database) = databases.first() else {
        return Ok(pass);
    };
    let mut messages = open_write(location, database, keys, options.allow_plaintext)?;
    let from = from.filter(|position| position.database == *database);
    pass.next = repair_database(&mut messages, database, from, &mut pass)?.or_else(|| {
        let database = databases.get(1)?.clone();
        Some(CompressedFieldPosition {
            database,
            table: String::new(),
            local_id: BEFORE_FIRST,
        })
    });
    Ok(pass)
}

/// The profile's message databases, in order.
fn message_databases(location: &ProfileLocation) -> Result<Vec<String>> {
    let entries = match fs::read_dir(location.storage.join("message")) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut found = Vec::new();
    for entry in entries {
        if let Some(name) = entry?.file_name().to_str().filter(|name| shard(name)) {
            found.push(format!("message/{name}"));
        }
    }
    found.sort();
    Ok(found)
}

/// What the pass may still read and save.
struct Budget {
    rows: usize,
    fields: usize,
    bytes: usize,
}
impl Budget {
    fn spent(&self) -> bool {
        self.rows == 0 || self.fields == 0 || self.bytes == 0
    }
}

/// Repair rows of one database from `from` on, until the pass reaches a limit.
/// Returns where to continue, or `None` at the end of the database.
fn repair_database(
    messages: &mut Connection,
    database: &str,
    from: Option<&CompressedFieldPosition>,
    pass: &mut CompressedFieldRepair,
) -> Result<Option<CompressedFieldPosition>> {
    let mut budget = Budget {
        rows: ROWS_READ,
        fields: FIELDS_SAVED,
        bytes: BYTES_SAVED,
    };
    let mut found = Vec::new();
    let mut after = from.map_or(BEFORE_FIRST, |position| position.local_id);
    let mut table = match from {
        Some(position) if !position.table.is_empty() => Some(position.table.clone()),
        _ => next_table(messages, "")?,
    };
    while let Some(name) = table.take() {
        if budget.spent() {
            table = Some(name);
            break;
        }
        budget.rows -= 1;
        let end = match exact_columns(messages, database, &name, MESSAGE_COLUMNS) {
            Ok(_) => {
                let mut repairs = Vec::new();
                let end = read_table(messages, &name, after, &mut budget, &mut repairs, pass)?;
                found.push((name.clone(), repairs));
                end
            }
            Err(ProfileError::UnsupportedSchema(_)) => {
                pass.unknown_tables += 1;
                None
            }
            Err(error) => return Err(error),
        };
        after = end.unwrap_or(BEFORE_FIRST);
        table = match end {
            Some(_) => Some(name),
            None => next_table(messages, &name)?,
        };
    }
    save(messages, &found, pass)?;
    Ok(table.map(|table| CompressedFieldPosition {
        database: database.into(),
        table,
        local_id: after,
    }))
}

/// The first message table after `table`, by name.
fn next_table(messages: &Connection, table: &str) -> Result<Option<String>> {
    let mut statement = messages.prepare(
        "SELECT name FROM sqlite_master WHERE type='table' AND name>?1 AND name LIKE 'Msg_%' \
         ORDER BY name",
    )?;
    let mut names = statement.query([table])?;
    while let Some(row) = names.next()? {
        let name: String = row.get(0)?;
        if message_table(&name) {
            return Ok(Some(name));
        }
    }
    Ok(None)
}

/// Collect the repairs of `table`'s rows after `after`. Returns the last row
/// read when the budget ended first, or `None` at the end of the table.
fn read_table(
    messages: &Connection,
    table: &str,
    after: i64,
    budget: &mut Budget,
    repairs: &mut Vec<Repair>,
    pass: &mut CompressedFieldRepair,
) -> Result<Option<i64>> {
    let fields = COMPRESSIBLE.map(|(column, flag)| {
        let (column, flag) = (quote_identifier(column), quote_identifier(flag));
        format!("CASE WHEN {flag}=4 THEN {column} END")
    });
    let mut statement = messages.prepare(&format!(
        "SELECT local_id,{} FROM {} WHERE local_id>?1 ORDER BY local_id",
        fields.join(","),
        quote_identifier(table)
    ))?;
    let mut rows = statement.query([after])?;
    while let Some(row) = rows.next()? {
        let local_id = row.get(0)?;
        for field in 0..COMPRESSIBLE.len() {
            let ValueRef::Blob(old) = row.get_ref(field + 1)? else {
                continue;
            };
            if !lacks_size(old) {
                continue;
            }
            let Some(new) = with_size(old) else {
                pass.unreadable += 1;
                continue;
            };
            budget.fields = budget.fields.saturating_sub(1);
            budget.bytes = budget.bytes.saturating_sub(old.len() + new.len());
            repairs.push(Repair {
                local_id,
                field,
                old: old.to_vec(),
                new,
            });
        }
        budget.rows = budget.rows.saturating_sub(1);
        if budget.spent() {
            return Ok(Some(local_id));
        }
    }
    Ok(None)
}

/// The same content in a frame that states its size, or `None` when it can't
/// be read, is too large, or doesn't come back the same.
fn with_size(old: &[u8]) -> Option<Vec<u8>> {
    let content = decompress(old)?;
    let new = compress(&content).ok()?;
    (!lacks_size(&new) && decompress(&new)? == content).then_some(new)
}

fn save(
    messages: &mut Connection,
    found: &[(String, Vec<Repair>)],
    pass: &mut CompressedFieldRepair,
) -> Result<()> {
    if found.iter().all(|(_, repairs)| repairs.is_empty()) {
        return Ok(());
    }
    let tx = messages.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut repaired = 0;
    for (table, repairs) in found {
        let table = quote_identifier(table);
        for repair in repairs {
            let (column, flag) = COMPRESSIBLE[repair.field];
            let (column, flag) = (quote_identifier(column), quote_identifier(flag));
            let sql = format!(
                "UPDATE {table} SET {column}=?3 WHERE local_id=?1 AND {flag}=4 AND {column}=?2"
            );
            repaired += tx.prepare_cached(&sql)?.execute(params![
                repair.local_id,
                repair.old,
                repair.new
            ])?;
        }
    }
    tx.commit()?;
    pass.repaired += repaired;
    Ok(())
}

#[cfg(test)]
#[path = "frame_repair_tests.rs"]
mod tests;
