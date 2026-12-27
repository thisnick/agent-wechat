//! Reads that keep a large `contact.db` cheap: a narrow pass over the contact
//! table for ordering and searching a list, and batched lookups by username.
//!
//! `contact.username` has no index in the official layout. The official client
//! keeps `name2id(username TEXT PRIMARY KEY)` beside it with
//! `name2id.rowid = contact.id`, so a lookup can go through that index instead
//! of scanning the table. [`ProfileReader::contact_lookup`] checks the binding
//! before any read relies on it, and falls back to a scan when it is missing or
//! incomplete.
use crate::{
    contact_ids::contact_id,
    contact_labels::label_list_in,
    model::{Contact, RawFields},
    reader::{contact, raw, validate_name},
    ProfileError, ProfileReader, Result,
};
use md5::Digest as _;
use rusqlite::{params_from_iter, types::ValueRef, Connection};
use std::collections::{BTreeMap, BTreeSet};

/// Most entries [`ProfileReader::contact_catalog_entries`] returns.
const MAX_CATALOG_ENTRIES: usize = 500_000;

/// Most usernames [`ProfileReader::contacts_by_usernames`] accepts.
const MAX_USERNAME_BATCH: usize = 200;

/// Which people [`ProfileReader::contact_catalog_entries`] returns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ContactCatalogRelation {
    /// People whose saved flags say they are friends.
    #[default]
    Friend,
    /// People whose saved flags are readable and say they are not friends.
    NonContact,
    /// People whose saved flags are missing or unreadable.
    Unknown,
    /// Everyone.
    All,
}

/// Filters for [`ProfileReader::contact_catalog_entries`].
#[derive(Clone, Debug, Default)]
pub struct ContactCatalogQuery {
    /// Which people to return.
    pub relation: ContactCatalogRelation,
    /// Only blocked (`true`) or only unblocked (`false`) people. Anyone who is
    /// not a friend counts as unblocked.
    pub blocked: Option<bool>,
    /// Also read the columns only a text search needs. Without it those fields
    /// are `None`.
    pub search_fields: bool,
}

/// The saved names of one person, for ordering and searching a contact list.
/// Read the full row with [`ProfileReader::contacts_by_usernames`].
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContactCatalogEntry {
    /// Canonical username.
    pub username: String,
    /// Personal remark.
    pub remark: Option<String>,
    /// Stored full pinyin of `remark`.
    pub remark_quan_pin: Option<String>,
    /// Nickname.
    pub nick_name: Option<String>,
    /// Stored full pinyin of `nick_name`.
    pub quan_pin: Option<String>,
    /// Custom WeChat ID. Read only with `search_fields`.
    pub alias: Option<String>,
    /// Stored pinyin initials of `remark`. Read only with `search_fields`.
    pub remark_pin_yin_initial: Option<String>,
    /// Stored pinyin initials of `nick_name`. Read only with `search_fields`.
    pub pin_yin_initial: Option<String>,
    /// Private description. Read only with `search_fields`.
    pub description: Option<String>,
    /// Saved comma-separated label IDs, as
    /// [`contact_label_list`](crate::contact_label_list) reads them. Read only
    /// with `search_fields`; `None` also when the saved list is unreadable.
    pub label_list: Option<String>,
}

/// Where to read contact rows from when a query selects them by username.
/// Contact columns are named `c.<column>`.
pub(crate) struct ContactLookup {
    /// The `FROM` clause.
    pub(crate) from: &'static str,
    /// The username column to compare and order by.
    pub(crate) username: &'static str,
}

