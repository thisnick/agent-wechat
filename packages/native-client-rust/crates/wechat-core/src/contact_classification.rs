// Shipped classifier constants; membership is exact and case sensitive.
pub(super) fn deleted_contact_local_type(username: &str) -> i64 {
    3 + i64::from(classified_account(username))
}

/// The Linux 4.1.13.26 client's account classifier, delegated to
/// `wechat-profile`. Contact removal stores its result in `local_type`;
/// session entry (status opcode 2) prepares a session only for peers it
/// classifies.
pub(crate) fn classified_account(username: &str) -> bool {
    wechat_profile::is_classified_account(username)
}

#[cfg(test)]
mod tests {
    use super::*;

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
