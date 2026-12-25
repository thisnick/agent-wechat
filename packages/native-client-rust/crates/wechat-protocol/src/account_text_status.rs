//! Account-owned TextStatus RPC helpers.

use super::*;
use crate::text_status as ts;

impl NativeClient {
    /// Fetch active TextStatus icons (`textstatusgeticonconfig`, CGI 4255).
    pub async fn fetch_text_status_icons(
        &self,
        active_at: Option<u32>,
    ) -> Result<ts::TextStatusIconCatalog> {
        self.account_single_rpc(
            |state| {
                Ok((
                    ts::TEXT_STATUS_ICON_CONFIG_CGI,
                    Cow::Borrowed(ts::TEXT_STATUS_ICON_CONFIG_PATH),
                    ts::encode_text_status_icon_config_request(state)?,
                ))
            },
            move |_, raw| ts::decode_text_status_icon_config_response(&raw, active_at),
        )
        .await
    }

    /// Fetch recent own TextStatus records (`textstatusgetselfhistories`, CGI 4245).
    pub async fn fetch_text_status_histories(
        &self,
        limit: u32,
    ) -> Result<Vec<ts::TextStatusEntry>> {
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

    /// Publish or update the account's own 24-hour status (`modtextstatus`, CGI 5293).
    pub async fn publish_text_status(
        &self,
        input: &ts::PublishTextStatusInput,
    ) -> Result<ts::TextStatusEntry> {
        let req = input.clone();
        self.account_single_rpc(
            move |state| {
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

    /// End the currently active 24-hour status (`textstatusdeleteselfhistory`, CGI 5967, `scene = 1`).
    pub async fn clear_text_status(&self, status_id: &str) -> Result<()> {
        let sid = status_id.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ts::TEXT_STATUS_DELETE_CGI,
                    Cow::Borrowed(ts::TEXT_STATUS_DELETE_PATH),
                    ts::encode_clear_text_status_request(state, &sid)?,
                ))
            },
            |_, raw| ts::decode_clear_text_status_response(&raw),
        )
        .await
    }
}
