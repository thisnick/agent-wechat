//! Finds one row of the official `contact` table by username.
use crate::Result;
use rusqlite::{Connection, OptionalExtension};

/// The `id` of a contact, or none when it isn't saved.
///
/// `contact.username` has no index. The official client numbers contacts by
/// their row in `name2id`, whose username is indexed, so that finds the row
/// without reading every contact. A name that isn't found there, such as a new
/// person's, is looked for in `contact` itself.
///
/// This is for saves, which look up single names on a connection of their own.
/// `ProfileReader::contact_lookup` finds whole lists through the same index
/// after one pass has shown that it covers every contact, an answer a reader
/// keeps until the file changes. Every save changes the file, so that pass
/// would cost a save as much as the search it avoids. Checking the one row
/// instead gives the same contact. When two rows have the same username, which
/// no complete profile has, this decides which one counts for lists too: the
/// numbered row, or without one the first.
pub(crate) fn contact_id(c: &Connection, username: &str) -> Result<Option<i64>> {
    let id = |row: &rusqlite::Row<'_>| row.get(0);
    // A database without a usable name2id fails here and is searched below.
    let numbered = c.query_row(
        "SELECT c.id FROM name2id n JOIN contact c ON c.id=n.rowid \
         WHERE n.username=?1 AND c.username=?1",
        [username],
        id,
    );
    if let Ok(found) = numbered {
        return Ok(Some(found));
    }
    Ok(
        c.query_row(
            "SELECT id FROM contact WHERE username=?1 ORDER BY id LIMIT 1",
            [username],
            id,
        )
        .optional()?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    };

    fn contacts() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE contact(id INTEGER PRIMARY KEY,username TEXT);
             CREATE TABLE name2id(username TEXT PRIMARY KEY);
             INSERT INTO name2id(rowid,username) VALUES(1,'one'),(2,'moved'),(3,'known');
             INSERT INTO contact(id,username) VALUES(1,'one'),(2,'other'),(7,'moved'),(8,'unnumbered');",
        )
        .unwrap();
        db
    }

    #[test]
    fn a_contact_is_found_with_or_without_its_number() {
        let db = contacts();
        for (username, id) in [
            ("one", Some(1)),
            // Another contact has this name's number.
            ("moved", Some(7)),
            ("unnumbered", Some(8)),
            ("known", None),
            ("nobody", None),
        ] {
            assert_eq!(contact_id(&db, username).unwrap(), id, "{username}");
        }
        db.execute_batch("DROP TABLE name2id").unwrap();
        assert_eq!(contact_id(&db, "one").unwrap(), Some(1));
        db.execute_batch("DROP TABLE contact").unwrap();
        assert!(contact_id(&db, "one").is_err());
    }

    /// Counts SQLite's instructions, not time: reading every contact takes at
    /// least one for each of them.
    #[test]
    fn a_numbered_contact_is_found_without_reading_the_others() {
        let db = contacts();
        db.execute_batch(
            "WITH RECURSIVE n(id) AS (SELECT 100 UNION ALL SELECT id+1 FROM n WHERE id<10000) \
             INSERT INTO contact(id,username) SELECT id,'person '||id FROM n;
             INSERT INTO name2id(rowid,username) SELECT id,username FROM contact WHERE id>=100;",
        )
        .unwrap();
        let hundreds = Arc::new(AtomicU64::new(0));
        let counted = hundreds.clone();
        db.progress_handler(
            100,
            Some(move || {
                counted.fetch_add(1, Ordering::Relaxed);
                false
            }),
        );
        assert_eq!(contact_id(&db, "person 9999").unwrap(), Some(9999));
        assert!(hundreds.load(Ordering::Relaxed) < 10);
        assert_eq!(contact_id(&db, "nobody").unwrap(), None);
        assert!(hundreds.load(Ordering::Relaxed) >= 100);
    }
}