fn optional_text(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<Option<String>> {
    Ok(match row.get_ref(index)? {
        ValueRef::Text(bytes) => std::str::from_utf8(bytes).ok().map(str::to_owned),
        _ => None,
    })
}

/// The SQL form of the relation and block filter. `relation` follows the saved
/// `flag` and `delete_flag` the same way the daemon's contact rows do.
fn relation_and_blocked_sql(
    has_flag: bool,
    has_delete_flag: bool,
    relation: ContactCatalogRelation,
    blocked: Option<bool>,
) -> String {
    // Without the column every contact is `unknown` and unblocked.
    let (friend, readable, block_bit) = if has_flag {
        (
            format!(
                "(typeof(c.flag)='integer' AND c.flag>=0 AND (c.flag&1)!=0{})",
                if has_delete_flag {
                    " AND (c.delete_flag IS NULL OR (typeof(c.delete_flag)='integer' AND c.delete_flag=0))"
                } else {
                    ""
                }
            ),
            "(typeof(c.flag)='integer' AND c.flag BETWEEN 0 AND 4294967295)",
            "((c.flag&8)!=0)",
        )
    } else {
        ("0".to_owned(), "0", "0")
    };
    let mut clause = match relation {
        ContactCatalogRelation::Friend => format!(" AND {friend}"),
        ContactCatalogRelation::NonContact => format!(" AND NOT {friend} AND {readable}"),
        ContactCatalogRelation::Unknown => format!(" AND NOT {friend} AND NOT {readable}"),
        ContactCatalogRelation::All => String::new(),
    };
    if let Some(blocked) = blocked {
        let not = if blocked { "" } else { "NOT " };
        clause.push_str(&format!(
            " AND {not}({friend} AND {readable} AND {block_bit})"
        ));
    }
    clause
}

/// Counts of contact reads on this thread, for tests that pin how much of the
/// table a read touches.
#[cfg(test)]
pub(crate) mod counters {
    use std::cell::Cell;

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub(crate) struct Counts {
        /// Statements run by the catalog and batch reads.
        pub(crate) queries: usize,
        /// Rows SQLite stepped over without an index in those statements.
        pub(crate) scanned: usize,
        /// Checks of the `name2id` binding, each one pass over the table.
        pub(crate) binding_checks: usize,
        /// Calls of `ProfileReader::labels`, each one pass over the table.
        pub(crate) label_scans: usize,
    }

    thread_local! {
        static COUNTS: Cell<Counts> = const { Cell::new(Counts {
            queries: 0, scanned: 0, binding_checks: 0, label_scans: 0,
        }) };
    }

    pub(crate) fn record(change: impl FnOnce(&mut Counts)) {
        COUNTS.with(|cell| {
            let mut counts = cell.get();
            change(&mut counts);
            cell.set(counts);
        });
    }

    /// The counts since the last call.
    pub(crate) fn take() -> Counts {
        COUNTS.with(Cell::take)
    }

    pub(crate) fn record_statement(statement: &rusqlite::Statement<'_>) {
        let scanned = statement.get_status(rusqlite::StatementStatus::FullscanStep);
        record(|counts| {
            counts.queries += 1;
            counts.scanned += usize::try_from(scanned).unwrap_or(0);
        });
    }
}

impl ProfileReader {
    /// Read the names of every saved person matching `query`, in one pass over
    /// the contact table and in no particular order. Leaves out groups, deleted
    /// rows and removed members, as [`Self::contacts`] does. Fails with
    /// [`ProfileError::ResourceLimit`] past 500,000 people.
    pub fn contact_catalog_entries(
        &self,
        query: &ContactCatalogQuery,
    ) -> Result<Vec<ContactCatalogEntry>> {
        self.contact_catalog_entries_up_to(query, MAX_CATALOG_ENTRIES)
    }

    fn contact_catalog_entries_up_to(
        &self,
        query: &ContactCatalogQuery,
        max: usize,
    ) -> Result<Vec<ContactCatalogEntry>> {
        let database = self.role("contact.db", "contacts")?;
        let c = self.snapshot.open(database)?;
        let has = |name: &str| self.contact_has_column(database, name);
        let column = |name: &str, wanted: bool| {
            if wanted && has(name) {
                format!("c.{name}")
            } else {
                "NULL".to_owned()
            }
        };
        let search = query.search_fields;
        let extra = if search && has("extra_buffer") {
            format!(
                "CASE WHEN length(c.extra_buffer)<={} THEN c.extra_buffer END",
                self.snapshot.options.max_blob_bytes
            )
        } else {
            "NULL".to_owned()
        };
        let mut statement = c.prepare(&format!(
            "SELECT c.username,{},{},{},{},{},{},{},{},{extra} FROM contact c \
             WHERE c.username>'' AND {} AND (typeof(c.username)!='text' OR substr(c.username,-9)!='@chatroom'){} \
             LIMIT ?1",
            column("remark", true),
            column("remark_quan_pin", true),
            column("nick_name", true),
            column("quan_pin", true),
            column("alias", search),
            column("remark_pin_yin_initial", search),
            column("pin_yin_initial", search),
            column("description", search),
            self.contact_active_filter(database),
            relation_and_blocked_sql(
                has("flag"),
                has("delete_flag"),
                query.relation,
                query.blocked,
            ),
        ))?;
        let mut entries = Vec::new();
        let mut rows = statement.query([i64::try_from(max + 1).unwrap_or(i64::MAX)])?;
        while let Some(row) = rows.next()? {
            if entries.len() >= max {
                return Err(ProfileError::ResourceLimit);
            }
            entries.push(ContactCatalogEntry {
                username: optional_text(row, 0)?.ok_or(ProfileError::InvalidMetadata)?,
                remark: optional_text(row, 1)?,
                remark_quan_pin: optional_text(row, 2)?,
                nick_name: optional_text(row, 3)?,
                quan_pin: optional_text(row, 4)?,
                alias: optional_text(row, 5)?,
                remark_pin_yin_initial: optional_text(row, 6)?,
                pin_yin_initial: optional_text(row, 7)?,
                description: optional_text(row, 8)?,
                label_list: match row.get_ref(9)? {
                    ValueRef::Blob(bytes) | ValueRef::Text(bytes) => {
                        label_list_in(bytes).ok().flatten()
                    }
                    _ => None,
                },
            });
        }
        drop(rows);
        #[cfg(test)]
        counters::record_statement(&statement);
        Ok(entries)
    }

    /// Read up to 200 retained contact or group rows by exact username in one
    /// query, including deleted rows, as [`Self::contact`] reads one. Usernames
    /// with no row, or that no row can have, are left out of the result. Of two
    /// rows with one username, which no complete profile has, the one that saves
    /// change counts, so that one damaged contact does not hide the others.
    pub fn contacts_by_usernames(&self, usernames: &[String]) -> Result<BTreeMap<String, Contact>> {
        if usernames.len() > MAX_USERNAME_BATCH {
            return Err(ProfileError::InvalidQuery);
        }
        let usernames: Vec<_> = usernames
            .iter()
            .filter(|username| validate_name(username).is_ok())
            .collect();
        if usernames.is_empty() {
            return Ok(BTreeMap::new());
        }
        let database = self.role("contact.db", "contacts")?;
        let c = self.snapshot.open(database)?;
        let ContactLookup { from, username } = self.contact_lookup(database, &c);
        let placeholders = vec!["?"; usernames.len()].join(",");
        let mut statement = c.prepare(&format!(
            "SELECT c.* FROM {from} WHERE {username} IN ({placeholders})"
        ))?;
        let records = statement
            .query_map(params_from_iter(usernames), raw)?
            .collect::<std::result::Result<Vec<RawFields>, _>>()?;
        #[cfg(test)]
        counters::record_statement(&statement);
        let mut contacts: BTreeMap<String, Contact> = BTreeMap::new();
        for record in records {
            let item = contact(record)?;
            if contacts.contains_key(&item.username) {
                let saved = contact_id(&c, &item.username)?.map(|id| id.to_string());
                if saved.as_ref() != Some(&item.local_id) {
                    continue;
                }
            }
            contacts.insert(item.username.clone(), item);
        }
        Ok(contacts)
    }

    pub(crate) fn contact_has_column(&self, database: &str, column: &str) -> bool {
        self.schemas
            .iter()
            .filter(|schema| schema.database == database)
            .flat_map(|schema| &schema.tables)
            .filter(|table| table.name == "contact")
            .flat_map(|table| &table.columns)
            .any(|col| col.name == column)
    }

    /// The `WHERE` condition that leaves out deleted rows and removed members.
    /// A layout without the columns it needs keeps every row.
    pub(crate) fn contact_active_filter(&self, database: &str) -> String {
        let has = |name: &str| self.contact_has_column(database, name);
        let present = if has("delete_flag") {
            "coalesce(c.delete_flag,0)=0"
        } else {
            "1"
        };
        let removed = if has("flag") && has("local_type") {
            " AND NOT (coalesce(c.local_type,0) IN (3,4) AND typeof(c.flag)='integer' AND (c.flag&1)=0)"
        } else {
            ""
        };
        format!("{present}{removed}")
    }

    /// Choose how to find contact rows by username: through the `name2id` index
    /// when it covers every contact, otherwise by scanning the table.
    pub(crate) fn contact_lookup(&self, database: &str, connection: &Connection) -> ContactLookup {
        if self.contact_names_indexed(database, connection) {
            ContactLookup {
                from: "name2id n JOIN contact c ON c.id=n.rowid",
                username: "n.username",
            }
        } else {
            ContactLookup {
                from: "contact c",
                username: "c.username",
            }
        }
    }

    /// Whether `name2id.rowid = contact.id` holds with the same username for
    /// every contact, so that a name missing from `name2id` has no contact row
    /// and no name has two. The answer is one pass over the table, which each
    /// cached reader keeps until `contact.db` changes. A pass that fails, such
    /// as one that ran out of time, is not kept.
    pub(crate) fn contact_names_indexed(&self, database: &str, connection: &Connection) -> bool {
        let generation = self
            .snapshot
            .inventory
            .iter()
            .find(|entry| entry.relative_path == database)
            .map_or("", |entry| entry.generation.as_str());
        let known = self.snapshot.contact_name2id.lock().ok();
        if let Some((checked, indexed)) = known.as_deref().and_then(Option::as_ref) {
            if checked == generation {
                return *indexed;
            }
        }
        drop(known);
        #[cfg(test)]
        counters::record(|counts| counts.binding_checks += 1);
        let checked = if self.schema_supports_name2id(database) {
            connection.query_row(
                "SELECT NOT EXISTS (SELECT 1 FROM contact c LEFT JOIN name2id n ON n.rowid=c.id \
                 WHERE typeof(c.username)!='text' OR typeof(n.username)!='text' \
                 OR n.username!=c.username COLLATE BINARY)",
                [],
                |row| row.get(0),
            )
        } else {
            Ok(false)
        };
        let Ok(indexed) = checked else {
            return false;
        };
        if let Ok(mut known) = self.snapshot.contact_name2id.lock() {
            *known = Some((generation.to_owned(), indexed));
        }
        indexed
    }

    fn schema_supports_name2id(&self, database: &str) -> bool {
        let Some(schema) = self.schemas.iter().find(|s| s.database == database) else {
            return false;
        };
        let Some(contact) = schema.tables.iter().find(|t| t.name == "contact") else {
            return false;
        };
        let contact_pk_cols: Vec<_> = contact
            .columns
            .iter()
            .filter(|c| c.primary_key_position > 0)
            .collect();
        if contact_pk_cols.len() != 1
            || contact_pk_cols[0].name != "id"
            || !contact_pk_cols[0]
                .declared_type
                .eq_ignore_ascii_case("integer")
        {
            return false;
        }
        let Some(name2id) = schema.tables.iter().find(|t| t.name == "name2id") else {
            return false;
        };
        if name2id.columns.len() != 1
            || name2id.columns[0].name != "username"
            || name2id.columns[0].primary_key_position != 1
        {
            return false;
        }
        let def_lower = name2id
            .definition
            .as_deref()
            .unwrap_or("")
            .to_ascii_lowercase();
        if def_lower.contains("without rowid") || def_lower.contains("collate") {
            return false;
        }
        name2id.indexes.iter().any(|idx| {
            idx.unique
                && !idx.partial
                && idx.columns.len() == 1
                && idx.columns[0].as_deref() == Some("username")
        })
    }

    /// [`Self::labels`] for only these usernames.
    pub(crate) fn labels_for_usernames(
        &self,
        usernames: &[String],
    ) -> Result<BTreeMap<String, String>> {
        if usernames.is_empty() {
            return Ok(BTreeMap::new());
        }
        let Ok(database) = self.role("contact.db", "contacts") else {
            return Ok(BTreeMap::new());
        };
        let c = self.snapshot.open(database)?;
        let ContactLookup { from, username } = self.contact_lookup(database, &c);
        let mut out = BTreeMap::new();
        for chunk in usernames.chunks(MAX_USERNAME_BATCH) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let mut statement = c.prepare(&format!(
                "SELECT c.username,c.remark,c.nick_name FROM {from} \
                 WHERE {username} IN ({placeholders})"
            ))?;
            let mut rows = statement.query(params_from_iter(chunk))?;
            while let Some(r) = rows.next()? {
                let name: String = r.get(0)?;
                let remark: Option<String> = r.get(1)?;
                let nick: Option<String> = r.get(2)?;
                out.insert(
                    name.clone(),
                    remark
                        .filter(|s| !s.is_empty())
                        .or_else(|| nick.filter(|s| !s.is_empty()))
                        .unwrap_or(name),
                );
            }
            drop(rows);
            #[cfg(test)]
            counters::record_statement(&statement);
        }
        Ok(out)
    }

    /// Resolve a message table (`Msg_<md5>`) to its unique peer username from
    /// the shard's `Name2Id` map first, consulting `contact.db` lazily only when
    /// `Name2Id` has no matching username.
    pub(crate) fn resolve_table_peer(
        &self,
        table: &str,
        names: &BTreeMap<i64, String>,
        cache: &mut BTreeMap<String, Option<String>>,
        contact_labels: &mut Option<BTreeMap<String, String>>,
    ) -> Result<Option<String>> {
        if let Some(peer) = cache.get(table) {
            return Ok(peer.clone());
        }
        let target = &table[4..];
        let mut candidates = names
            .values()
            .filter(|name| {
                format!("{:x}", md5::Md5::digest(name.as_bytes())).eq_ignore_ascii_case(target)
            })
            .cloned()
            .collect::<BTreeSet<_>>();
        if candidates.is_empty() {
            let labels = match contact_labels {
                Some(labels) => labels,
                None => contact_labels.insert(self.labels()?),
            };
            candidates.extend(
                labels
                    .keys()
                    .filter(|name| {
                        format!("{:x}", md5::Md5::digest(name.as_bytes()))
                            .eq_ignore_ascii_case(target)
                    })
                    .cloned(),
            );
        }
        let resolved = (candidates.len() == 1)
            .then(|| candidates.pop_first())
            .flatten();
        cache.insert(table.to_owned(), resolved.clone());
        Ok(resolved)
    }
}

#[cfg(test)]
#[path = "contact_catalog_tests.rs"]
mod tests;
