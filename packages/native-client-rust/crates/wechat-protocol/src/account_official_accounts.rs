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

    /// Trigger a custom menu click button on an Official Account (`clickcommand`, CGI 359).
    pub async fn click_official_account_menu(
        &self,
        username: &str,
        button_id: u32,
        key: &str,
    ) -> Result<()> {
        let username = username.to_owned();
        let key = key.to_owned();
        self.account_single_rpc(
            move |state| {
                let rpc = official_accounts::click_official_account_menu_request(
                    state, &username, button_id, &key,
                )?;
                Ok((rpc.cgi, Cow::Owned(rpc.path), rpc.body))
            },
            move |_, raw| official_accounts::decode_click_official_account_menu(&raw),
        )
        .await
    }

    /// Query read-only subscribe-message notification settings for an Official Account (`subscribemsg`, CGI 2920).
    pub async fn official_account_notices(
        &self,
        username: &str,
        action: official_accounts::SubscribeMsgReadAction,
    ) -> Result<official_accounts::SubscribeMsgReply> {
        let username = username.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    official_accounts::SUBSCRIBE_MSG_CGI,
                    Cow::Borrowed(official_accounts::SUBSCRIBE_MSG_PATH),
                    official_accounts::encode_official_account_notices_request(
                        state, &username, action,
                    )?,
                ))
            },
            move |_, raw| official_accounts::decode_official_account_notices_reply(&raw),
        )
        .await
    }
}
