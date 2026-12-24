//! Account-owned read-only payments and lifestyle RPC helpers.

use super::*;
use crate::{lifestyle_ext, payments_ext};

impl NativeClient {
    /// Query group AA split-bill details (`newaaquerydetail`, CGI 1695).
    pub async fn query_aa_detail(
        &self,
        bill_no: &str,
        group_id: &str,
        scene: u32,
        sign: Option<&str>,
        ver: Option<u32>,
    ) -> Result<payments_ext::GroupAADetailReply> {
        let bill_no = bill_no.to_owned();
        let group_id = group_id.to_owned();
        let sign = sign.map(str::to_owned);
        self.account_single_rpc(
            move |state| {
                let body = payments_ext::encode_aa_query_detail_request(
                    state,
                    &bill_no,
                    &group_id,
                    scene,
                    sign.as_deref(),
                    ver,
                )?;
                Ok((
                    payments_ext::AA_QUERY_DETAIL_CGI,
                    Cow::Borrowed(payments_ext::AA_QUERY_DETAIL_PATH),
                    body,
                ))
            },
            |_, raw| payments_ext::decode_aa_query_detail_response(&raw),
        )
        .await
    }

    /// Fetch the account's red-packet covers (`finderfetchmyredpacketcover`, CGI 8946).
    pub async fn fetch_my_red_packet_covers(
        &self,
        timestamp_secs: u32,
    ) -> Result<Vec<payments_ext::RedPacketCoverSummary>> {
        self.account_single_rpc(
            move |state| {
                let body =
                    payments_ext::encode_my_red_packet_covers_request(state, timestamp_secs)?;
                Ok((
                    payments_ext::MY_REDPACKET_COVER_CGI,
                    Cow::Borrowed(payments_ext::MY_REDPACKET_COVER_PATH),
                    body,
                ))
            },
            |_, raw| payments_ext::decode_my_red_packet_covers_response(&raw),
        )
        .await
    }

    /// Fetch story metadata for one red-packet cover (`getredpacketstory`, CGI 3634).
    pub async fn get_red_packet_story(
        &self,
        packet_id: &str,
    ) -> Result<Option<payments_ext::RedPacketStoryInfo>> {
        let packet_id = packet_id.to_owned();
        self.account_single_rpc(
            move |state| {
                let body = payments_ext::encode_red_packet_story_request(state, &packet_id)?;
                Ok((
                    payments_ext::GET_REDPACKET_STORY_CGI,
                    Cow::Borrowed(payments_ext::GET_REDPACKET_STORY_PATH),
                    body,
                ))
            },
            |_, raw| payments_ext::decode_red_packet_story_response(&raw),
        )
        .await
    }

    /// List saved receipt addresses (`rcptinfoquery`, CGI 417).
    pub async fn query_receipt_addresses(
        &self,
        timestamp: u32,
    ) -> Result<Vec<lifestyle_ext::RcptAddressNode>> {
        self.account_single_rpc(
            move |state| {
                let body = lifestyle_ext::encode_rcpt_query_request(state, timestamp)?;
                Ok((
                    lifestyle_ext::RCPT_QUERY_CGI,
                    Cow::Borrowed(lifestyle_ext::RCPT_QUERY_PATH),
                    body,
                ))
            },
            |_, raw| lifestyle_ext::decode_rcpt_query_response(&raw),
        )
        .await
    }

    /// Add a receipt address (`rcptinfoadd`, CGI 415).
    pub async fn add_receipt_address(
        &self,
        node: &lifestyle_ext::RcptAddressNode,
    ) -> Result<Vec<lifestyle_ext::RcptAddressNode>> {
        let node = node.clone();
        self.account_single_rpc(
            move |state| {
                let body = lifestyle_ext::encode_rcpt_add_request(state, &node)?;
                Ok((
                    lifestyle_ext::RCPT_ADD_CGI,
                    Cow::Borrowed(lifestyle_ext::RCPT_ADD_PATH),
                    body,
                ))
            },
            |_, raw| lifestyle_ext::decode_rcpt_add_response(&raw),
        )
        .await
    }

    /// Update a receipt address (`rcptinfoupdate`, CGI 418).
    pub async fn update_receipt_address(
        &self,
        node: &lifestyle_ext::RcptAddressNode,
    ) -> Result<Vec<lifestyle_ext::RcptAddressNode>> {
        let node = node.clone();
        self.account_single_rpc(
            move |state| {
                let body = lifestyle_ext::encode_rcpt_update_request(state, &node)?;
                Ok((
                    lifestyle_ext::RCPT_UPDATE_CGI,
                    Cow::Borrowed(lifestyle_ext::RCPT_UPDATE_PATH),
                    body,
                ))
            },
            |_, raw| lifestyle_ext::decode_rcpt_update_response(&raw),
        )
        .await
    }

    /// Delete a receipt address by ID (`rcptinforemove`, CGI 416).
    pub async fn remove_receipt_address(
        &self,
        id: u32,
    ) -> Result<Vec<lifestyle_ext::RcptAddressNode>> {
        self.account_single_rpc(
            move |state| {
                let body = lifestyle_ext::encode_rcpt_remove_request(state, id)?;
                Ok((
                    lifestyle_ext::RCPT_REMOVE_CGI,
                    Cow::Borrowed(lifestyle_ext::RCPT_REMOVE_PATH),
                    body,
                ))
            },
            |_, raw| lifestyle_ext::decode_rcpt_remove_response(&raw),
        )
        .await
    }

