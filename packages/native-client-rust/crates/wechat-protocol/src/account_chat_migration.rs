//! Account-owned chat migration signaling RPCs (CGIs 595 and 704).
use super::*;
use crate::chat_migration as cm;

impl NativeClient {
    /// Resolve LAN migration peer endpoints and key (`getconnectinfo`, CGI 595).
    pub async fn get_migration_connect_info(
        &self,
        raw_uri: &str,
    ) -> Result<cm::ResolvedConnectInfo> {
        let uri = raw_uri.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    cm::GET_CONNECT_INFO_CGI,
                    Cow::Borrowed(cm::GET_CONNECT_INFO_PATH),
                    cm::encode_get_connect_info_request(state, &uri)?,
                ))
            },
            |state, raw| cm::decode_get_connect_info_response(&raw, &state.own_username),
        )
        .await
    }

    /// Create a desktop/receiver migration ticket (`bakchatcreateqrcode`, CGI 704).
    pub async fn create_migration_qr_ticket(
        &self,
        req: &cm::CreateMigrationQrRequest,
    ) -> Result<cm::CreatedMigrationServerTicket> {
        let req = req.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    cm::BAK_CHAT_CREATE_QRCODE_CGI,
                    Cow::Borrowed(cm::BAK_CHAT_CREATE_QRCODE_PATH),
                    cm::encode_bak_chat_create_qrcode_request(state, &req)?,
                ))
            },
            |state, raw| cm::decode_bak_chat_create_qrcode_response(&raw, &state.own_username),
        )
        .await
    }
}
