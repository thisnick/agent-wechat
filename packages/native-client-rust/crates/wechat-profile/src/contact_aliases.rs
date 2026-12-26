//! Lightweight reader for non-empty WeChat ID aliases (`contact.alias`) from
//! `contact.db`, kept out of `reader.rs` to keep module sizes bounded.
use crate::{ProfileError, ProfileReader, Result};
use std::collections::BTreeMap;

impl ProfileReader {
    /// Read non-empty WeChat ID aliases (`alias`) from `contact.db`, keyed by
    /// username. Returns an empty map when `contact.db` is unavailable or an
    /// older readable layout has no `alias` column.
    pub fn contact_aliases(&self) -> Result<BTreeMap<String, String>> {
        let Ok(rel) = self.role("contact.db", "contacts") else {
            return Ok(BTreeMap::new());
        };
        let has_alias = self
            .schemas
            .iter()
            .filter(|schema| schema.database == rel)
            .flat_map(|schema| &schema.tables)
            .filter(|table| table.name == "contact")
            .flat_map(|table| &table.columns)
            .any(|col| col.name == "alias");
        if !has_alias {
            return Ok(BTreeMap::new());
        }
        let c = self.snapshot.open(rel)?;
        let mut s = c.prepare(
            "SELECT username,alias FROM contact \
             WHERE alias IS NOT NULL AND alias!='' LIMIT 1000001",
        )?;
        let mut out = BTreeMap::new();
        let mut rows = s.query([])?;
        while let Some(r) = rows.next()? {
            let username: Option<String> = r.get(0)?;
            let alias: Option<String> = r.get(1)?;
            if let (Some(username), Some(alias)) = (username, alias) {
                if !alias.is_empty() {
                    out.insert(username, alias);
                }
            }
            if out.len() > 1_000_000 {
                return Err(ProfileError::ResourceLimit);
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use crate::{KeyFile, ProfileLocation, ProfileReader, ReadOptions};
    use rusqlite::Connection;

    #[test]
    fn contact_aliases_reads_non_empty_aliases_and_handles_missing_column() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("account");
        let dir = root.join("db_storage/contact");
        std::fs::create_dir_all(&dir).unwrap();
        let db = Connection::open(dir.join("contact.db")).unwrap();
        db.execute_batch(
            "CREATE TABLE contact(id INTEGER PRIMARY KEY, username TEXT, nick_name TEXT, \
             remark TEXT, alias TEXT, local_type INTEGER);
             INSERT INTO contact(id,username,nick_name,remark,alias,local_type) \
             VALUES(1,'wx_a','Alice',NULL,'alice_alias',1),\
                   (2,'wx_b','Bob',NULL,'',1),\
                   (3,'wx_c','Carol',NULL,NULL,1);",
        )
        .unwrap();
        drop(db);
        let reader = ProfileReader::open(
            ProfileLocation::new(&root).unwrap(),
            KeyFile::empty("account"),
            ReadOptions {
                allow_plaintext: true,
                stopped_or_consistent_snapshot: true,
                ..Default::default()
            },
        )
        .unwrap();
        let aliases = reader.contact_aliases().unwrap();
        assert_eq!(aliases.len(), 1);
        assert_eq!(aliases.get("wx_a").map(String::as_str), Some("alice_alias"));

        // An older layout whose `contact` table omits `alias` returns an empty map cleanly.
        let no_alias_root = temp.path().join("no_alias");
        let no_alias_dir = no_alias_root.join("db_storage/contact");
        std::fs::create_dir_all(&no_alias_dir).unwrap();
        let db2 = Connection::open(no_alias_dir.join("contact.db")).unwrap();
        db2.execute_batch(
            "CREATE TABLE contact(id INTEGER PRIMARY KEY, username TEXT, nick_name TEXT);
             INSERT INTO contact(id,username,nick_name) VALUES(1,'wx_a','Alice');",
        )
        .unwrap();
        drop(db2);
        let reader2 = ProfileReader::open(
            ProfileLocation::new(&no_alias_root).unwrap(),
            KeyFile::empty("no_alias"),
            ReadOptions {
                allow_plaintext: true,
                stopped_or_consistent_snapshot: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(reader2.contact_aliases().unwrap().is_empty());

        // A valid profile without `contact.db` also returns an empty map cleanly.
        let empty_root = temp.path().join("no_contact_db");
        let sess_dir = empty_root.join("db_storage/session");
        std::fs::create_dir_all(&sess_dir).unwrap();
        let db3 = Connection::open(sess_dir.join("session.db")).unwrap();
        db3.execute_batch("CREATE TABLE SessionTable(username TEXT PRIMARY KEY);")
            .unwrap();
        drop(db3);
        let reader3 = ProfileReader::open(
            ProfileLocation::new(&empty_root).unwrap(),
            KeyFile::empty("no_contact_db"),
            ReadOptions {
                allow_plaintext: true,
                stopped_or_consistent_snapshot: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(reader3.contact_aliases().unwrap().is_empty());
    }
}
