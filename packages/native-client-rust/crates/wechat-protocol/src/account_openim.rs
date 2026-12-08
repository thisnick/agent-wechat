//! Account-owned OpenIM detail, resource wording and contact sync requests.
use super::*;

impl NativeClient {
    /// Read full OpenIM contact details (including `app_id`, `desc_wording_id`, sex, and custom info).
    pub async fn lookup_openim_contact_detail(
        &self,
        username: &str,
        room: Option<&str>,
        ticket: Option<&str>,
    ) -> Result<crate::OpenImContactDetail> {
        let raw = self
            .lookup_openim_contact_raw(username, room, ticket)
            .await?;
        crate::openim::decode_contact_detail(&raw, username)
    }

    /// Fetch OpenIM enterprise resource wordings (`GetOpenIMResource`, CGI `453`) for an `app_id`.
    pub async fn lookup_openim_resource(
        &self,
        language: &str,
        app_id: &str,
        wording_ids: &[&str],
    ) -> Result<crate::OpenImResourceWording> {
        let mut request = Zeroizing::new(crate::openim::encode_resource_request(
            language,
            app_id,
            wording_ids,
        )?);
        self.account_single_rpc(
            move |_| {
                Ok((
                    crate::openim::RESOURCE_CGI,
                    Cow::Borrowed(crate::openim::RESOURCE_PATH),
                    std::mem::take(&mut *request),
                ))
            },
            |_, raw| crate::openim::decode_resource_response(&raw),
        )
        .await
    }

    /// Sync one page of OpenIM contacts via `OpenIMSync` (CGI `810`).
    pub async fn sync_openim_contacts(&self, cursor: &[u8]) -> Result<crate::OpenImSyncPage> {
        let cursor = cursor.to_vec();
        self.account_single_rpc(
            move |state| {
                Ok((
                    crate::openim::SYNC_CGI,
                    Cow::Borrowed(crate::openim::SYNC_PATH),
                    crate::openim::encode_sync_request(state, 7, &cursor)?,
                ))
            },
            |_, raw| crate::openim::decode_sync_response(&raw),
        )
        .await
    }

    /// Sync one page of OpenIM contacts via `ReliableSync` (`openimcontactsync`, CGI `15031`).
    pub async fn sync_openim_contact_stream(
        &self,
        cursor: &[u8],
        message_cursor: &[u8],
        continuation: bool,
    ) -> Result<crate::OpenImSyncPage> {
        let cursor = cursor.to_vec();
        let message_cursor = message_cursor.to_vec();
        self.account_single_rpc(
            move |state| {
                Ok((
                    crate::openim::CONTACT_SYNC_CGI,
                    Cow::Borrowed(crate::openim::CONTACT_SYNC_PATH),
                    crate::openim::encode_contact_sync_request(
                        state,
                        &cursor,
                        &message_cursor,
                        continuation,
                    )?,
                ))
            },
            |_, raw| crate::openim::decode_contact_sync_response(&raw),
        )
        .await
    }
}
