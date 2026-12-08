//! Account-owned WeChat Pay transfer requests (CGI 385 `tenpay`).
use super::*;
use crate::payments::{TransferAction, TransferActionReply, TransferQuery, TransferRef};

impl NativeClient {
    /// Ask the service for a received transfer's status (command 84). It moves
    /// no money and may be repeated.
    pub async fn query_transfer(&self, transfer: &TransferRef) -> Result<TransferQuery> {
        let transfer = transfer.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    crate::payments::CGI,
                    Cow::Borrowed(crate::payments::PATH),
                    crate::payments::query_request(state, &transfer)?,
                ))
            },
            |_, raw| crate::payments::decode_query_response(&raw),
        )
        .await
    }

    /// Accept or refuse a received transfer (command 85). This moves money and
    /// carries no request ID, so the service can't recognize a repeat: after
    /// any error the outcome is uncertain. Never send it again; query the
    /// transfer instead.
    pub async fn act_on_transfer(
        &self,
        transfer: &TransferRef,
        action: TransferAction,
    ) -> Result<TransferActionReply> {
        let transfer = transfer.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    crate::payments::CGI,
                    Cow::Borrowed(crate::payments::PATH),
                    crate::payments::action_request(state, &transfer, action)?,
                ))
            },
            |_, raw| crate::payments::decode_action_response(&raw),
        )
        .await
    }
}
