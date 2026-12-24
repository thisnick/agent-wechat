//! Account-owned TextStatus RPC helpers.

use super::*;
use crate::text_status as ts;

impl NativeClient {
    /// Fetch available TextStatus icons (`textstatusgeticonconfig`, CGI 4255).
    pub async fn fetch_text_status_icons(&self) -> Result<ts::TextStatusReply> {
        self.account_single_rpc(
            |state| {
                Ok((
                    ts::TEXT_STATUS_ICON_CONFIG_CGI,
                    Cow::Borrowed(ts::TEXT_STATUS_ICON_CONFIG_PATH),
                    ts::encode_text_status_icon_config_request(state)?,
                ))
            },
            |_, raw| ts::decode_text_status_icon_config_response(&raw),
        )
        .await
    }

    /// Fetch the account's TextStatus history (`textstatusgetselfhistories`, CGI 4245).
    pub async fn fetch_text_status_histories(&self, limit: u32) -> Result<ts::TextStatusReply> {
        self.account_single_rpc(
            move |state| {
                Ok((
                    ts::TEXT_STATUS_HISTORIES_CGI,
                    Cow::Borrowed(ts::TEXT_STATUS_HISTORIES_PATH),
                    ts::encode_text_status_histories_request(state, limit)?,
                ))
            },
            |_, raw| ts::decode_text_status_histories_response(&raw),
        )
        .await
    }

    /// Publish or clear a TextStatus (`modtextstatus`, CGI 5293).
    pub async fn mod_text_status(
        &self,
        input: &ts::ModTextStatusInput<'_>,
    ) -> Result<ts::TextStatusReply> {
        let icon_id = input.icon_id.to_owned();
        let icon_label = input.icon_label.map(str::to_owned);
        let description = input.description.to_owned();
        let clear = input.clear;
        let existing_id = input.existing_id.map(str::to_owned);
        let background_id = input.background_id.map(str::to_owned);
        let poi_name = input.poi_name.map(str::to_owned);
        let longitude = input.longitude;
        let latitude = input.latitude;
        let now_unix = input.now_unix;
        self.account_single_rpc(
            move |state| {
                let req = ts::ModTextStatusInput {
                    icon_id: &icon_id,
                    icon_label: icon_label.as_deref(),
                    description: &description,
                    clear,
                    existing_id: existing_id.as_deref(),
                    background_id: background_id.as_deref(),
                    poi_name: poi_name.as_deref(),
                    longitude,
                    latitude,
                    now_unix,
                };
                Ok((
                    ts::MOD_TEXT_STATUS_CGI,
                    Cow::Borrowed(ts::MOD_TEXT_STATUS_PATH),
                    ts::encode_mod_text_status_request(state, &req)?,
                ))
            },
            |_, raw| ts::decode_mod_text_status_response(&raw),
        )
        .await
    }

    /// Delete one historical TextStatus record (`textstatusdeleteselfhistory`, CGI 5967).
    pub async fn delete_text_status(&self, status_id: &str) -> Result<()> {
        let sid = status_id.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ts::TEXT_STATUS_DELETE_CGI,
                    Cow::Borrowed(ts::TEXT_STATUS_DELETE_PATH),
                    ts::encode_text_status_delete_request(state, &sid)?,
                ))
            },
            |_, raw| ts::decode_text_status_delete_response(&raw),
        )
        .await
    }

    /// Like or unlike a TextStatus (`textstatuslike`, CGI 4099).
    pub async fn like_text_status(
        &self,
        status_id: &str,
        topic_id: Option<&str>,
        username: Option<&str>,
        cancel: bool,
    ) -> Result<ts::TextStatusSocialReply> {
        let sid = status_id.to_owned();
        let tid = topic_id.map(str::to_owned);
        let uname = username.map(str::to_owned);
        self.account_single_rpc(
            move |state| {
                Ok((
                    ts::TEXT_STATUS_LIKE_CGI,
                    Cow::Borrowed(ts::TEXT_STATUS_LIKE_PATH),
                    ts::encode_text_status_like_request(
                        state,
                        &sid,
                        tid.as_deref(),
                        uname.as_deref(),
                        cancel,
                    )?,
                ))
            },
            move |_, raw| ts::decode_text_status_like_response(&raw, cancel),
        )
        .await
    }

    /// Fetch users who liked the current TextStatus (`textstatusgetselflikeds`, CGI 6621).
    pub async fn fetch_text_status_self_likeds(
        &self,
        status_id: Option<&str>,
    ) -> Result<ts::TextStatusSocialReply> {
        let sid = status_id.map(str::to_owned);
        self.account_single_rpc(
            move |state| {
                Ok((
                    ts::TEXT_STATUS_SELF_LIKEDS_CGI,
                    Cow::Borrowed(ts::TEXT_STATUS_SELF_LIKEDS_PATH),
                    ts::encode_text_status_self_likeds_request(state, sid.as_deref())?,
                ))
            },
            |_, raw| ts::decode_text_status_self_likeds_response(&raw),
        )
        .await
    }

    /// Fetch counters for the current TextStatus (`textstatusgetselfinfo`, CGI 5215).
    pub async fn fetch_text_status_self_info(&self) -> Result<ts::TextStatusSocialReply> {
        self.account_single_rpc(
            |state| {
                Ok((
                    ts::TEXT_STATUS_SELF_INFO_CGI,
                    Cow::Borrowed(ts::TEXT_STATUS_SELF_INFO_PATH),
                    ts::encode_text_status_self_info_request(state)?,
                ))
            },
            |_, raw| ts::decode_text_status_self_info_response(&raw),
        )
        .await
    }
}
