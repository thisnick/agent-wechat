//! Account-owned group requests that return raw replies for the caller to
//! retain and decode.
use super::*;

impl NativeClient {
    pub async fn group_detail_raw(&self, group_id: &str) -> Result<Vec<u8>> {
        let group_id = group_id.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    223,
                    Cow::Borrowed("/cgi-bin/micromsg-bin/getchatroominfodetail"),
                    crate::group_detail_request(state, &group_id)?,
                ))
            },
            |_, raw| Ok(raw),
        )
        .await
    }

    /// Fetch a joined group's invite QR code (CGI 168) and return the raw reply
    /// for [`crate::decode_group_qr_code`].
    pub async fn group_qr_code_raw(&self, group_id: &str) -> Result<Vec<u8>> {
        let group_id = group_id.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    168,
                    Cow::Borrowed("/cgi-bin/micromsg-bin/getqrcode"),
                    crate::group_qr_code_request(state, &group_id)?,
                ))
            },
            |_, raw| Ok(raw),
        )
        .await
    }

    /// Pin one message in a joined group, or remove its pin (CGI 11965), and
    /// return the raw reply for [`crate::decode_group_pin_change`]. The request
    /// is sent once; read the group's pins again after a lost reply.
    pub async fn group_pin_change_raw(
        &self,
        group_id: &str,
        change: &crate::GroupPinChange,
    ) -> Result<Vec<u8>> {
        let group_id = group_id.to_owned();
        let change = change.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    11965,
                    Cow::Borrowed("/cgi-bin/micromsg-bin/chatroomtopmsg"),
                    crate::group_pin_change_request(state, &group_id, &change)?,
                ))
            },
            |_, raw| Ok(raw),
        )
        .await
    }

    pub async fn group_mutation_raw(&self, request: &crate::GroupRpc) -> Result<Vec<u8>> {
        let request = request.clone();
        self.account_single_rpc(
            move |_| {
                super::super::group_mutation::validate_group_rpc(&request)?;
                Ok((request.cgi, Cow::Owned(request.path), request.body))
            },
            |_, raw| Ok(raw),
        )
        .await
    }
}
