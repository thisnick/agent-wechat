//! Account-owned Official Account requests.
use super::*;
use crate::official_accounts;

impl NativeClient {
    /// Fetch an Official Account's public attributes (`bizattrsync`). Passing an
    /// empty `last_attr_version` asks WeChat for the complete attribute list.
    pub async fn sync_official_account_attributes(
        &self,
        username: &str,
        last_attr_version: &[u8],
    ) -> Result<official_accounts::BizAttrSyncReply> {
        let username = username.to_owned();
        let version = last_attr_version.to_vec();
        self.account_single_rpc(
            move |state| {
                Ok((
                    official_accounts::BIZ_ATTR_SYNC_CGI,
                    Cow::Borrowed(official_accounts::BIZ_ATTR_SYNC_PATH),
                    official_accounts::encode_biz_attr_sync_request(state, &username, &version)?,
                ))
            },
            move |_, raw| official_accounts::decode_biz_attr_sync_reply(&raw),
        )
        .await
    }
}
