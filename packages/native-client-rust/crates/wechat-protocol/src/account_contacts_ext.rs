//! Account-owned extended contact RPC helpers.

use super::*;
use crate::contacts_ext;

impl NativeClient {
    /// Upload one chunk of a contact remark card image (`uploadcardimg`, CGI 575).
    pub async fn upload_contact_card_img(
        &self,
        username: &str,
        client_id: &str,
        total_len: usize,
        start_pos: usize,
        chunk: &[u8],
    ) -> Result<Option<String>> {
        let user = username.to_owned();
        let cid = client_id.to_owned();
        let bytes = chunk.to_vec();
        self.account_single_rpc(
            move |state| {
                let body = contacts_ext::encode_upload_card_img_request(
                    state, &user, &cid, total_len, start_pos, &bytes,
                )?;
                Ok((
                    contacts_ext::UPLOAD_CARD_IMG_CGI,
                    Cow::Borrowed(contacts_ext::UPLOAD_CARD_IMG_PATH),
                    body,
                ))
            },
            |_, raw| contacts_ext::decode_upload_card_img_response(&raw),
        )
        .await
    }

    /// Delete a contact remark card image (`deletecardimg`, CGI 576).
    pub async fn delete_contact_card_img(&self, username: &str) -> Result<()> {
        let user = username.to_owned();
        self.account_single_rpc(
            move |state| {
                let body = contacts_ext::encode_delete_card_img_request(state, &user)?;
                Ok((
                    contacts_ext::DELETE_CARD_IMG_CGI,
                    Cow::Borrowed(contacts_ext::DELETE_CARD_IMG_PATH),
                    body,
                ))
            },
            |_, raw| contacts_ext::decode_delete_card_img_response(&raw),
        )
        .await
    }

    /// Submit a generic account setting (`generalset`, CGI 177).
    pub async fn contact_general_set(&self, set_type: u32, set_value: &str) -> Result<()> {
        let value = set_value.to_owned();
        self.account_single_rpc(
            move |state| {
                let body = contacts_ext::encode_general_set_request(state, set_type, &value)?;
                Ok((
                    contacts_ext::GENERAL_SET_CGI,
                    Cow::Borrowed(contacts_ext::GENERAL_SET_PATH),
                    body,
                ))
            },
            |_, raw| contacts_ext::decode_general_set_response(&raw),
        )
        .await
    }

    /// Submit one contact/privacy oplog item via `oplog` (CGI 681).
    pub async fn submit_contact_oplog(&self, cmd_id: u32, payload: &[u8]) -> Result<()> {
        let body = contacts_ext::encode_single_oplog_request(cmd_id, payload)?;
        self.account_single_rpc(
            move |_| {
                Ok((
                    contacts_ext::OPLOG_CGI,
                    Cow::Borrowed(contacts_ext::OPLOG_PATH),
                    body.clone(),
                ))
            },
            |_, raw| contacts_ext::decode_single_oplog_response(&raw),
        )
        .await
    }

    /// Upload normalized mobile number MD5 digests (`uploadmcontact`, CGI 133).
    pub async fn upload_mobile_contacts(&self, mobile_md5s: &[String]) -> Result<()> {
        let items = mobile_md5s.to_vec();
        self.account_single_rpc(
            move |state| {
                let body = contacts_ext::encode_upload_mcontact_request(state, &items)?;
                Ok((
                    contacts_ext::UPLOAD_MCONTACT_CGI,
                    Cow::Borrowed(contacts_ext::UPLOAD_MCONTACT_PATH),
                    body,
                ))
            },
            |_, raw| contacts_ext::decode_upload_mcontact_response(&raw),
        )
        .await
    }

    /// Match mobile contact MD5 digests (`getmfriend`, CGI 142).
    pub async fn get_mobile_friends(
        &self,
        mobile_md5s: &[String],
        md5_cursor: Option<&str>,
    ) -> Result<contacts_ext::MobileContactsReply> {
        let items = mobile_md5s.to_vec();
        let cursor = md5_cursor.map(str::to_owned);
        self.account_single_rpc(
            move |state| {
                let body =
                    contacts_ext::encode_get_mfriend_request(state, &items, cursor.as_deref())?;
                Ok((
                    contacts_ext::GET_MFRIEND_CGI,
                    Cow::Borrowed(contacts_ext::GET_MFRIEND_PATH),
                    body,
                ))
            },
            |_, raw| contacts_ext::decode_get_mfriend_response(&raw),
        )
        .await
    }

    /// List matched mobile contacts (`listmfriend`, CGI 431).
    pub async fn list_mobile_friends(
        &self,
        mobile_md5s: &[String],
    ) -> Result<contacts_ext::MobileContactsReply> {
        let items = mobile_md5s.to_vec();
        self.account_single_rpc(
            move |state| {
                let body = contacts_ext::encode_list_mfriend_request(state, &items)?;
                Ok((
                    contacts_ext::LIST_MFRIEND_CGI,
                    Cow::Borrowed(contacts_ext::LIST_MFRIEND_PATH),
                    body,
                ))
            },
            |_, raw| contacts_ext::decode_list_mfriend_response(&raw),
        )
        .await
    }

    /// Perform a nearby radar search (`mmradarsearch`, CGI 425).
    pub async fn radar_search(
        &self,
        op_code: u32,
        longitude: f32,
        latitude: f32,
        precision: i32,
    ) -> Result<contacts_ext::RadarSearchReply> {
        self.account_single_rpc(
            move |state| {
                let body = contacts_ext::encode_radar_search_request(
                    state, op_code, longitude, latitude, precision,
                )?;
                Ok((
                    contacts_ext::RADAR_SEARCH_CGI,
                    Cow::Borrowed(contacts_ext::RADAR_SEARCH_PATH),
                    body,
                ))
            },
            |_, raw| contacts_ext::decode_radar_search_response(&raw),
        )
        .await
    }
}
