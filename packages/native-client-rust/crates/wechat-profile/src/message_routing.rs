//! Message database routing for official Linux profiles.
//!
//! Official Linux profiles store conversation tables across two message
//! database families under `db_storage/message/`: ordinary conversations in
//! `message_<n>.db` and official-account / service / enterprise conversations
//! in `biz_message_<n>.db`. Both families share the same `Msg_<md5>` table
//! schema, while `session.db` and `message_resource.db` identify conversations
//! by username alone and resolve the family from that username.
use sha2::{Digest, Sha256};

/// Relative path under `db_storage/` for the primary business message shard.
pub const BIZ_MESSAGE_DATABASE: &str = "message/biz_message_0.db";

/// Filename prefix for ordinary message shards.
pub(crate) const ORDINARY_SHARD_PREFIX: &str = "message_";

/// Filename prefix for business message shards.
pub(crate) const BIZ_SHARD_PREFIX: &str = "biz_message_";

/// Basename for the primary ordinary message shard.
pub(crate) const ORDINARY_SHARD_BASENAME: &str = "message_0.db";

/// Basename for the primary business message shard.
pub(crate) const BIZ_SHARD_BASENAME: &str = "biz_message_0.db";

/// Bytes of one table entry: a SHA-256 digest of a username.
const ENTRY: usize = 32;

/// SHA-256 digests of the classified non-`gh_` usernames, concatenated in
/// ascending order. `contains` relies on that order; the tests below check it.
static CLASSIFIED_ACCOUNTS: &[u8] = include_bytes!("data/classified_accounts.bin");

/// SHA-256 digests of the `gh_` usernames the classifier excludes, in the same
/// layout.
static GH_EXCLUSIONS: &[u8] = include_bytes!("data/gh_exclusions.bin");

/// Whether `username` matches the official Linux client's business/service
/// account classifier.
///
/// Matches `gh_*` accounts (excluding Mini Programs ending in `@app` and
/// legacy excluded `gh_*` names), `phacct_*` accounts, and legacy non-`gh_`
/// classified accounts (excluding `weixin`). Membership is exact and
/// case-sensitive.
pub fn is_classified_account(username: &str) -> bool {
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

/// Whether messages for `peer` belong in `message/biz_message_<n>.db` rather
/// than `message/message_<n>.db` in an official Linux profile.
///
/// Routes official accounts (`gh_*` other than `@app` Mini Programs and legacy
/// exclusions), `phacct_*`, legacy classified service accounts, `newsapp`,
/// `notifymessage`, `notification_messages`, `brandprivatemsg@hardcode`, and
/// `@qy_u`/`@qy_g` enterprise peers to `biz_message_0.db`. Ordinary contacts,
/// groups (`@chatroom`), WeCom peers (`@openim`, `@im.chatroom`,
/// `@kefu.openim`), `weixin`, `filehelper`, and session folder holders
/// (`brandsessionholder`, `brandservicesessionholder`) route to `message_0.db`.
pub fn is_business_message_peer(peer: &str) -> bool {
    !peer.is_empty()
        && (matches!(
            peer,
            "newsapp" | "notifymessage" | "notification_messages" | "brandprivatemsg@hardcode"
        ) || peer.ends_with("@qy_u")
            || peer.ends_with("@qy_g")
            || is_classified_account(peer))
}

/// Basename (`biz_message_0.db` or `message_0.db`) of the primary shard for `peer`.
pub(crate) fn primary_message_basename(peer: &str) -> &'static str {
    if is_business_message_peer(peer) {
        BIZ_SHARD_BASENAME
    } else {
        ORDINARY_SHARD_BASENAME
    }
}

/// Filename prefix (`biz_message_` or `message_`) of the shard family for `peer`.
pub(crate) fn message_shard_prefix(peer: &str) -> &'static str {
    if is_business_message_peer(peer) {
        BIZ_SHARD_PREFIX
    } else {
        ORDINARY_SHARD_PREFIX
    }
}

/// Whether `name` is a numbered shard file with `prefix` (`<prefix><digits>.db`).
pub(crate) fn is_numbered_shard(name: &str, prefix: &str) -> bool {
    let base = name.rsplit('/').next().unwrap_or(name);
    base.strip_prefix(prefix)
        .and_then(|rest| rest.strip_suffix(".db"))
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether `table` holds the SHA-256 digest of `username`.
fn contains(table: &[u8], username: &str) -> bool {
    let digest: [u8; ENTRY] = Sha256::digest(username.as_bytes()).into();
    contains_digest(table, &digest)
}

/// Binary search over the table's sorted entries.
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

    #[test]
    fn routes_official_account_and_service_peers_to_biz_message_db() {
        for peer in [
            "gh_synthetic0000",
            "phacct_synthetic",
            "newsapp",
            "notifymessage",
            "notification_messages",
            "brandprivatemsg@hardcode",
            "person@qy_u",
            "room@qy_g",
            "mphelper",
            "readerapp",
            "qqsafe",
        ] {
            assert!(
                is_business_message_peer(peer),
                "{peer} should route to biz_message_0.db"
            );
            assert_eq!(primary_message_basename(peer), "biz_message_0.db");
        }
    }

    #[test]
    fn routes_ordinary_wecom_miniprogram_and_other_system_peers_to_message_db() {
        for peer in [
            "",
            "wxid_synthetic0000",
            "room@chatroom",
            "person@openim",
            "group@im.chatroom",
            "agent@kefu.openim",
            "gh_synthetic0000@app",
            "weixin",
            "filehelper",
            "fmessage",
            "qqmail",
            "qmessage",
            "tmessage",
            "medianote",
            "qqsync",
            "lbsapp",
            "shakeapp",
            "floatbottle",
            "masssendapp",
            "appbrandcustomerservicemsg",
            "service_officialaccounts",
            "brandsessionholder",
            "brandservicesessionholder",
            "@placeholder_foldgroup",
            "bot@weclaw",
            "MPHELPER",
            "mphelper ",
        ] {
            assert!(
                !is_business_message_peer(peer),
                "{peer} should route to message_0.db"
            );
            assert_eq!(primary_message_basename(peer), "message_0.db");
        }
    }
}