    /// Parse free-form address text into structured fields (`analysercptinfo`, CGI 6663).
    pub async fn analyse_receipt_address(
        &self,
        raw_text: &str,
    ) -> Result<Option<lifestyle_ext::RcptAddressNode>> {
        let text = raw_text.to_owned();
        self.account_single_rpc(
            move |state| {
                let body = lifestyle_ext::encode_rcpt_analyse_request(state, &text)?;
                Ok((
                    lifestyle_ext::RCPT_ANALYSE_CGI,
                    Cow::Borrowed(lifestyle_ext::RCPT_ANALYSE_PATH),
                    body,
                ))
            },
            |_, raw| lifestyle_ext::decode_rcpt_analyse_response(&raw),
        )
        .await
    }

    /// List saved invoice titles (`autofill/getinfo`, CGI 1191).
    pub async fn get_autofill_invoices(
        &self,
        app_id: &str,
        get_all: bool,
    ) -> Result<(Vec<lifestyle_ext::InvoiceTitleItem>, Option<String>)> {
        let app_id = app_id.to_owned();
        self.account_single_rpc(
            move |state| {
                let body =
                    lifestyle_ext::encode_autofill_get_invoice_request(state, &app_id, get_all)?;
                Ok((
                    lifestyle_ext::AUTOFILL_GET_CGI,
                    Cow::Borrowed(lifestyle_ext::AUTOFILL_GET_PATH),
                    body,
                ))
            },
            |_, raw| lifestyle_ext::decode_autofill_get_invoice_response(&raw),
        )
        .await
    }

    /// Save an invoice title (`autofill/saveinfo`, CGI 1180).
    pub async fn save_autofill_invoice(
        &self,
        app_id: &str,
        item: &lifestyle_ext::InvoiceTitleItem,
    ) -> Result<()> {
        let app_id = app_id.to_owned();
        let item = item.clone();
        self.account_single_rpc(
            move |state| {
                let body =
                    lifestyle_ext::encode_autofill_save_invoice_request(state, &app_id, &item)?;
                Ok((
                    lifestyle_ext::AUTOFILL_SAVE_CGI,
                    Cow::Borrowed(lifestyle_ext::AUTOFILL_SAVE_PATH),
                    body,
                ))
            },
            |_, raw| lifestyle_ext::decode_autofill_save_invoice_response(&raw),
        )
        .await
    }

    /// Delete an invoice title group (`autofill/deleteinfo`, CGI 1194).
    pub async fn delete_autofill_invoice(&self, app_id: &str, group_id: u32) -> Result<()> {
        let app_id = app_id.to_owned();
        self.account_single_rpc(
            move |state| {
                let body = lifestyle_ext::encode_autofill_delete_invoice_request(
                    state, &app_id, group_id,
                )?;
                Ok((
                    lifestyle_ext::AUTOFILL_DELETE_CGI,
                    Cow::Borrowed(lifestyle_ext::AUTOFILL_DELETE_PATH),
                    body,
                ))
            },
            |_, raw| lifestyle_ext::decode_autofill_delete_invoice_response(&raw),
        )
        .await
    }

    /// Fetch the WeChat card pack layout (`getcardslayout`, CGI 1054).
    pub async fn get_cards_layout(
        &self,
        latitude: f64,
        longitude: f64,
        scene: u32,
        layout_buff: &[u8],
    ) -> Result<Vec<lifestyle_ext::CardPackEntry>> {
        let buff = layout_buff.to_vec();
        self.account_single_rpc(
            move |state| {
                let body = lifestyle_ext::encode_cards_layout_request(
                    state, latitude, longitude, scene, &buff,
                )?;
                Ok((
                    lifestyle_ext::CARD_PACK_LIST_CGI,
                    Cow::Borrowed(lifestyle_ext::CARD_PACK_LIST_PATH),
                    body,
                ))
            },
            |_, raw| lifestyle_ext::decode_card_pack_response(&raw),
        )
        .await
    }

    /// Fetch the WeChat card pack homepage layout (`getcardshomepage`, CGI 1164).
    pub async fn get_cards_homepage(
        &self,
        latitude: f64,
        longitude: f64,
        buff: &[u8],
        red_buff: &[u8],
    ) -> Result<Vec<lifestyle_ext::CardPackEntry>> {
        let buff = buff.to_vec();
        let red_buff = red_buff.to_vec();
        self.account_single_rpc(
            move |state| {
                let body = lifestyle_ext::encode_cards_homepage_request(
                    state, latitude, longitude, &buff, &red_buff,
                )?;
                Ok((
                    lifestyle_ext::CARD_HOMEPAGE_CGI,
                    Cow::Borrowed(lifestyle_ext::CARD_HOMEPAGE_PATH),
                    body,
                ))
            },
            |_, raw| lifestyle_ext::decode_card_pack_response(&raw),
        )
        .await
    }
}
