use std::borrow::Cow;

use anyhow::Result;

use crate::{transport::MaybeSend, AccountState, NativeClient};

impl NativeClient {
    /// Execute one Red Packet (`receivewxhb`/`openwxhb`/`qrydetailwxhb`) or Transfer (`tenpay`) RPC.
    pub async fn payment_rpc_guarded<F>(
        &self,
        cgi: u16,
        path: &'static str,
        build: impl FnOnce(&AccountState) -> Result<Vec<u8>> + MaybeSend + 'static,
        before_submit: F,
    ) -> Result<super::PaymentJsonReply>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
    {
        self.account_single_rpc_guarded(
            move |state| Ok((cgi, Cow::Borrowed(path), build(state)?)),
            move |_, reply| {
                if cgi == 385 {
                    super::decode_tenpay_response(&reply)
                } else {
                    super::decode_hongbao_response(&reply)
                }
            },
            before_submit,
        )
        .await
    }
}
