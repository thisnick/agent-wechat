use sha2::{Digest, Sha256};

// Shipped classifier constants; membership is exact and case sensitive.
pub(super) fn deleted_contact_local_type(username: &str) -> i64 {
    3 + i64::from(classified_account(username))
}
/// The Linux 4.1.13.26 client's account classifier (`0x7393820`). Contact
/// removal stores its result in `local_type`; session entry (status opcode 2)
/// prepares a session only for peers it classifies.
pub(super) fn classified_account(username: &str) -> bool {
    if username.is_empty() || username == "weixin" {
        false
    } else if username.starts_with("gh_") {
        !contains(GH_EXCLUSIONS, username) && !username.ends_with("@app")
    } else if username.starts_with("phacct_") {
        true
    } else {
        contains(CLASSIFIED_ACCOUNTS, username)
    }
}

/// Bytes of one table entry: a SHA-256 digest of a username.
const ENTRY: usize = 32;

/// SHA-256 digests of the classified usernames, concatenated in ascending
/// order. `contains` relies on that order; the tests below check it.
static CLASSIFIED_ACCOUNTS: &[u8] = include_bytes!("data/classified_accounts.bin");
/// SHA-256 digests of the `gh_` usernames the classifier excludes, in the
/// same layout.
static GH_EXCLUSIONS: &[u8] = include_bytes!("data/gh_exclusions.bin");

/// Whether `table` holds the SHA-256 digest of `username`.
fn contains(table: &[u8], username: &str) -> bool {
    let digest: [u8; ENTRY] = Sha256::digest(username.as_bytes()).into();
    contains_digest(table, &digest)
}

/// Binary search over the table's entries.
fn contains_digest(table: &[u8], digest: &[u8; ENTRY]) -> bool {
    let (mut low, mut high) = (0, table.len() / ENTRY);
    while low < high {
        let middle = low + (high - low) / 2;
        match table[middle * ENTRY..(middle + 1) * ENTRY].cmp(&digest[..]) {
            std::cmp::Ordering::Less => low = middle + 1,
            std::cmp::Ordering::Greater => high = middle,
            std::cmp::Ordering::Equal => return true,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The binary search needs whole entries in strictly ascending order.
    fn assert_table(table: &[u8], entries: usize) {
        assert_eq!(table.len(), entries * ENTRY);
        let mut rows = table.chunks_exact(ENTRY);
        let mut previous = rows.next().unwrap();
        for row in rows {
            assert!(previous < row, "table entries must ascend without repeats");
            previous = row;
        }
    }

    #[test]
    fn tables_are_whole_sorted_and_unique() {
        assert_table(CLASSIFIED_ACCOUNTS, 2772);
        assert_table(GH_EXCLUSIONS, 442);
    }

    #[test]
    fn every_table_entry_is_found_and_other_digests_are_not() {
        for table in [CLASSIFIED_ACCOUNTS, GH_EXCLUSIONS] {
            for row in table.chunks_exact(ENTRY) {
                assert!(contains_digest(table, row.try_into().unwrap()));
            }
            // Below the first entry, above the last, and between two entries.
            assert!(!contains_digest(table, &[0x00; ENTRY]));
            assert!(!contains_digest(table, &[0xff; ENTRY]));
            let mut between: [u8; ENTRY] = table[..ENTRY].try_into().unwrap();
            between[ENTRY - 1] = between[ENTRY - 1].wrapping_add(1);
            assert_ne!(&between[..], &table[ENTRY..2 * ENTRY]);
            assert!(!contains_digest(table, &between));
        }
        assert!(!contains(CLASSIFIED_ACCOUNTS, "synthetic-not-in-any-table"));
        assert!(!contains(GH_EXCLUSIONS, "gh_synthetic-not-in-any-table"));
    }

    /// The tables are keyed by SHA-256 of the exact username. These built-in service
    /// account names are public; a table regenerated with another key derivation
    /// (another hash, changed case, added whitespace) would stop matching them.
    #[test]
    fn known_service_accounts_are_found_by_their_exact_name() {
        for name in ["mphelper", "readerapp", "qqsafe"] {
            assert!(classified_account(name), "{name}");
            assert_eq!(deleted_contact_local_type(name), 4);
        }
        assert!(!classified_account("MPHELPER"));
        assert!(!classified_account("mphelper "));
    }

    #[test]
    fn prefixes_and_fixed_names_classify_without_a_table_entry() {
        assert!(!classified_account(""));
        assert!(!classified_account("weixin"));
        assert!(classified_account("phacct_synthetic"));
        assert!(classified_account("gh_synthetic0000"));
        assert!(!classified_account("gh_synthetic0000@app"));
        assert!(!classified_account("wxid_synthetic0000"));
        assert_eq!(deleted_contact_local_type("wxid_synthetic0000"), 3);
        assert_eq!(deleted_contact_local_type("phacct_synthetic"), 4);
    }
}
