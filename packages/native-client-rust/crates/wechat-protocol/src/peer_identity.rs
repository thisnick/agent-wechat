//! Identifier-only presentation facts; these grant no membership or send permission.

/// Recognize a built-in system peer before applying group or contact filters.
pub fn is_builtin_peer(id: &str) -> bool {
    matches!(
        id,
        "filehelper"
            | "weixin"
            | "weibo"
            | "fmessage"
            | "floatbottle"
            | "medianote"
            | "qmessage"
            | "tmessage"
            | "masssendapp"
            | "newsapp"
            | "blogapp"
            | "qqmail"
            | "qqsync"
            | "lbsapp"
            | "shakeapp"
            | "brandsessionholder"
            | "brandservicesessionholder"
            | "appbrandcustomerservicemsg"
            | "service_officialaccounts"
            | "notifymessage"
            | "notification_messages"
            | "@placeholder_foldgroup"
            | "@opencustomerservicemsg"
            | "wa_app_kefu_message"
            | "wxzhifu"
            | "gh_22b87fa7cb3c"
            | "gh_43f2581f6fd6"
            | "gh_3dfda90e39d6"
            | "gh_25d9ac85a4bc"
            | "gh_579db1f2cf89"
    )
}

/// Recognize a group-shaped identity across the supported namespaces.
pub fn is_group_peer(id: &str) -> bool {
    id.contains("@chatroom")
        || (id.contains("@im.chatroom") && !id.contains("@openim") && !id.contains("@kefu.openim"))
        || id.ends_with("@qy_g")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_builtin_and_group_identities() {
        assert!(is_builtin_peer("filehelper"));
        assert!(is_builtin_peer("weixin"));
        assert!(!is_builtin_peer("wxid_alice"));

        assert!(is_group_peer("12345@chatroom"));
        assert!(is_group_peer("999@im.chatroom"));
        assert!(!is_group_peer("999@openim"));
        assert!(is_group_peer("group1@qy_g"));
    }
}
